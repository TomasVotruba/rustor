//! Folds the host and port of a two-argument `ldap_connect($host, $port)`,
//! deprecated in PHP 8.3, into the single URI argument: `ldap_connect('host',
//! 389)` becomes `ldap_connect('host:389')`, and `ldap_connect($host, $port)`
//! becomes `ldap_connect("{$host}:{$port}")`. Only a string and decimal
//! integer literal, or variable and property-fetch operands (a concatenation
//! for the host), are folded.

use php_parser::ast::{
    Arena, ExprBinaryConcat, IntoNode, Node, ScalarEncapsed, ScalarEncapsedStringBrackets, ScalarEncapsedStringPart,
    ScalarString, Vec,
};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{
    comment_text, inspect_mut, leading_token, set_leading_trivia, token_comments,
};
use rustor_base::rule::internal::tokens;

/// Combines the host and port arguments of `ldap_connect()`.
#[derive(Default)]
pub struct CombineHostPortLdapUri {
    pub php_version: Option<Version>,
}

impl CombineHostPortLdapUri {
    pub fn new(php_version: Option<Version>) -> Self {
        CombineHostPortLdapUri { php_version }
    }
}

impl Rule for CombineHostPortLdapUri {
    fn name(&self) -> &'static str {
        "combine-host-port-ldap-uri"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["ldap_connect"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 3)))
        {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Some(fold) = fold_of(node)
                && let Node::ExprFunctionCall(call) = node
            {
                changed = true;
                let mut expressions = funccall::take_argument_expressions(call).into_iter();
                if let (Some(host), Some(port)) = (expressions.next(), expressions.next()) {
                    let uri = combined_uri(context.arena, fold, host, port);
                    let mut arguments = Vec::new_in(context.arena);
                    arguments.push(
                        php_parser::ast::Argument {
                            expr: Some(uri),
                            ..Default::default()
                        }
                        .node(context.arena),
                    );
                    call.args = Some(arguments);
                    call.separator_tkns = None;
                }
            }
            true
        });
        changed
    }
}

/// How the host and port fold into one URI.
enum Fold {
    /// The string literal host, its quotes closing over `:port`.
    Literal(String),
    Concat,
    Interpolate,
}

fn fold_of(node: &Node<'_>) -> Option<Fold> {
    let call = funccall::named(node, "ldap_connect", 2)?;
    let separators = call.separator_tkns.as_deref().unwrap_or_default();
    if separators.len() != 1 {
        return None;
    }
    let arguments = call.args.as_deref().unwrap_or_default();
    if !token_comments(Some(separators[0])).is_empty() || !comment_text(&arguments[1]).is_empty() {
        return None;
    }
    let (Node::Argument(host), Node::Argument(port)) = (&arguments[0], &arguments[1]) else {
        return None;
    };
    let (host, port) = (host.expr.as_ref()?, port.expr.as_ref()?);

    if let Node::ScalarString(host) = host {
        return combined_literal(host, port).map(Fold::Literal);
    }
    if !is_interpolable(port) {
        return None;
    }
    if matches!(host, Node::ExprBinaryConcat(_)) {
        return Some(Fold::Concat);
    }
    is_interpolable(host).then_some(Fold::Interpolate)
}

/// The host literal with `:port` appended inside its quotes, accepting only a
/// plain decimal port.
fn combined_literal(host: &ScalarString<'_>, port: &Node<'_>) -> Option<String> {
    let Node::ScalarLnumber(number) = port else {
        return None;
    };
    let number = text(number.value);
    if !is_plain_decimal(number) || host.minus_tkn.is_some() {
        return None;
    }
    let raw = text(host.string_tkn?.value);
    if raw.len() < 2 || !(raw.starts_with('\'') || raw.starts_with('"')) {
        return None;
    }
    let (body, quote) = raw.split_at(raw.len() - 1);
    Some(format!("{body}:{number}{quote}"))
}

fn combined_uri<'a>(arena: &'a Arena, fold: Fold, mut host: Node<'a>, mut port: Node<'a>) -> Node<'a> {
    match fold {
        Fold::Literal(combined) => {
            if let Node::ScalarString(string) = &mut host
                && let Some(token) = string.string_tkn
            {
                let token = tokens::with_value(arena, token, &combined);
                string.string_tkn = Some(token);
                string.value = token.value;
            }
            host
        }
        Fold::Concat => {
            let colon = tokens::with_trivia(
                arena,
                tokens::token(arena, TokenId::T_CONSTANT_ENCAPSED_STRING, "':'"),
                tokens::whitespace(arena, " "),
            );
            let with_colon = ExprBinaryConcat {
                left: Some(host),
                op_tkn: Some(spaced_dot(arena)),
                right: Some(
                    ScalarString {
                        string_tkn: Some(colon),
                        value: colon.value,
                        ..Default::default()
                    }
                    .node(arena),
                ),
                ..Default::default()
            }
            .node(arena);
            set_leading_trivia(arena, &mut port, tokens::whitespace(arena, " "));
            ExprBinaryConcat {
                left: Some(with_colon),
                op_tkn: Some(spaced_dot(arena)),
                right: Some(port),
                ..Default::default()
            }
            .node(arena)
        }
        Fold::Interpolate => {
            set_leading_trivia(arena, &mut port, None);
            let host_trivia = leading_token(&host).and_then(|token| token.free_floating);
            let open_quote = tokens::with_trivia(arena, tokens::char_token(arena, b'"'), host_trivia);
            set_leading_trivia(arena, &mut host, None);

            let colon = tokens::token(arena, TokenId::T_ENCAPSED_AND_WHITESPACE, ":");
            let mut parts = Vec::new_in(arena);
            parts.push(bracketed(arena, host));
            parts.push(
                ScalarEncapsedStringPart {
                    encapsed_str_tkn: Some(colon),
                    value: colon.value,
                    ..Default::default()
                }
                .node(arena),
            );
            parts.push(bracketed(arena, port));
            ScalarEncapsed {
                open_quote_tkn: Some(open_quote),
                parts: Some(parts),
                close_quote_tkn: Some(tokens::char_token(arena, b'"')),
                ..Default::default()
            }
            .node(arena)
        }
    }
}

