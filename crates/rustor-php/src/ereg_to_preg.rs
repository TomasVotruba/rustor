//! Replaces the POSIX regex functions removed in PHP 7.0 with their PCRE counterparts: ereg() and eregi()
//! with preg_match(), ereg_replace() and eregi_replace() with preg_replace(), split() and spliti() with
//! preg_split(). A literal pattern is converted to a `#`-delimited PCRE pattern, a zero split() limit
//! becomes 1, and an ereg() assignment with a matches argument reads the match length its result was.
//!
//! Unlike Rector, a pattern held in a variable is converted only when it provably holds a literal free of
//! regex syntax, so the preg_quote() Rector wraps it in keeps its meaning; any other pattern expression, or
//! a literal that is not valid ERE, leaves the call alone.

use std::collections::HashSet;

use php_parser::ast::{
    Arena, ExprArrayDimFetch, ExprAssign, ExprBinaryConcat, ExprConstFetch, ExprFunctionCall, ExprTernary, IntoNode,
    Name, Node, ScalarLnumber, ScalarString, Vec as ArenaVec,
};
use php_parser::token::{Token, TokenId};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::literalvariable;
use rustor_base::rule::internal::nodeutil::{self, text};
use rustor_base::rule::internal::nodewalk;
use rustor_base::rule::internal::phpstring;
use rustor_base::rule::internal::tokens;

const PREG_BY_EREG: [(&str, &str); 6] = [
    ("ereg", "preg_match"),
    ("eregi", "preg_match"),
    ("ereg_replace", "preg_replace"),
    ("eregi_replace", "preg_replace"),
    ("split", "preg_split"),
    ("spliti", "preg_split"),
];

/// Turns ereg*() and split*() calls into preg_*() calls.
#[derive(Default)]
pub struct EregToPreg {
    pub php_version: Option<Version>,
}

impl EregToPreg {
    pub fn new(php_version: Option<Version>) -> Self {
        EregToPreg { php_version }
    }
}

impl Rule for EregToPreg {
    fn name(&self) -> &'static str {
        "ereg-to-preg"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["ereg", "split"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        if !calls_ereg_function(root) {
            return false;
        }
        let mut literal_patterns = HashSet::new();
        for (function, _) in PREG_BY_EREG {
            for argument_count in 2..=4 {
                literal_patterns.extend(
                    literalvariable::arguments(root, function, argument_count, 0, &is_plain_literal).into_keys(),
                );
            }
        }
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            match node {
                Node::ExprAssign(assign) => changed |= convert_match_length_assign(arena, assign, &literal_patterns),
                Node::ExprFunctionCall(call) => changed |= convert(arena, call, &literal_patterns),
                _ => {}
            }
            true
        });
        changed
    }
}

/// Turns `$length = ereg($pattern, $text, $matches)` into `$length = preg_match(...) ? strlen($matches[0]) :
/// false`, as ereg() returned the length of the match. Reports whether it changed the tree.
fn convert_match_length_assign<'a>(
    arena: &'a Arena,
    assign: &mut ExprAssign<'a>,
    literal_patterns: &HashSet<usize>,
) -> bool {
    let Some(Node::ExprFunctionCall(call)) = assign.expr.as_mut() else {
        return false;
    };
    if call.args.as_ref().is_none_or(|args| args.len() < 3) {
        return false;
    }
    if !matches!(ereg_function(call).as_deref(), Some("ereg" | "eregi")) || !convert(arena, call, literal_patterns) {
        return false;
    }
    let Some(Node::Argument(argument)) = call.args.as_deref().and_then(|args| args.get(2)) else {
        return true;
    };
    let Some(matches_expr) = argument.expr.as_ref() else {
        return true;
    };
    let mut matches_var = nodewalk::clone(arena, matches_expr);
    nodewalk::set_leading_trivia(arena, &mut matches_var, None);
    let first_match = ExprArrayDimFetch {
        var: Some(matches_var),
        open_bracket_tkn: Some(tokens::char_token(arena, b'[')),
        dim: Some(number(arena, "0")),
        close_bracket_tkn: Some(tokens::char_token(arena, b']')),
        ..Default::default()
    }
    .node(arena);
    let mut parts = ArenaVec::new_in(arena);
    parts.push(nodeutil::name_part(arena, "false", spaced(arena)));
    let false_fetch = ExprConstFetch {
        r#const: Some(
            Name {
                parts: Some(parts),
                ..Default::default()
            }
            .node(arena),
        ),
        ..Default::default()
    }
    .node(arena);
    let mut strlen = funccall::new(arena, "strlen", vec![first_match]);
    nodewalk::set_leading_trivia(arena, &mut strlen, spaced(arena));
    let Some(call) = assign.expr.take() else {
        return true;
    };
    assign.expr = Some(
        ExprTernary {
            cond: Some(call),
            question_tkn: Some(tokens::with_trivia(
                arena,
                tokens::char_token(arena, b'?'),
                spaced(arena),
            )),
            if_true: Some(strlen),
            colon_tkn: Some(tokens::with_trivia(
                arena,
                tokens::char_token(arena, b':'),
                spaced(arena),
            )),
            if_false: Some(false_fetch),
            ..Default::default()
        }
        .node(arena),
    );
    true
}

