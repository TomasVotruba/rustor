//! Rewrites the `utf8_decode()` and `utf8_encode()` calls PHP 8.2 deprecated
//! into the equivalent `mb_convert_encoding()` call. Only a single plain
//! positional argument is rewritten.

use php_parser::ast::{Argument, ExprFunctionCall, IntoNode, Node, ScalarString};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::{funccall, nodewalk, tokens};

/// Replaces `utf8_decode()` and `utf8_encode()` with `mb_convert_encoding()`.
#[derive(Default)]
pub struct Utf8DecodeEncodeToMbConvertEncoding {
    php_version: Option<Version>,
}

impl Utf8DecodeEncodeToMbConvertEncoding {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_version(php_version: Version) -> Self {
        Utf8DecodeEncodeToMbConvertEncoding {
            php_version: Some(php_version),
        }
    }
}

impl Rule for Utf8DecodeEncodeToMbConvertEncoding {
    fn name(&self) -> &'static str {
        "utf8-decode-encode-to-mb-convert-encoding"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["utf8_decode", "utf8_encode"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 2)))
        {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            let encodings: &[&str] = if funccall::named(node, "utf8_decode", 1).is_some_and(rewritable) {
                &["'ISO-8859-1'"]
            } else if funccall::named(node, "utf8_encode", 1).is_some_and(rewritable) {
                &["'UTF-8'", "'ISO-8859-1'"]
            } else {
                return true;
            };
            let Node::ExprFunctionCall(call) = node else {
                return true;
            };
            for encoding in encodings {
                let token = tokens::with_trivia(
                    arena,
                    tokens::token(arena, TokenId::T_CONSTANT_ENCAPSED_STRING, encoding),
                    tokens::whitespace(arena, " "),
                );
                let literal = ScalarString {
                    string_tkn: Some(token),
                    value: token.value,
                    ..Default::default()
                }
                .node(arena);
                if let Some(args) = call.args.as_mut() {
                    args.push(
                        Argument {
                            expr: Some(literal),
                            ..Default::default()
                        }
                        .node(arena),
                    );
                }
            }
            funccall::rename(arena, call, "mb_convert_encoding");
            changed = true;
            true
        });
        changed
    }
}

/// Rejects a call with a trailing comma, where the appended arguments would land
/// after the comma, or a comment before the closing parenthesis.
fn rewritable(call: &ExprFunctionCall<'_>) -> bool {
    call.separator_tkns
        .as_ref()
        .is_none_or(|separators| separators.is_empty())
        && nodewalk::token_comments(call.close_parenthesis_tkn).is_empty()
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::Utf8DecodeEncodeToMbConvertEncoding;
    use rustor_base::testing::assert_rule;

    fn assert(source: &str, expected: &str) {
        assert_rule(&Utf8DecodeEncodeToMbConvertEncoding::new(), source, expected);
    }

    #[test]
    fn rewrites_utf8_decode() {
        assert(
            "<?php\n$text = \"\\xE0\";\nutf8_decode($text);",
            "<?php\n$text = \"\\xE0\";\nmb_convert_encoding($text, 'ISO-8859-1');",
        );
    }

    #[test]
    fn rewrites_utf8_encode() {
        assert(
            "<?php\n$text = \"\\xE0\";\nutf8_encode($text);",
            "<?php\n$text = \"\\xE0\";\nmb_convert_encoding($text, 'UTF-8', 'ISO-8859-1');",
        );
    }

    #[test]
    fn rewrites_a_call_inside_an_expression() {
        assert(
            r"<?php $plain = trim(utf8_decode($this->read()));",
            r"<?php $plain = trim(mb_convert_encoding($this->read(), 'ISO-8859-1'));",
        );
    }

    #[test]
    fn rewrites_a_root_qualified_call_written_in_mixed_case() {
        assert(
            r"<?php $text = \UTF8_ENCODE($text);",
            r"<?php $text = \mb_convert_encoding($text, 'UTF-8', 'ISO-8859-1');",
        );
    }

    #[test]
    fn keeps_a_leading_comment() {
        assert(
            r"<?php $text = /* latin */ utf8_decode($text);",
            r"<?php $text = /* latin */ mb_convert_encoding($text, 'ISO-8859-1');",
        );
    }

    #[test]
    fn leaves_a_different_function_untouched() {
        assert(r"<?php strlen('test');", r"<?php strlen('test');");
    }

    #[test]
    fn leaves_an_argument_less_call_untouched() {
        assert(r"<?php utf8_decode();", r"<?php utf8_decode();");
    }

    #[test]
    fn leaves_a_namespaced_call_untouched() {
        assert(r"<?php Some\utf8_decode($text);", r"<?php Some\utf8_decode($text);");
    }

    #[test]
    fn leaves_a_named_argument_call_untouched() {
        assert(
            r"<?php utf8_decode(string: $text);",
            r"<?php utf8_decode(string: $text);",
        );
    }

    #[test]
    fn leaves_a_spread_argument_call_untouched() {
        assert(
            r"<?php utf8_decode(...$arguments);",
            r"<?php utf8_decode(...$arguments);",
        );
    }

    #[test]
    fn leaves_a_call_with_a_trailing_comma_untouched() {
        assert(r"<?php utf8_decode($text,);", r"<?php utf8_decode($text,);");
    }

    #[test]
    fn leaves_a_call_commented_before_its_closing_parenthesis_untouched() {
        assert(
            r"<?php utf8_decode($text /* raw */);",
            r"<?php utf8_decode($text /* raw */);",
        );
    }

    #[test]
    fn skips_old_version() {
        let source = r"<?php utf8_decode($text);";
        assert_rule(
            &Utf8DecodeEncodeToMbConvertEncoding::with_version(Version::new(8, 1)),
            source,
            source,
        );
    }
}
