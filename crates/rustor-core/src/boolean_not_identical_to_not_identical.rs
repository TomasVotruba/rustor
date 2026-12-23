//! Turns a negated identity check of two bools, `!$a === $b` or `!($a === $b)`, into `$a !== $b`. Both
//! operands must provably be bools - judged from syntax, a typed parameter or a `$this->method()` declaring
//! a bool return - as `!$a` casts a non-bool `$a`.

use std::collections::HashMap;

use php_parser::ast::{Arena, ExprBinaryNotIdentical, IntoNode, Node};
use php_parser::token::{Token, TokenId};
use php_parser::visitor::walk::for_each_child;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nativetype::{self, Kind};
use rustor_base::rule::internal::nodewalk;
use rustor_base::rule::internal::precedence;
use rustor_base::rule::internal::tokens;

/// Replaces a negated `===` between bools with `!==`.
#[derive(Default)]
pub struct BooleanNotIdenticalToNotIdentical;

#[derive(Clone, Copy)]
enum Action {
    /// `!$a === $b`
    NegatedLeft,
    /// `!($a === $b)`, the brackets kept for the surrounding operator.
    KeepBrackets,
    /// `!($a === $b)`
    Unwrap,
}

impl Rule for BooleanNotIdenticalToNotIdentical {
    fn name(&self) -> &'static str {
        "boolean-not-identical-to-not-identical"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut actions = HashMap::new();
        {
            let resolver = nativetype::LazyResolver::cached(root, context);
            let tree: &Node<'a> = root;
            for_each_child(tree, &mut |child| decide(child, tree, &resolver, &mut actions));
        }
        if actions.is_empty() {
            return false;
        }
        let arena = context.arena;
        nodewalk::replace(root, &mut |node| {
            let action = actions.get(&address(node)).copied()?;
            build(arena, node, action)
        });
        true
    }
}

fn address(node: &Node<'_>) -> usize {
    match node {
        Node::ExprBinaryIdentical(identical) => std::ptr::from_ref(&**identical) as *const () as usize,
        Node::ExprBooleanNot(not) => std::ptr::from_ref(&**not) as *const () as usize,
        _ => 0,
    }
}

fn decide<'t, 'a>(
    node: &'t Node<'a>,
    parent: &'t Node<'a>,
    resolver: &nativetype::Resolver<'_, '_>,
    actions: &mut HashMap<usize, Action>,
) {
    if let Some(action) = action(node, parent, resolver) {
        actions.insert(address(node), action);
    }
    for_each_child(node, &mut |child| decide(child, node, resolver, actions));
}

fn action(node: &Node<'_>, parent: &Node<'_>, resolver: &nativetype::Resolver<'_, '_>) -> Option<Action> {
    match node {
        Node::ExprBinaryIdentical(identical) => {
            let Some(Node::ExprBooleanNot(not)) = identical.left.as_ref() else {
                return None;
            };
            let operand = not.expr.as_ref()?;
            let right = identical.right.as_ref()?;
            (are_bools(operand, right, resolver)
                && precedence::binds_tighter(operand, precedence::EQUALITY)
                && can_take_over_trivia(operand))
            .then_some(Action::NegatedLeft)
        }
        Node::ExprBooleanNot(not) => {
            let Some(Node::ExprBrackets(brackets)) = not.expr.as_ref() else {
                return None;
            };
            let Some(Node::ExprBinaryIdentical(identical)) = brackets.expr.as_ref() else {
                return None;
            };
            let left = identical.left.as_ref()?;
            if !are_bools(left, identical.right.as_ref()?, resolver) {
                return None;
            }
            let open_comments = nodewalk::token_comments(brackets.open_parenthesis_tkn);
            if precedence::needs_brackets(parent, precedence::EQUALITY) {
                return open_comments.is_empty().then_some(Action::KeepBrackets);
            }
            (open_comments.is_empty()
                && nodewalk::token_comments(brackets.close_parenthesis_tkn).is_empty()
                && can_take_over_trivia(left))
            .then_some(Action::Unwrap)
        }
        _ => None,
    }
}

fn are_bools(left: &Node<'_>, right: &Node<'_>, resolver: &nativetype::Resolver<'_, '_>) -> bool {
    resolver.kind(left) == Kind::Bool && resolver.kind(right) == Kind::Bool
}

