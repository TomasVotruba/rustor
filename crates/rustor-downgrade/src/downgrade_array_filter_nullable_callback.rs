//! Downgrades an `array_filter()` callback that may be null: PHP 8.0 treats a
//! null callback like a missing one, while older versions reject it. A literal
//! null is dropped; a variable that may hold null is swapped for the default
//! filter whenever it does.

use std::collections::HashMap;

use php_parser::ast::{Arena, Argument, ExprFunctionCall, IntoNode, Node};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::{self, Parent, node_id};
use rustor_base::rule::internal::flow::Kind;
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nativetype::Resolver;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, leading_token, set_leading_trivia};
use rustor_base::rule::internal::sideeffect;
use rustor_base::rule::internal::snippet::parse_expression;
use rustor_base::rule::internal::tokens;
use rustor_base::rule::internal::types::Types;

/// Guards the callback of `array_filter()` against null.
pub struct DowngradeArrayFilterNullableCallback;

#[derive(Clone, Copy)]
enum Change {
    DropCallback,
    GuardCallback,
}

impl Rule for DowngradeArrayFilterNullableCallback {
    fn name(&self) -> &'static str {
        "downgrade-array-filter-nullable-callback"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["array_filter"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let changes = changes(root, context);
        if changes.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            let Some(&change) = changes.get(&node_id(node)) else {
                return true;
            };
            let Node::ExprFunctionCall(call) = node else {
                return true;
            };
            match change {
                Change::DropCallback => {
                    if let Some(arguments) = call.args.as_mut() {
                        arguments.truncate(1);
                    }
                    call.separator_tkns = None;
                }
                Change::GuardCallback => guard_callback(context.arena, call),
            }
            true
        });
        true
    }
}

/// Decides, by call identity, what to do with every `array_filter()` call
/// whose callback may be null.
fn changes<'a>(root: &Node<'a>, context: &FileContext<'a>) -> HashMap<usize, Change> {
    let mut changes = HashMap::new();
    let mut resolver: Option<Resolver<'_, '_>> = None;
    let kinds = context.file_object_types(root);
    inspect(root, &mut |node| {
        let Some(call) = array_filter_call(node) else {
            return true;
        };
        let Some(callback) = argument_expr(call, 1) else {
            return true;
        };
        if funccall::is_constant(callback, "null") {
            changes.insert(node_id(node), Change::DropCallback);
            return true;
        }
        let resolver = resolver.get_or_insert_with(|| Resolver::cached(root, context));
        if !may_be_null(callback, resolver, &kinds) {
            return true;
        }
        if argument_expr(call, 2).is_some_and(|mode| !sideeffect::pure(Some(mode))) {
            return true;
        }
        changes.insert(node_id(node), Change::GuardCallback);
        true
    });
    changes
}

/// Matches `array_filter()` passed a callback, every argument plain and
/// positional.
fn array_filter_call<'t, 'a>(node: &'t Node<'a>) -> Option<&'t ExprFunctionCall<'a>> {
    funccall::named(node, "array_filter", 2).or_else(|| funccall::named(node, "array_filter", 3))
}

fn argument_expr<'t, 'a>(call: &'t ExprFunctionCall<'a>, index: usize) -> Option<&'t Node<'a>> {
    match call.args.as_deref()?.get(index)? {
        Node::Argument(argument) => argument.expr.as_ref(),
        _ => None,
    }
}

/// Whether the callback is an expression read three times without side
/// effects that nothing proves non-null: not a literal callable, a typed
/// parameter or a local seeded with one, nor a callback a ternary already
/// guards.
fn may_be_null(callback: &Node<'_>, resolver: &Resolver<'_, '_>, kinds: &Types<'_>) -> bool {
    if !sideeffect::free(callback) {
        return false;
    }
    if is_literal_callable(callback) || matches!(callback, Node::ExprConstFetch(_) | Node::ExprClassConstFetch(_)) {
        return false;
    }
    if kinds.kind(callback) != Kind::Unknown {
        return false;
    }
    !resolver.value(callback).is_some_and(is_literal_callable)
}

fn is_literal_callable(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::ScalarString(_) | Node::ExprArray(_) | Node::ExprClosure(_) | Node::ExprArrowFunction(_)
    )
}