fn is_plain_decimal(value: &str) -> bool {
    if value.is_empty() || (value.len() > 1 && value.starts_with('0')) {
        return false;
    }
    value.bytes().all(|byte| byte.is_ascii_digit())
}

/// Accepts a plain variable or a chain of named property fetches on one,
/// which read the same inside `{...}` interpolation.
fn is_interpolable(expr: &Node<'_>) -> bool {
    match expr {
        Node::ExprVariable(fetch) => matches!(fetch.name, Some(Node::Identifier(_))),
        Node::ExprPropertyFetch(fetch) => {
            matches!(fetch.prop, Some(Node::Identifier(_))) && fetch.var.as_ref().is_some_and(is_interpolable)
        }
        _ => false,
    }
}

fn bracketed<'a>(arena: &'a Arena, expr: Node<'a>) -> Node<'a> {
    ScalarEncapsedStringBrackets {
        open_curly_bracket_tkn: Some(tokens::token(arena, TokenId::T_CURLY_OPEN, "{")),
        var: Some(expr),
        close_curly_bracket_tkn: Some(tokens::char_token(arena, b'}')),
        ..Default::default()
    }
    .node(arena)
}

fn spaced_dot<'a>(arena: &'a Arena) -> &'a php_parser::token::Token<'a> {
    tokens::with_trivia(arena, tokens::char_token(arena, b'.'), tokens::whitespace(arena, " "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use php_parser::{Config, parse};
    use rustor_base::testing::{apply_and_print, assert_rule};

    fn assert_default(source: &str, expected: &str) {
        assert_rule(&CombineHostPortLdapUri::default(), source, expected);
    }

    #[test]
    fn combines_a_literal_host_and_port() {
        assert_default(
            "<?php $connection = ldap_connect('ldap://ldap.example.com', 389);",
            "<?php $connection = ldap_connect('ldap://ldap.example.com:389');",
        );
    }

    #[test]
    fn combines_a_double_quoted_literal_host() {
        assert_default(
            "<?php $connection = ldap_connect(\"ldap://ldap.example.com\", 636);",
            "<?php $connection = ldap_connect(\"ldap://ldap.example.com:636\");",
        );
    }

    #[test]
    fn interpolates_variable_host_and_port() {
        assert_default(
            "<?php $connection = ldap_connect($host, $port);",
            "<?php $connection = ldap_connect(\"{$host}:{$port}\");",
        );
    }

    #[test]
    fn interpolates_property_fetches() {
        assert_default(
            "<?php $connection = ldap_connect($this->host, $this->port);",
            "<?php $connection = ldap_connect(\"{$this->host}:{$this->port}\");",
        );
    }

    #[test]
    fn appends_to_a_concatenated_host() {
        assert_default(
            "<?php $connection = ldap_connect($this->protocol . $this->server, $this->port);",
            "<?php $connection = ldap_connect($this->protocol . $this->server . ':' . $this->port);",
        );
    }

    #[test]
    fn leaves_a_single_argument_call_untouched() {
        let source = "<?php $connection = ldap_connect($uri);";
        assert_default(source, source);
    }

    #[test]
    fn leaves_a_literal_host_with_a_variable_port_untouched() {
        let source = "<?php $connection = ldap_connect('ldap://ldap.example.com', $port);";
        assert_default(source, source);
    }

    #[test]
    fn leaves_a_hexadecimal_port_untouched() {
        let source = "<?php $connection = ldap_connect('ldap://ldap.example.com', 0x185);";
        assert_default(source, source);
    }

    #[test]
    fn leaves_a_call_argument_untouched() {
        let source = "<?php $connection = ldap_connect($this->host(), $port);";
        assert_default(source, source);
    }

    #[test]
    fn leaves_a_commented_port_untouched() {
        let source = "<?php $connection = ldap_connect($host, /* default */ $port);";
        assert_default(source, source);
    }

    #[test]
    fn leaves_another_function_untouched() {
        let source = "<?php $found = str_contains($host, $port);";
        assert_default(source, source);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php $connection = ldap_connect($host, $port);";
        assert_rule(&CombineHostPortLdapUri::new(Some(Version::new(8, 2))), source, source);
    }

    #[test]
    fn rewrite_parses() {
        for source in [
            "<?php ldap_connect($host, $port);",
            "<?php ldap_connect($this->config->host, $this->port);",
            "<?php ldap_connect($scheme . $host, $port);",
        ] {
            let rewritten = apply_and_print(&CombineHostPortLdapUri::default(), source);
            let arena = Arena::new();
            let config = Config {
                version: Some(Version::new(8, 3)),
            };
            let result = parse(&arena, rewritten.as_bytes(), config).expect("supported version");
            assert!(
                result.errors.is_empty(),
                "rewritten source does not parse: {rewritten} ({:?})",
                result.errors
            );
        }
    }
}
