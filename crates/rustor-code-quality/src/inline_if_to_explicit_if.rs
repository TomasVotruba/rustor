//! Turns a bool guard written as an expression statement, `is_null($id) && $id = 5;`, into an
//! explicit if. A `||` guard runs its right side when the left one is false, so its condition is
//! negated. Like Rector it only fires when the left side is a bool.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Arena, IntoNode, Node, StmtExpression, StmtIf, StmtStmtList};
use php_parser::token::{Token, TokenId};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::flow::{Type, TypeMap};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{
    self, comment_text, indentation, leading_token, reindent, set_leading_trivia, token_comments, token_text,
};
use rustor_base::rule::internal::{boolexpr, downgrade, tokens};

/// The extra indentation of the new if body.
const INDENT_UNIT: &str = "    ";

/// Replaces `$guard && $action;` with `if ($guard) { $action; }`.
pub struct InlineIfToExplicitIf;

impl Rule for InlineIfToExplicitIf {
    fn name(&self) -> &'static str {
        "inline-if-to-explicit-if"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let types = has_property_guard(root).then(|| context.file_types_alone(root));
        let types = types.as_deref();
        // only a statement list: a braceless if body followed by an else would
        // hand that else to the new if
        let mut changed = false;
        let mut close_curlies = HashSet::new();
        nodewalk::rewrite_statements(root, &mut |statements| {
            for statement in statements.iter_mut() {
                // a guard is taken apart even when building the if fails
                changed |= guard(statement, types).is_some();
                if let Some((replacement, close_curly)) = explicit_if(arena, statement, types) {
                    *statement = replacement;
                    close_curlies.insert(close_curly);
                }
            }
        });
        if !close_curlies.is_empty() {
            move_trailing_comments(arena, root, &close_curlies);
        }
        changed
    }
}

/// Moves a comment written after a guard on its line, now after the closing brace of the if, behind
/// the body statement it describes.
fn move_trailing_comments<'a>(arena: &'a Arena, root: &mut Node<'a>, close_curlies: &HashSet<*const Token<'a>>) {
    // by token address: the trivia to add before a brace, and the trivia left on the token after it
    let mut rewritten: HashMap<*const Token<'a>, std::vec::Vec<Token<'a>>> = HashMap::new();
    let mut previous: Option<&'a Token<'a>> = None;
    nodewalk::for_each_token(root, &mut |token| {
        if let Some(close_curly) = previous.replace(token)
            && close_curlies.contains(&std::ptr::from_ref(close_curly))
            && let Some(length) = trailing_comment_length(token)
        {
            let trivia = token.free_floating.unwrap_or_default();
            let mut moved = trivia[..length].to_vec();
            let mut rest = trivia[length..].to_vec();
            // a line comment can carry the line break itself
            if let Some(comment) = moved.last_mut()
                && let Some(text) = comment.bytes().strip_suffix(b"\n")
            {
                comment.value = Some(arena.alloc_slice_copy(text));
                rest.splice(
                    0..0,
                    tokens::whitespace(arena, "\n").unwrap_or_default().iter().copied(),
                );
            }
            moved.extend_from_slice(close_curly.free_floating.unwrap_or_default());
            rewritten.insert(close_curly, moved);
            rewritten.entry(token).or_insert(rest);
        }
    });
    nodewalk::for_each_token_mut(root, &mut |slot| {
        if let Some(trivia) = rewritten.remove(&std::ptr::from_ref(*slot)) {
            *slot = tokens::with_trivia(arena, slot, Some(arena.alloc_slice_copy(&trivia)));
        }
    });
}

/// How many pieces of the trivia form a comment closing the line the previous token sits on.
fn trailing_comment_length(token: &Token<'_>) -> Option<usize> {
    let trivia = token.free_floating?;
    let comment = usize::from(trivia.first()?.id == TokenId::T_WHITESPACE);
    if trivia[..comment].iter().any(|space| space.bytes().contains(&b'\n')) {
        return None;
    }
    let text = trivia
        .get(comment)
        .filter(|item| item.id == TokenId::T_COMMENT)?
        .bytes();
    let ends_line = text.ends_with(b"\n")
        || match trivia.get(comment + 1) {
            Some(next) => next.id == TokenId::T_WHITESPACE && next.bytes().contains(&b'\n'),
            // the end of the file
            None => token.bytes().is_empty(),
        };
    (ends_line && !text.trim_ascii_end().contains(&b'\n')).then_some(comment + 1)
}

