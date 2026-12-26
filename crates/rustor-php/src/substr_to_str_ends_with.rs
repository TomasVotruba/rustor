//! Rewrites the tail idioms `substr($haystack, -strlen($needle)) === $needle`
//! and `substr_compare($haystack, $needle, -strlen($needle)) === 0` (or their
//! negations) into the `str_ends_with()` call PHP 8.0 added for them.

use php_parser::ast::{Arena, Argument, ExprFunctionCall, Node};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::{callarg, funccall, nodewalk, sideeffect};

/// Replaces the `substr()` tail comparison with `str_ends_with()`.
#[derive(Default)]
pub struct SubstrToStrEndsWith {
    php_version: Option<Version>,
}

impl SubstrToStrEndsWith {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_version(php_version: Version) -> Self {
        SubstrToStrEndsWith {
            php_version: Some(php_version),
        }
    }
}

impl Rule for SubstrToStrEndsWith {
    fn name(&self) -> &'static str {
        "substr-to-str-ends-with"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["substr"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 0)))
        {
            return false;
        }
        let mut changed = false;
        nodewalk::replace(root, &mut |node| {
            let replaced = as_str_ends_with(context.arena, node);
            changed |= replaced.is_some();
            replaced
        });
        changed
    }
}

/// How the call side of a tail comparison becomes `str_ends_with()`.
#[derive(Clone, Copy)]
enum Rewrite {
    /// `substr($haystack, $offset)`, the needle taking the offset's place.
    Substr,
    /// `substr_compare()`, the arguments after the needle dropped.
    SubstrCompare,
}

/// The call a tail comparison collapses to. In a yoda comparison the
/// comparison's own leading trivia hangs on the operand written first, so the
/// call takes it over.
fn as_str_ends_with<'a>(arena: &'a Arena, node: &mut Node<'a>) -> Option<Node<'a>> {
    let (left, right, strict, negated) = match node {
        Node::ExprBinaryIdentical(comparison) => (&mut comparison.left, &mut comparison.right, true, false),
        Node::ExprBinaryNotIdentical(comparison) => (&mut comparison.left, &mut comparison.right, true, true),
        Node::ExprBinaryEqual(comparison) => (&mut comparison.left, &mut comparison.right, false, false),
        Node::ExprBinaryNotEqual(comparison) => (&mut comparison.left, &mut comparison.right, false, true),
        _ => return None,
    };
    let (left_node, right_node) = (left.as_ref()?, right.as_ref()?);
    let left_trivia = nodewalk::leading_token(left_node).and_then(|leading| leading.free_floating);
    let (rewrite, call_on_left) = match tail_rewrite(left_node, right_node, strict) {
        Some(rewrite) => (rewrite, true),
        None => (tail_rewrite(right_node, left_node, strict)?, false),
    };
    let (mut call_side, other_side) = if call_on_left {
        (left.take()?, right.take()?)
    } else {
        (right.take()?, left.take()?)
    };
    let Node::ExprFunctionCall(call) = &mut call_side else {
        return None;
    };
    rewrite_call(arena, call, rewrite, other_side);
    if !call_on_left {
        nodewalk::set_leading_trivia(arena, &mut call_side, left_trivia);
    }
    Some(if negated {
        funccall::negated(arena, call_side)
    } else {
        call_side
    })
}

/// Decides how the call side of a tail comparison is rewritten. It accepts
/// `substr($haystack, -strlen($needle))` compared against `$needle`, loosely
/// only when the needle is no literal holding a digit; and
/// `substr_compare($haystack, $needle, -strlen($needle))` compared against `0`,
/// optionally passing a length of the whole needle and a `false`
/// case-insensitivity flag, by position or by name. The offset may also be the
/// negated byte length of a literal needle.
fn tail_rewrite(call_side: &Node<'_>, other_side: &Node<'_>, strict: bool) -> Option<Rewrite> {
    if let Some(call) = funccall::named(call_side, "substr", 2) {
        let arguments = argument_expressions(call);
        if !measures_from_end(arguments[1], other_side) {
            return None;
        }
        if !strict && is_digit_literal(other_side) {
            return None;
        }
        return Some(Rewrite::Substr);
    }
    if let Some(call) = substr_compare_call(call_side)
        && is_zero_literal(other_side)
    {
        let arguments = call.args.as_deref().unwrap_or_default();
        let needle = substr_compare_argument(arguments, "needle", 1)?;
        let offset = substr_compare_argument(arguments, "offset", 2)?;
        if !measures_from_end(offset, needle) || !droppable_tail(call) {
            return None;
        }
        if substr_compare_argument(arguments, "length", 3)
            .is_some_and(|length| !funccall::is_constant(length, "null") && !is_length_of(length, needle))
        {
            return None;
        }
        if substr_compare_argument(arguments, "case_insensitive", 4)
            .is_some_and(|case_insensitive| !funccall::is_constant(case_insensitive, "false"))
        {
            return None;
        }
        return Some(Rewrite::SubstrCompare);
    }
    None
}

