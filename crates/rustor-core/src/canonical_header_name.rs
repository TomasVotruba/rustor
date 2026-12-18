//! Writes the lowercase header name passed to `header()` in its canonical form, which saves a conversion on
//! SAPIs such as FrankenPHP.

use php_parser::ast::{Arena, ExprFunctionCall, Node};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::is_first_class_callable;
use rustor_base::rule::internal::funccall::single_name_part;
use rustor_base::rule::internal::headername::{canonical, rewrite_literal, rewrite_part};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::inspect_mut;

/// Turns `header('x-request-id: ' . $id)` into `header('X-Request-Id: ' . $id)`.
#[derive(Default)]
pub struct CanonicalHeaderName;

impl Rule for CanonicalHeaderName {
    fn name(&self) -> &'static str {
        "canonical-header-name"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::ExprFunctionCall(call) = node {
                changed |= canonicalize_call(context.arena, call);
            }
            true
        });
        changed
    }
}

fn canonicalize_call<'a>(arena: &'a Arena, call: &mut ExprFunctionCall<'a>) -> bool {
    if !single_name_part(call.function.as_ref()).is_some_and(|part| text(part.value).eq_ignore_ascii_case("header")) {
        return false;
    }
    let arguments = call.args.as_deref_mut().unwrap_or_default();
    if is_first_class_callable(arguments) {
        return false;
    }
    let Some(Node::Argument(argument)) = arguments.first_mut() else {
        return false;
    };
    if argument.name.is_some() {
        return false;
    }
    let mut head = argument.expr.as_mut();
    while let Some(Node::ExprBinaryConcat(concat)) = head {
        head = concat.left.as_mut();
    }
    match head {
        Some(Node::ScalarString(string)) => rewrite_literal(arena, string, canonical_header),
        // a heredoc is a ScalarHeredoc, left alone
        Some(Node::ScalarEncapsed(string)) => match string.parts.as_deref_mut().and_then(|parts| parts.first_mut()) {
            Some(Node::ScalarEncapsedStringPart(part)) => rewrite_part(arena, part, canonical_header),
            _ => false,
        },
        _ => false,
    }
}

/// `x-request-id: abc` as `X-Request-Id: abc`.
fn canonical_header(header: &str) -> Option<String> {
    let (name, rest) = header.split_at(header.find(':')?);
    canonical(name).map(|name| name + rest)
}

#[cfg(test)]
mod tests {
    use super::CanonicalHeaderName;
    use rustor_base::testing::assert_rule;

    #[test]
    fn canonicalizes_lowercase_names() {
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
    fn skips_other_names() {
        let source = r#"<?php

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
}"#;
        assert_rule(&CanonicalHeaderName, source, source);
    }

    #[test]
    fn skips_escaped_interpolated_strings() {
        let source = r#"<?php

namespace Rector\Tests\CodingStyle\Rector\FuncCall\CanonicalHeaderNameRector\Fixture;

function skipEscapedInterpolatedString(string $id)
{
    header("etag: \"$id\"");
    header("x-price: \$x $id");
    header(<<<TXT
        x-request-id: $id
        TXT);
}"#;
        assert_rule(&CanonicalHeaderName, source, source);
    }
}
