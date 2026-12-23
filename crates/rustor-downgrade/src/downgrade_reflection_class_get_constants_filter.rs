//! Replaces a `ReflectionClass::getConstants()` call with a visibility filter, an argument PHP 8.0 added, with a
//! walk over the reflection constants.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Arena, Node, Vec};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::{
    Parent, exact_class, lead_with_space, node_id, source, substitute, whitespace,
};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{indentation, leading_token, rewrite_statements, set_leading_trivia};
use rustor_base::rule::internal::scope::{self, Scope};
use rustor_base::rule::internal::snippet::{parse_expression, parse_statements};
use rustor_base::rule::internal::types::Types;
use rustor_base::rule::internal::variablescope::{count_variable, has_hidden_access};

/// Each filter constant with the ReflectionClassConstant method testing it.
const VISIBILITY_METHODS: &[(&str, &str)] = &[
    ("IS_PUBLIC", "isPublic"),
    ("IS_PROTECTED", "isProtected"),
    ("IS_PRIVATE", "isPrivate"),
];

/// Replaces a filtered `getConstants()` assignment.
#[derive(Default)]
pub struct DowngradeReflectionClassGetConstantsFilter {
    registry: Option<Arc<Registry>>,
}

impl DowngradeReflectionClassGetConstantsFilter {
    /// Resolves ReflectionClass subclasses declared in other files.
    pub fn with_registry(registry: Arc<Registry>) -> Self {
        Self {
            registry: Some(registry),
        }
    }
}

/// The reflection class source of one `$constants = $reflectionClass->getConstants(FILTER);` statement and the
/// visibility methods its filter asks for.
struct Rewrite {
    reflection_class: String,
    methods: std::vec::Vec<&'static str>,
}

impl Rule for DowngradeReflectionClassGetConstantsFilter {
    fn name(&self) -> &'static str {
        "downgrade-reflection-class-get-constants-filter"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["getconstants"]
    }

    /// Rewrites each `$constants = $reflectionClass->getConstants(FILTER);` statement, `$reflectionClass` proven
    /// a ReflectionClass and FILTER made of ReflectionClassConstant visibility constants.
    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut rewrites = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = context.object_types(tree, self.registry.as_deref());
            scope::walk(tree, &mut |node, scope| {
                if let Some(rewrite) = find_rewrite(tree, node, &resolver, scope) {
                    rewrites.insert(node_id(node), rewrite);
                }
            });
        }
        if rewrites.is_empty() {
            return false;
        }

        let arena = context.arena;
        let mut changed = false;
        rewrite_statements(root, &mut |statements| {
            if !statements
                .iter()
                .any(|statement| rewrites.contains_key(&node_id(statement)))
            {
                return;
            }
            let original = std::mem::replace(statements, Vec::new_in(arena));
            for mut statement in original {
                let Some(found) = rewrites.get(&node_id(&statement)) else {
                    statements.push(statement);
                    continue;
                };
                match walk_statements(arena, &mut statement, found) {
                    Some(added) => {
                        changed = true;
                        statements.extend(added);
                        statements.push(statement);
                    }
                    None => statements.push(statement),
                }
            }
        });
        changed
    }
}

fn find_rewrite<'t, 'a>(
    root: &'t Node<'a>,
    node: &'t Node<'a>,
    resolver: &Types<'_>,
    scope: &Scope<'t, 'a>,
) -> Option<Rewrite> {
    let Node::StmtExpression(statement) = node else {
        return None;
    };
    let Some(Node::ExprAssign(assign)) = &statement.expr else {
        return None;
    };
    let Some(Node::ExprMethodCall(call)) = &assign.expr else {
        return None;
    };
    let [argument] = call.args.as_deref().unwrap_or_default() else {
        return None;
    };
    if !identifier_name(call.method.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("getConstants")) {
        return None;
    }
    let Node::Argument(argument) = argument else {
        return None;
    };
    if argument.name.is_some() || argument.variadic_tkn.is_some() {
        return None;
    }
    let methods = filter_methods(argument.expr.as_ref()?)?;
    if !free_names(root, scope) {
        return None;
    }
    let var = call.var.as_ref()?;
    if !exact_class(resolver, var, scope).is_some_and(|class_name| class_name.eq_ignore_ascii_case("ReflectionClass")) {
        return None;
    }
    Some(Rewrite {
        reflection_class: source(var),
        methods,
    })
}

/// Builds the statements collecting the filtered constants, to put before the original assignment, which now
/// assigns the result.
fn walk_statements<'a>(arena: &'a Arena, statement: &mut Node<'a>, found: &Rewrite) -> Option<Vec<'a, Node<'a>>> {
    let indent = indentation(statement);
    let mut code = format!(
        "$reflectionClassConstants = {}->getReflectionConstants();\n",
        found.reflection_class
    );
    code.push_str(&format!("{indent}$result = [];\n"));
    code.push_str(&format!(
        "{indent}array_walk($reflectionClassConstants, function ($value) use (&$result) {{\n"
    ));
    for method in &found.methods {
        code.push_str(&format!("{indent}    if ($value->{method}()) {{\n"));
        code.push_str(&format!(
            "{indent}        $result[$value->getName()] = $value->getValue();\n"
        ));
        code.push_str(&format!("{indent}    }}\n"));
    }
    code.push_str(&format!("{indent}}});"));
    let mut added = parse_statements(arena, &code)?;
    if added.len() != 3 {
        return None;
    }
    let mut result = parse_expression(arena, "$result")?;

    let first = added.remove(0);
    let first = substitute(arena, first, statement, Parent::NONE);
    added.insert(0, first);
    lead_with_space(arena, &mut result);
    if let Node::StmtExpression(expression) = statement
        && let Some(Node::ExprAssign(assign)) = expression.expr.as_mut()
    {
        assign.expr = Some(result);
    }
    if leading_token(statement).is_some() {
        set_leading_trivia(arena, statement, whitespace(arena, &format!("\n{indent}")));
    }
    Some(added)
}

