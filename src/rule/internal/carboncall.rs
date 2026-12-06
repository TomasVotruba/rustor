//! Builds the calls the rules write in place of other expressions.

use php_parser::ast::{Arena, Argument, ExprMethodCall, IntoNode, Node, Vec};
use php_parser::token::TokenId;

use super::nodeutil;
use super::nodewalk::{leading_token, set_leading_trivia};
use super::tokens::{self, whitespace_only};

/// Builds `receiver->method(arguments)`.
pub fn method_call<'a>(
    arena: &'a Arena,
    receiver: Node<'a>,
    method: &str,
    arguments: std::vec::Vec<Node<'a>>,
) -> Node<'a> {
    let (args, separators) = argument_list(arena, arguments);
    ExprMethodCall {
        var: Some(receiver),
        object_operator_tkn: Some(tokens::token(arena, TokenId::T_OBJECT_OPERATOR, "->")),
        method: Some(nodeutil::identifier(arena, TokenId::T_STRING, method)),
        open_parenthesis_tkn: Some(tokens::char_token(arena, b'(')),
        args,
        separator_tkns: separators,
        close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
        ..Default::default()
    }
    .node(arena)
}

type ArgumentList<'a> = (
    Option<Vec<'a, Node<'a>>>,
    Option<Vec<'a, &'a php_parser::token::Token<'a>>>,
);

/// Wraps expressions as arguments separated by `, `. An expression moved from
/// another call keeps a comment before it, but its whitespace is normalized to
/// the new position.
fn argument_list<'a>(arena: &'a Arena, expressions: std::vec::Vec<Node<'a>>) -> ArgumentList<'a> {
    if expressions.is_empty() {
        return (None, None);
    }
    let mut arguments = Vec::new_in(arena);
    let mut separators = Vec::new_in(arena);
    for (index, mut expression) in expressions.into_iter().enumerate() {
        if index > 0 {
            separators.push(tokens::char_token(arena, b','));
        }
        if leading_token(&expression).is_some_and(|leading| whitespace_only(leading.free_floating)) {
            let trivia = if index > 0 {
                tokens::whitespace(arena, " ")
            } else {
                None
            };
            set_leading_trivia(arena, &mut expression, trivia);
        }
        arguments.push(
            Argument {
                expr: Some(expression),
                ..Default::default()
            }
            .node(arena),
        );
    }
    (Some(arguments), (!separators.is_empty()).then_some(separators))
}

pub const CARBON: &str = "Carbon\\Carbon";
pub const CARBON_IMMUTABLE: &str = "Carbon\\CarbonImmutable";

const STATIC_DATES: [&str; 4] = ["now", "yesterday", "today", "tomorrow"];

/// Unit spellings in pattern order, each with Carbon's plural.
const UNITS: [(&str, &str); 16] = [
    ("seconds", "Seconds"),
    ("second", "Seconds"),
    ("sec", "Seconds"),
    ("minutes", "Minutes"),
    ("minute", "Minutes"),
    ("min", "Minutes"),
    ("hours", "Hours"),
    ("hour", "Hours"),
    ("days", "Days"),
    ("day", "Days"),
    ("weeks", "Weeks"),
    ("week", "Weeks"),
    ("months", "Months"),
    ("month", "Months"),
    ("years", "Years"),
    ("year", "Years"),
];

/// Builds `\Class::method(arguments)`, taking over the leading trivia of the
/// node it replaces, if any.
pub fn static_call<'a>(
    arena: &'a Arena,
    class_name: &str,
    method: &str,
    replaced: &Node<'a>,
    arguments: std::vec::Vec<Node<'a>>,
) -> Node<'a> {
    let trivia = leading_token(replaced).and_then(|leading| leading.free_floating);
    static_call_with_trivia(arena, class_name, method, trivia, arguments)
}

