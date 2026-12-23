//! Rewrites the `call_user_method()` pair PHP 7.0 removed into the
//! `call_user_func()` pair that replaced it, swapping `($method, $object, ...)`
//! for `([$object, $method], ...)`.

use php_parser::ast::{Arena, Argument, ExprArray, ExprArrayItem, ExprFunctionCall, IntoNode, Node, Vec};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{comment_text, leading_token, replace, set_leading_trivia};
use rustor_base::rule::internal::tokens;

/// Replaces the removed `call_user_method()` pair with the `call_user_func()` pair.
#[derive(Default)]
pub struct CallUserMethodToCallUserFunc {
    pub php_version: Option<Version>,
}

impl CallUserMethodToCallUserFunc {
    pub fn new(php_version: Option<Version>) -> Self {
        CallUserMethodToCallUserFunc { php_version }
    }
}

impl Rule for CallUserMethodToCallUserFunc {
    fn name(&self) -> &'static str {
        "call-user-method-to-call-user-func"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["call_user_method"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        let mut changed = false;
        replace(root, &mut |node| {
            changed |= as_call_user_func(context.arena, node);
            None
        });
        changed
    }
}

/// Rewrites the call in place, reporting whether it did.
fn as_call_user_func<'a>(arena: &'a Arena, node: &mut Node<'a>) -> bool {
    let Some(new_name) = removed_call(node) else {
        return false;
    };
    let Node::ExprFunctionCall(call) = node else {
        return false;
    };
    let arguments = call.args.as_deref().unwrap_or_default();
    if !comment_text(&arguments[0]).is_empty() || !comment_text(&arguments[1]).is_empty() || separator_has_comment(call)
    {
        return false;
    }
    swap_object_and_method(arena, call);
    funccall::rename(arena, call, new_name);
    true
}

/// The name taking over from a call to one of the removed functions: an
/// unqualified or root-qualified name, matched without regard to case, with
/// at least two plain positional arguments.
fn removed_call(node: &Node<'_>) -> Option<&'static str> {
    let Node::ExprFunctionCall(call) = node else {
        return None;
    };
    let arguments = call.args.as_deref().unwrap_or_default();
    if arguments.len() < 2 {
        return None;
    }
    let part = funccall::single_name_part(call.function.as_ref())?;
    let new_name = match text(part.value).to_ascii_lowercase().as_str() {
        "call_user_method" => "call_user_func",
        "call_user_method_array" => "call_user_func_array",
        _ => return None,
    };
    for argument in arguments {
        let Node::Argument(argument) = argument else {
            return None;
        };
        if argument.expr.is_none() || argument.name.is_some() || argument.variadic_tkn.is_some() {
            return None;
        }
    }
    Some(new_name)
}

/// Folds the leading method-name and object arguments into the single
/// `[$object, $method]` callable the surviving function expects.
fn swap_object_and_method<'a>(arena: &'a Arena, call: &mut ExprFunctionCall<'a>) {
    let Some(arguments) = call.args.as_mut() else {
        return;
    };
    let mut expressions = arguments.drain(..2).filter_map(|mut argument| match &mut argument {
        Node::Argument(argument) => argument.expr.take(),
        _ => None,
    });
    let (Some(method), Some(object)) = (expressions.next(), expressions.next()) else {
        return;
    };
    drop(expressions);
    let callable = as_array_callable(arena, object, method);
    arguments.insert(
        0,
        Argument {
            expr: Some(callable),
            ..Default::default()
        }
        .node(arena),
    );

    // two arguments became one, so the comma written between them goes
    if let Some(separators) = call.separator_tkns.as_mut()
        && !separators.is_empty()
    {
        separators.remove(0);
    }
}

/// Builds the `[$object, $method]` literal; the whitespace in front of each
/// operand moves with the position rather than with the operand.
fn as_array_callable<'a>(arena: &'a Arena, mut object: Node<'a>, mut method: Node<'a>) -> Node<'a> {
    let mut open_bracket = tokens::char_token(arena, b'[');
    if let (Some(method_leading), Some(object_leading)) = (leading_token(&method), leading_token(&object)) {
        let (method_trivia, object_trivia) = (method_leading.free_floating, object_leading.free_floating);
        open_bracket = tokens::with_trivia(arena, open_bracket, method_trivia);
        set_leading_trivia(arena, &mut method, object_trivia);
        set_leading_trivia(arena, &mut object, None);
    }

    let mut items = Vec::new_in(arena);
    for value in [object, method] {
        items.push(
            ExprArrayItem {
                val: Some(value),
                ..Default::default()
            }
            .node(arena),
        );
    }
    let mut separators = Vec::new_in(arena);
    separators.push(tokens::char_token(arena, b','));
    ExprArray {
        open_bracket_tkn: Some(open_bracket),
        items: Some(items),
        separator_tkns: Some(separators),
        close_bracket_tkn: Some(tokens::char_token(arena, b']')),
        ..Default::default()
    }
    .node(arena)
}

