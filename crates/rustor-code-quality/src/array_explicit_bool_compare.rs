//! Makes the truthiness check of an array explicit: an `if`, `elseif` or
//! ternary condition of `$items` becomes `$items !== []` and `!$items` becomes
//! `$items === []`. The variable must provably hold an array on every path: one
//! left undefined is no empty array.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Arena, ExprArray, ExprBinaryIdentical, ExprBinaryNotIdentical, ExprVariable, IntoNode, Node};
use php_parser::token::TokenId;

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::flow::{Atom, TypeMap};
use rustor_base::rule::internal::nativetype::{Kind, LazyResolver};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, leading_token, set_leading_trivia, token_comments};
use rustor_base::rule::internal::tokens;

/// Compares an array condition against `[]`.
#[derive(Default)]
pub struct ArrayExplicitBoolCompare {
    signatures: Option<Arc<Collector>>,
}

impl ArrayExplicitBoolCompare {
    pub fn new(signatures: Arc<Collector>) -> Self {
        ArrayExplicitBoolCompare {
            signatures: Some(signatures),
        }
    }
}

impl Rule for ArrayExplicitBoolCompare {
    fn name(&self) -> &'static str {
        "array-explicit-bool-compare"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arrays = array_conditions(root, context, &context.types(root, self.signatures.as_deref()));
        if arrays.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            let condition = match node {
                Node::StmtIf(conditional) => &mut conditional.cond,
                Node::StmtElseIf(conditional) => &mut conditional.cond,
                Node::ExprTernary(conditional) if conditional.if_true.is_some() => &mut conditional.cond,
                _ => return true,
            };
            *condition = condition.take().map(|condition| explicit(arena, condition, &arrays));
            true
        });
        true
    }
}

/// The variables, bare or negated in a condition, that hold an array.
fn array_conditions<'a>(root: &Node<'a>, context: &FileContext<'a>, types: &TypeMap) -> HashSet<*const ()> {
    let resolver = LazyResolver::cached(root, context);
    let mut arrays = HashSet::new();
    inspect(root, &mut |node| {
        let condition = match node {
            Node::StmtIf(conditional) => conditional.cond.as_ref(),
            Node::StmtElseIf(conditional) => conditional.cond.as_ref(),
            Node::ExprTernary(conditional) if conditional.if_true.is_some() => conditional.cond.as_ref(),
            _ => return true,
        };
        let variable = match condition {
            Some(Node::ExprBooleanNot(not)) => not.expr.as_ref(),
            other => other,
        };
        if let Some(variable @ Node::ExprVariable(own)) = variable
            && (resolver.kind(variable) == Kind::Array
                || types.get_defined(variable).is_some_and(|known| known.is(&Atom::Array)))
        {
            arrays.insert(address(own));
        }
        true
    });
    arrays
}

fn address(variable: &ExprVariable<'_>) -> *const () {
    (variable as *const ExprVariable<'_>).cast()
}

fn is_array(variable: &Node<'_>, arrays: &HashSet<*const ()>) -> bool {
    matches!(variable, Node::ExprVariable(own) if arrays.contains(&address(own)))
}

/// The comparison a bare or negated array variable condition stands for, or
/// the condition unchanged.
fn explicit<'a>(arena: &'a Arena, condition: Node<'a>, arrays: &HashSet<*const ()>) -> Node<'a> {
    match condition {
        Node::ExprBooleanNot(not) => {
            let Some(variable) = not.expr.as_ref() else {
                return Node::ExprBooleanNot(not);
            };
            if !is_array(variable, arrays) {
                return Node::ExprBooleanNot(not);
            }
            let leading = leading_token(variable);
            if leading.is_none() || !token_comments(leading).is_empty() {
                return Node::ExprBooleanNot(not);
            }
            let Some(mut variable) = not.expr.take() else {
                return Node::ExprBooleanNot(not);
            };
            set_leading_trivia(
                arena,
                &mut variable,
                not.exclamation_tkn.and_then(|token| token.free_floating),
            );
            ExprBinaryIdentical {
                left: Some(variable),
                op_tkn: Some(spaced(arena, TokenId::T_IS_IDENTICAL, "===")),
                right: Some(empty_array(arena)),
                ..Default::default()
            }
            .node(arena)
        }
        variable if is_array(&variable, arrays) => ExprBinaryNotIdentical {
            left: Some(variable),
            op_tkn: Some(spaced(arena, TokenId::T_IS_NOT_IDENTICAL, "!==")),
            right: Some(empty_array(arena)),
            ..Default::default()
        }
        .node(arena),
        other => other,
    }
}

fn spaced<'a>(arena: &'a Arena, id: TokenId, value: &str) -> &'a php_parser::token::Token<'a> {
    tokens::with_trivia(arena, tokens::token(arena, id, value), tokens::whitespace(arena, " "))
}

fn empty_array<'a>(arena: &'a Arena) -> Node<'a> {
    ExprArray {
        open_bracket_tkn: Some(tokens::with_trivia(
            arena,
            tokens::char_token(arena, b'['),
            tokens::whitespace(arena, " "),
        )),
        close_bracket_tkn: Some(tokens::char_token(arena, b']')),
        ..Default::default()
    }
    .node(arena)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn compares_a_negated_array_param_to_an_empty_array() {
        assert_rule(
            &ArrayExplicitBoolCompare::default(),
            "<?php\nfunction run(array $items) {\n    if (!$items) {\n        return 'none';\n    }\n    if ($items) {\n        return 'many';\n    }\n}",
            "<?php\nfunction run(array $items) {\n    if ($items === []) {\n        return 'none';\n    }\n    if ($items !== []) {\n        return 'many';\n    }\n}",
        );
    }

    #[test]
    fn rewrites_an_elseif_and_a_ternary_on_an_array_local() {
        assert_rule(
            &ArrayExplicitBoolCompare::default(),
            "<?php\nfunction run($flag) {\n    $items = [];\n    if ($flag) {\n    } elseif (! $items) {\n    }\n    return $items ? 1 : 2;\n}",
            "<?php\nfunction run($flag) {\n    $items = [];\n    if ($flag) {\n    } elseif ($items === []) {\n    }\n    return $items !== [] ? 1 : 2;\n}",
        );
    }

    #[test]
    fn keeps_a_short_ternary() {
        let source = "<?php\nfunction run(array $items) {\n    return $items ?: null;\n}";
        assert_rule(&ArrayExplicitBoolCompare::default(), source, source);
    }

    #[test]
    fn keeps_an_untyped_variable() {
        let source = "<?php\nfunction run($items) {\n    if (!$items) {\n    }\n}";
        assert_rule(&ArrayExplicitBoolCompare::default(), source, source);
    }

    #[test]
    fn keeps_a_property_fetch() {
        let source = "<?php\nfunction run(\\stdClass $data) {\n    if ($data->items) {\n    }\n}";
        assert_rule(&ArrayExplicitBoolCompare::default(), source, source);
    }

    #[test]
    fn rewrites_a_local_written_by_a_call() {
        assert_rule(
            &ArrayExplicitBoolCompare::default(),
            "<?php\nfunction run($data) {\n    $items = array_filter((array) $data);\n    if (! $items) {\n    }\n}",
            "<?php\nfunction run($data) {\n    $items = array_filter((array) $data);\n    if ($items === []) {\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_local_some_path_leaves_undefined() {
        let source = "<?php\nfunction run($flag) {\n    if ($flag) {\n        $items = explode(',', 'a,b');\n    }\n    if (! $items) {\n    }\n}";
        assert_rule(&ArrayExplicitBoolCompare::default(), source, source);
    }
}