/// The if, with its closing brace.
fn explicit_if<'a>(
    arena: &'a Arena,
    node: &mut Node<'a>,
    types: Option<&TypeMap>,
) -> Option<(Node<'a>, *const Token<'a>)> {
    let negate = guard(node, types)?;
    let indent = indentation(node);
    let statement_trivia = leading_token(node)?.free_floating;
    let Node::StmtExpression(expression) = node else {
        return None;
    };
    let (mut left, mut right) = match expression.expr.take()? {
        Node::ExprBinaryBooleanAnd(binary) => (binary.left.take()?, binary.right.take()?),
        Node::ExprBinaryBooleanOr(binary) => (binary.left.take()?, binary.right.take()?),
        _ => return None,
    };

    // the if brings its own parentheses, like Rector's printer
    while let Node::ExprBrackets(brackets) = left {
        left = brackets.expr.take()?;
    }
    set_leading_trivia(arena, &mut left, None);
    let condition = if negate { boolexpr::negate(arena, left) } else { left };

    let body_indent = format!("{indent}{INDENT_UNIT}");
    reindent(arena, &mut right, &indent, &body_indent);
    set_leading_trivia(
        arena,
        &mut right,
        tokens::whitespace(arena, &format!("\n{body_indent}")),
    );
    if let Some(semicolon) = expression.semi_colon_tkn {
        expression.semi_colon_tkn = Some(tokens::with_trivia(arena, semicolon, None));
    }
    let close_tag = downgrade::take_close_tag(arena, expression);

    let if_tkn = tokens::token(arena, TokenId::T_IF, "if");
    let open = tokens::char_token(arena, b'(');
    let open_curly = tokens::char_token(arena, b'{');
    // a `?>` the parser folded into the semicolon follows the if
    let close_curly = tokens::token(arena, TokenId::char(b'}'), &format!("}}{close_tag}"));
    let close_curly = tokens::with_trivia(arena, close_curly, tokens::whitespace(arena, &format!("\n{indent}")));
    let body = StmtStmtList {
        open_curly_bracket_tkn: Some(tokens::with_trivia(arena, open_curly, tokens::whitespace(arena, " "))),
        stmts: Some(php_parser::ast::Vec::from_iter_in(
            [StmtExpression {
                expr: Some(right),
                semi_colon_tkn: expression.semi_colon_tkn,
                ..Default::default()
            }
            .node(arena)],
            arena,
        )),
        close_curly_bracket_tkn: Some(close_curly),
        ..Default::default()
    };
    Some((
        StmtIf {
            if_tkn: Some(tokens::with_trivia(arena, if_tkn, statement_trivia)),
            open_parenthesis_tkn: Some(tokens::with_trivia(arena, open, tokens::whitespace(arena, " "))),
            cond: Some(condition),
            close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
            stmt: Some(body.node(arena)),
            ..Default::default()
        }
        .node(arena),
        std::ptr::from_ref(close_curly),
    ))
}

/// Whether the statement is a bool guard to rewrite, and if so whether its
/// condition needs negating.
fn guard(node: &Node<'_>, types: Option<&TypeMap>) -> Option<bool> {
    let Node::StmtExpression(expression) = node else {
        return None;
    };
    let expr = expression.expr.as_ref()?;
    let (left, negate) = match expr {
        Node::ExprBinaryBooleanAnd(binary) => (binary.left.as_ref()?, false),
        Node::ExprBinaryBooleanOr(binary) => (binary.left.as_ref()?, true),
        _ => return None,
    };
    if is_same_local_method_call_chain(expr) || !(boolexpr::is_bool(left) || is_documented_bool(left, types)) {
        return None;
    }
    // a comment inside the expression would end up in a different place
    if comment_text(node) != token_comments(leading_token(node)) {
        return None;
    }
    Some(negate)
}

/// Whether the expression is a property fetch whose type, by its `@var` too, is a bool, as Rector reads it.
fn is_documented_bool(expr: &Node<'_>, types: Option<&TypeMap>) -> bool {
    is_property_fetch(expr)
        && types
            .and_then(|types| types.documented(expr))
            .is_some_and(Type::is_bool)
}

