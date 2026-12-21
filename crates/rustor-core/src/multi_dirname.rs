//! Collapses nested `dirname()` calls into one call with the levels argument
//! PHP 7.0 added: `dirname(dirname($path))` becomes `dirname($path, 2)`.

use php_parser::ast::{Arena, Argument, IntoNode, Node, ScalarLnumber, Vec};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{comment_text, leading_token, replace, token_comments};
use rustor_base::rule::internal::tokens;

/// Collapses a chain of `dirname()` calls.
#[derive(Default)]
pub struct MultiDirname {
    pub php_version: Option<Version>,
}

impl MultiDirname {
    pub fn new(php_version: Option<Version>) -> Self {
        MultiDirname { php_version }
    }
}

impl Rule for MultiDirname {
    fn name(&self) -> &'static str {
        "multi-dirname"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["dirname"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        let mut changed = false;
        replace(root, &mut |node| {
            changed |= collapse(context.arena, node);
            None
        });
        changed
    }
}

/// Folds a `dirname()` call wrapping further `dirname()` calls into one call
/// on the innermost path, summing their levels. A comment anywhere in the
/// dropped calls would be lost, so such a chain is left alone. Whether it folded.
fn collapse<'a>(arena: &'a Arena, node: &mut Node<'a>) -> bool {
    let Some(mut level) = dirname_level(node) else {
        return false;
    };
    let mut innermost: &Node<'a> = node;
    let mut calls = 1;
    while let Some(path) = path_of(innermost)
        && let Some(nested_level) = dirname_level(path)
    {
        innermost = path;
        level += nested_level;
        calls += 1;
    }
    if calls < 2 {
        return false;
    }
    let Node::ExprFunctionCall(inner) = innermost else {
        return false;
    };
    let Some(path_argument) = inner.args.as_deref().and_then(<[Node<'a>]>::first) else {
        return false;
    };
    if comments_beyond_name(node) != comment_text(path_argument) {
        return false;
    }

    let mut current: &mut Node<'a> = node;
    for _ in 1..calls {
        let Some(path) = path_of_mut(current) else {
            return false;
        };
        current = path;
    }
    let Node::ExprFunctionCall(inner) = current else {
        return false;
    };
    let close = inner.close_parenthesis_tkn;
    let Some(path_argument) = inner.args.take().and_then(|args| args.into_iter().next()) else {
        return true;
    };

    let Node::ExprFunctionCall(outer) = node else {
        return true;
    };
    let digits = level.to_string();
    let number = tokens::with_trivia(
        arena,
        tokens::token(arena, TokenId::T_LNUMBER, &digits),
        tokens::whitespace(arena, " "),
    );
    let mut args = Vec::new_in(arena);
    args.push(path_argument);
    args.push(
        Argument {
            expr: Some(
                ScalarLnumber {
                    number_tkn: Some(number),
                    value: number.value,
                    ..Default::default()
                }
                .node(arena),
            ),
            ..Default::default()
        }
        .node(arena),
    );
    let mut separators = Vec::new_in(arena);
    separators.push(tokens::char_token(arena, b','));
    outer.args = Some(args);
    outer.separator_tkns = Some(separators);
    outer.close_parenthesis_tkn = close;
    true
}

/// The levels a `dirname($path)` or `dirname($path, <int>)` call climbs.
fn dirname_level(node: &Node<'_>) -> Option<i64> {
    if funccall::named(node, "dirname", 1).is_some() {
        return Some(1);
    }
    let call = funccall::named(node, "dirname", 2)?;
    let Some(Node::Argument(argument)) = call.args.as_deref().and_then(|args| args.get(1)) else {
        return None;
    };
    let Some(Node::ScalarLnumber(number)) = &argument.expr else {
        return None;
    };
    text(number.value).parse::<i64>().ok().filter(|level| *level >= 1)
}

/// The first argument expression of a call.
fn path_of<'t, 'a>(node: &'t Node<'a>) -> Option<&'t Node<'a>> {
    let Node::ExprFunctionCall(call) = node else {
        return None;
    };
    match call.args.as_deref()?.first()? {
        Node::Argument(argument) => argument.expr.as_ref(),
        _ => None,
    }
}

fn path_of_mut<'t, 'a>(node: &'t mut Node<'a>) -> Option<&'t mut Node<'a>> {
    let Node::ExprFunctionCall(call) = node else {
        return None;
    };
    match call.args.as_deref_mut()?.first_mut()? {
        Node::Argument(argument) => argument.expr.as_mut(),
        _ => None,
    }
}

/// The comments of a call past the leading trivia of its name, which stays
/// in place.
fn comments_beyond_name(call: &Node<'_>) -> String {
    let all = comment_text(call);
    let leading = token_comments(leading_token(call));
    all.strip_prefix(leading.as_str()).map(str::to_string).unwrap_or(all)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&MultiDirname::default(), source, expected);
    }

    #[test]
    fn collapses_two_calls() {
        check("<?php dirname(dirname($path));", "<?php dirname($path, 2);");
    }

    #[test]
    fn collapses_a_root_qualified_call() {
        check("<?php dirname(\\dirname(dirname($path)));", "<?php dirname($path, 3);");
    }

    #[test]
    fn sums_existing_levels() {
        check("<?php dirname(dirname($path, 2), 3);", "<?php dirname($path, 5);");
    }

    #[test]
    fn collapses_each_chain_around_another_call() {
        check(
            "<?php dirname(dirname(foo(dirname(dirname($path)))));",
            "<?php dirname(foo(dirname($path, 2)), 2);",
        );
    }

    #[test]
    fn stops_at_a_computed_level() {
        check(
            "<?php dirname(dirname(dirname($path, $level)));",
            "<?php dirname(dirname($path, $level), 2);",
        );
    }

    #[test]
    fn leaves_a_single_call_untouched() {
        check("<?php dirname($path, 2);", "<?php dirname($path, 2);");
    }

    #[test]
    fn leaves_a_concatenated_path_untouched() {
        let source = "<?php dirname(\"foo/\" . dirname($path));";
        check(source, source);
    }

    #[test]
    fn leaves_a_namespaced_function_untouched() {
        let source = "<?php foo\\dirname(dirname($path));";
        check(source, source);
    }

    #[test]
    fn leaves_a_chain_with_a_comment_untouched() {
        let source = "<?php dirname(/* up */ dirname($path));";
        check(source, source);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php dirname(dirname($path));";
        assert_rule(&MultiDirname::new(Some(Version::new(5, 6))), source, source);
    }
}
