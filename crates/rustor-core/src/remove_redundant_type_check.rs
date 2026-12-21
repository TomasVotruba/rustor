//! Drops an is_<type>() check that can never fail: `null === $value ||
//! !is_string($value)` keeps only the null check when $value is declared
//! `?string`, and `$items && is_array($items)` keeps only the truthy check
//! when $items is declared `array` (or `?array`). The variable's native type
//! must be certain.

use std::collections::HashSet;

use php_parser::ast::{ExprBinaryBooleanAnd, ExprBinaryBooleanOr, ExprBinaryIdentical, Node};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall::{self, is_constant, single_name_part};
use rustor_base::rule::internal::nativetype::{Kind, LazyResolver, Resolver};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{inspect, replace};

/// Removes type checks the native type already answers.
#[derive(Default)]
pub struct RemoveRedundantTypeCheck;

impl RemoveRedundantTypeCheck {
    pub fn new() -> Self {
        RemoveRedundantTypeCheck
    }
}

impl Rule for RemoveRedundantTypeCheck {
    fn name(&self) -> &'static str {
        "remove-redundant-type-check"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["is_"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, _context: &FileContext<'a>) -> bool {
        let mut reduced = HashSet::new();
        {
            let resolver = LazyResolver::new(root);
            inspect(root, &mut |node| {
                let redundant = match node {
                    Node::ExprBinaryBooleanOr(expr) => is_redundant_or(&resolver, expr),
                    Node::ExprBinaryBooleanAnd(expr) => is_redundant_and(&resolver, expr),
                    _ => false,
                };
                if redundant {
                    reduced.insert(address(node));
                }
                true
            });
        }
        if reduced.is_empty() {
            return false;
        }
        replace(root, &mut |node| {
            if !reduced.contains(&address(node)) {
                return None;
            }
            match node {
                Node::ExprBinaryBooleanOr(expr) => expr.left.take(),
                Node::ExprBinaryBooleanAnd(expr) => expr.left.take(),
                _ => None,
            }
        });
        true
    }
}

/// The kind each type-check function, lowercased, tests.
fn check_kind(name: &str) -> Option<Kind> {
    Some(match name {
        "is_string" => Kind::String,
        "is_int" | "is_integer" | "is_long" => Kind::Int,
        "is_float" | "is_double" => Kind::Float,
        "is_bool" => Kind::Bool,
        "is_array" => Kind::Array,
        "is_object" => Kind::Object,
        _ => return None,
    })
}

/// Matches `null === $value || !is_string($value)`.
fn is_redundant_or(resolver: &Resolver<'_, '_>, boolean_or: &ExprBinaryBooleanOr<'_>) -> bool {
    let Some(Node::ExprBinaryIdentical(identical)) = &boolean_or.left else {
        return false;
    };
    let Some(variable) = null_compared_variable(identical) else {
        return false;
    };
    let Some(Node::ExprBooleanNot(boolean_not)) = &boolean_or.right else {
        return false;
    };
    checked_kind(boolean_not.expr.as_ref(), variable).is_some_and(|kind| resolver.nullable_kind(variable) == kind)
}

/// Matches `$items && is_array($items)`; the truthy check already rules out
/// null.
fn is_redundant_and(resolver: &Resolver<'_, '_>, boolean_and: &ExprBinaryBooleanAnd<'_>) -> bool {
    let Some(variable @ Node::ExprVariable(_)) = &boolean_and.left else {
        return false;
    };
    checked_kind(boolean_and.right.as_ref(), variable)
        .is_some_and(|kind| resolver.kind(variable) == kind || resolver.nullable_kind(variable) == kind)
}

/// The kind an is_<type>() call on the same variable tests.
fn checked_kind(expr: Option<&Node<'_>>, variable: &Node<'_>) -> Option<Kind> {
    let call_node = expr?;
    let Node::ExprFunctionCall(call) = call_node else {
        return None;
    };
    let part = single_name_part(call.function.as_ref())?;
    let name = text(part.value).to_lowercase();
    let kind = check_kind(&name)?;
    funccall::named(call_node, &name, 1)?;
    let Some(Node::Argument(argument)) = call.args.as_deref().unwrap_or_default().first() else {
        return None;
    };
    let argument = argument.expr.as_ref()?;
    same_variable(argument, variable).then_some(kind)
}