fn is_property_fetch(expr: &Node<'_>) -> bool {
    matches!(expr, Node::ExprPropertyFetch(_) | Node::ExprStaticPropertyFetch(_))
}

/// Whether a statement guards with a property fetch on the left, which only its type can prove a bool.
fn has_property_guard(root: &Node<'_>) -> bool {
    let mut found = false;
    nodewalk::inspect(root, &mut |node| {
        if let Node::StmtExpression(expression) = node {
            let left = match expression.expr.as_ref() {
                Some(Node::ExprBinaryBooleanAnd(binary)) => binary.left.as_ref(),
                Some(Node::ExprBinaryBooleanOr(binary)) => binary.left.as_ref(),
                _ => None,
            };
            found |= left.is_some_and(is_property_fetch);
        }
        !found
    });
    found
}

/// Whether the expression chains calls to one `$this` method, which reads as
/// a list of validations rather than a guard.
fn is_same_local_method_call_chain(expr: &Node<'_>) -> bool {
    let mut first_name: Option<&str> = None;
    let mut list = std::vec::Vec::new();
    operands(expr, &mut list);
    for operand in list {
        let Node::ExprMethodCall(call) = operand else {
            return false;
        };
        let Some(variable @ Node::ExprVariable(_)) = call.var.as_ref() else {
            return false;
        };
        if token_text(variable) != "$this" {
            return false;
        }
        let Some(Node::Identifier(name)) = call.method.as_ref() else {
            return false;
        };
        let name = text(name.value);
        match first_name {
            Some(first) if !first.is_empty() => {
                if !first.eq_ignore_ascii_case(name) {
                    return false;
                }
            }
            _ => first_name = Some(name),
        }
    }
    first_name.is_some_and(|name| !name.is_empty())
}