/// Rewrites an ereg*() or split*() call in place, reporting whether it did; a call already converted reads as
/// a preg_*() one and is left alone.
fn convert<'a>(arena: &'a Arena, call: &mut ExprFunctionCall<'a>, literal_patterns: &HashSet<usize>) -> bool {
    let Some(function) = ereg_function(call) else {
        return false;
    };
    let Some(args) = call.args.as_mut() else {
        return false;
    };
    if args.len() < 2 {
        return false;
    }
    for argument in args.iter() {
        let Node::Argument(argument) = argument else {
            return false;
        };
        if argument.name.is_some() || argument.variadic_tkn.is_some() || argument.expr.is_none() {
            return false;
        }
    }
    let ignore_case = function.starts_with("eregi") || function == "spliti";
    let Node::Argument(pattern_argument) = &mut args[0] else {
        return false;
    };
    match pattern_argument.expr.as_mut() {
        Some(Node::ScalarString(pattern)) => {
            if pattern.minus_tkn.is_some() {
                return false;
            }
            let Some((value, quote)) = pattern.value.and_then(phpstring::decode) else {
                return false;
            };
            let Some(converted) = to_pcre(&value, ignore_case) else {
                return false;
            };
            let raw: &'a [u8] = arena.alloc_slice_copy(&phpstring::encode(&converted, quote));
            pattern.value = Some(raw);
            if let Some(token) = pattern.string_tkn {
                pattern.string_tkn = Some(arena.alloc(Token {
                    value: Some(raw),
                    ..*token
                }));
            }
        }
        Some(Node::ExprVariable(variable)) => {
            if !literal_patterns.contains(&literalvariable::address(variable)) {
                return false;
            }
            let Some(variable) = pattern_argument.expr.take() else {
                return false;
            };
            pattern_argument.expr = Some(quoted_pattern(arena, variable, ignore_case));
        }
        _ => return false,
    }

    if function.starts_with("split")
        && args.len() > 2
        && let Node::Argument(limit_argument) = &mut args[2]
        && let Some(Node::ScalarLnumber(limit)) = limit_argument.expr.as_mut()
        && text(limit.value) == "0"
    {
        limit.value = Some(b"1");
        if let Some(token) = limit.number_tkn {
            limit.number_tkn = Some(tokens::with_value(arena, token, "1"));
        }
    }
    if let Some((_, preg)) = PREG_BY_EREG.iter().find(|(ereg, _)| *ereg == function) {
        funccall::rename(arena, call, preg);
    }
    true
}

/// Whether the file has any ereg*() or split*() call, so the costlier walks can be skipped.
fn calls_ereg_function(root: &Node<'_>) -> bool {
    let mut found = false;
    nodewalk::inspect(root, &mut |node| {
        if let Node::ExprFunctionCall(call) = node
            && ereg_function(call).is_some()
        {
            found = true;
        }
        !found
    });
    found
}