fn null_compared_variable<'t, 'a>(identical: &'t ExprBinaryIdentical<'a>) -> Option<&'t Node<'a>> {
    let (left, right) = (identical.left.as_ref()?, identical.right.as_ref()?);
    if is_constant(left, "null") {
        return matches!(right, Node::ExprVariable(_)).then_some(right);
    }
    if is_constant(right, "null") {
        return matches!(left, Node::ExprVariable(_)).then_some(left);
    }
    None
}

fn same_variable(left: &Node<'_>, right: &Node<'_>) -> bool {
    let (Node::ExprVariable(left), Node::ExprVariable(right)) = (left, right) else {
        return false;
    };
    match (&left.name, &right.name) {
        (Some(Node::Identifier(left)), Some(Node::Identifier(right))) => left.value == right.value,
        _ => false,
    }
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

#[cfg(test)]
mod tests {
    use super::RemoveRedundantTypeCheck;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveRedundantTypeCheck::new(), source, expected);
    }

    #[test]
    fn drops_is_string_after_a_null_check_on_a_nullable_string() {
        check(
            "<?php
function run(?string $value) {
    if (null === $value || ! is_string($value)) {
        return;
    }
}
",
            "<?php
function run(?string $value) {
    if (null === $value) {
        return;
    }
}
",
        );
    }

    #[test]
    fn drops_is_array_after_a_truthy_check_on_an_array() {
        check(
            "<?php
function run($query, array $clauses) {
    if ($clauses && is_array($clauses)) {
        return;
    }
}
",
            "<?php
function run($query, array $clauses) {
    if ($clauses) {
        return;
    }
}
",
        );
    }

    #[test]
    fn drops_is_string_after_a_truthy_check_on_a_nullable_string() {
        check(
            "<?php
function run(?string $value) {
    if ($value && is_string($value)) {
        echo $value;
    }
}
",
            "<?php
function run(?string $value) {
    if ($value) {
        echo $value;
    }
}
",
        );
    }

    #[test]
    fn drops_is_int_on_a_local_from_a_nullable_int_method() {
        check(
            "<?php
final class Counter {
    public function run() {
        $count = $this->resolveCount();
        if ($count === null || ! is_int($count)) {
            return;
        }
    }
    private function resolveCount(): ?int {
        return 1;
    }
}
",
            "<?php
final class Counter {
    public function run() {
        $count = $this->resolveCount();
        if ($count === null) {
            return;
        }
    }
    private function resolveCount(): ?int {
        return 1;
    }
}
",
        );
    }

    #[test]
    fn keeps_a_check_on_another_variable() {
        let source = "<?php
function run(?string $value, mixed $another) {
    if (null === $value || ! is_string($another)) {
        return;
    }
}
";
        check(source, source);
    }

    #[test]
    fn keeps_a_docblock_only_type() {
        let source = "<?php
/**
 * @param ?string $value
 */
function run($value) {
    if (null === $value || ! is_string($value)) {
        return;
    }
}
";
        check(source, source);
    }

    #[test]
    fn keeps_a_wider_union() {
        let source = "<?php
function run(string|int|null $value) {
    if (null === $value || ! is_string($value)) {
        return;
    }
}
";
        check(source, source);
    }

    #[test]
    fn keeps_a_truthy_check_on_a_union() {
        let source = "<?php
function run(array|string $value) {
    if ($value && is_array($value)) {
        return;
    }
}
";
        check(source, source);
    }

    #[test]
    fn keeps_a_parameter_written_in_the_function() {
        let source = "<?php
function run(?string $value) {
    $value = load();
    if (null === $value || ! is_string($value)) {
        return;
    }
}
";
        check(source, source);
    }

    #[test]
    fn keeps_a_parameter_passed_by_reference() {
        let source = "<?php
function run(?string $value) {
    settype($value, 'int');
    if (null === $value || ! is_string($value)) {
        return;
    }
}
";
        check(source, source);
    }
}