fn operands<'t, 'a>(expr: &'t Node<'a>, list: &mut std::vec::Vec<&'t Node<'a>>) {
    match expr {
        Node::ExprBrackets(node) => {
            if let Some(inner) = node.expr.as_ref() {
                operands(inner, list);
            }
        }
        Node::ExprBinaryBooleanAnd(node) => {
            node.left
                .iter()
                .chain(node.right.iter())
                .for_each(|operand| operands(operand, list));
        }
        Node::ExprBinaryBooleanOr(node) => {
            node.left
                .iter()
                .chain(node.right.iter())
                .for_each(|operand| operands(operand, list));
        }
        _ => list.push(expr),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&InlineIfToExplicitIf, source, expected);
    }

    #[test]
    fn turns_an_and_guard_into_an_if() {
        check(
            "<?php\nfunction run($userId) {\n    is_null($userId) && $userId = 5;\n}",
            "<?php\nfunction run($userId) {\n    if (is_null($userId)) {\n        $userId = 5;\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_braceless_if_body_whose_else_would_move_to_the_new_if() {
        check(
            "<?php\nif ($ready) is_null($userId) && $userId = 5; else $userId = 1;",
            "<?php\nif ($ready) is_null($userId) && $userId = 5; else $userId = 1;",
        );
    }

    #[test]
    fn negates_an_or_guard() {
        check(
            "<?php\nfunction run($value) {\n    is_string($value) || $value .= 'append';\n}",
            "<?php\nfunction run($value) {\n    if (!is_string($value)) {\n        $value .= 'append';\n    }\n}",
        );
    }

    #[test]
    fn flips_a_comparison_in_an_or_guard() {
        check(
            "<?php\nfunction run($data) {\n    $data === null || execute();\n}",
            "<?php\nfunction run($data) {\n    if ($data !== null) {\n        execute();\n    }\n}",
        );
    }

    #[test]
    fn keeps_the_comment_above_the_statement() {
        check(
            "<?php\nfunction run($userId) {\n    // a comment\n    is_null($userId) && $userId = 5;\n}",
            "<?php\nfunction run($userId) {\n    // a comment\n    if (is_null($userId)) {\n        $userId = 5;\n    }\n}",
        );
    }

    #[test]
    fn moves_a_comment_behind_the_statement_into_the_if() {
        check(
            "<?php\ndefined('A') || define('A', 1); // first\ndefined('B') || define('B', 2);   # second\n\n// own line\nrun();",
            "<?php\nif (!defined('A')) {\n    define('A', 1); // first\n}\nif (!defined('B')) {\n    define('B', 2);   # second\n}\n\n// own line\nrun();",
        );
    }

    #[test]
    fn moves_a_comment_behind_the_last_statement() {
        check(
            "<?php\nfunction run($id) {\n    is_null($id) && $id = 5; // default\n}\nis_null($id) && $id = 5; /* default */\n",
            "<?php\nfunction run($id) {\n    if (is_null($id)) {\n        $id = 5; // default\n    }\n}\nif (is_null($id)) {\n    $id = 5; /* default */\n}\n",
        );
    }

    #[test]
    fn keeps_a_comment_leading_the_next_statement() {
        check(
            "<?php\nis_null($id) && $id = 5; /* next */ run();",
            "<?php\nif (is_null($id)) {\n    $id = 5;\n} /* next */ run();",
        );
    }

    #[test]
    fn reindents_a_multi_line_right_side() {
        check(
            "<?php\nfunction run($userId) {\n    is_null($userId) && execute(\n        $userId\n    );\n}",
            "<?php\nfunction run($userId) {\n    if (is_null($userId)) {\n        execute(\n            $userId\n        );\n    }\n}",
        );
    }

    #[test]
    fn skips_a_left_side_not_known_to_be_a_bool() {
        check(
            "<?php\nfunction run($userId) {\n    $userId && $userId = 5;\n}",
            "<?php\nfunction run($userId) {\n    $userId && $userId = 5;\n}",
        );
    }

    #[test]
    fn keeps_a_closing_tag_after_the_if() {
        check(
            "<?php\nis_int($a) && bar();\n\n?>\n",
            "<?php\nif (is_int($a)) {\n    bar();\n}\n\n?>\n",
        );
    }

    #[test]
    fn rewrites_the_defined_constant_guard() {
        check(
            "<?php\ndefined('DEBUG') || define('DEBUG', true);\n!defined('DEBUG') && define('DEBUG', true);",
            "<?php\nif (!defined('DEBUG')) {\n    define('DEBUG', true);\n}\nif (!defined('DEBUG')) {\n    define('DEBUG', true);\n}",
        );
    }

    #[test]
    fn drops_the_parentheses_around_the_left_side() {
        check(
            "<?php\nfunction run($property) {\n    (\\PHP_VERSION_ID < 80100) && $property->setAccessible(true);\n    ($a === null) || execute();\n}",
            "<?php\nfunction run($property) {\n    if (\\PHP_VERSION_ID < 80100) {\n        $property->setAccessible(true);\n    }\n    if ($a !== null) {\n        execute();\n    }\n}",
        );
    }

    #[test]
    fn skips_the_and_word_operator() {
        check(
            "<?php\nfunction run($userId) {\n    is_null($userId) and $userId = 5;\n}",
            "<?php\nfunction run($userId) {\n    is_null($userId) and $userId = 5;\n}",
        );
    }

    #[test]
    fn skips_a_comment_inside_the_expression() {
        check(
            "<?php\nfunction run($userId) {\n    is_null($userId) /* fallback */ && $userId = 5;\n}",
            "<?php\nfunction run($userId) {\n    is_null($userId) /* fallback */ && $userId = 5;\n}",
        );
    }

    #[test]
    fn skips_a_lone_bool_expression() {
        check(
            "<?php\nfunction run($userId) {\n    is_null($userId);\n}",
            "<?php\nfunction run($userId) {\n    is_null($userId);\n}",
        );
    }

    #[test]
    fn turns_a_guard_on_a_property_documented_as_a_bool() {
        check(
            "<?php\nclass SomeClass {\n    /** @var bool */\n    private $enabled = false;\n    /** @var int */\n    private $count = 0;\n    public function run() {\n        $this->enabled && $this->go();\n        $this->count && $this->go();\n    }\n}",
            "<?php\nclass SomeClass {\n    /** @var bool */\n    private $enabled = false;\n    /** @var int */\n    private $count = 0;\n    public function run() {\n        if ($this->enabled) {\n            $this->go();\n        }\n        $this->count && $this->go();\n    }\n}",
        );
    }
}