/// Swaps a null callback for the default filter, which keeps the truthy
/// values, and its mode for one passing both value and key.
fn guard_callback<'a>(arena: &'a Arena, call: &mut ExprFunctionCall<'a>) {
    let Some(callback_source) = argument_expr(call, 1).map(downgrade::source) else {
        return;
    };
    let mode = argument_expr(call, 2).map_or_else(|| "0".to_string(), downgrade::source);
    let guard = format!("{callback_source} === null ? ");
    let Some(guarded_callback) = parse_expression(
        arena,
        &format!("{guard}fn($value, $key): bool => !empty($value) : {callback_source}"),
    ) else {
        return;
    };
    let Some(mut guarded_mode) = parse_expression(arena, &format!("{guard}ARRAY_FILTER_USE_BOTH : {mode}")) else {
        return;
    };
    let Some(arguments) = call.args.as_mut() else {
        return;
    };
    let has_mode = arguments.len() == 3;

    substitute_argument(arena, &mut arguments[1], guarded_callback);
    if has_mode {
        substitute_argument(arena, &mut arguments[2], guarded_mode);
        return;
    }
    if leading_token(&guarded_mode).is_some() {
        set_leading_trivia(arena, &mut guarded_mode, tokens::whitespace(arena, " "));
    }
    arguments.push(
        Argument {
            expr: Some(guarded_mode),
            ..Default::default()
        }
        .node(arena),
    );
    call.separator_tkns
        .get_or_insert_with(|| php_parser::ast::Vec::new_in(arena))
        .push(tokens::char_token(arena, b','));
}

/// Puts replacement in the expression slot of an argument.
fn substitute_argument<'a>(arena: &'a Arena, argument: &mut Node<'a>, replacement: Node<'a>) {
    let parent = match &*argument {
        Node::Argument(typed) => match &typed.expr {
            Some(expr) => Parent::of(argument, expr),
            None => return,
        },
        _ => return,
    };
    let Node::Argument(typed) = argument else {
        return;
    };
    let Some(replaced) = typed.expr.as_mut() else {
        return;
    };
    let substituted = downgrade::substitute(arena, replacement, replaced, parent);
    typed.expr = Some(substituted);
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeArrayFilterNullableCallback;
    use rustor_base::testing::assert_rule_as;

    #[test]
    fn applies() {
        let cases = [
            // drops a null callback
            (r#"<?php array_filter($data, null);"#, r#"<?php array_filter($data);"#),
            // guards a callback that may be null
            (
                r#"<?php function run(array $data, $callback = null) { return array_filter($data, $callback); }"#,
                r#"<?php function run(array $data, $callback = null) { return array_filter($data, $callback === null ? fn($value, $key): bool => !empty($value) : $callback, $callback === null ? ARRAY_FILTER_USE_BOTH : 0); }"#,
            ),
            // guards the mode too
            (
                r#"<?php function run(array $data, $callback = null) { return array_filter($data, $callback, ARRAY_FILTER_USE_KEY); }"#,
                r#"<?php function run(array $data, $callback = null) { return array_filter($data, $callback === null ? fn($value, $key): bool => !empty($value) : $callback, $callback === null ? ARRAY_FILTER_USE_BOTH : ARRAY_FILTER_USE_KEY); }"#,
            ),
            // skips a typed parameter
            (
                r#"<?php function run(array $data, string $filter) { return array_filter($data, $filter); }"#,
                r#"<?php function run(array $data, string $filter) { return array_filter($data, $filter); }"#,
            ),
            // skips a local holding a closure
            (
                r#"<?php function run(array $data) { $filter = fn ($k): bool => $k === 0; return array_filter($data, $filter, ARRAY_FILTER_USE_KEY); }"#,
                r#"<?php function run(array $data) { $filter = fn ($k): bool => $k === 0; return array_filter($data, $filter, ARRAY_FILTER_USE_KEY); }"#,
            ),
            // skips a literal callable
            (
                r#"<?php array_filter($data, 'strlen'); array_filter($data, [$this, 'filter']);"#,
                r#"<?php array_filter($data, 'strlen'); array_filter($data, [$this, 'filter']);"#,
            ),
            // skips a callback with side effects
            (
                r#"<?php array_filter($data, $this->getFilter());"#,
                r#"<?php array_filter($data, $this->getFilter());"#,
            ),
            // skips a guarded callback
            (
                r#"<?php array_filter($data, $callback === null ? fn($v, $k): bool => !empty($v) : $callback, $callback === null ? ARRAY_FILTER_USE_BOTH : 0);"#,
                r#"<?php array_filter($data, $callback === null ? fn($v, $k): bool => !empty($v) : $callback, $callback === null ? ARRAY_FILTER_USE_BOTH : 0);"#,
            ),
            // skips named arguments
            (
                r#"<?php array_filter(array: $data, callback: null);"#,
                r#"<?php array_filter(array: $data, callback: null);"#,
            ),
        ];
        for (source, expected) in cases {
            assert_rule_as(
                &DowngradeArrayFilterNullableCallback,
                Version::new(8, 0),
                source,
                expected,
            );
        }
    }
}