/// Builds `\Class::method(arguments)` carrying the given leading trivia.
pub fn static_call_with_trivia<'a>(
    arena: &'a Arena,
    class_name: &str,
    method: &str,
    trivia: tokens::Trivia<'a>,
    arguments: std::vec::Vec<Node<'a>>,
) -> Node<'a> {
    let (args, separators) = argument_list(arena, arguments);
    php_parser::ast::ExprStaticCall {
        class: Some(nodeutil::fully_qualified_name(arena, class_name, trivia)),
        double_colon_tkn: Some(tokens::token(arena, TokenId::T_PAAMAYIM_NEKUDOTAYIM, "::")),
        call: Some(nodeutil::identifier(arena, TokenId::T_STRING, method)),
        open_parenthesis_tkn: Some(tokens::char_token(arena, b'(')),
        args,
        separator_tkns: separators,
        close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
        ..Default::default()
    }
    .node(arena)
}

/// Builds a decimal integer literal.
pub fn int(arena: &Arena, value: i64) -> Node<'_> {
    let token = tokens::token(arena, TokenId::T_LNUMBER, &value.to_string());
    php_parser::ast::ScalarLnumber {
        number_tkn: Some(token),
        value: token.value,
        ..Default::default()
    }
    .node(arena)
}

/// Builds a single-quoted string literal holding text.
pub fn string<'a>(arena: &'a Arena, text: &str) -> Node<'a> {
    let quoted = format!("'{}'", text.replace('\\', "\\\\").replace('\'', "\\'"));
    let token = tokens::token(arena, TokenId::T_CONSTANT_ENCAPSED_STRING, &quoted);
    php_parser::ast::ScalarString {
        string_tkn: Some(token),
        value: token.value,
        ..Default::default()
    }
    .node(arena)
}

/// Turns a DateTime constructor string into Carbon calls: `today +5 days`
/// becomes `\Carbon\Carbon::today()->addDays(5)`, and whatever the keywords
/// and offsets leave over falls back to `::parse()`. None when an offset count
/// does not fit an int.
pub fn from_date_time_string<'a>(
    arena: &'a Arena,
    class_name: &str,
    text: &str,
    replaced: &Node<'a>,
) -> Option<Node<'a>> {
    let start = first_static_date(text).unwrap_or("now");
    let mut text = remove_static_dates(text);

    let mut modifiers = std::vec::Vec::new();
    while let Some(offset) = find_offset(&text) {
        let count: i64 = text[offset.digits.clone()].parse().ok()?;
        let operator = if offset.minus { "sub" } else { "add" };
        modifiers.push((format!("{operator}{}", offset.unit), count));
        text.replace_range(offset.whole, "");
    }

    let rest = text.trim();
    let mut carbon_call = if rest.is_empty() {
        static_call(arena, class_name, start, replaced, vec![])
    } else {
        // a parse keeps the today/tomorrow/yesterday keyword it replaces
        let mut rest = rest.to_string();
        if start != "now" {
            rest = format!("{rest} {start}");
        }
        static_call(arena, class_name, "parse", replaced, vec![string(arena, &rest)])
    };
    for (method, count) in modifiers {
        carbon_call = method_call(arena, carbon_call, &method, vec![int(arena, count)]);
    }
    Some(carbon_call)
}

/// The leftmost static date keyword in text.
fn first_static_date(text: &str) -> Option<&'static str> {
    (0..text.len()).find_map(|index| static_date_at(text, index))
}

fn static_date_at(text: &str, index: usize) -> Option<&'static str> {
    let rest = text.as_bytes().get(index..)?;
    STATIC_DATES
        .into_iter()
        .find(|keyword| rest.starts_with(keyword.as_bytes()))
}

/// The text with every static date keyword removed.
fn remove_static_dates(text: &str) -> String {
    let mut kept = std::vec::Vec::with_capacity(text.len());
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if let Some(keyword) = static_date_at(text, index) {
            index += keyword.len();
            continue;
        }
        kept.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&kept).into_owned()
}

/// A `+5 days` like offset found in a date string.
struct Offset {
    whole: std::ops::Range<usize>,
    minus: bool,
    digits: std::ops::Range<usize>,
    unit: &'static str,
}