fn ereg_function(call: &ExprFunctionCall<'_>) -> Option<String> {
    let part = funccall::single_name_part(call.function.as_ref())?;
    let function = text(part.value).to_lowercase();
    PREG_BY_EREG
        .iter()
        .any(|(ereg, _)| *ereg == function)
        .then_some(function)
}

/// Builds `'#' . preg_quote($pattern, '#') . '#m'`.
fn quoted_pattern<'a>(arena: &'a Arena, mut variable: Node<'a>, ignore_case: bool) -> Node<'a> {
    let modifiers = if ignore_case { "mi" } else { "m" };
    let mut opening = single_quoted(arena, "#");
    let trivia = nodewalk::leading_token(&variable).and_then(|leading| leading.free_floating);
    nodewalk::set_leading_trivia(arena, &mut opening, trivia);
    nodewalk::set_leading_trivia(arena, &mut variable, None);
    let mut preg_quote = funccall::new(arena, "preg_quote", vec![variable, single_quoted(arena, "#")]);
    nodewalk::set_leading_trivia(arena, &mut preg_quote, spaced(arena));
    let mut closing = single_quoted(arena, &format!("#{modifiers}"));
    nodewalk::set_leading_trivia(arena, &mut closing, spaced(arena));
    let concat = |left: Node<'a>, right: Node<'a>| {
        ExprBinaryConcat {
            left: Some(left),
            op_tkn: Some(tokens::with_trivia(
                arena,
                tokens::char_token(arena, b'.'),
                spaced(arena),
            )),
            right: Some(right),
            ..Default::default()
        }
        .node(arena)
    };
    concat(concat(opening, preg_quote), closing)
}

/// Accepts a string literal holding no ERE syntax, which matches itself whether read as a regex or quoted with
/// preg_quote().
fn is_plain_literal(literal: &Node<'_>) -> bool {
    let Node::ScalarString(scalar) = literal else {
        return false;
    };
    if scalar.minus_tkn.is_some() {
        return false;
    }
    scalar
        .value
        .and_then(phpstring::decode)
        .is_some_and(|(value, _)| !value.is_empty() && !value.iter().any(|byte| b"\\^$.[]|()?*+{}\x00".contains(byte)))
}

fn single_quoted<'a>(arena: &'a Arena, value: &str) -> Node<'a> {
    let token = tokens::token(arena, TokenId::T_CONSTANT_ENCAPSED_STRING, &format!("'{value}'"));
    ScalarString {
        string_tkn: Some(token),
        value: token.value,
        ..Default::default()
    }
    .node(arena)
}

fn number<'a>(arena: &'a Arena, value: &str) -> Node<'a> {
    let token = tokens::token(arena, TokenId::T_LNUMBER, value);
    ScalarLnumber {
        number_tkn: Some(token),
        value: token.value,
        ..Default::default()
    }
    .node(arena)
}

fn spaced(arena: &Arena) -> tokens::Trivia<'_> {
    tokens::whitespace(arena, " ")
}

/// Maps a POSIX bracket class to its PCRE spelling.
fn character_class(name: &[u8]) -> Option<&'static [u8]> {
    Some(match name {
        b":alnum:" => b"[:alnum:]",
        b":alpha:" => b"[:alpha:]",
        b":blank:" => b"[:blank:]",
        b":cntrl:" => b"[:cntrl:]",
        b":digit:" => b"\\d",
        b":graph:" => b"[:graph:]",
        b":lower:" => b"[:lower:]",
        b":print:" => b"[:print:]",
        b":punct:" => b"[:punct:]",
        b":space:" => b"\\013\\s",
        b":upper:" => b"[:upper:]",
        b":xdigit:" => b"[:xdigit:]",
        _ => return None,
    })
}