/// Turns the call into `str_ends_with($haystack, $needle)`, reusing the call
/// node so the trivia hanging off it, and the separator between its
/// arguments, carry over.
fn rewrite_call<'a>(arena: &'a Arena, call: &mut ExprFunctionCall<'a>, rewrite: Rewrite, mut other_side: Node<'a>) {
    match rewrite {
        Rewrite::Substr => {
            // the needle takes the place of the offset, so it inherits the space
            // that followed the comma
            if let Some(Node::Argument(offset)) = call.args.as_mut().and_then(|args| args.get_mut(1)) {
                if let Some(dropped) = offset.expr.as_ref() {
                    funccall::adopt_leading_trivia(arena, &mut other_side, dropped);
                }
                offset.expr = Some(other_side);
            }
        }
        Rewrite::SubstrCompare => {
            if let Some(args) = call.args.as_mut() {
                args.truncate(2);
            }
            if let Some(separators) = call.separator_tkns.as_mut() {
                separators.truncate(1);
            }
        }
    }
    funccall::rename(arena, call, "str_ends_with");
}

/// A `substr_compare()` call of up to five arguments, none spread, passing
/// the haystack and the needle by position, so the arguments after them can
/// be dropped.
fn substr_compare_call<'t, 'a>(node: &'t Node<'a>) -> Option<&'t ExprFunctionCall<'a>> {
    let Node::ExprFunctionCall(call) = node else {
        return None;
    };
    let part = funccall::single_name_part(call.function.as_ref())?;
    if !text(part.value).eq_ignore_ascii_case("substr_compare") {
        return None;
    }
    let arguments = call.args.as_deref().unwrap_or_default();
    if !(3..=5).contains(&arguments.len()) {
        return None;
    }
    for (position, argument) in arguments.iter().enumerate() {
        let Node::Argument(argument) = argument else {
            return None;
        };
        if argument.variadic_tkn.is_some() || argument.expr.is_none() || (position < 2 && argument.name.is_some()) {
            return None;
        }
    }
    Some(call)
}

/// The `substr_compare()` argument passed by that name, or at that position
/// when it is not named.
fn substr_compare_argument<'t, 'a>(arguments: &'t [Node<'a>], name: &str, position: usize) -> Option<&'t Node<'a>> {
    let as_argument = |argument: &'t Node<'a>| -> Option<&'t Argument<'a>> {
        match argument {
            Node::Argument(argument) => Some(argument),
            _ => None,
        }
    };
    if let Some(named) = arguments
        .iter()
        .filter_map(as_argument)
        .find(|argument| identifier_name(argument.name.as_ref()) == Some(name))
    {
        return named.expr.as_ref();
    }
    let argument = as_argument(arguments.get(position)?)?;
    if argument.name.is_some() {
        return None;
    }
    argument.expr.as_ref()
}

/// The argument expressions of a call [`funccall::named`] accepted.
fn argument_expressions<'t, 'a>(call: &'t ExprFunctionCall<'a>) -> Vec<&'t Node<'a>> {
    call.args
        .iter()
        .flatten()
        .filter_map(|argument| match argument {
            Node::Argument(argument) => argument.expr.as_ref(),
            _ => None,
        })
        .collect()
}

/// Whether an offset counts the needle back from the end: `-strlen()` of the
/// same side-effect-free expression, or the negated byte length of a non-empty
/// literal needle.
fn measures_from_end(offset: &Node<'_>, needle: &Node<'_>) -> bool {
    let Node::ExprUnaryMinus(unary_minus) = offset else {
        return false;
    };
    unary_minus
        .expr
        .as_ref()
        .is_some_and(|length| is_length_of(length, needle))
}

