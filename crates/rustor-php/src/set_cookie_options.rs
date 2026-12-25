//! Folds the positional expires, path, domain, secure and httponly arguments
//! of `setcookie()` and `setrawcookie()` into the options array PHP 7.3 added.
//! With exactly three arguments the third one may already be an options array,
//! so the call is rewritten only when it is an integer literal, arithmetic over
//! integer literals and `time()`, or a variable proven to hold an int. With more
//! arguments anything but an array literal is folded.

use std::collections::HashSet;

use php_parser::ast::{Arena, Argument, ExprArray, ExprArrayItem, ExprFunctionCall, IntoNode, Node, ScalarString, Vec};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::flow::Type;
use rustor_base::rule::internal::funccall::{named, single_name_part};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{
    comment_text, inspect, inspect_mut, leading_token, set_leading_trivia, token_comments,
};
use rustor_base::rule::internal::tokens;
use rustor_base::rule::internal::types::Types;

/// The option keys of the positional arguments from the third on.
const OPTION_NAMES: [&str; 5] = ["expires", "path", "domain", "secure", "httponly"];

/// Folds the positional cookie arguments into an options array.
#[derive(Default)]
pub struct SetCookieOptions {
    pub php_version: Option<Version>,
}

impl SetCookieOptions {
    pub fn new(php_version: Option<Version>) -> Self {
        SetCookieOptions { php_version }
    }
}

fn address(call: &ExprFunctionCall<'_>) -> usize {
    std::ptr::from_ref(call) as *const () as usize
}

impl Rule for SetCookieOptions {
    fn name(&self) -> &'static str {
        "set-cookie-options"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["setcookie", "setrawcookie"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 3)))
        {
            return false;
        }
        let mut foldable = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let types = context.file_object_types(tree);
            inspect(tree, &mut |node| {
                if let Some(call) = cookie_call(node)
                    && can_fold(call, &types)
                {
                    foldable.insert(address(call));
                }
                true
            });
        }
        if foldable.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            if let Node::ExprFunctionCall(call) = node
                && foldable.contains(&address(call))
            {
                fold(arena, call);
            }
            true
        });
        true
    }
}

/// A `setcookie()` or `setrawcookie()` call with three to seven plain
/// positional arguments.
fn cookie_call<'t, 'a>(node: &'t Node<'a>) -> Option<&'t ExprFunctionCall<'a>> {
    let Node::ExprFunctionCall(call) = node else {
        return None;
    };
    let count = call.args.as_ref().map_or(0, |args| args.len());
    if !(3..=2 + OPTION_NAMES.len()).contains(&count) {
        return None;
    }
    let name = text(single_name_part(call.function.as_ref())?.value).to_lowercase();
    if name != "setcookie" && name != "setrawcookie" {
        return None;
    }
    named(node, &name, count)
}

fn argument_expr<'t, 'a>(argument: &'t Node<'a>) -> Option<&'t Node<'a>> {
    match argument {
        Node::Argument(argument) => argument.expr.as_ref(),
        _ => None,
    }
}

/// Whether the third argument is surely not an options array and no comment
/// sits among the folded arguments.
fn can_fold(call: &ExprFunctionCall<'_>, types: &Types<'_>) -> bool {
    let arguments = call.args.as_deref().unwrap_or_default();
    let Some(third) = arguments.get(2).and_then(argument_expr) else {
        return false;
    };
    if matches!(third, Node::ExprArray(_)) {
        return false;
    }
    if arguments.len() == 3 && !is_integer_expression(third) && !types.bound(third).is_some_and(Type::is_int) {
        return false;
    }
    if arguments[2..].iter().any(|argument| !comment_text(argument).is_empty()) {
        return false;
    }
    call.separator_tkns
        .as_deref()
        .unwrap_or_default()
        .iter()
        .skip(1)
        .all(|separator| token_comments(Some(separator)).is_empty())
}

/// Whether an expression is an integer literal, a `time()` call, or +, - or *
/// over those.
fn is_integer_expression(expr: &Node<'_>) -> bool {
    let both = |left: &Option<Node<'_>>, right: &Option<Node<'_>>| {
        left.as_ref().is_some_and(is_integer_expression) && right.as_ref().is_some_and(is_integer_expression)
    };
    match expr {
        Node::ScalarLnumber(_) => true,
        Node::ExprFunctionCall(_) => named(expr, "time", 0).is_some(),
        Node::ExprBinaryPlus(binary) => both(&binary.left, &binary.right),
        Node::ExprBinaryMinus(binary) => both(&binary.left, &binary.right),
        Node::ExprBinaryMul(binary) => both(&binary.left, &binary.right),
        Node::ExprBrackets(brackets) => brackets.expr.as_ref().is_some_and(is_integer_expression),
        _ => false,
    }
}

