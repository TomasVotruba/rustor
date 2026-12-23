//! Spells lowercase header names passed to `header()` in their canonical form - port of Rector's
//! CanonicalHeaderNameRector. It saves a conversion on SAPIs such as FrankenPHP.

use php_parser::ast::{Arena, Node, ScalarEncapsedStringPart};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall::single_name_part;
use rustor_base::rule::internal::headername::{canonical_line, change_literal, set_literal};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::phpstring::decode_allowing_dollar;
use rustor_base::rule::internal::tokens;

/// Turns `header('x-request-id: abc')` into `header('X-Request-Id: abc')`.
pub struct CanonicalHeaderName;

impl Rule for CanonicalHeaderName {
    fn name(&self) -> &'static str {
        "canonical-header-name"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::ExprFunctionCall(call) = node else {
                return true;
            };
            if !single_name_part(call.function.as_ref())
                .is_some_and(|part| text(part.value).eq_ignore_ascii_case("header"))
            {
                return true;
            }
            let arguments = call.args.as_deref_mut().unwrap_or_default();
            // a placeholder makes it a closure, not a call
            if arguments
                .iter()
                .any(|argument| !matches!(argument, Node::Argument(argument) if argument.expr.is_some()))
            {
                return true;
            }
            if let Some(Node::Argument(argument)) = arguments.first_mut()
                && argument.name.is_none()
                && let Some(expr) = argument.expr.as_mut()
            {
                changed |= canonicalize_head(context.arena, expr);
            }
            true
        });
        changed
    }
}

/// Changes the string the expression starts with.
fn canonicalize_head<'a>(arena: &'a Arena, expr: &mut Node<'a>) -> bool {
    match expr {
        Node::ExprBinaryConcat(concat) => concat.left.as_mut().is_some_and(|left| canonicalize_head(arena, left)),
        Node::ExprBrackets(brackets) => brackets
            .expr
            .as_mut()
            .is_some_and(|inner| canonicalize_head(arena, inner)),
        Node::ScalarString(literal) => {
            let Some(raw) = change_literal(literal, canonical_line) else {
                return false;
            };
            set_literal(arena, literal, &raw);
            true
        }
        Node::ScalarEncapsed(encapsed) => match encapsed.parts.as_mut().and_then(|parts| parts.first_mut()) {
            Some(Node::ScalarEncapsedStringPart(part)) => canonicalize_part(arena, part),
            _ => false,
        },
        _ => false,
    }
}

/// Changes a part without escapes only, as Rector would print an escaped one unescaped.
fn canonicalize_part<'a>(arena: &'a Arena, part: &mut ScalarEncapsedStringPart<'a>) -> bool {
    let Some(token) = part.encapsed_str_tkn else {
        return false;
    };
    let Ok(raw) = std::str::from_utf8(token.bytes()) else {
        return false;
    };
    if decode_allowing_dollar(format!("\"{raw}\"").as_bytes()).is_none_or(|(value, _)| value != raw.as_bytes()) {
        return false;
    }
    let Some(line) = canonical_line(raw) else {
        return false;
    };
    let replaced = tokens::with_value(arena, token, &line);
    part.encapsed_str_tkn = Some(replaced);
    part.value = replaced.value;
    true
}

#[cfg(test)]
mod tests {
    use super::CanonicalHeaderName;
    use rustor_base::testing::assert_rule;

    #[test]
    fn lowercase_name() {
        assert_rule(
            &CanonicalHeaderName,
            r#"<?php

namespace Rector\Tests\CodingStyle\Rector\FuncCall\CanonicalHeaderNameRector\Fixture;

function lowercaseName(string $id, string $value)
{
    header('x-request-id: abc');
    header("content-type: text/html");
    header('cache-control: ' . $value);
    header('location: /' . $id . '/edit', true, 302);
    header("x-request-id: $id");
    \header('vary: Accept');
}"#,
            r#"<?php

namespace Rector\Tests\CodingStyle\Rector\FuncCall\CanonicalHeaderNameRector\Fixture;

function lowercaseName(string $id, string $value)
{
    header('X-Request-Id: abc');
    header("Content-Type: text/html");
    header('Cache-Control: ' . $value);
    header('Location: /' . $id . '/edit', true, 302);
    header("X-Request-Id: $id");
    \header('Vary: Accept');
}"#,
        );
    }

    #[test]
    fn skip_escaped_interpolated_string() {
        assert_rule(
            &CanonicalHeaderName,
            r#"<?php

namespace Rector\Tests\CodingStyle\Rector\FuncCall\CanonicalHeaderNameRector\Fixture;

function skipEscapedInterpolatedString(string $id)
{
    header("etag: \"$id\"");
    header("x-price: \$x $id");
    header(<<<TXT
        x-request-id: $id
        TXT);
}"#,
            r#"<?php

namespace Rector\Tests\CodingStyle\Rector\FuncCall\CanonicalHeaderNameRector\Fixture;

function skipEscapedInterpolatedString(string $id)
{
    header("etag: \"$id\"");
    header("x-price: \$x $id");
    header(<<<TXT
        x-request-id: $id
        TXT);
}"#,
        );
    }

    #[test]
    fn skip_not_lowercase_name() {
        assert_rule(
            &CanonicalHeaderName,
            r#"<?php

namespace Rector\Tests\CodingStyle\Rector\FuncCall\CanonicalHeaderNameRector\Fixture;

function skipNotLowercaseName(string $header, string $value)
{
    header('X-Request-Id: abc');
    header('ETag: "abc"');
    header('WWW-Authenticate: Basic');
    header('DNT: 1');
    header('HTTP/1.1 404 Not Found');
    header('x-request-id : abc');
    header('x-request-id');
    header('x-request-id' . ': ' . $value);
    header($header);
    header("$header: $value");
    header(replace: false, header: 'x-request-id: abc');
    header_remove('x-request-id');
    $callable = header(...);
}"#,
            r#"<?php

namespace Rector\Tests\CodingStyle\Rector\FuncCall\CanonicalHeaderNameRector\Fixture;

function skipNotLowercaseName(string $header, string $value)
{
    header('X-Request-Id: abc');
    header('ETag: "abc"');
    header('WWW-Authenticate: Basic');
    header('DNT: 1');
    header('HTTP/1.1 404 Not Found');
    header('x-request-id : abc');
    header('x-request-id');
    header('x-request-id' . ': ' . $value);
    header($header);
    header("$header: $value");
    header(replace: false, header: 'x-request-id: abc');
    header_remove('x-request-id');
    $callable = header(...);
}"#,
        );
    }
}