/// Whether a length counts the whole needle: `strlen()` of the same
/// side-effect-free expression, or the byte length of a non-empty literal
/// needle.
fn is_length_of(length: &Node<'_>, needle: &Node<'_>) -> bool {
    if let Some(call) = funccall::named(length, "strlen", 1) {
        let measured = argument_expressions(call)[0];
        return sideeffect::free(needle) && nodewalk::token_text(measured) == nodewalk::token_text(needle);
    }
    let Some(needle_value) = callarg::string_value(needle) else {
        return false;
    };
    if needle_value.is_empty() {
        return false;
    }
    matches!(length, Node::ScalarLnumber(number) if text(number.value) == needle_value.len().to_string())
}

/// Whether an expression is a literal holding a digit, which PHP may read as a
/// numeric string.
fn is_digit_literal(expr: &Node<'_>) -> bool {
    if !matches!(expr, Node::ScalarString(_)) {
        return matches!(expr, Node::ScalarLnumber(_) | Node::ScalarDnumber(_));
    }
    funccall::plain_string(expr).is_none_or(|text| text.is_empty() || text.contains(|c: char| c.is_ascii_digit()))
}

/// Whether the arguments after the needle can go without losing a comment or
/// leaving a trailing comma behind.
fn droppable_tail(call: &ExprFunctionCall<'_>) -> bool {
    let separators = call.separator_tkns.as_deref().unwrap_or_default();
    let arguments = call.args.as_deref().unwrap_or_default();
    if separators.len() + 1 != arguments.len() {
        return false;
    }
    separators[1..]
        .iter()
        .all(|separator| nodewalk::token_comments(Some(separator)).is_empty())
        && arguments[2..]
            .iter()
            .all(|argument| nodewalk::comment_text(argument).is_empty())
        && nodewalk::token_comments(call.close_parenthesis_tkn).is_empty()
}