/// Converts a POSIX extended regular expression into a `#`-delimited PCRE pattern with the m modifier, and i
/// when ignore_case - a port of Rector's EregToPcreTransformer. None for a pattern that is not valid ERE.
fn to_pcre(pattern: &[u8], ignore_case: bool) -> Option<Vec<u8>> {
    let (converted, end) = convert_branches(pattern, 0)?;
    if end != pattern.len() {
        return None;
    }
    let mut result = vec![b'#'];
    for &byte in &converted {
        if byte == b'#' {
            result.push(b'\\');
        }
        result.push(byte);
    }
    result.push(b'#');
    result.extend_from_slice(if ignore_case { b"mi" } else { b"m" });
    Some(result)
}

/// Converts the ERE from index on, up to an unmatched `)` or the end, and returns the index it stopped at.
fn convert_branches(pattern: &[u8], mut index: usize) -> Option<(Vec<u8>, usize)> {
    let mut branches: Vec<Vec<u8>> = vec![Vec::new()];
    let length = pattern.len();
    let mut empty_branch = false;

    while index < length {
        let last = branches.len() - 1;
        let character = pattern[index];
        match character {
            b'(' => {
                if index + 1 < length && pattern[index + 1] == b')' {
                    branches[last].extend_from_slice(b"()");
                    index += 1;
                } else {
                    let (group, end) = convert_branches(pattern, index + 1)?;
                    if end >= length || pattern[end] != b')' {
                        return None;
                    }
                    branches[last].push(b'(');
                    branches[last].extend_from_slice(&group);
                    branches[last].push(b')');
                    index = end;
                }
            }
            b'[' => {
                index += 1;
                let mut class = Vec::new();
                if index < length && pattern[index] == b'^' {
                    class.push(b'^');
                    index += 1;
                }
                if index >= length {
                    return None;
                }
                let (class, end) = bracket(pattern, index, class)?;
                index = end;
                if index >= length {
                    return None;
                }
                branches[last].push(b'[');
                branches[last].extend_from_slice(&class);
                branches[last].push(b']');
            }
            b')' => break,
            b'*' | b'+' | b'?' => return None,
            // a "{" in atom position is a literal
            b'{' => branches[last].extend_from_slice(b"\\{"),
            b'.' => branches[last].push(b'.'),
            b'^' | b'$' => {
                branches[last].push(character);
                index += 1;
                continue;
            }
            b'|' => {
                if branches[last].is_empty() {
                    empty_branch = true;
                }
                branches.push(Vec::new());
                index += 1;
                continue;
            }
            b'\\' => {
                index += 1;
                if index >= length {
                    return None;
                }
                branches[last].extend_from_slice(&escape(pattern[index])?);
            }
            _ => branches[last].extend_from_slice(&escape(character)?),
        }

        index += 1;
        if index >= length {
            break;
        }

        // the piece after the atom
        match pattern[index] {
            b'*' | b'+' | b'?' => {
                branches[last].push(pattern[index]);
                index += 1;
            }
            b'{' => index = bound(pattern, index, &mut branches[last])?,
            _ => {}
        }
    }

    if branches.last().is_none_or(Vec::is_empty) {
        return None;
    }
    let mut converted = branches.join(&b'|');
    if empty_branch {
        let mut replaced = Vec::with_capacity(converted.len());
        for byte in converted {
            if byte == 0x0C {
                replaced.extend_from_slice(b"\\\\f");
            } else {
                replaced.push(byte);
            }
        }
        converted = replaced;
    }
    Some((converted, index))
}

/// Converts the body of a bracket expression up to its closing `]`.
fn bracket(pattern: &[u8], mut index: usize, mut class: Vec<u8>) -> Option<(Vec<u8>, usize)> {
    let length = pattern.len();
    let mut start = true;
    loop {
        if pattern[index] == b'[' && index + 1 < length && b".=:".contains(&pattern[index + 1]) {
            let end = index + pattern[index..].iter().position(|&byte| byte == b']')?;
            class.extend_from_slice(character_class(&pattern[index + 1..end])?);
            index = end + 1;
        } else {
            let first = pattern[index];
            index += 1;
            if first == b'-' && !start && (index >= length || pattern[index] != b']') {
                return None;
            }
            let escaped_first = escape(first)?;
            if index < length && pattern[index] == b'-' {
                index += 1;
                if index >= length {
                    return None;
                }
                let second = pattern[index];
                if second == b']' {
                    class.extend_from_slice(&escaped_first);
                    class.extend_from_slice(b"\\-");
                    break;
                }
                let escaped_second = escape(second)?;
                if first > second {
                    return None;
                }
                class.extend_from_slice(&escaped_first);
                class.push(b'-');
                class.extend_from_slice(&escaped_second);
                index += 1;
            } else {
                class.extend_from_slice(&escaped_first);
            }
        }
        start = false;
        if index >= length || pattern[index] == b']' {
            break;
        }
    }
    Some((class, index))
}

