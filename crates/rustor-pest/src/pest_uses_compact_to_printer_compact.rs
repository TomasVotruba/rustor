//! Moves the deprecated uses()->compact() onto its own
//! pest()->printer()->compact() statement - port of Rector's
//! UsesCompactToPrinterCompactRector.

use php_parser::ast::{Arena, IntoNode, Node, StmtExpression};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::{indentation, rewrite_statements, set_leading_trivia};
use rustor_base::rule::internal::pest::{is_function_call, method_call_named};
use rustor_base::rule::internal::snippet::parse_expression;
use rustor_base::rule::internal::tokens;

/// Turns `uses(...)->compact()->in(...);` into `uses(...)->in(...);` followed
/// by `pest()->printer()->compact();`.
pub struct PestUsesCompactToPrinterCompact;

impl Rule for PestUsesCompactToPrinterCompact {
    fn name(&self) -> &'static str {
        "pest-uses-compact-to-printer-compact"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        rewrite_statements(root, &mut |statements| {
            let mut index = 0;
            while index < statements.len() {
                if let Some(printer_statement) = move_compact(arena, &mut statements[index]) {
                    index += 1;
                    statements.insert(index, printer_statement);
                    changed = true;
                }
                index += 1;
            }
        });
        changed
    }
}

/// Drops the compact() call closest to the uses() root of the statement's
/// chain and returns the printer statement to add after it.
fn move_compact<'a>(arena: &'a Arena, statement: &mut Node<'a>) -> Option<Node<'a>> {
    let depth = compact_depth(statement)?;
    let mut printer_compact = parse_expression(arena, "pest()->printer()->compact()")?;
    let trivia = tokens::whitespace(arena, &format!("\n{}", indentation(statement)));

    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let mut slot = expression.expr.as_mut()?;
    for _ in 0..depth {
        let Node::ExprMethodCall(call) = slot else {
            return None;
        };
        slot = call.var.as_mut()?;
    }
    let Node::ExprMethodCall(compact) = slot else {
        return None;
    };
    *slot = compact.var.take()?;

    set_leading_trivia(arena, &mut printer_compact, trivia);
    Some(
        StmtExpression {
            expr: Some(printer_compact),
            semi_colon_tkn: Some(tokens::char_token(arena, b';')),
            ..Default::default()
        }
        .node(arena),
    )
}

/// How many calls of the statement's chain sit above its argument-less
/// compact() call closest to a uses() root.
fn compact_depth(statement: &Node<'_>) -> Option<usize> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let mut current = expression.expr.as_ref()?;
    let mut depth = 0;
    let mut compact_depth = None;
    while let Node::ExprMethodCall(call) = current {
        if method_call_named(current, &["compact"]).is_some()
            && call.args.as_ref().is_none_or(|arguments| arguments.is_empty())
        {
            compact_depth = Some(depth);
        }
        depth += 1;
        current = call.var.as_ref()?;
    }
    if !is_function_call(current, &["uses"]) {
        return None;
    }
    compact_depth
}

#[cfg(test)]
mod tests {
    use super::PestUsesCompactToPrinterCompact;
    use rustor_base::testing::assert_rule;

    #[test]
    fn moves_compact_in_the_middle_of_the_chain() {
        assert_rule(
            &PestUsesCompactToPrinterCompact,
            "<?php\n\nuses(TestCase::class)->compact()->in('Feature');\n",
            "<?php\n\nuses(TestCase::class)->in('Feature');\npest()->printer()->compact();\n",
        );
    }

    #[test]
    fn moves_a_trailing_compact() {
        assert_rule(
            &PestUsesCompactToPrinterCompact,
            "<?php\nuses(TestCase::class)->in('Feature')->compact();",
            "<?php\nuses(TestCase::class)->in('Feature');\npest()->printer()->compact();",
        );
    }

    #[test]
    fn leaves_compact_outside_uses_untouched() {
        assert_rule(
            &PestUsesCompactToPrinterCompact,
            "<?php\n$collection->compact();",
            "<?php\n$collection->compact();",
        );
    }
}
