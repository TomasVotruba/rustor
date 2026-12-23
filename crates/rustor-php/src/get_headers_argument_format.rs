//! Replaces `get_headers($url, 1)` with `get_headers($url, true)`. Before PHP
//! 8.0 the parameter is an int, which strict_types would not let a bool fill.

use php_parser::ast::{Arena, ExprConstFetch, IntoNode, Name, Node, Vec};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nodeutil::{name_part, text};
use rustor_base::rule::internal::nodewalk::{self, token_comments};

/// Replaces `get_headers($url, 1)` with `get_headers($url, true)`.
#[derive(Default)]
pub struct GetHeadersArgumentFormat {
    pub php_version: Option<Version>,
}

impl GetHeadersArgumentFormat {
    pub fn new(php_version: Option<Version>) -> Self {
        GetHeadersArgumentFormat { php_version }
    }
}

impl Rule for GetHeadersArgumentFormat {
    fn name(&self) -> &'static str {
        "get-headers-argument-format"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["get_headers"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 0)))
        {
            return false;
        }
        let mut changed = false;
        let arena = context.arena;
        nodewalk::inspect_mut(root, &mut |node| {
            let argument_count = match node {
                Node::ExprFunctionCall(call) => call.args.as_deref().unwrap_or_default().len(),
                _ => return true,
            };
            if argument_count < 2 || funccall::named(node, "get_headers", argument_count).is_none() {
                return true;
            }
            let Node::ExprFunctionCall(call) = node else {
                return true;
            };
            if let Some(Node::Argument(argument)) = call.args.as_mut().and_then(|args| args.get_mut(1))
                && let Some(replacement) = argument.expr.as_ref().and_then(|expr| bool_from_int(arena, expr))
            {
                argument.expr = Some(replacement);
                changed = true;
            }
            true
        });
        changed
    }
}

/// The false or true constant a literal 0 or 1 becomes. A literal carrying a
/// comment is left alone, so nothing a reader wrote is dropped.
fn bool_from_int<'a>(arena: &'a Arena, expr: &Node<'a>) -> Option<Node<'a>> {
    let Node::ScalarLnumber(number) = expr else {
        return None;
    };
    let number_tkn = number.number_tkn?;
    if !token_comments(Some(number_tkn)).is_empty() {
        return None;
    }
    let name = match parse_int(&text(number.value).replace('_', ""))? {
        0 => "false",
        1 => "true",
        _ => return None,
    };
    let mut parts = Vec::new_in(arena);
    parts.push(name_part(arena, name, number_tkn.free_floating));
    Some(
        ExprConstFetch {
            r#const: Some(
                Name {
                    parts: Some(parts),
                    ..Default::default()
                }
                .node(arena),
            ),
            ..Default::default()
        }
        .node(arena),
    )
}

/// An integer literal in any base, as Go's `strconv.ParseInt(text, 0, 64)`.
fn parse_int(literal: &str) -> Option<i64> {
    let lower = literal.to_ascii_lowercase();
    let (digits, radix) = if let Some(rest) = lower.strip_prefix("0x") {
        (rest, 16)
    } else if let Some(rest) = lower.strip_prefix("0b") {
        (rest, 2)
    } else if let Some(rest) = lower.strip_prefix("0o") {
        (rest, 8)
    } else if lower.len() > 1 && lower.starts_with('0') {
        (&lower[1..], 8)
    } else {
        (lower.as_str(), 10)
    };
    if digits.is_empty() || digits.starts_with(['+', '-']) {
        return None;
    }
    i64::from_str_radix(digits, radix).ok()
}

#[cfg(test)]
mod tests {
    use super::GetHeadersArgumentFormat;
    use php_parser::version::Version;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&GetHeadersArgumentFormat::default(), source, expected);
    }

    #[test]
    fn replaces_zero_with_false() {
        check("<?php get_headers($url, 0);", "<?php get_headers($url, false);");
    }

    #[test]
    fn replaces_one_with_true() {
        check("<?php get_headers($url, 1);", "<?php get_headers($url, true);");
    }

    #[test]
    fn replaces_the_format_next_to_a_context_argument() {
        check(
            r"<?php \get_headers($url, 1, $context);",
            r"<?php \get_headers($url, true, $context);",
        );
    }

    #[test]
    fn keeps_the_spacing_before_the_format() {
        check(
            "<?php get_headers(\n    $url,\n    1\n);",
            "<?php get_headers(\n    $url,\n    true\n);",
        );
    }

    #[test]
    fn leaves_a_bool_format_untouched() {
        let source = "<?php get_headers($url, true);";
        check(source, source);
    }

    #[test]
    fn leaves_a_variable_format_untouched() {
        let source = "<?php get_headers($url, $format);";
        check(source, source);
    }

    #[test]
    fn leaves_another_integer_untouched() {
        let source = "<?php get_headers($url, 2);";
        check(source, source);
    }

    #[test]
    fn leaves_a_commented_format_untouched() {
        let source = "<?php get_headers($url, /* assoc */ 1);";
        check(source, source);
    }

    #[test]
    fn leaves_a_one_argument_call_untouched() {
        let source = "<?php get_headers($url);";
        check(source, source);
    }

    #[test]
    fn leaves_a_first_class_callable_untouched() {
        let source = "<?php $callable = get_headers(...);";
        check(source, source);
    }

    #[test]
    fn leaves_a_named_argument_call_untouched() {
        let source = "<?php get_headers(url: $url, associative: 1);";
        check(source, source);
    }

    #[test]
    fn leaves_a_method_call_untouched() {
        let source = "<?php $client->get_headers($url, 1);";
        check(source, source);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php get_headers($url, 1);";
        assert_rule(&GetHeadersArgumentFormat::new(Some(Version::new(7, 4))), source, source);
    }
}
