//! Drops an `if ($value === LITERAL) { return LITERAL; }` right before
//! `return $value;`: when the condition holds, both returns hand back the same
//! value. The compared operand must be a plain variable and the literal an
//! int, string, bool, null or empty array - never a float. A loose `==` is
//! taken only where it cannot match a different value: an int variable against
//! an int, an array variable against `[]` or an int, a bool against a bool.

use std::collections::HashMap;

use php_parser::ast::{Node, Vec};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nativetype::{Kind, LazyResolver};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{
    comment_text, inspect, leading_token, rewrite_statements, set_leading_trivia, token_comments, token_text,
};

/// Removes an if that returns what the next return returns anyway.
#[derive(Default)]
pub struct RemoveConditionExactReturn;

impl RemoveConditionExactReturn {
    pub fn new() -> Self {
        RemoveConditionExactReturn
    }
}

impl Rule for RemoveConditionExactReturn {
    fn name(&self) -> &'static str {
        "remove-condition-exact-return"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["=="]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        // the native kind of each variable a loose `==` compares, by the if's address
        let mut loose_kinds = HashMap::new();
        {
            let resolver = LazyResolver::new(root);
            inspect(root, &mut |node| {
                if let Node::StmtIf(if_node) = node
                    && let Some((variable, _, true)) = if_node.cond.as_ref().and_then(compared_operands)
                {
                    loose_kinds.insert(address(node), resolver.kind(variable));
                }
                true
            });
        }
        let arena = context.arena;
        let mut changed = false;
        rewrite_statements(root, &mut |statements| {
            let redundant: std::vec::Vec<bool> = (0..statements.len())
                .map(|index| {
                    index + 1 < statements.len()
                        && is_redundant(&statements[index], &statements[index + 1], &loose_kinds)
                })
                .collect();
            if !redundant.contains(&true) {
                return;
            }
            changed = true;
            let all = std::mem::replace(statements, Vec::new_in(arena));
            let mut dropped_trivia = None;
            for (index, mut statement) in all.into_iter().enumerate() {
                if redundant[index] {
                    dropped_trivia = Some(leading_token(&statement).and_then(|token| token.free_floating));
                    continue;
                }
                if let Some(trivia) = dropped_trivia.take()
                    && leading_token(&statement).is_some()
                {
                    set_leading_trivia(arena, &mut statement, trivia);
                }
                statements.push(statement);
            }
        });
        changed
    }
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

/// Whether an `if` only returns, when its condition holds, the value the
/// return after it returns too.
fn is_redundant(statement: &Node<'_>, next: &Node<'_>, loose_kinds: &HashMap<usize, Kind>) -> bool {
    let Node::StmtIf(if_node) = statement else {
        return false;
    };
    if if_node.colon_tkn.is_some()
        || if_node.else_if.as_ref().is_some_and(|else_ifs| !else_ifs.is_empty())
        || if_node.r#else.is_some()
    {
        return false;
    }
    // the return takes over the trivia ahead of the if, so it must carry no comment
    let Node::StmtReturn(next_return) = next else {
        return false;
    };
    let Some(next_expr) = &next_return.expr else {
        return false;
    };
    if !token_comments(next_return.return_tkn).is_empty() {
        return false;
    }
    let Some(Node::StmtReturn(sole_return)) = sole_statement(if_node.stmt.as_ref()) else {
        return false;
    };
    let Some(sole_expr) = &sole_return.expr else {
        return false;
    };
    let Some((variable, literal, loose)) = if_node.cond.as_ref().and_then(compared_operands) else {
        return false;
    };
    if !is_plain_variable(variable) || !is_plain_variable(next_expr) || token_text(variable) != token_text(next_expr) {
        return false;
    }
    let Some(literal_kind) = literal_kind(literal) else {
        return false;
    };
    if !same_literal(literal, sole_expr) {
        return false;
    }
    if loose
        && !loose_matches_exactly(
            loose_kinds.get(&address(statement)).copied().unwrap_or_default(),
            literal_kind,
            literal,
        )
    {
        return false;
    }
    // the dropped if must carry no comment beyond those ahead of it
    comment_text(statement) == token_comments(if_node.if_tkn)
}

fn sole_statement<'t, 'a>(node: Option<&'t Node<'a>>) -> Option<&'t Node<'a>> {
    match node? {
        Node::StmtStmtList(block) => match block.stmts.as_deref() {
            Some([only]) => Some(only),
            _ => None,
        },
        other => Some(other),
    }
}

/// Splits `$value === literal` or `$value == literal` into the variable and the
/// literal, telling whether the comparison is loose.
fn compared_operands<'t, 'a>(condition: &'t Node<'a>) -> Option<(&'t Node<'a>, &'t Node<'a>, bool)> {
    match condition {
        Node::ExprBinaryIdentical(expr) => Some((expr.left.as_ref()?, expr.right.as_ref()?, false)),
        Node::ExprBinaryEqual(expr) => Some((expr.left.as_ref()?, expr.right.as_ref()?, true)),
        _ => None,
    }
}

