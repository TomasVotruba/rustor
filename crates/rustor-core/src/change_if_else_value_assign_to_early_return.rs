//! Returns straight from an if/else whose branches both end by assigning the
//! variable the next statement returns: the if branch returns its value, the
//! else is unwrapped and the trailing return takes the else value. A write is
//! only dropped when nothing can observe it - no reference binds the
//! variable, the body has no `finally`, and the function does not return by
//! reference.

use std::collections::HashSet;

use php_parser::ast::{Arena, ExprAssign, IntoNode, Node, StmtReturn, Vec};
use php_parser::token::{Token, TokenId};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::{
    comment_text, indentation, leading_token, reindent, set_leading_trivia, token_comments,
};
use rustor_base::rule::internal::returnscope::{self, variable_name};
use rustor_base::rule::internal::tokens;

/// Turns `if (...) { $x = a; } else { $x = b; } return $x;` into early returns.
#[derive(Default)]
pub struct ChangeIfElseValueAssignToEarlyReturn;

impl ChangeIfElseValueAssignToEarlyReturn {
    pub fn new() -> Self {
        ChangeIfElseValueAssignToEarlyReturn
    }
}

impl Rule for ChangeIfElseValueAssignToEarlyReturn {
    fn name(&self) -> &'static str {
        "change-if-else-value-assign-to-early-return"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        returnscope::rewrite(
            root,
            &mut |statements, unsafe_names| changed |= rewrite(arena, statements, unsafe_names),
            // a `finally` runs after the return and may read the dropped write
            &|node| matches!(node, Node::StmtFinally(_)),
        );
        changed
    }
}

fn rewrite<'a>(arena: &'a Arena, statements: &mut Vec<'a, Node<'a>>, unsafe_names: &HashSet<String>) -> bool {
    let mut changed = false;
    let mut index = 1;
    while index < statements.len() {
        if is_eligible(&statements[index - 1], &statements[index], unsafe_names) {
            let moved = apply_at(arena, statements, index);
            index += moved;
            changed = true;
        }
        index += 1;
    }
    changed
}

fn is_eligible(previous: &Node<'_>, statement: &Node<'_>, unsafe_names: &HashSet<String>) -> bool {
    let Node::StmtReturn(return_statement) = statement else {
        return false;
    };
    let Some(name) = return_statement.expr.as_ref().and_then(variable_name) else {
        return false;
    };
    if unsafe_names.contains(name) || comment_text(statement) != token_comments(return_statement.return_tkn) {
        return false;
    }
    let Node::StmtIf(if_statement) = previous else {
        return false;
    };
    if if_statement.colon_tkn.is_some()
        || if_statement
            .else_if
            .as_ref()
            .is_some_and(|else_ifs| !else_ifs.is_empty())
    {
        return false;
    }
    let Some(Node::StmtStmtList(if_body)) = &if_statement.stmt else {
        return false;
    };
    let Some(else_node @ Node::StmtElse(else_statement)) = &if_statement.r#else else {
        return false;
    };
    if else_statement.colon_tkn.is_some() {
        return false;
    }
    let Some(Node::StmtStmtList(else_body)) = &else_statement.stmt else {
        return false;
    };
    let else_statements = else_body.stmts.as_deref().unwrap_or_default();
    last_assign(if_body.stmts.as_deref().unwrap_or_default(), name).is_some()
        && last_assign(else_statements, name).is_some()
        && only_statement_comments(else_node, else_statements)
}

