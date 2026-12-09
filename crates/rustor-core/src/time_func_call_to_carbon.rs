//! Replaces `time()` with `\Carbon\Carbon::now()->getTimestamp()`. A first-class
//! `time(...)` becomes a static arrow function returning the same.

use php_parser::ast::{Arena, ExprArrowFunction, ExprBrackets, IntoNode, Node};
use php_parser::token::TokenId;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::tokens::{self, Trivia};
use rustor_base::rule::internal::{carboncall, funccall, nodewalk};

/// Migrates `time()` calls to Carbon.
pub struct TimeFuncCallToCarbon;

impl Rule for TimeFuncCallToCarbon {
    fn name(&self) -> &'static str {
        "time-func-call-to-carbon"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        nodewalk::replace(root, &mut |node| {
            let trivia = nodewalk::leading_token(node).and_then(|leading| leading.free_floating);
            if funccall::named(node, "time", 0).is_some() {
                changed = true;
                return Some(timestamp(arena, trivia));
            }
            if is_first_class_time(node) {
                changed = true;
                return Some(arrow_function(arena, trivia));
            }
            None
        });
        changed
    }
}

fn timestamp<'a>(arena: &'a Arena, trivia: Trivia<'a>) -> Node<'a> {
    let now = carboncall::static_call_with_trivia(arena, carboncall::CARBON, "now", trivia, Vec::new());
    carboncall::method_call(arena, now, "getTimestamp", Vec::new())
}

fn is_first_class_time(node: &Node<'_>) -> bool {
    let Node::ExprFunctionCall(call) = node else {
        return false;
    };
    let Some([Node::Argument(argument)]) = call.args.as_deref() else {
        return false;
    };
    funccall::single_name_part(call.function.as_ref()).is_some_and(|part| text(part.value).eq_ignore_ascii_case("time"))
        && argument.variadic_tkn.is_some()
        && argument.expr.is_none()
}

/// Builds `(static fn() => <timestamp>)`, bracketed as Rector prints it.
fn arrow_function<'a>(arena: &'a Arena, trivia: Trivia<'a>) -> Node<'a> {
    let space = || tokens::whitespace(arena, " ");
    ExprBrackets {
        open_parenthesis_tkn: Some(tokens::with_trivia(arena, tokens::char_token(arena, b'('), trivia)),
        expr: Some(
            ExprArrowFunction {
                static_tkn: Some(tokens::token(arena, TokenId::T_STATIC, "static")),
                fn_tkn: Some(tokens::with_trivia(
                    arena,
                    tokens::token(arena, TokenId::T_FN, "fn"),
                    space(),
                )),
                open_parenthesis_tkn: Some(tokens::char_token(arena, b'(')),
                close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
                double_arrow_tkn: Some(tokens::with_trivia(
                    arena,
                    tokens::token(arena, TokenId::T_DOUBLE_ARROW, "=>"),
                    space(),
                )),
                expr: Some(timestamp(arena, space())),
                ..Default::default()
            }
            .node(arena),
        ),
        close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
        ..Default::default()
    }
    .node(arena)
}

#[cfg(test)]
mod tests {
    use super::TimeFuncCallToCarbon;
    use rustor_base::testing::assert_rule;

    fn assert(source: &str, expected: &str) {
        assert_rule(&TimeFuncCallToCarbon, source, expected);
    }

    #[test]
    fn replaces_a_time_call() {
        assert(
            r"<?php class SomeClass { public function run() { $time = time(); } }",
            r"<?php class SomeClass { public function run() { $time = \Carbon\Carbon::now()->getTimestamp(); } }",
        );
    }

    #[test]
    fn replaces_a_root_qualified_call_in_any_case() {
        assert(
            r"<?php $time = \TIME();",
            r"<?php $time = \Carbon\Carbon::now()->getTimestamp();",
        );
    }

    #[test]
    fn turns_a_first_class_callable_into_an_arrow_function() {
        assert(
            r"<?php $time = time(...);",
            r"<?php $time = (static fn() => \Carbon\Carbon::now()->getTimestamp());",
        );
    }

    #[test]
    fn keeps_a_call_with_arguments() {
        assert(r"<?php $time = time($value);", r"<?php $time = time($value);");
    }

    #[test]
    fn keeps_a_namespaced_function() {
        assert(r"<?php $time = Clock\time();", r"<?php $time = Clock\time();");
    }

    #[test]
    fn keeps_a_method_named_time() {
        assert(r"<?php $time = $clock->time();", r"<?php $time = $clock->time();");
    }
}
