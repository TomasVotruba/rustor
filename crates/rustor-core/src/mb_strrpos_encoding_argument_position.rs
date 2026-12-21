//! Moves an `mb_strrpos()` encoding from the third argument, where PHP 8.0
//! stopped reading it, into the fourth, inserting the implied `0` offset -
//! only when the third argument is a plain encoding-name string literal, or a
//! variable proven a string.

use std::collections::HashSet;

use php_parser::ast::{Arena, Argument, IntoNode, Node, ScalarLnumber, ScalarString};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nativetype::{self, Kind};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, leading_token};
use rustor_base::rule::internal::tokens::{self, Trivia};

/// Moves the encoding of an `mb_strrpos()` call from the third argument to
/// the fourth, inserting the offset the old form implied.
#[derive(Default)]
pub struct MbStrrposEncodingArgumentPosition {
    pub php_version: Option<Version>,
}

impl MbStrrposEncodingArgumentPosition {
    pub fn new(php_version: Option<Version>) -> Self {
        MbStrrposEncodingArgumentPosition { php_version }
    }
}

impl Rule for MbStrrposEncodingArgumentPosition {
    fn name(&self) -> &'static str {
        "mb-strrpos-encoding-argument-position"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["mb_strrpos"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 0)))
        {
            return false;
        }
        let mut picked = HashSet::new();
        {
            let resolver = nativetype::LazyResolver::new(root);
            inspect(root, &mut |node| {
                if carries_encoding_third(node, &resolver) {
                    picked.insert(address(node));
                }
                true
            });
        }
        if picked.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            if picked.contains(&address(node))
                && let Node::ExprFunctionCall(call) = node
            {
                move_encoding_to_fourth(arena, call);
            }
            true
        });
        true
    }
}

/// Whether a node is an `mb_strrpos()` call carrying its encoding third.
fn carries_encoding_third(node: &Node<'_>, resolver: &nativetype::Resolver<'_, '_>) -> bool {
    let Some(call) = funccall::named(node, "mb_strrpos", 3) else {
        return false;
    };
    let Some(Node::Argument(argument)) = call.args.as_deref().and_then(|args| args.get(2)) else {
        return false;
    };
    if argument.name.is_some() || argument.variadic_tkn.is_some() {
        return false;
    }
    let Some(expr) = &argument.expr else {
        return false;
    };
    is_encoding_name(expr) || (matches!(expr, Node::ExprVariable(_)) && resolver.kind(expr) == Kind::String)
}

/// Inserts a `0` offset before the third argument. The first two arguments
/// and the comma between them stay as written; the encoding moves one place
/// along, behind a comma of its own.
fn move_encoding_to_fourth<'a>(arena: &'a Arena, call: &mut php_parser::ast::ExprFunctionCall<'a>) {
    let Some(arguments) = call.args.as_mut() else {
        return;
    };
    let spacing = spacing_before(arena, &arguments[2]);
    let number = tokens::with_trivia(arena, tokens::token(arena, TokenId::T_LNUMBER, "0"), spacing);
    let offset = Argument {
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
    .node(arena);
    arguments.insert(2, offset);
    if let Some(separators) = call.separator_tkns.as_mut() {
        separators.push(tokens::char_token(arena, b','));
    }
}

/// Whether an expression is a string literal that can only be an encoding
/// name: encoding-name characters only, at least one letter, no escapes.
fn is_encoding_name(expr: &Node<'_>) -> bool {
    let Node::ScalarString(literal) = expr else {
        return false;
    };
    if literal.minus_tkn.is_some() {
        return false;
    }
    let Some(body) = quoted_body(literal) else {
        return false;
    };
    let mut has_letter = false;
    for character in body.bytes() {
        match character {
            b'a'..=b'z' | b'A'..=b'Z' => has_letter = true,
            b'0'..=b'9' | b'-' | b'_' | b'.' => {}
            _ => return false,
        }
    }
    has_letter
}

