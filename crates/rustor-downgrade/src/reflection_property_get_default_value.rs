//! Downgrades `ReflectionProperty::getDefaultValue()`, which PHP 8.0 added, to a read of the declaring class's
//! default properties.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::{exact_class, node_id, replace_expression, replace_with_parent, source};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::scope;
use rustor_base::rule::internal::sideeffect;

/// Replaces `getDefaultValue()` on a ReflectionProperty.
#[derive(Default)]
pub struct ReflectionPropertyGetDefaultValue {
    class_registry: Option<Arc<Registry>>,
}

impl ReflectionPropertyGetDefaultValue {
    /// Resolves classes declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        ReflectionPropertyGetDefaultValue {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for ReflectionPropertyGetDefaultValue {
    fn name(&self) -> &'static str {
        "downgrade-reflection-property-get-default-value"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["getdefaultvalue"]
    }

    /// Rewrites `$property->getDefaultValue()` into
    /// `$property->getDeclaringClass()->getDefaultProperties()[$property->getName()] ?? null` where `$property` is
    /// proven a ReflectionProperty.
    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut calls = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let resolver = context.object_types(tree, self.class_registry.as_deref());
            scope::walk(tree, &mut |node, scope| {
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                if !call.args.as_deref().unwrap_or_default().is_empty() {
                    return;
                }
                let Some(var) = call.var.as_ref() else {
                    return;
                };
                if !sideeffect::free(var) {
                    return;
                }
                if !identifier_name(call.method.as_ref())
                    .is_some_and(|name| name.eq_ignore_ascii_case("getDefaultValue"))
                {
                    return;
                }
                if exact_class(&resolver, var, scope)
                    .is_some_and(|name| name.eq_ignore_ascii_case("ReflectionProperty"))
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
        replace_with_parent(root, &mut |node, parent| {
            if !calls.contains(&node_id(node)) {
                return None;
            }
            let Node::ExprMethodCall(call) = node else {
                return None;
            };
            let property = source(call.var.as_ref()?);
            let code =
                format!("{property}->getDeclaringClass()->getDefaultProperties()[{property}->getName()] ?? null");
            let replaced = replace_expression(arena, &code, node, parent);
            changed |= replaced.is_some();
            replaced
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::ReflectionPropertyGetDefaultValue;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(
            &ReflectionPropertyGetDefaultValue::default(),
            Version::new(8, 0),
            source,
            expected,
        );
    }

    #[test]
    fn reads_the_declaring_class_defaults() {
        check(
            "<?php use ReflectionProperty; class SomeClass { public function run(ReflectionProperty $reflectionProperty) { return $reflectionProperty->getDefaultValue(); } }",
            "<?php use ReflectionProperty; class SomeClass { public function run(ReflectionProperty $reflectionProperty) { return $reflectionProperty->getDeclaringClass()->getDefaultProperties()[$reflectionProperty->getName()] ?? null; } }",
        );
    }

    #[test]
    fn reads_a_local_holding_a_new_property_reflection() {
        check(
            "<?php function run() { $property = new \\ReflectionProperty('Foo', 'bar'); return $property->getDefaultValue(); }",
            "<?php function run() { $property = new \\ReflectionProperty('Foo', 'bar'); return $property->getDeclaringClass()->getDefaultProperties()[$property->getName()] ?? null; }",
        );
    }

    #[test]
    fn skips_a_nullable_reflection() {
        check(
            "<?php function run(?\\ReflectionProperty $property) { return $property->getDefaultValue(); }",
            "<?php function run(?\\ReflectionProperty $property) { return $property->getDefaultValue(); }",
        );
    }

    #[test]
    fn skips_another_class() {
        check(
            "<?php function run(SomeClassHasGetDefaultValue $someClass) { return $someClass->getDefaultValue(); }",
            "<?php function run(SomeClassHasGetDefaultValue $someClass) { return $someClass->getDefaultValue(); }",
        );
    }

    #[test]
    fn skips_an_unknown_type() {
        check(
            "<?php function run($phpPropertyReflection) { $reflectionProperty = $phpPropertyReflection->getNativeReflection(); return is_array($reflectionProperty->getDefaultValue()); }",
            "<?php function run($phpPropertyReflection) { $reflectionProperty = $phpPropertyReflection->getNativeReflection(); return is_array($reflectionProperty->getDefaultValue()); }",
        );
    }
}