fn is_plain_variable(node: &Node<'_>) -> bool {
    matches!(node, Node::ExprVariable(variable)
        if matches!(&variable.name, Some(Node::Identifier(identifier)) if text(identifier.value) != "$this"))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LiteralKind {
    Int,
    String,
    Bool,
    Null,
    EmptyArray,
}

/// The kind of a literal that is identical only to a value equal to it.
fn literal_kind(node: &Node<'_>) -> Option<LiteralKind> {
    match node {
        Node::ScalarLnumber(_) => Some(LiteralKind::Int),
        Node::ScalarString(_) => Some(LiteralKind::String),
        Node::ExprArray(array) => array
            .items
            .as_ref()
            .is_none_or(|items| items.is_empty())
            .then_some(LiteralKind::EmptyArray),
        Node::ExprConstFetch(_) => match constant_name(node).as_str() {
            "true" | "false" => Some(LiteralKind::Bool),
            "null" => Some(LiteralKind::Null),
            _ => None,
        },
        _ => None,
    }
}

fn constant_name(node: &Node<'_>) -> String {
    let Node::ExprConstFetch(fetch) = node else {
        return String::new();
    };
    match &fetch.r#const {
        Some(Node::Name(name)) => match name.parts.as_deref() {
            Some([Node::NamePart(part)]) => text(part.value).to_lowercase(),
            _ => String::new(),
        },
        _ => String::new(),
    }
}

/// Whether two literals are written as the same value.
fn same_literal(left: &Node<'_>, right: &Node<'_>) -> bool {
    match (left, right) {
        (Node::ExprConstFetch(_), _) => {
            matches!(right, Node::ExprConstFetch(_)) && constant_name(left) == constant_name(right)
        }
        (Node::ExprArray(left_array), _) => {
            let Node::ExprArray(right_array) = right else {
                return false;
            };
            left_array.items.as_ref().is_none_or(|items| items.is_empty())
                && right_array.items.as_ref().is_none_or(|items| items.is_empty())
        }
        _ => token_text(left) == token_text(right),
    }
}

/// Whether `==` against the literal holds only for the literal's own value,
/// given the variable's proven native type.
fn loose_matches_exactly(variable_kind: Kind, literal: LiteralKind, node: &Node<'_>) -> bool {
    match variable_kind {
        Kind::Int => literal == LiteralKind::Int,
        Kind::Bool => literal == LiteralKind::Bool,
        // an array never loosely equals an int, and equals [] only when empty
        Kind::Array => literal == LiteralKind::EmptyArray || matches!(node, Node::ScalarLnumber(_)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveConditionExactReturn::new(), source, expected);
    }

    #[test]
    fn drops_an_if_returning_the_literal_the_variable_is_identical_to() {
        check(
            r"<?php
final class SomeClass
{
    public function run($result)
    {
        // empty stays empty
        if ($result === []) {
            return [];
        }
        return $result;
    }
}",
            r"<?php
final class SomeClass
{
    public function run($result)
    {
        // empty stays empty
        return $result;
    }
}",
        );
    }

    #[test]
    fn takes_a_loose_comparison_of_a_typed_array_against_an_empty_array() {
        check(
            "<?php\nfunction run(array $items)\n{\n    if ($items == []) {\n        return [];\n    }\n    return $items;\n}",
            "<?php\nfunction run(array $items)\n{\n    return $items;\n}",
        );
    }

    #[test]
    fn takes_a_loose_comparison_of_a_typed_int_against_an_int() {
        check(
            "<?php\nfunction run(int $number)\n{\n    if ($number == 5) {\n        return 5;\n    }\n    return $number;\n}",
            "<?php\nfunction run(int $number)\n{\n    return $number;\n}",
        );
    }

    #[test]
    fn keeps_a_loose_comparison_of_an_untyped_variable() {
        let source =
            "<?php\nfunction run($value)\n{\n    if ($value == 0) {\n        return 0;\n    }\n    return $value;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_float_literal() {
        let source = "<?php\nfunction run($value)\n{\n    if ($value === 0.0) {\n        return 0.0;\n    }\n    return $value;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_different_return() {
        let source =
            "<?php\nfunction run($value)\n{\n    if ($value === []) {\n        return [];\n    }\n    return 500;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_comparison_to_a_call() {
        let source = "<?php\nfunction run($value)\n{\n    if ($value === array_push($value, 1)) {\n        return array_push($value, 1);\n    }\n    return $value;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_if_with_a_comment_inside() {
        let source = "<?php\nfunction run($value)\n{\n    if ($value === null) {\n        // nothing\n        return null;\n    }\n    return $value;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_if_with_an_else() {
        let source = "<?php\nfunction run($value)\n{\n    if ($value === null) {\n        return null;\n    } else {\n        echo 1;\n    }\n    return $value;\n}";
        check(source, source);
    }
}
