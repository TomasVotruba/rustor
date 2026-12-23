//! Guards a PHP 8.1 `ReflectionClass::isEnum()` call with `method_exists()`,
//! falling back to false where the method does not exist.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{ExprVariable, IntoNode, Node};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::{expression, is_instance, node_id};
use rustor_base::rule::internal::funccall::single_name_part;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{self, clone, inspect, leading_token, set_leading_trivia};
use rustor_base::rule::internal::scope;

/// Wraps `$reflectionClass->isEnum()` in a `method_exists()` ternary.
#[derive(Default)]
pub struct DowngradeIsEnum {
    class_registry: Option<Arc<Registry>>,
}

impl DowngradeIsEnum {
    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        DowngradeIsEnum {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for DowngradeIsEnum {
    fn name(&self) -> &'static str {
        "downgrade-is-enum"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["isenum"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut calls = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let mut guarded = HashSet::new();
            inspect(tree, &mut |node| {
                if let Node::ExprTernary(ternary) = node
                    && ternary.cond.as_ref().is_some_and(is_method_exists)
                    && let Some(if_true) = ternary.if_true.as_ref()
                {
                    guarded.insert(node_id(if_true));
                }
                true
            });
            let resolver = context.object_types(tree, self.class_registry.as_deref());
            scope::walk(tree, &mut |node, scope| {
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                if guarded.contains(&node_id(node)) {
                    return;
                }
                if !identifier_name(call.method.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("isEnum")) {
                    return;
                }
                if call
                    .var
                    .as_ref()
                    .is_some_and(|var| is_instance(&resolver, var, scope, "ReflectionClass"))
                {
                    calls.insert(node_id(node));
                }
            });
        }
        if calls.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        nodewalk::replace(root, &mut |node| {
            if !calls.remove(&node_id(node)) {
                return None;
            }
            let Node::ExprMethodCall(call) = node else {
                return None;
            };
            let var = clone(arena, call.var.as_ref()?);
            let trivia = leading_token(node).and_then(|leading| leading.free_floating);
            changed = true;
            let call = std::mem::replace(node, ExprVariable::default().node(arena));
            let nodes = HashMap::from([("var", var), ("call", call)]);
            let mut replacement = expression(arena, "method_exists($__var, 'isEnum') ? $__call : false", nodes)?;
            set_leading_trivia(arena, &mut replacement, trivia);
            Some(replacement)
        });
        changed
    }
}

fn is_method_exists(node: &Node<'_>) -> bool {
    let Node::ExprFunctionCall(call) = node else {
        return false;
    };
    single_name_part(call.function.as_ref()).is_some_and(|part| text(part.value).eq_ignore_ascii_case("method_exists"))
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeIsEnum;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradeIsEnum::default(), Version::new(8, 1), source, expected);
    }

    #[test]
    fn guards_is_enum_on_a_reflection_class_parameter() {
        check(
            "<?php function run(\\ReflectionClass $reflectionClass) { return $reflectionClass->isEnum(); }",
            "<?php function run(\\ReflectionClass $reflectionClass) { return method_exists($reflectionClass, 'isEnum') ? $reflectionClass->isEnum() : false; }",
        );
    }

    #[test]
    fn guards_is_enum_on_a_new_reflection_object() {
        check(
            "<?php $reflection = new \\ReflectionObject($object); $isEnum = $reflection->isEnum();",
            "<?php $reflection = new \\ReflectionObject($object); $isEnum = method_exists($reflection, 'isEnum') ? $reflection->isEnum() : false;",
        );
    }

    #[test]
    fn leaves_an_already_guarded_call_untouched() {
        let source = "<?php function run(\\ReflectionClass $reflectionClass) { return method_exists($reflectionClass, 'isEnum') ? $reflectionClass->isEnum() : false; }";
        check(source, source);
    }

    #[test]
    fn leaves_is_enum_on_an_unknown_type_untouched() {
        let source = "<?php function run($value) { return $value->isEnum(); }";
        check(source, source);
    }
}
