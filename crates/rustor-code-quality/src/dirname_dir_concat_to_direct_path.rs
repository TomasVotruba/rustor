//! Replaces `dirname(__DIR__) . '/path'` with `__DIR__ . '/../path'`.

use php_parser::ast::{Arena, IntoNode, Node, ScalarMagicConstant};
use php_parser::token::TokenId;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{self, comment_text, leading_token, token_comments};
use rustor_base::rule::internal::tokens;

/// Replaces `dirname(__DIR__) . '/path'` with `__DIR__ . '/../path'` in an
/// include or require.
#[derive(Default)]
pub struct DirnameDirConcatToDirectPath;

impl Rule for DirnameDirConcatToDirectPath {
    fn name(&self) -> &'static str {
        "dirname-dir-concat-to-direct-path"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            if let Node::ExprBinaryConcat(concat) = node {
                changed |= rewrite(arena, &mut concat.left, &mut concat.right);
            }
            true
        });
        changed
    }
}

/// Rewrites the concat operands, telling whether it did.
fn rewrite<'a>(arena: &'a Arena, left: &mut Option<Node<'a>>, right: &mut Option<Node<'a>>) -> bool {
    let Some(left_node) = left.as_ref() else {
        return false;
    };
    let Some(call) = funccall::named(left_node, "dirname", 1) else {
        return false;
    };
    let Some(argument @ Node::Argument(argument_node)) = call.args.as_deref().and_then(|args| args.first()) else {
        return false;
    };
    let Some(Node::ScalarMagicConstant(constant)) = &argument_node.expr else {
        return false;
    };
    if !text(constant.value).eq_ignore_ascii_case("__DIR__") {
        return false;
    }
    let Some(Node::ScalarString(literal)) = right else {
        return false;
    };
    let quoted = literal.value.unwrap_or_default();
    if literal.minus_tkn.is_some() || !starts_with_single_separator(quoted) {
        return false;
    }
    if !comment_text(argument).is_empty()
        || !token_comments(call.open_parenthesis_tkn).is_empty()
        || !token_comments(call.close_parenthesis_tkn).is_empty()
    {
        return false;
    }

    let trivia = leading_token(left_node).and_then(|leading| leading.free_floating);
    let dir_token = tokens::with_trivia(arena, tokens::token(arena, TokenId::T_DIR, "__DIR__"), trivia);
    *left = Some(
        ScalarMagicConstant {
            magic_const_tkn: Some(dir_token),
            value: dir_token.value,
            ..Default::default()
        }
        .node(arena),
    );

    let mut value = vec![quoted[0], quoted[1], b'.', b'.'];
    value.extend_from_slice(&quoted[1..]);
    let value = String::from_utf8_lossy(&value);
    if let Some(string_tkn) = literal.string_tkn {
        let token = tokens::with_value(arena, string_tkn, &value);
        literal.string_tkn = Some(token);
        literal.value = token.value;
    }
    true
}

/// Whether a quoted literal's content starts with exactly one `/`, or with
/// exactly one `\` in a single-quoted literal, where the backslash escapes
/// nothing.
fn starts_with_single_separator(quoted: &[u8]) -> bool {
    if quoted.len() < 3 || (quoted[0] != b'\'' && quoted[0] != b'"') {
        return false;
    }
    if quoted[1] == b'\\' {
        return quoted[0] == b'\'' && quoted[2] != b'\\' && quoted[2] != b'\'';
    }
    quoted[1] == b'/' && quoted[2] != b'/'
}

#[cfg(test)]
mod tests {
    use super::DirnameDirConcatToDirectPath;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&DirnameDirConcatToDirectPath, source, expected);
    }

    #[test]
    fn rewrites_a_required_path() {
        check(
            "<?php\nrequire dirname(__DIR__) . '/vendor/autoload.php';",
            "<?php\nrequire __DIR__ . '/../vendor/autoload.php';",
        );
    }

    #[test]
    fn rewrites_include_once_with_a_double_quoted_path_in_brackets() {
        check(
            "<?php\ninclude_once(dirname(__DIR__) . \"/config.php\");",
            "<?php\ninclude_once(__DIR__ . \"/../config.php\");",
        );
    }

    #[test]
    fn rewrites_a_path_assigned_to_a_variable() {
        check(
            "<?php\n$path = dirname(__DIR__) . '/file.txt';",
            "<?php\n$path = __DIR__ . '/../file.txt';",
        );
    }

    #[test]
    fn keeps_a_path_without_a_leading_slash() {
        let source = "<?php\nrequire dirname(__DIR__) . 'file.php';";
        check(source, source);
    }

    #[test]
    fn rewrites_a_single_quoted_windows_path() {
        check(
            "<?php\nrequire dirname(__DIR__) . '\\some\\file.php';",
            "<?php\nrequire __DIR__ . '\\..\\some\\file.php';",
        );
    }

    #[test]
    fn keeps_a_double_quoted_backslash_path_where_the_backslash_may_escape() {
        let source = "<?php\nrequire dirname(__DIR__) . \"\\some\\file.php\";";
        check(source, source);
    }

    #[test]
    fn keeps_a_dirname_with_levels() {
        let source = "<?php\nrequire dirname(__DIR__, 2) . '/file.php';";
        check(source, source);
    }

    #[test]
    fn keeps_dirname_of_another_path() {
        let source = "<?php\nrequire dirname(__FILE__) . '/file.php';";
        check(source, source);
    }

    #[test]
    fn keeps_a_comment_inside_the_call() {
        let source = "<?php\nrequire dirname(/* root */ __DIR__) . '/file.php';";
        check(source, source);
    }
}