/// Converts a `{min,max}` repetition, returning the index after it.
fn bound(pattern: &[u8], index: usize, branch: &mut Vec<u8>) -> Option<usize> {
    let end = index + pattern[index..].iter().position(|&byte| byte == b'}')?;
    let content = &pattern[index + 1..end];
    let (minimum, maximum) = match content.iter().position(|&byte| byte == b',') {
        Some(comma) => (&content[..comma], Some(&content[comma + 1..])),
        None => (content, None),
    };
    let minimum_number = bound_number(minimum)?;
    if let Some(maximum) = maximum.filter(|maximum| !maximum.is_empty())
        && minimum_number > bound_number(maximum)?
    {
        return None;
    }
    branch.push(b'{');
    branch.extend_from_slice(minimum);
    if let Some(maximum) = maximum {
        branch.push(b',');
        branch.extend_from_slice(maximum);
    }
    branch.push(b'}');
    Some(end + 1)
}

/// Reads a repetition count of 0-255 written without a leading zero.
fn bound_number(digits: &[u8]) -> Option<u32> {
    if digits.is_empty() || digits.len() > 3 || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    if digits.len() > 1 && digits[0] == b'0' {
        return None;
    }
    let value = digits
        .iter()
        .fold(0, |value, digit| value * 10 + u32::from(digit - b'0'));
    (value <= 255).then_some(value)
}