/// Rewrites the if/else before the return at index, returning how many
/// statements moved out of the else in front of the return.
fn apply_at<'a>(arena: &'a Arena, statements: &mut Vec<'a, Node<'a>>, index: usize) -> usize {
    let to_indent = indentation(&statements[index]);
    let Node::StmtIf(if_statement) = &mut statements[index - 1] else {
        return 0;
    };

    if let Some(Node::StmtStmtList(if_body)) = &mut if_statement.stmt
        && let Some(last) = if_body.stmts.as_mut().and_then(|stmts| stmts.last_mut())
    {
        let trivia = leading_token(last).and_then(|token| token.free_floating);
        if let Some(mut value) = take_assigned_value(last) {
            set_leading_trivia(arena, &mut value, tokens::whitespace(arena, " "));
            *last = StmtReturn {
                return_tkn: Some(tokens::with_trivia(
                    arena,
                    tokens::token(arena, TokenId::T_RETURN, "return"),
                    trivia,
                )),
                expr: Some(value),
                semi_colon_tkn: Some(tokens::char_token(arena, b';')),
                ..Default::default()
            }
            .node(arena);
        }
    }

    let Some(Node::StmtElse(else_statement)) = if_statement.r#else.take() else {
        return 0;
    };
    let Some(Node::StmtStmtList(else_body)) = &mut else_statement.stmt else {
        return 0;
    };
    let mut moved: std::vec::Vec<Node<'a>> = else_body.stmts.take().into_iter().flatten().collect();
    let Some(mut else_last) = moved.pop() else {
        return 0;
    };
    let from_indent = moved.first().map_or_else(|| indentation(&else_last), indentation);
    for statement in &mut moved {
        reindent(arena, statement, &from_indent, &to_indent);
    }
    reindent(arena, &mut else_last, &from_indent, &to_indent);
    let comments = leading_comments(&else_last);

    let Some(mut value) = take_assigned_value(&mut else_last) else {
        return 0;
    };
    set_leading_trivia(arena, &mut value, tokens::whitespace(arena, " "));
    if let Node::StmtReturn(return_statement) = &mut statements[index] {
        if let Some(return_token) = return_statement.return_tkn {
            let mut trivia = return_token.free_floating.unwrap_or_default().to_vec();
            trivia.extend_from_slice(comments);
            let trivia: &'a [Token<'a>] = arena.alloc_slice_copy(&trivia);
            return_statement.return_tkn = Some(tokens::with_trivia(arena, return_token, Some(trivia)));
        }
        return_statement.expr = Some(value);
    }

    let count = moved.len();
    for (offset, statement) in moved.into_iter().enumerate() {
        statements.insert(index + offset, statement);
    }
    count
}

/// The value of the `$name = <expr>;` statement, taken out of it.
fn take_assigned_value<'a>(statement: &mut Node<'a>) -> Option<Node<'a>> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let Some(Node::ExprAssign(assign)) = &mut expression.expr else {
        return None;
    };
    assign.expr.take()
}

/// The plain `$name = <expr>;` a branch ends with. A comment anywhere in it
/// but before the statement or inside the value would be lost.
fn last_assign<'t, 'a>(statements: &'t [Node<'a>], name: &str) -> Option<&'t ExprAssign<'a>> {
    let statement = statements.last()?;
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let Some(Node::ExprAssign(assign)) = &expression.expr else {
        return None;
    };
    if assign.var.as_ref().and_then(variable_name) != Some(name) {
        return None;
    }
    let value = assign.expr.as_ref()?;
    if !token_comments(leading_token(value)).is_empty() {
        return None;
    }
    if comment_text(statement) != token_comments(leading_token(statement)) + &comment_text(value) {
        return None;
    }
    Some(assign)
}

/// Whether every comment of the else sits on one of its statements, which
/// survive; one on `else` or a brace would be dropped.
fn only_statement_comments(else_statement: &Node<'_>, statements: &[Node<'_>]) -> bool {
    let kept: String = statements.iter().map(comment_text).collect();
    comment_text(else_statement) == kept
}

