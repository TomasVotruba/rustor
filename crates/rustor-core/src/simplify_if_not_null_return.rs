//! Folds `if ($x !== null) { return $x; }` followed by `return null;` into `return $x;`: both return null
//! when $x is null. $x must be free of side effects, since it is evaluated once instead of twice.

use std::collections::HashSet;

use php_parser::ast::{Arena, Node};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::{comment_text, indentation, reindent, rewrite_statements};
use rustor_base::rule::internal::{notnullreturn, tokens};

/// Replaces a not-null guarded return and the `return null;` after it with the guarded return.
#[derive(Default)]
pub struct SimplifyIfNotNullReturn;

impl Rule for SimplifyIfNotNullReturn {
    fn name(&self) -> &'static str {
        "simplify-if-not-null-return"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let by_reference = notnullreturn::by_reference_ifs(root);
        let arena = context.arena;
        let mut changed = false;
        rewrite_statements(root, &mut |statements| {
            let mut index = 0;
            while index + 1 < statements.len() {
                if can_fold(&statements[index], &statements[index + 1], &by_reference) {
                    changed = true;
                    statements.remove(index + 1);
                    fold(arena, &mut statements[index]);
                }
                index += 1;
            }
        });
        changed
    }
}

/// Whether the `if` and the `return null;` after it fold. The leading trivia of the `if` moves onto the
/// return; any other comment would be lost, so such a pair is left alone.
fn can_fold(statement: &Node<'_>, next: &Node<'_>, by_reference: &HashSet<usize>) -> bool {
    let Some((if_stmt, _)) = notnullreturn::match_guard(statement) else {
        return false;
    };
    !by_reference.contains(&notnullreturn::address(if_stmt))
        && notnullreturn::is_return_null(next)
        && !notnullreturn::has_inner_comment(statement)
        && comment_text(next).is_empty()
}

/// Puts the guarded return in place of the `if`.
fn fold<'a>(arena: &'a Arena, statement: &mut Node<'a>) {
    let if_indent = indentation(statement);
    let Node::StmtIf(if_stmt) = statement else {
        return;
    };
    let if_trivia = if_stmt.if_tkn.and_then(|token| token.free_floating);
    let guarded = match if_stmt.stmt.as_mut() {
        Some(Node::StmtStmtList(list)) => list.stmts.as_mut().and_then(|stmts| stmts.pop()),
        _ => if_stmt.stmt.take(),
    };
    let Some(mut guarded) = guarded else {
        return;
    };
    let guarded_indent = indentation(&guarded);
    reindent(arena, &mut guarded, &guarded_indent, &if_indent);
    if let Node::StmtReturn(return_stmt) = &mut guarded {
        return_stmt.return_tkn = return_stmt
            .return_tkn
            .map(|token| tokens::with_trivia(arena, token, if_trivia));
    }
    *statement = guarded;
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&SimplifyIfNotNullReturn, source, expected);
    }

    #[test]
    fn folds_the_guard_and_return_null_into_the_guarded_return() {
        check(
            "<?php\nfunction run($value)\n{\n    if ($value !== null) {\n        return $value;\n    }\n\n    return null;\n}",
            "<?php\nfunction run($value)\n{\n    return $value;\n}",
        );
    }

    #[test]
    fn keeps_a_function_returning_by_reference() {
        check(
            "<?php\nfunction &run($value)\n{\n    if ($value !== null) {\n        return $value;\n    }\n\n    return null;\n}",
            "<?php\nfunction &run($value)\n{\n    if ($value !== null) {\n        return $value;\n    }\n\n    return null;\n}",
        );
    }

    #[test]
    fn folds_a_yoda_null_compare_on_a_property_fetch() {
        check(
            "<?php\nfunction run()\n{\n    if (null !== $this->item) {\n        return $this->item;\n    }\n    return NULL;\n}",
            "<?php\nfunction run()\n{\n    return $this->item;\n}",
        );
    }

    #[test]
    fn keeps_the_leading_comment_of_the_if() {
        check(
            "<?php\nfunction run($value)\n{\n    // resolved\n    if ($value !== null) {\n        return $value;\n    }\n    return null;\n}",
            "<?php\nfunction run($value)\n{\n    // resolved\n    return $value;\n}",
        );
    }

    #[test]
    fn skips_a_call_evaluated_twice() {
        check(
            "<?php\nfunction run()\n{\n    if (find() !== null) {\n        return find();\n    }\n    return null;\n}",
            "<?php\nfunction run()\n{\n    if (find() !== null) {\n        return find();\n    }\n    return null;\n}",
        );
    }

    #[test]
    fn skips_a_different_returned_expression() {
        check(
            "<?php\nfunction run($value, $other)\n{\n    if ($value !== null) {\n        return $other;\n    }\n    return null;\n}",
            "<?php\nfunction run($value, $other)\n{\n    if ($value !== null) {\n        return $other;\n    }\n    return null;\n}",
        );
    }

    #[test]
    fn skips_an_if_with_else() {
        check(
            "<?php\nfunction run($value)\n{\n    if ($value !== null) {\n        return $value;\n    } else {\n        echo 1;\n    }\n    return null;\n}",
            "<?php\nfunction run($value)\n{\n    if ($value !== null) {\n        return $value;\n    } else {\n        echo 1;\n    }\n    return null;\n}",
        );
    }

    #[test]
    fn skips_a_non_null_return_after_the_if() {
        check(
            "<?php\nfunction run($value)\n{\n    if ($value !== null) {\n        return $value;\n    }\n    return 5;\n}",
            "<?php\nfunction run($value)\n{\n    if ($value !== null) {\n        return $value;\n    }\n    return 5;\n}",
        );
    }

    #[test]
    fn skips_a_comment_inside_the_if() {
        check(
            "<?php\nfunction run($value)\n{\n    if ($value !== null) {\n        // found\n        return $value;\n    }\n    return null;\n}",
            "<?php\nfunction run($value)\n{\n    if ($value !== null) {\n        // found\n        return $value;\n    }\n    return null;\n}",
        );
    }
}