/// Escapes a literal character PCRE reads as syntax.
fn escape(character: u8) -> Option<Vec<u8>> {
    if character == 0 {
        return None;
    }
    if b"\\^$.[]|()?*+{}-/".contains(&character) {
        return Some(vec![b'\\', character]);
    }
    Some(vec![character])
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&EregToPreg::default(), source, expected);
    }

    #[test]
    fn converts_ereg_and_eregi_patterns() {
        check(
            "<?php\nereg('^[a-z]+$', $text);\neregi(\"a.b\", $text);\n",
            "<?php\npreg_match('#^[a-z]+$#m', $text);\npreg_match(\"#a.b#mi\", $text);\n",
        );
    }

    #[test]
    fn converts_split_and_raises_a_zero_limit() {
        check(
            "<?php\nsplit(',', $text, 0);\n",
            "<?php\npreg_split('#,#m', $text, 1);\n",
        );
    }

    #[test]
    fn reads_the_match_length_of_an_assigned_ereg() {
        check(
            "<?php\n$length = ereg('hi', $text, $matches);\n",
            "<?php\n$length = preg_match('#hi#m', $text, $matches) ? strlen($matches[0]) : false;\n",
        );
    }

    #[test]
    fn quotes_a_variable_holding_a_plain_literal() {
        check(
            "<?php\nfunction run($text) {\n    $pattern = 'hi';\n    eregi_replace($pattern, 'x', $text);\n}\n",
            "<?php\nfunction run($text) {\n    $pattern = 'hi';\n    preg_replace('#' . preg_quote($pattern, '#') . '#mi', 'x', $text);\n}\n",
        );
    }

    #[test]
    fn skips_a_variable_holding_regex_syntax() {
        let source = "<?php\nfunction run($text) {\n    $pattern = 'h.i';\n    ereg($pattern, $text);\n}\n";
        check(source, source);
    }

    #[test]
    fn skips_a_parameter_pattern() {
        let source = "<?php\nfunction run($pattern, $text) {\n    return ereg($pattern, $text);\n}\n";
        check(source, source);
    }

    #[test]
    fn skips_an_invalid_pattern() {
        let source = "<?php\nereg('*a', $text);\n";
        check(source, source);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php\nereg('^[a-z]+$', $text);\n";
        assert_rule(&EregToPreg::new(Some(Version::new(5, 6))), source, source);
    }

    #[test]
    fn converts_ere_to_pcre() {
        for (ere, pcre) in [
            (r"hi", r"#hi#m"),
            (r"mearie\.org", r"#mearie\.org#m"),
            (r"mearie[.,]org", r"#mearie[\.,]org#m"),
            (r"[a-z]+[.,][a-z]+", r"#[a-z]+[\.,][a-z]+#m"),
            (r"^[a-z]+[.,][a-z]+$", r"#^[a-z]+[\.,][a-z]+$#m"),
            (r"^[a-z]+[.,][a-z]{3,}$", r"#^[a-z]+[\.,][a-z]{3,}$#m"),
            (r"a|b|(c|d)|e", r"#a|b|(c|d)|e#m"),
            (r"a|b|()|c", r"#a|b|()|c#m"),
            (r"[[:alnum:][:punct:]]", r"#[[:alnum:][:punct:]]#m"),
            (r"[]-z]", r"#[\]-z]#m"),
            (r"[[a]]", r"#[\[a]\]#m"),
            (r"[---]", r"#[\--\-]#m"),
            (r"[a\z]", r"#[a\\z]#m"),
            (r"[^^]", r"#[^\^]#m"),
            (r"^$^$^$^$", r"#^$^$^$^$#m"),
            (r#"\([^>]*\"?[^)]*\)"#, r#"#\([^>]*"?[^\)]*\)#m"#),
            (r"a{2,5}b{3}", r"#a{2,5}b{3}#m"),
            (r"Look for #anchors", r"#Look for \#anchors#m"),
            (
                r"^(http(s?):\/\/|ftp:\/\/)*([[:alpha:]][-[:alnum:]]*[[:alnum:]])(\.[[:alpha:]][-[:alnum:]]*[[:alpha:]])+(/[[:alpha:]][-[:alnum:]]*[[:alnum:]])*(\/?)(/[[:alpha:]][-[:alnum:]]*\.[[:alpha:]]{3,5})?(\?([[:alnum:]][-_%[:alnum:]]*=[-_%[:alnum:]]+)(&([[:alnum:]][-_%[:alnum:]]*=[-_%[:alnum:]]+))*)?$",
                r"#^(http(s?):\/\/|ftp:\/\/)*([[:alpha:]][\-[:alnum:]]*[[:alnum:]])(\.[[:alpha:]][\-[:alnum:]]*[[:alpha:]])+(\/[[:alpha:]][\-[:alnum:]]*[[:alnum:]])*(\/?)(\/[[:alpha:]][\-[:alnum:]]*\.[[:alpha:]]{3,5})?(\?([[:alnum:]][\-_%[:alnum:]]*=[\-_%[:alnum:]]+)(&([[:alnum:]][\-_%[:alnum:]]*=[\-_%[:alnum:]]+))*)?$#m",
            ),
        ] {
            assert_eq!(
                to_pcre(ere.as_bytes(), false).map(|pcre| String::from_utf8_lossy(&pcre).into_owned()),
                Some(pcre.to_string()),
                "{ere}"
            );
        }
    }

    #[test]
    fn converts_ere_to_pcre_case_insensitive() {
        assert_eq!(to_pcre(b"hi", true), Some(b"#hi#mi".to_vec()));
    }

    #[test]
    fn rejects_invalid_ere() {
        for ere in [
            r"*a",
            r"(a",
            r"a)",
            r"[a",
            r"a|",
            r"a{300}",
            r"a{5,2}",
            r"[[:nope:]]",
            r"[z-a]",
            r"a\",
        ] {
            assert_eq!(to_pcre(ere.as_bytes(), false), None, "{ere}");
        }
    }
}