/// A statement's leading trivia from its first comment on.
fn leading_comments<'a>(statement: &Node<'a>) -> &'a [Token<'a>] {
    let trivia = leading_token(statement)
        .and_then(|token| token.free_floating)
        .unwrap_or_default();
    match trivia
        .iter()
        .position(|each| each.id == TokenId::T_COMMENT || each.id == TokenId::T_DOC_COMMENT)
    {
        Some(index) => &trivia[index..],
        None => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn assert_default(source: &str, expected: &str) {
        assert_rule(&ChangeIfElseValueAssignToEarlyReturn, source, expected);
    }

    #[test]
    fn returns_from_both_branches() {
        assert_default(
            "<?php\nfunction run($value)\n{\n    if ($value) {\n        $result = 10;\n    } else {\n        $result = null;\n    }\n\n    return $result;\n}",
            "<?php\nfunction run($value)\n{\n    if ($value) {\n        return 10;\n    }\n\n    return null;\n}",
        );
    }

    #[test]
    fn moves_the_rest_of_the_else_out() {
        assert_default(
            "<?php\nfunction run($value, $bonus)\n{\n    if ($value) {\n        $result = 10;\n    } else {\n        $bonus *= 2;\n        $result = 20 + $bonus;\n    }\n\n    return $result;\n}",
            "<?php\nfunction run($value, $bonus)\n{\n    if ($value) {\n        return 10;\n    }\n    $bonus *= 2;\n\n    return 20 + $bonus;\n}",
        );
    }

    #[test]
    fn keeps_the_comment_of_each_assignment() {
        assert_default(
            "<?php\nfunction run($value)\n{\n    if ($value) {\n        // first\n        $result = 1;\n    } else {\n        // second\n        $result = 2;\n    }\n\n    return $result;\n}",
            "<?php\nfunction run($value)\n{\n    if ($value) {\n        // first\n        return 1;\n    }\n\n    // second\n    return 2;\n}",
        );
    }

    #[test]
    fn rewrites_a_nested_block() {
        assert_default(
            "<?php\nclass SomeClass\n{\n    public function run($value)\n    {\n        foreach ($value as $item) {\n            if ($item) {\n                $result = 1;\n            } else {\n                $result = 2;\n            }\n            return $result;\n        }\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function run($value)\n    {\n        foreach ($value as $item) {\n            if ($item) {\n                return 1;\n            }\n            return 2;\n        }\n    }\n}",
        );
    }

    #[test]
    fn skips_different_variables() {
        let source = "<?php\nfunction run($value) {\n    if ($value) {\n        $a = 1;\n    } else {\n        $b = 2;\n    }\n    return $a;\n}";
        assert_default(source, source);
    }

    #[test]
    fn skips_an_elseif() {
        let source = "<?php\nfunction run($value) {\n    if ($value) {\n        $a = 1;\n    } elseif ($value > 1) {\n        $a = 3;\n    } else {\n        $a = 2;\n    }\n    return $a;\n}";
        assert_default(source, source);
    }

    #[test]
    fn skips_a_by_reference_parameter() {
        let source = "<?php\nfunction run($value, &$a) {\n    if ($value) {\n        $a = 1;\n    } else {\n        $a = 2;\n    }\n    return $a;\n}";
        assert_default(source, source);
    }

    #[test]
    fn skips_a_variable_captured_by_reference() {
        let source = "<?php\nfunction run($value) {\n    $callback = function () use (&$a) { return $a; };\n    if ($value) {\n        $a = 1;\n    } else {\n        $a = 2;\n    }\n    return $a;\n}";
        assert_default(source, source);
    }

    #[test]
    fn skips_a_global() {
        let source = "<?php\nfunction run($value) {\n    global $a;\n    if ($value) {\n        $a = 1;\n    } else {\n        $a = 2;\n    }\n    return $a;\n}";
        assert_default(source, source);
    }

    #[test]
    fn skips_a_by_reference_return() {
        let source = "<?php\nfunction &run($value) {\n    if ($value) {\n        $a = 1;\n    } else {\n        $a = 2;\n    }\n    return $a;\n}";
        assert_default(source, source);
    }

    #[test]
    fn skips_a_body_with_finally() {
        let source = "<?php\nfunction run($value) {\n    try {\n        if ($value) {\n            $a = 1;\n        } else {\n            $a = 2;\n        }\n        return $a;\n    } finally {\n        echo $a;\n    }\n}";
        assert_default(source, source);
    }

    #[test]
    fn skips_code_outside_a_function() {
        let source = "<?php\nif ($value) {\n    $a = 1;\n} else {\n    $a = 2;\n}\nreturn $a;";
        assert_default(source, source);
    }

    #[test]
    fn skips_a_comment_on_the_else() {
        let source = "<?php\nfunction run($value) {\n    if ($value) {\n        $a = 1;\n    } /* fallback */ else {\n        $a = 2;\n    }\n    return $a;\n}";
        assert_default(source, source);
    }
}