/// Whether a comment sits on the comma between the two folded arguments.
fn separator_has_comment(call: &ExprFunctionCall<'_>) -> bool {
    call.separator_tkns
        .as_deref()
        .and_then(<[_]>::first)
        .and_then(|separator| separator.free_floating)
        .unwrap_or_default()
        .iter()
        .any(|trivia| trivia.id == TokenId::T_COMMENT || trivia.id == TokenId::T_DOC_COMMENT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use php_parser::{Config, parse};
    use rustor_base::testing::{apply_and_print, assert_rule};

    fn assert_default(source: &str, expected: &str) {
        assert_rule(&CallUserMethodToCallUserFunc::default(), source, expected);
    }

    #[test]
    fn rewrites_call_user_method() {
        assert_default(
            "<?php call_user_method($method, $object);",
            "<?php call_user_func([$object, $method]);",
        );
    }

    #[test]
    fn rewrites_call_user_method_array() {
        assert_default(
            "<?php call_user_method_array($method, $object, $arguments);",
            "<?php call_user_func_array([$object, $method], $arguments);",
        );
    }

    #[test]
    fn puts_the_object_before_the_method_name() {
        assert_default(
            "<?php call_user_method('notify', $subscriber);",
            "<?php call_user_func([$subscriber, 'notify']);",
        );
    }

    #[test]
    fn carries_the_extra_arguments_across_in_order() {
        assert_default(
            "<?php call_user_method($method, $object, $first, $second, $third);",
            "<?php call_user_func([$object, $method], $first, $second, $third);",
        );
    }

    #[test]
    fn rewrites_property_fetches() {
        assert_default(
            "<?php $result = call_user_method($this->method, $this->handler, 1);",
            "<?php $result = call_user_func([$this->handler, $this->method], 1);",
        );
    }

    #[test]
    fn matches_the_name_without_regard_to_case() {
        assert_default(
            "<?php CALL_USER_METHOD($method, $object);",
            "<?php call_user_func([$object, $method]);",
        );
    }

    #[test]
    fn rewrites_a_root_qualified_call() {
        assert_default(
            "<?php \\call_user_method($method, $object);",
            "<?php \\call_user_func([$object, $method]);",
        );
    }

    #[test]
    fn keeps_the_indentation_of_the_statement() {
        assert_default(
            "<?php\nfunction run($method, $object) {\n    call_user_method($method, $object, 1);\n}\n",
            "<?php\nfunction run($method, $object) {\n    call_user_func([$object, $method], 1);\n}\n",
        );
    }

    #[test]
    fn keeps_a_comment_written_on_a_later_argument() {
        assert_default(
            "<?php call_user_method($method, $object, /* first */ $first);",
            "<?php call_user_func([$object, $method], /* first */ $first);",
        );
    }

    #[test]
    fn leaves_untouched_calls() {
        for source in [
            "<?php Some\\call_user_method($method, $object);",
            "<?php call_user_method($method);",
            "<?php call_user_method();",
            "<?php $callable = call_user_method(...);",
            "<?php call_user_method($method, ...$arguments);",
            "<?php call_user_method(method_name: $method, obj: $object);",
            "<?php call_user_method(/* the method */ $method, $object);",
            "<?php call_user_method($method, /* the object */ $object);",
            "<?php call_user_method($method /* by name */, $object);",
            "<?php call_user_func([$object, $method], $first);",
            "<?php $this->call_user_method($method, $object);",
        ] {
            assert_default(source, source);
        }
    }

    #[test]
    fn skips_before_php70() {
        let source = "<?php call_user_method($method, $object);";
        assert_rule(
            &CallUserMethodToCallUserFunc::new(Some(Version::new(5, 6))),
            source,
            source,
        );
    }

    #[test]
    fn applies_on_php70() {
        assert_rule(
            &CallUserMethodToCallUserFunc::new(Some(Version::new(7, 0))),
            "<?php call_user_method($method, $object);",
            "<?php call_user_func([$object, $method]);",
        );
    }

    #[test]
    fn prints_parseable_code() {
        for source in [
            "<?php call_user_method($method, $object);",
            "<?php call_user_method_array($method, $object, $arguments);",
            "<?php call_user_method($method, $object, $first, $second);",
            "<?php $result = call_user_method($this->method, $this->handler, 1);",
            "<?php call_user_method('notify', new Subscriber(), 1 + 2);",
        ] {
            let rewritten = apply_and_print(&CallUserMethodToCallUserFunc::default(), source);
            assert_ne!(rewritten, source, "expected a rewrite of:\n{source}");
            let arena = Arena::new();
            let config = Config {
                version: Some(Version::new(8, 0)),
            };
            let result = parse(&arena, rewritten.as_bytes(), config).expect("supported version");
            assert!(
                result.errors.is_empty(),
                "rewrite does not parse:\n{rewritten}\n\n{:?}",
                result.errors
            );
        }
    }
}
