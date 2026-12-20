//! Changes an array_filter() callback returning the `int|false` of preg_match() to return a bool, by comparing it
//! with 1. The callback is an arrow function, or a closure of a single return. A declared return type becomes `bool`.

use php_parser::ast::{Arena, ExprBinaryIdentical, ExprFunctionCall, IntoNode, Node, ScalarLnumber};
use php_parser::token::TokenId;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::is_first_class_callable;
use rustor_base::rule::internal::funccall::single_name_part;
use rustor_base::rule::internal::methodreturn::type_identifier;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::tokens;

/// Compares preg_match() in an array_filter() callback with 1.
pub struct ArrayFilterPregMatchToBool;

impl Rule for ArrayFilterPregMatchToBool {
    fn name(&self) -> &'static str {
        "array-filter-preg-match-to-bool"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::ExprFunctionCall(call) = node
                && is_call_of(call, "array_filter")
                && let Some(callback) = callback_mut(call)
            {
                changed |= return_bool(context.arena, callback);
            }
            true
        });
        changed
    }
}

fn is_call_of(call: &ExprFunctionCall<'_>, name: &str) -> bool {
    single_name_part(call.function.as_ref()).is_some_and(|part| text(part.value).eq_ignore_ascii_case(name))
        && !is_first_class_callable(call.args.as_deref().unwrap_or_default())
}

/// The second argument, or the one named `callback`.
fn callback_mut<'t, 'a>(call: &'t mut ExprFunctionCall<'a>) -> Option<&'t mut Node<'a>> {
    for (position, argument) in call.args.as_mut()?.iter_mut().enumerate() {
        let Node::Argument(argument) = argument else {
            return None;
        };
        if argument.variadic_tkn.is_some() {
            return None;
        }
        let is_callback = match &argument.name {
            Some(name) => identifier_name(Some(name)) == Some("callback"),
            None => position == 1,
        };
        if is_callback {
            return argument.expr.as_mut();
        }
    }
    None
}

fn return_bool<'a>(arena: &'a Arena, callback: &mut Node<'a>) -> bool {
    let (returned, return_type) = match callback {
        Node::ExprArrowFunction(arrow) => (&mut arrow.expr, &mut arrow.return_type),
        Node::ExprClosure(closure) => {
            let Some([Node::StmtReturn(statement)]) = closure.stmts.as_deref_mut() else {
                return false;
            };
            (&mut statement.expr, &mut closure.return_type)
        }
        _ => return false,
    };
    if !matches!(returned, Some(Node::ExprFunctionCall(call)) if is_call_of(call, "preg_match")) {
        return false;
    }
    *returned = returned.take().map(|matched| identical_to_one(arena, matched));
    if return_type.is_some() {
        *return_type = Some(type_identifier(arena, "bool"));
    }
    true
}

fn identical_to_one<'a>(arena: &'a Arena, left: Node<'a>) -> Node<'a> {
    let space = tokens::whitespace(arena, " ");
    let one = tokens::with_trivia(arena, tokens::token(arena, TokenId::T_LNUMBER, "1"), space);
    ExprBinaryIdentical {
        left: Some(left),
        op_tkn: Some(tokens::with_trivia(
            arena,
            tokens::token(arena, TokenId::T_IS_IDENTICAL, "==="),
            space,
        )),
        right: Some(
            ScalarLnumber {
                number_tkn: Some(one),
                value: one.value,
                ..Default::default()
            }
            .node(arena),
        ),
        ..Default::default()
    }
    .node(arena)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn compares_with_one() {
        let cases = [
            (
                "fn (string $name) => preg_match('#^a#', $name)",
                "fn (string $name) => preg_match('#^a#', $name) === 1",
            ),
            (
                "static fn (string $name): int|false => \\preg_match('#^a#', $name)",
                "static fn (string $name): bool => \\preg_match('#^a#', $name) === 1",
            ),
            (
                "function (string $name): int {\n    return preg_match('#^a#', $name);\n}, ARRAY_FILTER_USE_KEY",
                "function (string $name): bool {\n    return preg_match('#^a#', $name) === 1;\n}, ARRAY_FILTER_USE_KEY",
            ),
        ];
        for (source, expected) in cases {
            assert_rule(
                &ArrayFilterPregMatchToBool,
                &format!("<?php\narray_filter($names, {source});"),
                &format!("<?php\narray_filter($names, {expected});"),
            );
        }
        assert_rule(
            &ArrayFilterPregMatchToBool,
            "<?php\narray_filter(callback: fn ($name) => preg_match('#^a#', $name), array: $names);",
            "<?php\narray_filter(callback: fn ($name) => preg_match('#^a#', $name) === 1, array: $names);",
        );
    }

    #[test]
    fn keeps_other_callbacks() {
        for source in [
            "array_filter($names, fn (string $name): bool => preg_match('#^a#', $name) === 1);",
            "array_map(fn (string $name): int|false => preg_match('#^a#', $name), $names);",
            "array_filter($names, fn (string $name): int|false => preg_match_all('#a#', $name));",
            "array_filter($names, function ($name) {\n    if ($name === '') {\n        return 0;\n    }\n\n    return preg_match('#^a#', $name);\n});",
            "array_filter($names, fn () => preg_match(...));",
        ] {
            let source = format!("<?php\n{source}");
            assert_rule(&ArrayFilterPregMatchToBool, &source, &source);
        }
    }
}