/// Whether the operand can take over the dropped `!` trivia: its own leading trivia holds no comment.
fn can_take_over_trivia(operand: &Node<'_>) -> bool {
    nodewalk::leading_token(operand).is_some_and(|leading| nodewalk::token_comments(Some(leading)).is_empty())
}

fn build<'a>(arena: &'a Arena, node: &mut Node<'a>, action: Action) -> Option<Node<'a>> {
    match (node, action) {
        (Node::ExprBinaryIdentical(identical), Action::NegatedLeft) => {
            let Some(Node::ExprBooleanNot(not)) = identical.left.as_mut() else {
                return None;
            };
            let exclamation = not.exclamation_tkn.and_then(|token| token.free_floating);
            let mut operand = not.expr.take()?;
            nodewalk::set_leading_trivia(arena, &mut operand, exclamation);
            Some(not_identical(arena, operand, identical.op_tkn, identical.right.take()?))
        }
        (Node::ExprBooleanNot(not), Action::KeepBrackets | Action::Unwrap) => {
            let exclamation = not.exclamation_tkn.and_then(|token| token.free_floating);
            let mut bracketed = not.expr.take()?;
            let Node::ExprBrackets(brackets) = &mut bracketed else {
                return None;
            };
            let Some(Node::ExprBinaryIdentical(identical)) = brackets.expr.as_mut() else {
                return None;
            };
            let mut left = identical.left.take()?;
            let operator = identical.op_tkn;
            let right = identical.right.take()?;
            if matches!(action, Action::Unwrap) {
                nodewalk::set_leading_trivia(arena, &mut left, exclamation);
                return Some(not_identical(arena, left, operator, right));
            }
            brackets.expr = Some(not_identical(arena, left, operator, right));
            if let Some(open) = brackets.open_parenthesis_tkn {
                brackets.open_parenthesis_tkn = Some(tokens::with_trivia(arena, open, exclamation));
            }
            Some(bracketed)
        }
        _ => None,
    }
}

fn not_identical<'a>(arena: &'a Arena, left: Node<'a>, operator: Option<&'a Token<'a>>, right: Node<'a>) -> Node<'a> {
    let mut op_tkn = tokens::token(arena, TokenId::T_IS_NOT_IDENTICAL, "!==");
    if let Some(operator) = operator {
        op_tkn = tokens::with_trivia(arena, op_tkn, operator.free_floating);
    }
    ExprBinaryNotIdentical {
        left: Some(left),
        op_tkn: Some(op_tkn),
        right: Some(right),
        ..Default::default()
    }
    .node(arena)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&BooleanNotIdenticalToNotIdentical, source, expected);
    }

    #[test]
    fn rewrites_a_negated_left_operand_of_bool_params() {
        check(
            "<?php\nfunction run(bool $a, bool $b) {\n    return ! $a === $b;\n}",
            "<?php\nfunction run(bool $a, bool $b) {\n    return $a !== $b;\n}",
        );
    }

    #[test]
    fn rewrites_a_negated_bracketed_identity() {
        check(
            "<?php\nfunction run(bool $a, bool $b) {\n    var_dump(! ($a === $b));\n}",
            "<?php\nfunction run(bool $a, bool $b) {\n    var_dump($a !== $b);\n}",
        );
    }

    #[test]
    fn rewrites_bool_expressions_on_both_sides() {
        check(
            "<?php\nreturn !is_int($value) === ($other instanceof Foo);",
            "<?php\nreturn is_int($value) !== ($other instanceof Foo);",
        );
    }

    #[test]
    fn keeps_brackets_the_surrounding_operator_needs() {
        check(
            "<?php\nfunction run(bool $a, bool $b, $c) {\n    return !($a === $b) === $c;\n}",
            "<?php\nfunction run(bool $a, bool $b, $c) {\n    return ($a !== $b) === $c;\n}",
        );
    }

    #[test]
    fn keeps_a_non_bool_left_operand() {
        let source = "<?php\nfunction run(string $a, bool $b) {\n    return !$a === $b;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_untyped_right_operand() {
        let source = "<?php\nfunction run(bool $a, $b) {\n    return !($a === $b);\n}";
        check(source, source);
    }

    #[test]
    fn keeps_untyped_locals() {
        let source = "<?php\n$a = 'true';\n$b = false;\nvar_dump(! $a === $b);";
        check(source, source);
    }

    #[test]
    fn keeps_a_comment_after_the_negation() {
        let source = "<?php\nfunction run(bool $a, bool $b) {\n    return ! /* flip */ $a === $b;\n}";
        check(source, source);
    }
}