/// The leftmost offset, matching `(\+|-)(\s+)?(\d+)(\s+)?(unit)`.
fn find_offset(text: &str) -> Option<Offset> {
    let bytes = text.as_bytes();
    (0..bytes.len()).find_map(|start| {
        let minus = match bytes[start] {
            b'+' => false,
            b'-' => true,
            _ => return None,
        };
        let digits_start = skip_while(bytes, start + 1, is_space);
        let digits_end = skip_while(bytes, digits_start, |byte| byte.is_ascii_digit());
        if digits_end == digits_start {
            return None;
        }
        let unit_start = skip_while(bytes, digits_end, is_space);
        let (spelling, unit) = UNITS
            .into_iter()
            .find(|(spelling, _)| bytes[unit_start..].starts_with(spelling.as_bytes()))?;
        Some(Offset {
            whole: start..unit_start + spelling.len(),
            minus,
            digits: digits_start..digits_end,
            unit,
        })
    })
}

/// Whitespace as `\s` matches it.
fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | b'\x0c')
}

fn skip_while(bytes: &[u8], mut index: usize, accept: impl Fn(u8) -> bool) -> usize {
    while bytes.get(index).is_some_and(|&byte| accept(byte)) {
        index += 1;
    }
    index
}

/// The Carbon class standing in for a `new \DateTime` or `new
/// \DateTimeImmutable`.
pub fn carbon_class(new_expr: &php_parser::ast::ExprNew<'_>) -> Option<&'static str> {
    let class = new_expr.class.as_ref()?;
    if !matches!(
        class,
        Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_)
    ) {
        return None;
    }
    let resolved = php_parser::visitor::nsresolver::resolved_name(class).unwrap_or_default();
    let resolved = resolved.strip_prefix('\\').unwrap_or(resolved);
    if resolved.eq_ignore_ascii_case("datetime") {
        Some(CARBON)
    } else if resolved.eq_ignore_ascii_case("datetimeimmutable") {
        Some(CARBON_IMMUTABLE)
    } else {
        None
    }
}

/// The text of a lone positional argument written as a plain string literal.
pub fn single_string<'a>(arguments: &[Node<'a>]) -> Option<&'a str> {
    let [Node::Argument(argument)] = arguments else {
        return None;
    };
    if argument.name.is_some() || argument.variadic_tkn.is_some() {
        return None;
    }
    super::funccall::plain_string(argument.expr.as_ref()?)
}

#[cfg(test)]
mod tests {
    use super::method_call;
    use crate::rule::internal::nodewalk::clone;
    use crate::testing::{print, with_root};
    use php_parser::ast::Node;

    fn build(source: &str, method: &str, argument_count: usize) -> String {
        with_root(source, |arena, root| {
            let Node::Root(file) = root else { panic!("root") };
            let Some([Node::StmtExpression(statement), ..]) = file.stmts.as_deref() else {
                panic!("expression statement")
            };
            let Some(Node::ExprFunctionCall(call)) = statement.expr.as_ref() else {
                panic!("call")
            };
            let arguments: Vec<_> = call.args.iter().flatten().take(argument_count).collect();
            let expressions = arguments
                .iter()
                .filter_map(|argument| match argument {
                    Node::Argument(argument) => argument.expr.as_ref().map(|expr| clone(arena, expr)),
                    _ => None,
                })
                .collect();
            let receiver = clone(arena, statement.expr.as_ref().expect("expression"));
            print(&method_call(arena, receiver, method, expressions))
        })
    }

    #[test]
    fn builds_call_without_arguments() {
        assert_eq!(build("<?php foo();", "atLeastOnce", 0), "<?php foo()->atLeastOnce()");
    }

    #[test]
    fn normalizes_argument_whitespace() {
        assert_eq!(
            build("<?php foo(\n    $a,\n    $b\n);", "with", 2),
            "<?php foo(\n    $a,\n    $b\n)->with($a, $b)"
        );
    }

    #[test]
    fn keeps_argument_comment() {
        assert_eq!(
            build("<?php foo(/* one */ $a);", "with", 1),
            "<?php foo(/* one */ $a)->with(/* one */ $a)"
        );
    }
}
