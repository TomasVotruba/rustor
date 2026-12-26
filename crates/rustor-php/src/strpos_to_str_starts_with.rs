//! Rewrites the prefix idioms `strpos() === 0`,
//! `strncmp($haystack, $needle, strlen($needle)) === 0` and
//! `substr($haystack, 0, strlen($needle)) === $needle` (or their negations)
//! into the `str_starts_with()` call PHP 8.0 added for them. Like Rector, a
//! loose `strpos() == 0` is rewritten too.

use php_parser::ast::{Arena, ExprFunctionCall, Node};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::{callarg, funccall, nodewalk, sideeffect};

/// Replaces the prefix idioms with `str_starts_with()`.
#[derive(Default)]
pub struct StrposToStrStartsWith {
    php_version: Option<Version>,
}

impl StrposToStrStartsWith {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_version(php_version: Version) -> Self {
        StrposToStrStartsWith {
            php_version: Some(php_version),
        }
    }
}

impl Rule for StrposToStrStartsWith {
    fn name(&self) -> &'static str {
        "strpos-to-str-starts-with"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["strpos", "strncmp", "substr"]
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
            if unwrap_negated_brackets(context.arena, node) {
                changed = true;
                return None;
            }
            let replacement = as_str_starts_with(context.arena, node);
            changed |= replacement.is_some();
            replacement
        });
        changed
    }
}

/// How the call side of a prefix comparison becomes `str_starts_with()`.
#[derive(Clone, Copy)]
enum Rewrite {
    /// `strpos($haystack, $needle)`, renamed as it is.
    Rename,
    /// `strpos()` with an offset or `strncmp()`, its third argument dropped.
    DropThird,
    /// `substr($haystack, 0, $length)`, the needle taking the offset's place.
    Substr,
}

