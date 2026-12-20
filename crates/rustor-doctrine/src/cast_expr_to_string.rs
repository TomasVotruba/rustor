//! Casts a Doctrine `Expr` function passed to a comparison to string, which ORM 3 requires:
//! `$expr->like($expr->lower($column), ...)` becomes `$expr->like((string) $expr->lower($column), ...)`.

use std::sync::Arc;

use php_parser::ast::{Argument, ExprCastString, ExprMethodCall, ExprVariable, IntoNode, Node};
use php_parser::token::TokenId;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::{QUERY_EXPR_CLASS, is_instance};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token, set_leading_trivia};
use rustor_base::rule::internal::scope::{Scope, walk};
use rustor_base::rule::internal::tokens;
use rustor_base::rule::internal::types::Types;

/// The Expr methods taking a string operand.
const COMPARISON_METHODS: [&str; 13] = [
    "like",
    "notLike",
    "eq",
    "neq",
    "lt",
    "lte",
    "gt",
    "gte",
    "between",
    "in",
    "notIn",
    "isMemberOf",
    "isInstanceOf",
];

/// The Expr methods returning an Expr\Func.
const FUNCTION_METHODS: [&str; 16] = [
    "lower",
    "upper",
    "length",
    "trim",
    "avg",
    "max",
    "min",
    "count",
    "countDistinct",
    "exists",
    "all",
    "some",
    "any",
    "not",
    "abs",
    "sqrt",
];

/// Casts Expr functions passed to comparisons to string.
#[derive(Default)]
pub struct CastExprToString {
    class_registry: Option<Arc<Registry>>,
}

impl CastExprToString {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        CastExprToString {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for CastExprToString {
    fn name(&self) -> &'static str {
        "doctrine-cast-expr-to-string"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut arguments = Vec::new();
        {
            let resolver = context.object_types(root, self.class_registry.as_deref());
            walk(root, &mut |node, scope| {
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                if !is_expr_call(&resolver, call, scope, &COMPARISON_METHODS) {
                    return;
                }
                let call_arguments = call.args.as_deref().unwrap_or_default();
                if !call_arguments
                    .iter()
                    .all(|argument| matches!(argument, Node::Argument(argument) if argument.expr.is_some()))
                {
                    return;
                }
                for argument in call_arguments {
                    if let Node::Argument(argument) = argument
                        && let Some(Node::ExprMethodCall(inner)) = argument.expr.as_ref()
                        && is_expr_call(&resolver, inner, scope, &FUNCTION_METHODS)
                    {
                        arguments.push(&**argument as *const Argument<'_> as usize);
                    }
                }
            });
        }
        if arguments.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            if let Node::Argument(argument) = node
                && arguments.contains(&(&**argument as *const Argument<'_> as usize))
                && let Some(expr) = argument.expr.as_mut()
            {
                let mut inner = std::mem::replace(expr, ExprVariable::default().node(arena));
                let leading = leading_token(&inner).and_then(|token| token.free_floating);
                set_leading_trivia(arena, &mut inner, tokens::whitespace(arena, " "));
                let cast_token = tokens::token(arena, TokenId::T_STRING_CAST, "(string)");
                *expr = ExprCastString {
                    cast_tkn: Some(tokens::with_trivia(arena, cast_token, leading)),
                    expr: Some(inner),
                    ..Default::default()
                }
                .node(arena);
            }
            true
        });
        true
    }
}

/// Whether the call is one of methods on a proven Expr.
fn is_expr_call<'t, 'a>(
    resolver: &Types<'_>,
    call: &ExprMethodCall<'_>,
    scope: &Scope<'t, 'a>,
    methods: &[&str],
) -> bool {
    identifier_name(call.method.as_ref()).is_some_and(|name| methods.contains(&name))
        && call
            .var
            .as_ref()
            .is_some_and(|receiver| is_instance(resolver, receiver, scope, QUERY_EXPR_CLASS))
}

#[cfg(test)]
mod tests {
    use super::CastExprToString;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&CastExprToString::new(), source, expected);
    }

    #[test]
    fn casts_expr_functions_passed_to_like() {
        check(
            r#"<?php
use Doctrine\ORM\Query\Expr;
final class ExprBuilderCall
{
    public function run()
    {
        $expr = new Expr();
        $expr->like($expr->lower('test'), $expr->lower($expr->literal('%' . 'query' . '%')));
    }
}"#,
            r#"<?php
use Doctrine\ORM\Query\Expr;
final class ExprBuilderCall
{
    public function run()
    {
        $expr = new Expr();
        $expr->like((string) $expr->lower('test'), (string) $expr->lower($expr->literal('%' . 'query' . '%')));
    }
}"#,
        );
    }

    #[test]
    fn skips_an_explicit_tostring_and_a_literal() {
        check(
            r#"<?php
use Doctrine\ORM\Query\Expr;
function run(Expr $expr)
{
    $expr->like($expr->lower('test')->__toString(), 'x');
    $expr->eq('column', $expr->literal('value'));
}"#,
            r#"<?php
use Doctrine\ORM\Query\Expr;
function run(Expr $expr)
{
    $expr->like($expr->lower('test')->__toString(), 'x');
    $expr->eq('column', $expr->literal('value'));
}"#,
        );
    }

    #[test]
    fn skips_a_receiver_not_proven_an_expr() {
        check(
            r#"<?php
function run($expr)
{
    $expr->like($expr->lower('test'), 'x');
}"#,
            r#"<?php
function run($expr)
{
    $expr->like($expr->lower('test'), 'x');
}"#,
        );
    }
}
