//! Drops a `true` operand of `&&`: `true && $a` and `$a && true` become `$a`.
//! `&&` always yields a bool while `$a` may not, so the operand is cast to bool
//! unless its type, or the `@var` of a property, proves it a bool, or the `&&` sits where only its
//! truthiness counts - a condition, or an operand of `!`, `&&` or `||`.

use std::collections::HashSet;

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::boolexpr::{cast, is_true};
use rustor_base::rule::internal::flow::Type;
use rustor_base::rule::internal::nativetype::{Kind, LazyResolver};
use rustor_base::rule::internal::nodeutil::node_id;
use rustor_base::rule::internal::nodewalk::{inspect, leading_token, replace, set_leading_trivia};

/// Removes `&& true` and `true &&`.
#[derive(Default)]
pub struct RemoveAndTrue;

impl RemoveAndTrue {
    pub fn new() -> Self {
        RemoveAndTrue
    }
}

impl Rule for RemoveAndTrue {
    fn name(&self) -> &'static str {
        "remove-and-true"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["true"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let conditions = collect_conditions(root);
        let bools = collect_bools(root, context);
        let arena = context.arena;
        let mut changed = false;
        replace(root, &mut |node| {
            let is_condition = conditions.contains(&node_id(node));
            let Node::ExprBinaryBooleanAnd(and) = node else {
                return None;
            };
            let (left, right) = (and.left.as_ref()?, and.right.as_ref()?);
            let drop_left = if is_all_true(left) {
                true
            } else if is_all_true(right) {
                false
            } else {
                return None;
            };
            let kept = if drop_left { right } else { left };
            let needs_cast = !is_condition && !bools.contains(&node_id(kept));
            changed = true;
            if drop_left {
                // the kept operand moves into the place of the dropped one
                let trivia = leading_token(left).map(|token| token.free_floating);
                let mut kept = and.right.take()?;
                if let Some(trivia) = trivia
                    && leading_token(&kept).is_some()
                {
                    set_leading_trivia(arena, &mut kept, trivia);
                }
                return Some(if needs_cast { cast(arena, kept) } else { kept });
            }
            let kept = and.left.take()?;
            Some(if needs_cast { cast(arena, kept) } else { kept })
        });
        changed
    }
}

/// Whether an expression is `true` or an `&&` chain of them.
fn is_all_true(expr: &Node<'_>) -> bool {
    if is_true(expr) {
        return true;
    }
    matches!(expr, Node::ExprBinaryBooleanAnd(and)
        if and.left.as_ref().is_some_and(is_all_true) && and.right.as_ref().is_some_and(is_all_true))
}

/// The `&&` operands whose type is bool, a property fetch by its `@var` too, as Rector reads it.
fn collect_bools<'a>(root: &Node<'a>, context: &FileContext<'a>) -> HashSet<usize> {
    let resolver = LazyResolver::cached(root, context);
    let mut types = None;
    let mut is_documented_bool = |operand: &Node<'_>| {
        matches!(operand, Node::ExprPropertyFetch(_) | Node::ExprStaticPropertyFetch(_))
            && types
                .get_or_insert_with(|| context.file_types_alone(root))
                .documented(operand)
                .is_some_and(Type::is_bool)
    };
    let mut bools = HashSet::new();
    inspect(root, &mut |node| {
        if let Node::ExprBinaryBooleanAnd(and) = node {
            for operand in [and.left.as_ref(), and.right.as_ref()].into_iter().flatten() {
                if resolver.kind(operand) == Kind::Bool || is_documented_bool(operand) {
                    bools.insert(node_id(operand));
                }
            }
        }
        true
    });
    bools
}