/// The call a prefix comparison collapses to.
fn as_str_starts_with<'a>(arena: &'a Arena, node: &mut Node<'a>) -> Option<Node<'a>> {
    let (left, right, strict, negated) = match node {
        Node::ExprBinaryIdentical(comparison) => (&mut comparison.left, &mut comparison.right, true, false),
        Node::ExprBinaryNotIdentical(comparison) => (&mut comparison.left, &mut comparison.right, true, true),
        Node::ExprBinaryEqual(comparison) => (&mut comparison.left, &mut comparison.right, false, false),
        Node::ExprBinaryNotEqual(comparison) => (&mut comparison.left, &mut comparison.right, false, true),
        _ => return None,
    };
    let (left_node, right_node) = (left.as_ref()?, right.as_ref()?);
    let left_trivia = nodewalk::leading_token(left_node).and_then(|leading| leading.free_floating);
    let (rewrite, call_on_left) = match prefix_rewrite(left_node, right_node, strict) {
        Some(rewrite) => (rewrite, true),
        None => (prefix_rewrite(right_node, left_node, strict)?, false),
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

/// Rewrites `!(strpos() === 0)` to `!str_starts_with()`, without the brackets the comparison needed.
fn unwrap_negated_brackets<'a>(arena: &'a Arena, node: &mut Node<'a>) -> bool {
    let Node::ExprBooleanNot(not) = node else {
        return false;
    };
    let Some(Node::ExprBrackets(brackets)) = &mut not.expr else {
        return false;
    };
    if !nodewalk::token_comments(brackets.open_parenthesis_tkn).is_empty()
        || !nodewalk::token_comments(brackets.close_parenthesis_tkn).is_empty()
    {
        return false;
    }
    let trivia = brackets.open_parenthesis_tkn.and_then(|open| open.free_floating);
    let Some(inner) = brackets.expr.as_mut() else {
        return false;
    };
    match as_str_starts_with(arena, inner) {
        Some(mut call @ Node::ExprFunctionCall(_)) => {
            nodewalk::set_leading_trivia(arena, &mut call, trivia);
            not.expr = Some(call);
            true
        }
        Some(negated) => {
            brackets.expr = Some(negated);
            true
        }
        None => false,
    }
}

/// Decides how the call side of a prefix comparison is rewritten. It accepts
/// `strpos()` compared against `0`, with any offset dropped as Rector does;
/// `strncmp($haystack, $needle, strlen($needle))` compared against `0`; and
/// `substr($haystack, 0, strlen($needle))` compared against `$needle`, loosely
/// only when the needle is no literal holding a digit. The length may also be
/// the literal byte length of a literal needle.
fn prefix_rewrite(call_side: &Node<'_>, other_side: &Node<'_>, strict: bool) -> Option<Rewrite> {
    if funccall::named(call_side, "strpos", 2).is_some() && is_zero_literal(other_side) {
        return Some(Rewrite::Rename);
    }
    if let Some(call) = funccall::named(call_side, "strpos", 3)
        && is_zero_literal(other_side)
        && droppable_third(call)
    {
        return Some(Rewrite::DropThird);
    }
    if let Some(call) = funccall::named(call_side, "strncmp", 3)
        && is_zero_literal(other_side)
    {
        let arguments = argument_expressions(call);
        if !measures(arguments[2], arguments[1]) || !droppable_third(call) {
            return None;
        }
        return Some(Rewrite::DropThird);
    }
    if let Some(call) = funccall::named(call_side, "substr", 3) {
        let arguments = argument_expressions(call);
        if !is_zero_literal(arguments[1]) {
            return None;
        }
        if !measures(arguments[2], other_side) || !droppable_third(call) {
            return None;
        }
        if !strict && is_digit_literal(other_side) {
            return None;
        }
        return Some(Rewrite::Substr);
    }
    None
}

/// Turns the call into `str_starts_with($haystack, $needle)`, reusing the call
/// node so the trivia hanging off it carries over.
fn rewrite_call<'a>(arena: &'a Arena, call: &mut ExprFunctionCall<'a>, rewrite: Rewrite, mut other_side: Node<'a>) {
    if let Rewrite::Substr = rewrite
        && let Some(Node::Argument(offset)) = call.args.as_mut().and_then(|args| args.get_mut(1))
    {
        if let Some(dropped) = offset.expr.as_ref() {
            funccall::adopt_leading_trivia(arena, &mut other_side, dropped);
        }
        offset.expr = Some(other_side);
    }
    if !matches!(rewrite, Rewrite::Rename) {
        if let Some(args) = call.args.as_mut() {
            args.truncate(2);
        }
        if let Some(separators) = call.separator_tkns.as_mut() {
            separators.truncate(1);
        }
    }
    funccall::rename(arena, call, "str_starts_with");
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

/// Whether a length argument is the length of the needle: `strlen()` of the
/// same side-effect-free expression, or the byte length of a non-empty literal
/// needle.
fn measures(length: &Node<'_>, needle: &Node<'_>) -> bool {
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

/// Whether the third argument can go without losing a comment or leaving a
/// trailing comma behind.
fn droppable_third(call: &ExprFunctionCall<'_>) -> bool {
    let Some([_, second_separator]) = call.separator_tkns.as_deref() else {
        return false;
    };
    nodewalk::token_comments(Some(second_separator)).is_empty()
        && nodewalk::token_comments(call.close_parenthesis_tkn).is_empty()
        && call
            .args
            .as_ref()
            .and_then(|args| args.get(2))
            .is_none_or(|argument| nodewalk::comment_text(argument).is_empty())
}

/// Whether an expression is the integer literal written as a plain `0`.
fn is_zero_literal(expr: &Node<'_>) -> bool {
    matches!(expr, Node::ScalarLnumber(number) if text(number.value) == "0")
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::StrposToStrStartsWith;
    use rustor_base::testing::assert_rule;

    fn assert(source: &str, expected: &str) {
        assert_rule(&StrposToStrStartsWith::new(), source, expected);
    }

    #[test]
    fn rewrites_an_identical_comparison() {
        assert(
            r"<?php if (strpos($path, '/api') === 0) {}",
            r"<?php if (str_starts_with($path, '/api')) {}",
        );
    }

    #[test]
    fn negates_a_not_identical_comparison() {
        assert(
            r"<?php if (strpos($path, '/api') !== 0) {}",
            r"<?php if (!str_starts_with($path, '/api')) {}",
        );
    }

    #[test]
    fn drops_the_brackets_of_a_negated_comparison() {
        assert(
            r"<?php if (!(strpos($path, '/api') === 0)) {}",
            r"<?php if (!str_starts_with($path, '/api')) {}",
        );
    }

    #[test]
    fn keeps_the_brackets_of_a_negated_negation() {
        assert(
            r"<?php if (!(strpos($path, '/api') !== 0)) {}",
            r"<?php if (!(!str_starts_with($path, '/api'))) {}",
        );
    }

    #[test]
    fn rewrites_a_yoda_comparison() {
        assert(
            r"<?php if (0 === strpos($path, '/api')) {}",
            r"<?php if (str_starts_with($path, '/api')) {}",
        );
    }

    #[test]
    fn negates_a_yoda_not_identical_comparison() {
        assert(
            r"<?php if (0 !== strpos($path, '/api')) {}",
            r"<?php if (!str_starts_with($path, '/api')) {}",
        );
    }

    #[test]
    fn rewrites_a_root_qualified_call() {
        assert(
            r"<?php $ok = \strpos($path, $prefix) === 0;",
            r"<?php $ok = \str_starts_with($path, $prefix);",
        );
    }

    #[test]
    fn keeps_the_argument_expressions() {
        assert(
            r"<?php $ok = strpos($this->path, $this->prefix()) === 0;",
            r"<?php $ok = str_starts_with($this->path, $this->prefix());",
        );
    }

    #[test]
    fn rewrites_a_strncmp_comparison() {
        assert(
            r"<?php $ok = strncmp($path, $prefix, strlen($prefix)) === 0;",
            r"<?php $ok = str_starts_with($path, $prefix);",
        );
    }

    #[test]
    fn rewrites_a_loose_yoda_strncmp_comparison() {
        assert(
            r"<?php $ok = 0 == strncmp($path, $prefix, strlen($prefix));",
            r"<?php $ok = str_starts_with($path, $prefix);",
        );
    }

    #[test]
    fn rewrites_a_strncmp_comparison_with_a_literal_length() {
        assert(
            r"<?php $ok = strncmp($path, '/api', 4) !== 0;",
            r"<?php $ok = !str_starts_with($path, '/api');",
        );
    }

    #[test]
    fn rewrites_a_substr_comparison() {
        assert(
            r"<?php $ok = substr($path, 0, strlen($prefix)) === $prefix;",
            r"<?php $ok = str_starts_with($path, $prefix);",
        );
    }

    #[test]
    fn rewrites_a_yoda_substr_comparison() {
        assert(
            r"<?php $ok = $prefix !== substr($path, 0, strlen($prefix));",
            r"<?php $ok = !str_starts_with($path, $prefix);",
        );
    }

    #[test]
    fn rewrites_a_substr_comparison_with_a_literal_length() {
        assert(
            r"<?php $ok = '/api' === substr($path, 0, 4);",
            r"<?php $ok = str_starts_with($path, '/api');",
        );
    }

    #[test]
    fn measures_a_literal_needle_by_its_escaped_bytes() {
        assert(
            r#"<?php $ok = "\xEF\xBB\xBF" === substr($data, 0, 3);"#,
            r#"<?php $ok = str_starts_with($data, "\xEF\xBB\xBF");"#,
        );
    }

    #[test]
    fn rewrites_a_loose_substr_comparison_against_a_non_numeric_literal() {
        assert(
            r"<?php $ok = substr($path, 0, 4) != '/api';",
            r"<?php $ok = !str_starts_with($path, '/api');",
        );
    }

    #[test]
    fn rewrites_a_loose_substr_comparison_against_a_variable() {
        assert(
            r"<?php $ok = substr($path, 0, strlen($prefix)) == $prefix;",
            "<?php $ok = str_starts_with($path, $prefix);",
        );
    }

    #[test]
    fn leaves_a_loose_substr_comparison_against_a_numeric_literal() {
        assert(
            r"<?php $ok = substr($path, 0, 2) == '10';",
            r"<?php $ok = substr($path, 0, 2) == '10';",
        );
    }

    #[test]
    fn leaves_a_literal_length_that_differs_from_the_needle() {
        assert(
            r"<?php $ok = substr($path, 0, 3) === '/api';",
            r"<?php $ok = substr($path, 0, 3) === '/api';",
        );
    }

    #[test]
    fn leaves_a_strncmp_literal_length_that_differs_from_the_needle() {
        assert(
            r"<?php $ok = strncmp($path, '/api', 3) === 0;",
            r"<?php $ok = strncmp($path, '/api', 3) === 0;",
        );
    }

    #[test]
    fn leaves_a_length_of_another_expression() {
        assert(
            r"<?php $ok = substr($path, 0, strlen($other)) === $prefix;",
            r"<?php $ok = substr($path, 0, strlen($other)) === $prefix;",
        );
    }

    #[test]
    fn leaves_a_needle_with_a_side_effect() {
        assert(
            r"<?php $ok = strncmp($path, next($prefixes), strlen(next($prefixes))) === 0;",
            r"<?php $ok = strncmp($path, next($prefixes), strlen(next($prefixes))) === 0;",
        );
    }

    #[test]
    fn leaves_a_substr_from_another_offset() {
        assert(
            r"<?php $ok = substr($path, 1, strlen($prefix)) === $prefix;",
            r"<?php $ok = substr($path, 1, strlen($prefix)) === $prefix;",
        );
    }

    #[test]
    fn rewrites_a_loose_comparison() {
        assert(
            r"<?php if (strpos($path, '/api') == 0) {}",
            r"<?php if (str_starts_with($path, '/api')) {}",
        );
    }

    #[test]
    fn leaves_a_comparison_against_false() {
        assert(
            r"<?php if (strpos($path, '/api') === false) {}",
            r"<?php if (strpos($path, '/api') === false) {}",
        );
    }

    #[test]
    fn leaves_a_comparison_against_another_offset() {
        assert(
            r"<?php if (strpos($path, '/api') === 1) {}",
            r"<?php if (strpos($path, '/api') === 1) {}",
        );
    }

    #[test]
    fn drops_an_offset_as_rector_does() {
        assert(
            r"<?php if (strpos($path, '/api', 2) === 0) {}",
            r"<?php if (str_starts_with($path, '/api')) {}",
        );
    }

    #[test]
    fn leaves_a_named_argument() {
        assert(
            r"<?php if (strpos(haystack: $path, needle: '/api') === 0) {}",
            r"<?php if (strpos(haystack: $path, needle: '/api') === 0) {}",
        );
    }

    #[test]
    fn leaves_a_namespaced_function_of_the_same_name() {
        assert(
            r"<?php if (Utils\strpos($path, '/api') === 0) {}",
            r"<?php if (Utils\strpos($path, '/api') === 0) {}",
        );
    }

    #[test]
    fn leaves_another_function() {
        assert(
            r"<?php if (stripos($path, '/api') === 0) {}",
            r"<?php if (stripos($path, '/api') === 0) {}",
        );
    }

    #[test]
    fn skips_before_php80() {
        let source = r"<?php if (strpos($path, '/api') === 0) {}";
        assert_rule(&StrposToStrStartsWith::with_version(Version::new(7, 4)), source, source);
    }
}