/// Whether an expression is the integer literal written as a plain `0`.
fn is_zero_literal(expr: &Node<'_>) -> bool {
    matches!(expr, Node::ScalarLnumber(number) if text(number.value) == "0")
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::SubstrToStrEndsWith;
    use rustor_base::testing::assert_rule;

    fn assert(source: &str, expected: &str) {
        assert_rule(&SubstrToStrEndsWith::new(), source, expected);
    }

    #[test]
    fn rewrites_an_identical_comparison() {
        assert(
            r"<?php if (substr($file, -strlen($suffix)) === $suffix) {}",
            r"<?php if (str_ends_with($file, $suffix)) {}",
        );
    }

    #[test]
    fn negates_a_not_identical_comparison() {
        assert(
            r"<?php if (substr($file, -strlen($suffix)) !== $suffix) {}",
            r"<?php if (!str_ends_with($file, $suffix)) {}",
        );
    }

    #[test]
    fn rewrites_a_yoda_comparison() {
        assert(
            r"<?php if ($suffix === substr($file, -strlen($suffix))) {}",
            r"<?php if (str_ends_with($file, $suffix)) {}",
        );
    }

    #[test]
    fn rewrites_a_property_needle() {
        assert(
            r"<?php $ok = substr($file, -strlen($this->suffix)) === $this->suffix;",
            r"<?php $ok = str_ends_with($file, $this->suffix);",
        );
    }

    #[test]
    fn rewrites_a_subscript_needle() {
        assert(
            r"<?php $ok = substr($file, -strlen($map['ext'])) === $map['ext'];",
            r"<?php $ok = str_ends_with($file, $map['ext']);",
        );
    }

    #[test]
    fn keeps_the_haystack_expression() {
        assert(
            r"<?php $ok = substr($this->path(), -strlen($suffix)) === $suffix;",
            r"<?php $ok = str_ends_with($this->path(), $suffix);",
        );
    }

    #[test]
    fn leaves_a_needle_written_differently() {
        assert(
            r#"<?php $ok = substr($file, -strlen($map['ext'])) === $map["ext"];"#,
            r#"<?php $ok = substr($file, -strlen($map['ext'])) === $map["ext"];"#,
        );
    }

    #[test]
    fn leaves_a_comparison_against_another_needle() {
        assert(
            r"<?php $ok = substr($file, -strlen($suffix)) === $other;",
            r"<?php $ok = substr($file, -strlen($suffix)) === $other;",
        );
    }

    #[test]
    fn rewrites_a_literal_offset_matching_a_literal_needle() {
        assert(
            r"<?php $ok = substr($file, -3) === '.md';",
            r"<?php $ok = str_ends_with($file, '.md');",
        );
    }

    #[test]
    fn rewrites_a_yoda_literal_needle_comparison() {
        assert(
            r"<?php $ok = '.md' !== substr($file, -3);",
            r"<?php $ok = !str_ends_with($file, '.md');",
        );
    }

    #[test]
    fn measures_a_literal_needle_by_its_escaped_bytes() {
        assert(
            r#"<?php $ok = "\r" === substr($chunk, -1);"#,
            r#"<?php $ok = str_ends_with($chunk, "\r");"#,
        );
    }

    #[test]
    fn rewrites_a_loose_comparison_against_a_non_numeric_literal() {
        assert(
            r"<?php $ok = '.md' == substr($file, -3);",
            r"<?php $ok = str_ends_with($file, '.md');",
        );
    }

    #[test]
    fn rewrites_a_substr_compare_comparison() {
        assert(
            r"<?php $ok = substr_compare($file, $suffix, -strlen($suffix)) === 0;",
            r"<?php $ok = str_ends_with($file, $suffix);",
        );
    }

    #[test]
    fn rewrites_a_loose_yoda_substr_compare_comparison() {
        assert(
            r"<?php $ok = 0 != substr_compare($file, $suffix, -strlen($suffix));",
            r"<?php $ok = !str_ends_with($file, $suffix);",
        );
    }

    #[test]
    fn rewrites_a_substr_compare_comparison_with_a_literal_offset() {
        assert(
            r"<?php $ok = substr_compare($file, '.md', -3) == 0;",
            r"<?php $ok = str_ends_with($file, '.md');",
        );
    }

    #[test]
    fn drops_a_default_length_and_case_sensitive_flag() {
        assert(
            r"<?php $ok = substr_compare($file, $suffix, -strlen($suffix), null, false) === 0;",
            r"<?php $ok = str_ends_with($file, $suffix);",
        );
    }

    #[test]
    fn drops_a_null_length() {
        assert(
            r"<?php $ok = substr_compare($file, $suffix, -strlen($suffix), null) === 0;",
            r"<?php $ok = str_ends_with($file, $suffix);",
        );
    }

    #[test]
    fn drops_a_length_of_the_whole_needle() {
        assert(
            r"<?php $ok = substr_compare($file, $suffix, -strlen($suffix), strlen($suffix)) === 0;",
            r"<?php $ok = str_ends_with($file, $suffix);",
        );
    }

    #[test]
    fn drops_a_literal_length_of_a_literal_needle() {
        assert(
            r"<?php $ok = substr_compare($file, '.md', -3, 3) === 0;",
            r"<?php $ok = str_ends_with($file, '.md');",
        );
    }

    #[test]
    fn drops_a_named_case_sensitive_flag() {
        assert(
            r"<?php $ok = substr_compare($file, $suffix, -strlen($suffix), case_insensitive: false) === 0;",
            r"<?php $ok = str_ends_with($file, $suffix);",
        );
    }

    #[test]
    fn rewrites_a_named_offset() {
        assert(
            r"<?php $ok = substr_compare($file, $suffix, offset: -strlen($suffix)) === 0;",
            r"<?php $ok = str_ends_with($file, $suffix);",
        );
    }

    #[test]
    fn leaves_a_case_insensitive_flag_that_may_be_true() {
        assert(
            r"<?php $ok = substr_compare($file, $suffix, -strlen($suffix), null, $this->ignoreCase) === 0;",
            r"<?php $ok = substr_compare($file, $suffix, -strlen($suffix), null, $this->ignoreCase) === 0;",
        );
    }

    #[test]
    fn leaves_a_named_case_insensitive_flag_that_may_be_true() {
        assert(
            r"<?php $ok = substr_compare($file, $suffix, -strlen($suffix), case_insensitive: $ignoreCase) === 0;",
            r"<?php $ok = substr_compare($file, $suffix, -strlen($suffix), case_insensitive: $ignoreCase) === 0;",
        );
    }

    #[test]
    fn leaves_a_literal_length_shorter_than_a_literal_needle() {
        assert(
            r"<?php $ok = substr_compare($file, '.md', -3, 2) === 0;",
            r"<?php $ok = substr_compare($file, '.md', -3, 2) === 0;",
        );
    }

    #[test]
    fn leaves_spread_arguments() {
        assert(
            r"<?php $ok = substr_compare(...$args) === 0;",
            r"<?php $ok = substr_compare(...$args) === 0;",
        );
    }

    #[test]
    fn leaves_a_substr_compare_without_an_offset() {
        assert(
            r"<?php $ok = substr_compare($file, $suffix) === 0;",
            r"<?php $ok = substr_compare($file, $suffix) === 0;",
        );
    }

    #[test]
    fn leaves_a_case_insensitive_substr_compare() {
        assert(
            r"<?php $ok = substr_compare($file, $suffix, -strlen($suffix), null, true) === 0;",
            r"<?php $ok = substr_compare($file, $suffix, -strlen($suffix), null, true) === 0;",
        );
    }

    #[test]
    fn leaves_a_substr_compare_with_a_length() {
        assert(
            r"<?php $ok = substr_compare($file, $suffix, -strlen($suffix), 2) === 0;",
            r"<?php $ok = substr_compare($file, $suffix, -strlen($suffix), 2) === 0;",
        );
    }

    #[test]
    fn leaves_a_substr_compare_against_another_value() {
        assert(
            r"<?php $ok = substr_compare($file, $suffix, -strlen($suffix)) === 1;",
            r"<?php $ok = substr_compare($file, $suffix, -strlen($suffix)) === 1;",
        );
    }

    #[test]
    fn leaves_a_substr_compare_measuring_another_expression() {
        assert(
            r"<?php $ok = substr_compare($file, $suffix, -strlen($other)) === 0;",
            r"<?php $ok = substr_compare($file, $suffix, -strlen($other)) === 0;",
        );
    }

    #[test]
    fn leaves_a_literal_offset_that_differs_from_the_needle() {
        assert(
            r"<?php $ok = substr($file, -2) === '.md';",
            r"<?php $ok = substr($file, -2) === '.md';",
        );
    }

    #[test]
    fn leaves_a_loose_comparison_against_a_numeric_literal() {
        assert(
            r"<?php $ok = substr($file, -2) == '10';",
            r"<?php $ok = substr($file, -2) == '10';",
        );
    }

    #[test]
    fn leaves_a_positive_strlen_offset() {
        assert(
            r"<?php $ok = substr($file, strlen($suffix)) === $suffix;",
            r"<?php $ok = substr($file, strlen($suffix)) === $suffix;",
        );
    }

    #[test]
    fn leaves_a_three_argument_substr() {
        assert(
            r"<?php $ok = substr($file, -strlen($suffix), 2) === $suffix;",
            r"<?php $ok = substr($file, -strlen($suffix), 2) === $suffix;",
        );
    }

    #[test]
    fn leaves_a_needle_with_a_side_effect() {
        assert(
            r"<?php $ok = substr($file, -strlen(suffix())) === suffix();",
            r"<?php $ok = substr($file, -strlen(suffix())) === suffix();",
        );
    }

    #[test]
    fn rewrites_a_loose_comparison_against_a_variable() {
        assert(
            r"<?php $ok = substr($file, -strlen($suffix)) == $suffix;",
            r"<?php $ok = str_ends_with($file, $suffix);",
        );
    }

    #[test]
    fn leaves_mb_substr() {
        assert(
            r"<?php $ok = mb_substr($file, -strlen($suffix)) === $suffix;",
            r"<?php $ok = mb_substr($file, -strlen($suffix)) === $suffix;",
        );
    }

    #[test]
    fn skips_before_php80() {
        let source = r"<?php $ok = substr($file, -strlen($suffix)) === $suffix;";
        assert_rule(&SubstrToStrEndsWith::with_version(Version::new(7, 4)), source, source);
    }
}