/// The text a string literal holds between its quotes.
fn quoted_body<'a>(literal: &ScalarString<'a>) -> Option<&'a str> {
    let raw = match literal.string_tkn {
        Some(token) => text(token.value),
        None => text(literal.value),
    };
    let bytes = raw.as_bytes();
    if bytes.len() < 2 || bytes[0] != bytes[bytes.len() - 1] || (bytes[0] != b'\'' && bytes[0] != b'"') {
        return None;
    }
    Some(&raw[1..raw.len() - 1])
}

/// The whitespace an argument is written after, so the inserted offset sits
/// where the encoding sat. A comment stays with the encoding and the offset
/// falls back to a single space.
fn spacing_before<'a>(arena: &'a Arena, argument: &Node<'a>) -> Trivia<'a> {
    let Some(leading) = leading_token(argument) else {
        return tokens::whitespace(arena, " ");
    };
    if !tokens::whitespace_only(leading.free_floating) {
        return tokens::whitespace(arena, " ");
    }
    Some(leading.free_floating.unwrap_or_default())
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{apply_and_print, assert_rule};

    fn check(source: &str, expected: &str) {
        assert_rule(&MbStrrposEncodingArgumentPosition::default(), source, expected);
    }

    fn unchanged(source: &str) {
        check(source, source);
    }

    #[test]
    fn moves_a_single_quoted_encoding_to_the_fourth_argument() {
        check(
            "<?php $position = mb_strrpos($text, 'abc', 'UTF-8');",
            "<?php $position = mb_strrpos($text, 'abc', 0, 'UTF-8');",
        );
    }

    #[test]
    fn moves_a_double_quoted_encoding() {
        check(
            "<?php $position = mb_strrpos($text, \"abc\", \"UTF-8\");",
            "<?php $position = mb_strrpos($text, \"abc\", 0, \"UTF-8\");",
        );
    }

    #[test]
    fn moves_an_encoding_written_with_digits_and_dots() {
        check(
            "<?php $position = mb_strrpos($text, 'abc', 'ISO-8859-1');",
            "<?php $position = mb_strrpos($text, 'abc', 0, 'ISO-8859-1');",
        );
    }

    #[test]
    fn rewrites_a_root_qualified_call() {
        check(
            "<?php $position = \\mb_strrpos($text, 'abc', 'UTF-8');",
            "<?php $position = \\mb_strrpos($text, 'abc', 0, 'UTF-8');",
        );
    }

    #[test]
    fn rewrites_a_call_written_in_mixed_case() {
        check(
            "<?php $position = MB_StrrPos($text, 'abc', 'UTF-8');",
            "<?php $position = MB_StrrPos($text, 'abc', 0, 'UTF-8');",
        );
    }

    #[test]
    fn keeps_the_spacing_of_a_call_written_without_spaces() {
        check(
            "<?php $position = mb_strrpos($text,'abc','UTF-8');",
            "<?php $position = mb_strrpos($text,'abc',0,'UTF-8');",
        );
    }

    #[test]
    fn keeps_the_indentation_of_a_call_written_across_lines() {
        check(
            "<?php\n$position = mb_strrpos(\n    $text,\n    'abc',\n    'UTF-8'\n);",
            "<?php\n$position = mb_strrpos(\n    $text,\n    'abc',\n    0,\n    'UTF-8'\n);",
        );
    }

    #[test]
    fn keeps_a_comment_with_the_encoding_it_describes() {
        check(
            "<?php $position = mb_strrpos($text, 'abc', /* the encoding */ 'UTF-8');",
            "<?php $position = mb_strrpos($text, 'abc', 0, /* the encoding */ 'UTF-8');",
        );
    }

    #[test]
    fn rewrites_a_call_nested_in_another_expression() {
        check(
            "<?php $found = mb_strrpos($text, 'abc', 'UTF-8') !== false;",
            "<?php $found = mb_strrpos($text, 'abc', 0, 'UTF-8') !== false;",
        );
    }

    #[test]
    fn leaves_a_numeric_third_argument_untouched() {
        unchanged("<?php $position = mb_strrpos($text, 'abc', 3);");
    }

    #[test]
    fn leaves_a_numeric_string_third_argument_untouched() {
        unchanged("<?php $position = mb_strrpos($text, 'abc', '3');");
    }

    #[test]
    fn leaves_a_negative_offset_untouched() {
        unchanged("<?php $position = mb_strrpos($text, 'abc', -3);");
    }

    #[test]
    fn moves_a_string_typed_parameter() {
        check(
            "<?php function run($text, string $encoding) { return mb_strrpos($text, 'abc', $encoding); }",
            "<?php function run($text, string $encoding) { return mb_strrpos($text, 'abc', 0, $encoding); }",
        );
    }

    #[test]
    fn leaves_a_variable_third_argument_untouched() {
        unchanged("<?php $position = mb_strrpos($text, 'abc', $offset);");
    }

    #[test]
    fn leaves_a_constant_third_argument_untouched() {
        unchanged("<?php $position = mb_strrpos($text, 'abc', self::ENCODING);");
    }

    #[test]
    fn leaves_a_call_third_argument_untouched() {
        unchanged("<?php $position = mb_strrpos($text, 'abc', $this->encoding());");
    }

    #[test]
    fn leaves_an_interpolated_string_third_argument_untouched() {
        unchanged("<?php $position = mb_strrpos($text, 'abc', \"UTF-$suffix\");");
    }

    #[test]
    fn leaves_an_empty_string_third_argument_untouched() {
        unchanged("<?php $position = mb_strrpos($text, 'abc', '');");
    }

    #[test]
    fn leaves_an_already_four_argument_call_untouched() {
        unchanged("<?php $position = mb_strrpos($text, 'abc', 0, 'UTF-8');");
    }

    #[test]
    fn leaves_a_two_argument_call_untouched() {
        unchanged("<?php $position = mb_strrpos($text, 'abc');");
    }

    #[test]
    fn leaves_mb_strpos_untouched() {
        unchanged("<?php $position = mb_strpos($text, 'abc', 'UTF-8');");
    }

    #[test]
    fn leaves_a_namespaced_call_untouched() {
        unchanged("<?php $position = Some\\mb_strrpos($text, 'abc', 'UTF-8');");
    }

    #[test]
    fn leaves_a_named_argument_call_untouched() {
        unchanged("<?php $position = mb_strrpos($text, 'abc', encoding: 'UTF-8');");
    }

    #[test]
    fn leaves_a_spread_argument_call_untouched() {
        unchanged("<?php $position = mb_strrpos($text, 'abc', ...$rest);");
    }

    #[test]
    fn leaves_a_method_call_of_the_same_name_untouched() {
        unchanged("<?php $position = $this->mb_strrpos($text, 'abc', 'UTF-8');");
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php $position = mb_strrpos($text, 'abc', 'UTF-8');";
        assert_rule(
            &MbStrrposEncodingArgumentPosition::new(Some(Version::new(7, 4))),
            source,
            source,
        );
    }

    #[test]
    fn rewrite_parses() {
        let sources = [
            "<?php $position = mb_strrpos($text, 'abc', 'UTF-8');",
            "<?php $position = mb_strrpos($text,'abc','UTF-8');",
            "<?php $position = mb_strrpos($text, 'abc', /* the encoding */ 'UTF-8');",
            "<?php\n$position = mb_strrpos(\n    $text,\n    'abc',\n    'UTF-8'\n);",
            "<?php $position = mb_strrpos(mb_substr($haystack, 1), 'abc', 'UTF-8');",
        ];
        for source in sources {
            let rewritten = apply_and_print(&MbStrrposEncodingArgumentPosition::default(), source);
            let arena = php_parser::ast::Arena::new();
            let config = php_parser::Config {
                version: Some(Version::new(8, 0)),
            };
            let result = php_parser::parse(&arena, rewritten.as_bytes(), config).expect("supported version");
            assert!(result.errors.is_empty(), "rewritten source does not parse: {rewritten}");
        }
    }
}
