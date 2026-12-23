//! Replaces the PHP 8.2 `ReflectionMethod::hasPrototype()` with an immediately invoked closure that calls
//! `getPrototype()` and catches the `ReflectionException` it throws when the method has no prototype.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::{expression, is_instance, node_id};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{
    indentation, inspect, leading_token, replace, rewrite_statements, set_leading_trivia,
};
use rustor_base::rule::internal::scope;

/// Rewrites `hasPrototype()` calls on a ReflectionMethod.
#[derive(Default)]
pub struct DowngradeReflectionMethodHasPrototype {
    class_registry: Option<Arc<Registry>>,
}

impl DowngradeReflectionMethodHasPrototype {
    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        DowngradeReflectionMethodHasPrototype {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for DowngradeReflectionMethodHasPrototype {
    fn name(&self) -> &'static str {
        "downgrade-reflection-method-has-prototype"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["hasprototype"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut calls = HashSet::new();
        let mut variables = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let resolver = context.object_types(tree, self.class_registry.as_deref());
            scope::walk(tree, &mut |node, scope| match node {
                Node::ExprVariable(variable) => {
                    if let Some(name) = identifier_name(variable.name.as_ref()) {
                        variables.insert(name.to_string());
                    }
                }
                Node::ExprMethodCall(call) => {
                    if !identifier_name(call.method.as_ref())
                        .is_some_and(|name| name.eq_ignore_ascii_case("hasPrototype"))
                        || is_first_class_callable(call.args.as_deref().unwrap_or_default())
                    {
                        return;
                    }
                    if call
                        .var
                        .as_ref()
                        .is_some_and(|var| is_instance(&resolver, var, scope, "ReflectionMethod"))
                    {
                        calls.insert(node_id(node));
                    }
                }
                _ => {}
            });
        }
        if calls.is_empty() {
            return false;
        }

        // the innermost statement holding a call sets the closure's indentation
        let mut indents: HashMap<usize, String> = HashMap::new();
        rewrite_statements(root, &mut |statements| {
            for statement in statements.iter() {
                let indent = indentation(statement);
                inspect(statement, &mut |node| {
                    if calls.contains(&node_id(node)) {
                        indents.insert(node_id(node), indent.clone());
                    }
                    true
                });
            }
        });

        let arena = context.arena;
        let parameter = parameter_name(&variables);
        let mut changed = false;
        replace(root, &mut |node| {
            let id = node_id(node);
            if !calls.remove(&id) {
                return None;
            }
            let trivia = leading_token(node)?.free_floating;
            let Node::ExprMethodCall(call) = node else {
                return None;
            };
            let indent = indents.get(&id).map_or("", String::as_str);
            let code = format!(
                "(function (\\ReflectionMethod {parameter}): bool {{\n\
                 {indent}    try {{\n\
                 {indent}        {parameter}->getPrototype();\n\
                 {indent}        return true;\n\
                 {indent}    }} catch (\\ReflectionException) {{\n\
                 {indent}        return false;\n\
                 {indent}    }}\n\
                 {indent}}})($__var)"
            );
            changed = true;
            let var = call.var.take()?;
            let mut replacement = expression(arena, &code, HashMap::from([("var", var)]))?;
            set_leading_trivia(arena, &mut replacement, trivia);
            Some(replacement)
        });
        changed
    }
}

/// `$reflectionMethod`, numbered from 2 when the file already uses the name, as Rector counts it.
fn parameter_name(variables: &HashSet<String>) -> String {
    let mut name = "$reflectionMethod".to_string();
    let mut count = 2;
    while variables.contains(&name) {
        name = format!("$reflectionMethod{count}");
        count += 1;
    }
    name
}

fn is_first_class_callable(arguments: &[Node<'_>]) -> bool {
    let [Node::Argument(argument)] = arguments else {
        return false;
    };
    argument.placeholder_tkn.is_some() || (argument.variadic_tkn.is_some() && argument.expr.is_none())
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeReflectionMethodHasPrototype;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(
            &DowngradeReflectionMethodHasPrototype::default(),
            Version::new(8, 2),
            source,
            expected,
        );
    }

    #[test]
    fn replaces_has_prototype_on_a_reflection_method_parameter() {
        check(
            r"<?php
function checkPrototype(\ReflectionMethod $method): bool
{
    return $method->hasPrototype();
}",
            r"<?php
function checkPrototype(\ReflectionMethod $method): bool
{
    return (function (\ReflectionMethod $reflectionMethod): bool {
        try {
            $reflectionMethod->getPrototype();
            return true;
        } catch (\ReflectionException) {
            return false;
        }
    })($method);
}",
        );
    }

    #[test]
    fn numbers_the_closure_parameter_when_the_name_is_taken() {
        check(
            r"<?php
function checkPrototype(\ReflectionMethod $reflectionMethod): bool
{
    return $reflectionMethod->hasPrototype();
}",
            r"<?php
function checkPrototype(\ReflectionMethod $reflectionMethod): bool
{
    return (function (\ReflectionMethod $reflectionMethod2): bool {
        try {
            $reflectionMethod2->getPrototype();
            return true;
        } catch (\ReflectionException) {
            return false;
        }
    })($reflectionMethod);
}",
        );
    }

    #[test]
    fn replaces_has_prototype_on_a_parameter_reassigned_to_its_prototype() {
        check(
            r"<?php
function resolve(\ReflectionMethod $method): \ReflectionMethod
{
    if ($method->hasPrototype()) {
        $method = $method->getPrototype();
    }
    return $method;
}",
            r"<?php
function resolve(\ReflectionMethod $method): \ReflectionMethod
{
    if ((function (\ReflectionMethod $reflectionMethod): bool {
        try {
            $reflectionMethod->getPrototype();
            return true;
        } catch (\ReflectionException) {
            return false;
        }
    })($method)) {
        $method = $method->getPrototype();
    }
    return $method;
}",
        );
    }

    #[test]
    fn skips_a_first_class_callable() {
        check(
            r"<?php function run(\ReflectionMethod $method) { return $method->hasPrototype(...); }",
            r"<?php function run(\ReflectionMethod $method) { return $method->hasPrototype(...); }",
        );
    }

    #[test]
    fn skips_another_type() {
        check(
            "<?php function run(SomeCustomReflection $method) { return $method->hasPrototype(); }",
            "<?php function run(SomeCustomReflection $method) { return $method->hasPrototype(); }",
        );
    }
}
