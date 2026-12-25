//! Downgrades `instanceof \Stringable`, an interface PHP 8.0 added, to the
//! `__toString()` check it stands for.

use std::collections::HashMap;

use php_parser::ast::{ExprInstanceOf, Node};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::{node_id, replace_expression, replace_with_parent, source};
use rustor_base::rule::internal::flow::{Atom, Type};
use rustor_base::rule::internal::nodewalk::inspect;
use rustor_base::rule::internal::sideeffect;

/// Replaces `instanceof \Stringable` with `method_exists()`.
#[derive(Default)]
pub struct DowngradeInstanceofStringable;

impl Rule for DowngradeInstanceofStringable {
    fn name(&self) -> &'static str {
        "downgrade-instanceof-stringable"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["stringable"]
    }

    /// Rewrites every `instanceof \Stringable` into
    /// `is_object($value) && method_exists($value, '__toString')`, dropping the
    /// is_object() check when the value is a typed object.
    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let objects = typed_objects(root, context);
        if objects.is_empty() {
            return false;
        }
        let mut changed = false;
        replace_with_parent(root, &mut |node, parent| {
            let &is_object = objects.get(&node_id(node))?;
            let Node::ExprInstanceOf(instance_of) = node else {
                return None;
            };
            let expr = instance_of.expr.as_ref()?;
            let value = source(expr);
            let method_exists = format!("method_exists({value}, '__toString')");
            let code = if is_object {
                method_exists
            } else if sideeffect::free(expr) {
                format!("is_object({value}) && {method_exists}")
            } else {
                return None;
            };
            let replaced = replace_expression(context.arena, &code, node, parent);
            changed |= replaced.is_some();
            replaced
        });
        changed
    }
}

/// Per `instanceof \Stringable` of the tree, by node id, whether its value is
/// a typed object.
fn typed_objects<'a>(root: &Node<'a>, context: &FileContext<'a>) -> HashMap<usize, bool> {
    let mut checks = std::vec::Vec::new();
    inspect(root, &mut |node| {
        if let Node::ExprInstanceOf(instance_of) = node
            && is_stringable(instance_of)
        {
            checks.push(node);
        }
        true
    });
    if checks.is_empty() {
        return HashMap::new();
    }
    let types = context.file_object_types(root);
    checks
        .into_iter()
        .filter_map(|node| {
            let Node::ExprInstanceOf(instance_of) = node else {
                return None;
            };
            let expr = instance_of.expr.as_ref()?;
            Some((node_id(node), types.bound(expr).is_some_and(is_object)))
        })
        .collect()
}

/// Whether every value of the type is an object.
fn is_object(known: &Type) -> bool {
    !known.is_never() && known.atoms().iter().all(Atom::is_object)
}

fn is_stringable(instance_of: &ExprInstanceOf<'_>) -> bool {
    let Some(class) = instance_of.class.as_ref() else {
        return false;
    };
    if !matches!(
        class,
        Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_)
    ) {
        return false;
    }
    resolved_name(class).is_some_and(|name| name.eq_ignore_ascii_case("Stringable"))
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeInstanceofStringable;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradeInstanceofStringable, Version::new(8, 0), source, expected);
    }

    #[test]
    fn rewrites_an_untyped_value() {
        check(
            "<?php function run($obj) { return $obj instanceof \\Stringable; }",
            "<?php function run($obj) { return is_object($obj) && method_exists($obj, '__toString'); }",
        );
    }

    #[test]
    fn drops_the_is_object_check_on_a_typed_object() {
        check(
            "<?php function run(object $obj) { return $obj instanceof \\Stringable; }",
            "<?php function run(object $obj) { return method_exists($obj, '__toString'); }",
        );
    }

    #[test]
    fn resolves_an_imported_name() {
        check(
            "<?php namespace App; use Stringable; function run($obj) { return $obj instanceof Stringable; }",
            "<?php namespace App; use Stringable; function run($obj) { return is_object($obj) && method_exists($obj, '__toString'); }",
        );
    }

    #[test]
    fn parenthesizes_under_a_negation() {
        check(
            "<?php if (! $obj instanceof \\Stringable) {}",
            "<?php if (! (is_object($obj) && method_exists($obj, '__toString'))) {}",
        );
    }

    #[test]
    fn skips_a_namespaced_class_of_the_same_short_name() {
        let source = "<?php namespace App; function run($obj) { return $obj instanceof Stringable; }";
        check(source, source);
    }

    #[test]
    fn skips_another_class() {
        let source = "<?php function run($obj) { return $obj instanceof \\stdClass; }";
        check(source, source);
    }
}