/// The expressions whose value only counts as a bool.
fn collect_conditions(root: &Node<'_>) -> HashSet<usize> {
    let mut conditions = HashSet::new();
    let mut mark = |expr: Option<&Node<'_>>| {
        let mut expr = expr;
        while let Some(Node::ExprBrackets(brackets)) = expr {
            expr = brackets.expr.as_ref();
        }
        if let Some(expr) = expr {
            conditions.insert(node_id(expr));
        }
    };
    inspect(root, &mut |node| {
        match node {
            Node::StmtIf(node) => mark(node.cond.as_ref()),
            Node::StmtElseIf(node) => mark(node.cond.as_ref()),
            Node::StmtWhile(node) => mark(node.cond.as_ref()),
            Node::StmtDo(node) => mark(node.cond.as_ref()),
            Node::ExprTernary(node) if node.if_true.is_some() => mark(node.cond.as_ref()),
            Node::ExprBooleanNot(node) => mark(node.expr.as_ref()),
            Node::ExprBinaryBooleanAnd(node) => {
                mark(node.left.as_ref());
                mark(node.right.as_ref());
            }
            Node::ExprBinaryBooleanOr(node) => {
                mark(node.left.as_ref());
                mark(node.right.as_ref());
            }
            _ => {}
        }
        true
    });
    conditions
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveAndTrue::new(), source, expected);
    }

    #[test]
    fn drops_true_operands_next_to_a_comparison() {
        check(
            r"<?php
$isTrue = true && 5 === 1;
$isFalse = true && true && 5 === 1;
$isBoth = true && true;
$isLast = isset($value) && TRUE;",
            r"<?php
$isTrue = 5 === 1;
$isFalse = 5 === 1;
$isBoth = true;
$isLast = isset($value);",
        );
    }

    #[test]
    fn drops_true_where_only_truthiness_counts() {
        check(
            r"<?php
if ($value && true) {
    return 1;
}
while (true && $next) {
}
$result = ($value && true) ? 1 : 2;
$negated = !(true && $value);
$both = $other || ($value && true);",
            r"<?php
if ($value) {
    return 1;
}
while ($next) {
}
$result = ($value) ? 1 : 2;
$negated = !($value);
$both = $other || ($value);",
        );
    }

    #[test]
    fn casts_an_operand_that_may_not_be_a_bool() {
        check(
            r"<?php
$result = true && $value;
$other = getValue() && true;
return $value && true;",
            r"<?php
$result = (bool) $value;
$other = (bool) getValue();
return (bool) $value;",
        );
    }

    #[test]
    fn keeps_a_bool_value_and_casts_others() {
        check(
            r"<?php
final class CastNonBool
{
    /**
     * @param mixed $id
     */
    public function isValid($id): bool
    {
        return $id && true;
    }

    public function isActive(bool $isActive): bool
    {
        return $isActive && true;
    }

    public function hasItems(array $items, ?string $name): array
    {
        return [true && $items, ($name ?? '') && true];
    }
}",
            r"<?php
final class CastNonBool
{
    /**
     * @param mixed $id
     */
    public function isValid($id): bool
    {
        return (bool) $id;
    }

    public function isActive(bool $isActive): bool
    {
        return $isActive;
    }

    public function hasItems(array $items, ?string $name): array
    {
        return [(bool) $items, (bool) ($name ?? '')];
    }
}",
        );
    }

    #[test]
    fn keeps_an_and_without_a_true_operand() {
        let source = r"<?php
$result = !$this->isBoolAssert && $expected;";
        check(source, source);
    }

    #[test]
    fn keeps_a_property_documented_as_a_bool_uncast() {
        check(
            r"<?php
class SomeClass
{
    /** @var bool */
    private $enabled = false;
    /** @var int */
    private $count = 0;

    public function run()
    {
        return [$this->enabled && true, $this->count && true];
    }
}",
            r"<?php
class SomeClass
{
    /** @var bool */
    private $enabled = false;
    /** @var int */
    private $count = 0;

    public function run()
    {
        return [$this->enabled, (bool) $this->count];
    }
}",
        );
    }
}