/// Replaces the arguments from the third on with one options array.
fn fold<'a>(arena: &'a Arena, call: &mut ExprFunctionCall<'a>) {
    let Some(arguments) = call.args.as_mut() else {
        return;
    };
    let argument_count = arguments.len();
    let folded: std::vec::Vec<Node<'a>> = arguments.drain(2..).collect();
    let leading = folded
        .first()
        .and_then(leading_token)
        .and_then(|token| token.free_floating);

    let mut items = Vec::new_in(arena);
    let mut separators = Vec::new_in(arena);
    for (index, argument) in folded.into_iter().enumerate() {
        let Node::Argument(argument) = argument else {
            continue;
        };
        let Some(mut value) = argument.expr.take() else {
            continue;
        };
        let mut key_leading = None;
        if index > 0 {
            key_leading = tokens::whitespace(arena, " ");
            separators.push(tokens::char_token(arena, b','));
        }
        set_leading_trivia(arena, &mut value, tokens::whitespace(arena, " "));
        let quoted = format!("'{}'", OPTION_NAMES[index]);
        let key = tokens::with_trivia(
            arena,
            tokens::token(arena, TokenId::T_CONSTANT_ENCAPSED_STRING, &quoted),
            key_leading,
        );
        items.push(
            ExprArrayItem {
                key: Some(
                    ScalarString {
                        string_tkn: Some(key),
                        value: key.value,
                        ..Default::default()
                    }
                    .node(arena),
                ),
                double_arrow_tkn: Some(tokens::with_trivia(
                    arena,
                    tokens::token(arena, TokenId::T_DOUBLE_ARROW, "=>"),
                    tokens::whitespace(arena, " "),
                )),
                val: Some(value),
                ..Default::default()
            }
            .node(arena),
        );
    }
    let array = ExprArray {
        open_bracket_tkn: Some(tokens::with_trivia(arena, tokens::char_token(arena, b'['), leading)),
        items: Some(items),
        separator_tkns: Some(separators),
        close_bracket_tkn: Some(tokens::char_token(arena, b']')),
        ..Default::default()
    }
    .node(arena);
    arguments.push(
        Argument {
            expr: Some(array),
            ..Default::default()
        }
        .node(arena),
    );
    if let Some(call_separators) = call.separator_tkns.as_mut() {
        let trailing = (call_separators.len() == argument_count)
            .then(|| call_separators.last().copied())
            .flatten();
        call_separators.truncate(2);
        if let Some(trailing) = trailing {
            call_separators.push(trailing);
        }
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::SetCookieOptions;
    use rustor_base::testing::assert_rule;

    #[test]
    fn applies() {
        let cases = [
            // folds an integer expiry
            (
                "<?php setcookie('name', 'value', 3600);",
                "<?php setcookie('name', 'value', ['expires' => 3600]);",
            ),
            // folds an expiry computed from time()
            (
                "<?php setrawcookie('name', 'value', time() + 60 * 60);",
                "<?php setrawcookie('name', 'value', ['expires' => time() + 60 * 60]);",
            ),
            // folds every positional option
            (
                "<?php setcookie('name', 'value', $expire, $path, $domain, $secure, $httponly);",
                "<?php setcookie('name', 'value', ['expires' => $expire, 'path' => $path, 'domain' => $domain, 'secure' => $secure, 'httponly' => $httponly]);",
            ),
            // folds a multi-line call onto one line
            (
                "<?php setcookie(
    'name',
    'value',
    0,
    '/'
);",
                "<?php setcookie(
    'name',
    'value',
    ['expires' => 0, 'path' => '/']
);",
            ),
            // keeps a three-argument call with a variable
            (
                "<?php setcookie('name', 'value', $expiresOrOptions);",
                "<?php setcookie('name', 'value', $expiresOrOptions);",
            ),
            // folds a three-argument call with a variable proven to hold an int
            (
                "<?php function run() { $expire = 3600; setcookie('name', 'value', $expire); }",
                "<?php function run() { $expire = 3600; setcookie('name', 'value', ['expires' => $expire]); }",
            ),
            // keeps a three-argument call with a variable reassigned to an array
            (
                "<?php function run($flag) { $expire = 3600; if ($flag) { $expire = ['expires' => 0]; } setcookie('name', 'value', $expire); }",
                "<?php function run($flag) { $expire = 3600; if ($flag) { $expire = ['expires' => 0]; } setcookie('name', 'value', $expire); }",
            ),
            // keeps an options array
            (
                "<?php setcookie('name', 'value', ['expires' => 0]);",
                "<?php setcookie('name', 'value', ['expires' => 0]);",
            ),
            // keeps a two-argument call
            ("<?php setcookie('name', 'value');", "<?php setcookie('name', 'value');"),
            // keeps a spread
            (
                "<?php setcookie('name', 'value', ...$rest);",
                "<?php setcookie('name', 'value', ...$rest);",
            ),
            // keeps a call carrying a comment
            (
                "<?php setcookie('name', 'value', 0, /* root */ '/');",
                "<?php setcookie('name', 'value', 0, /* root */ '/');",
            ),
        ];
        for (source, expected) in cases {
            assert_rule(&SetCookieOptions::default(), source, expected);
        }
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php setcookie('name', 'value', 3600);";
        assert_rule(&SetCookieOptions::new(Some(Version::new(7, 2))), source, source);
    }
}
