//! Guards a `getAttributes()` call on a reflector, a method PHP 8.0 added, with a `method_exists()` check.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::{lead_with_space, node_id, replace_with_parent, source, substitute};
use rustor_base::rule::internal::funccall::single_name_part;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::scope::{self, Scope};
use rustor_base::rule::internal::sideeffect;
use rustor_base::rule::internal::snippet::parse_expression;
use rustor_base::rule::internal::types::Types;

/// PHP's own classes implementing Reflector, lowercased.
const REFLECTORS: &[&str] = &[
    "reflector",
    "reflectionclass",
    "reflectionobject",
    "reflectionenum",
    "reflectionfunctionabstract",
    "reflectionfunction",
    "reflectionmethod",
    "reflectionproperty",
    "reflectionclassconstant",
    "reflectionenumunitcase",
    "reflectionenumbackedcase",
    "reflectionparameter",
    "reflectionextension",
    "reflectionzendextension",
    "reflectionattribute",
    "reflectionconstant",
];

/// Guards `getAttributes()` calls on reflectors.
#[derive(Default)]
pub struct DowngradeReflectionGetAttributes {
    registry: Option<Arc<Registry>>,
}

impl DowngradeReflectionGetAttributes {
    /// Resolves reflector subclasses declared in other files.
    pub fn with_registry(registry: Arc<Registry>) -> Self {
        Self {
            registry: Some(registry),
        }
    }
}

impl Rule for DowngradeReflectionGetAttributes {
    fn name(&self) -> &'static str {
        "downgrade-reflection-get-attributes"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["getattributes"]
    }

    /// Rewrites `$reflector->getAttributes()` into
    /// `method_exists($reflector, 'getAttributes') ? $reflector->getAttributes() : []`, unless a
    /// `method_exists()` ternary already guards it.
    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut calls = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let resolver = context.object_types(tree, self.registry.as_deref());
            let mut guarded = HashSet::new();
            scope::walk(tree, &mut |node, scope| {
                if let Node::ExprTernary(ternary) = node {
                    if ternary.cond.as_ref().is_some_and(is_method_exists_call)
                        && let Some(if_true) = &ternary.if_true
                    {
                        guarded.insert(node_id(if_true));
                    }
                    return;
                }
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                let Some(var) = call.var.as_ref() else {
                    return;
                };
                if guarded.contains(&node_id(node)) || !sideeffect::free(var) {
                    return;
                }
                if !identifier_name(call.method.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("getAttributes"))
                {
                    return;
                }
                if is_reflector(&resolver, var, scope) {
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
            let Node::ExprMethodCall(call) = &*node else {
                return None;
            };
            if !calls.remove(&node_id(node)) {
                return None;
            }
            let reflector = source(call.var.as_ref()?);
            let replacement = parse_expression(
                arena,
                &format!("method_exists({reflector}, 'getAttributes') ? $call : []"),
            )?;
            changed = true;
            let mut replacement = substitute(arena, replacement, node, parent);
            let ternary = match &mut replacement {
                Node::ExprBrackets(brackets) => brackets.expr.as_mut()?,
                other => other,
            };
            let Node::ExprTernary(ternary) = ternary else {
                return None;
            };
            let if_true = ternary.if_true.as_mut()?;
            std::mem::swap(if_true, node);
            lead_with_space(arena, if_true);
            Some(replacement)
        });
        changed
    }
}

/// Whether every class the value may be an instance of is a reflector.
fn is_reflector<'t, 'a>(resolver: &Types<'_>, value: &Node<'_>, scope: &Scope<'t, 'a>) -> bool {
    let Some(names) = resolver.object_types(value, scope) else {
        return false;
    };
    !names.is_empty()
        && names
            .iter()
            .all(|name| REFLECTORS.contains(&name.to_lowercase().as_str()) || resolver.is_subtype(name, "Reflector"))
}

/// Whether the node is a `method_exists()` call.
fn is_method_exists_call(node: &Node<'_>) -> bool {
    let Node::ExprFunctionCall(call) = node else {
        return false;
    };
    single_name_part(call.function.as_ref()).is_some_and(|part| text(part.value).eq_ignore_ascii_case("method_exists"))
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeReflectionGetAttributes;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(
            &DowngradeReflectionGetAttributes::default(),
            Version::new(8, 0),
            source,
            expected,
        );
    }

    #[test]
    fn guards_the_call() {
        check(
            r"<?php function run(\ReflectionClass $reflectionClass) { if ($reflectionClass->getAttributes('someName', 1)) {} }",
            r"<?php function run(\ReflectionClass $reflectionClass) { if (method_exists($reflectionClass, 'getAttributes') ? $reflectionClass->getAttributes('someName', 1) : []) {} }",
        );
    }

    #[test]
    fn parenthesizes_an_offset_read_on_the_result() {
        check(
            r"<?php function run(?\ReflectionClass $reflectionClass) { return $reflectionClass->getAttributes('SomeAttribute')[0] ?? null; }",
            r"<?php function run(?\ReflectionClass $reflectionClass) { return (method_exists($reflectionClass, 'getAttributes') ? $reflectionClass->getAttributes('SomeAttribute') : [])[0] ?? null; }",
        );
    }

    #[test]
    fn guards_any_reflector() {
        check(
            r"<?php function run(\ReflectionMethod $method) { return $method->getAttributes(); }",
            r"<?php function run(\ReflectionMethod $method) { return method_exists($method, 'getAttributes') ? $method->getAttributes() : []; }",
        );
    }

    #[test]
    fn skips_a_call_already_guarded() {
        let source = r"<?php function run(\ReflectionClass $reflectionClass) { return method_exists($reflectionClass, 'getAttributes') ? $reflectionClass->getAttributes() : []; }";
        check(source, source);
    }

    #[test]
    fn skips_a_non_reflection_class() {
        let source = "<?php function run(NonReflectionGetAttributes $object) { return $object->getAttributes(); }";
        check(source, source);
    }
}
