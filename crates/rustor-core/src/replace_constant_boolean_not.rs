//! Folds a run of `!` operators in front of a `true` or `false` literal into
//! the literal it evaluates to: `!true` becomes `false`, `!!false` becomes
//! `false`.

use php_parser::ast::{Arena, Node};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::boolexpr::{is_false, is_true};
use rustor_base::rule::internal::nodewalk::{self, comment_text, token_comments};
use rustor_base::rule::internal::tokens;

/// Replaces `!true` with `false` and `!false` with `true`.
pub struct ReplaceConstantBooleanNot;

impl Rule for ReplaceConstantBooleanNot {
    fn name(&self) -> &'static str {
        "replace-constant-boolean-not"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        nodewalk::replace(root, &mut |node| {
            let replacement = fold(context.arena, node);
            changed |= replacement.is_some();
            replacement
        });
        changed
    }
}

fn fold<'a>(arena: &'a Arena, node: &mut Node<'a>) -> Option<Node<'a>> {
    let Node::ExprBooleanNot(outer) = &*node else {
        return None;
    };
    let mut negations = 0;
    let mut operand: &Node<'a> = node;
    while let Node::ExprBooleanNot(inner) = operand {
        negations += 1;
        operand = inner.expr.as_ref()?;
    }
    let mut value = if is_true(operand) {
        true
    } else if is_false(operand) {
        false
    } else {
        return None;
    };
    // a comment past the first operator would be dropped with the others
    if comment_text(node) != token_comments(outer.exclamation_tkn) {
        return None;
    }
    if negations % 2 == 1 {
        value = !value;
    }
    let trivia = outer.exclamation_tkn.and_then(|token| token.free_floating);

    let Node::ExprBooleanNot(outer) = node else {
        return None;
    };
    let mut constant = outer.expr.take()?;
    while let Node::ExprBooleanNot(inner) = constant {
        constant = inner.expr.take()?;
    }
    let literal = if value { "true" } else { "false" };
    if let Node::ExprConstFetch(fetch) = &mut constant {
        let parts = match fetch.r#const.as_mut() {
            Some(Node::Name(name)) => name.parts.as_deref_mut(),
            Some(Node::NameFullyQualified(name)) => name.parts.as_deref_mut(),
            _ => None,
        };
        if let Some([Node::NamePart(part)]) = parts {
            if let Some(token) = part.string_tkn {
                part.string_tkn = Some(tokens::with_value(arena, token, literal));
            }
            part.value = Some(literal.as_bytes());
        }
    }
    nodewalk::set_leading_trivia(arena, &mut constant, trivia);
    Some(constant)
}

#[cfg(test)]
mod tests {
    use super::ReplaceConstantBooleanNot;
    use rustor_base::testing::assert_rule;

    #[test]
    fn applies() {
        let cases = [
            // replaces a negated true
            (
                "<?php
$bool = !true;",
                "<?php
$bool = false;",
            ),
            // replaces a negated false
            (
                "<?php
$bool = !false;",
                "<?php
$bool = true;",
            ),
            // folds a double negation
            (
                "<?php
$bool = !!false;",
                "<?php
$bool = false;",
            ),
            // folds a triple negation in an if condition
            (
                "<?php
if (!!!TRUE) {
}",
                "<?php
if (false) {
}",
            ),
            // keeps a negated variable
            (
                "<?php
$bool = !$value;",
                "<?php
$bool = !$value;",
            ),
            // keeps a negated namespaced constant
            (
                r#"<?php
$bool = !Foo\true;"#,
                r#"<?php
$bool = !Foo\true;"#,
            ),
            // folds only past a comment inside the chain
            (
                "<?php
$bool = ! /* twice */ !true;",
                "<?php
$bool = ! /* twice */ false;",
            ),
        ];
        for (source, expected) in cases {
            assert_rule(&ReplaceConstantBooleanNot, source, expected);
        }
    }
}