/// Resolves a filter of ReflectionClassConstant visibility constants, joined with `|`, to the methods testing
/// them in written order.
fn filter_methods(filter: &Node<'_>) -> Option<std::vec::Vec<&'static str>> {
    let mut methods = std::vec::Vec::new();
    collect(filter, &mut methods).then_some(methods)
}

fn collect(expr: &Node<'_>, methods: &mut std::vec::Vec<&'static str>) -> bool {
    if let Node::ExprBinaryBitwiseOr(bitwise_or) = expr {
        return bitwise_or.left.as_ref().is_some_and(|left| collect(left, methods))
            && bitwise_or.right.as_ref().is_some_and(|right| collect(right, methods));
    }
    let Node::ExprClassConstFetch(fetch) = expr else {
        return false;
    };
    let Some(class) = fetch.class.as_ref() else {
        return false;
    };
    if !matches!(class, Node::Name(_) | Node::NameFullyQualified(_)) {
        return false;
    }
    if resolved_name(class) != Some("ReflectionClassConstant") {
        return false;
    }
    let Some(constant) = identifier_name(fetch.r#const.as_ref()) else {
        return false;
    };
    let Some((_, method)) = VISIBILITY_METHODS.iter().find(|(name, _)| *name == constant) else {
        return false;
    };
    if !methods.contains(method) {
        methods.push(method);
    }
    true
}

/// Whether the variables the rewrite introduces are unused in the scope it lands in.
fn free_names<'t, 'a>(root: &'t Node<'a>, scope: &Scope<'t, 'a>) -> bool {
    let body = scope.function.unwrap_or(root);
    if has_hidden_access(body) {
        return false;
    }
    count_variable(body, "$reflectionClassConstants") == 0 && count_variable(body, "$result") == 0
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeReflectionClassGetConstantsFilter;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(
            &DowngradeReflectionClassGetConstantsFilter::default(),
            Version::new(8, 0),
            source,
            expected,
        );
    }

    #[test]
    fn walks_the_reflection_constants() {
        check(
            "<?php\n$reflectionClass = new \\ReflectionClass(Foo::class);\n$constants = $reflectionClass->getConstants(\\ReflectionClassConstant::IS_PUBLIC | \\ReflectionClassConstant::IS_PUBLIC | \\ReflectionClassConstant::IS_PRIVATE);\n",
            "<?php\n$reflectionClass = new \\ReflectionClass(Foo::class);\n$reflectionClassConstants = $reflectionClass->getReflectionConstants();\n$result = [];\narray_walk($reflectionClassConstants, function ($value) use (&$result) {\n    if ($value->isPublic()) {\n        $result[$value->getName()] = $value->getValue();\n    }\n    if ($value->isPrivate()) {\n        $result[$value->getName()] = $value->getValue();\n    }\n});\n$constants = $result;\n",
        );
    }

    #[test]
    fn keeps_the_indentation_of_a_method_body() {
        check(
            "<?php\nclass Some\n{\n    public function run(\\ReflectionClass $class)\n    {\n        $constants = $class->getConstants(\\ReflectionClassConstant::IS_PROTECTED);\n    }\n}\n",
            "<?php\nclass Some\n{\n    public function run(\\ReflectionClass $class)\n    {\n        $reflectionClassConstants = $class->getReflectionConstants();\n        $result = [];\n        array_walk($reflectionClassConstants, function ($value) use (&$result) {\n            if ($value->isProtected()) {\n                $result[$value->getName()] = $value->getValue();\n            }\n        });\n        $constants = $result;\n    }\n}\n",
        );
    }

    #[test]
    fn skips_a_scope_already_using_the_result_name() {
        let source = "<?php\nfunction run(\\ReflectionClass $class) { $result = 1; $constants = $class->getConstants(\\ReflectionClassConstant::IS_PUBLIC); }\n";
        check(source, source);
    }

    #[test]
    fn skips_another_constant_class() {
        let source = "<?php\n$reflectionClass = new \\ReflectionClass(Foo::class);\n$constants = $reflectionClass->getConstants(SOMEOTHERCLASS::IS_PUBLIC);\n";
        check(source, source);
    }

    #[test]
    fn skips_a_call_without_a_filter() {
        let source = "<?php\n$reflectionClass = new \\ReflectionClass(Foo::class);\n$constants = $reflectionClass->getConstants();\n$other = $reflectionClass->getConstants(null);\n";
        check(source, source);
    }
}
