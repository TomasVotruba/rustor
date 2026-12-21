//! Replaces `current(array_keys($items))` and `reset(array_keys($items))` with
//! `array_key_first($items)`, and `end(array_keys($items))` with
//! `array_key_last($items)` (requires PHP 7.3+). On an empty array the old form
//! returns false and the new one null, so the call is rewritten only when the
//! native types prove the array holds an item: a non-empty array literal, or an
//! `array` parameter a guard has narrowed.

use std::collections::HashSet;

use php_parser::ast::{Arena, ExprFunctionCall, Node};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::arraydoc;
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::methodreturn;
use rustor_base::rule::internal::nativetype::is_int_literal;
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, leading_token, set_leading_trivia, token_comments};

type Names = HashSet<String>;

/// Replaces a pointer function over `array_keys()` with `array_key_first()`/`array_key_last()`.
#[derive(Default)]
pub struct ArrayKeysToKeyFirstLast {
    pub php_version: Option<Version>,
}

impl ArrayKeysToKeyFirstLast {
    pub fn new(php_version: Option<Version>) -> Self {
        ArrayKeysToKeyFirstLast { php_version }
    }
}

impl Rule for ArrayKeysToKeyFirstLast {
    fn name(&self) -> &'static str {
        "array-keys-to-key-first-last"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["array_keys"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 3)))
        {
            return false;
        }

        let mut rewrites = HashSet::new();
        walk(Some(root), &Names::new(), &Names::new(), &mut rewrites);
        if rewrites.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            if rewrites.contains(&address(node))
                && let Node::ExprFunctionCall(call) = node
            {
                rewrite(context.arena, call);
            }
            true
        });
        true
    }
}

/// Collects every call under node to rewrite. arrays names the variables of
/// the enclosing function natively typed `array`, non_empty those of them a
/// guard has proven to hold an item at this point.
fn walk(node: Option<&Node<'_>>, arrays: &Names, non_empty: &Names, rewrites: &mut HashSet<usize>) {
    let Some(node) = node else {
        return;
    };
    if let Node::StmtStmtList(list) = node {
        walk_statements(list.stmts.as_deref(), arrays, non_empty, rewrites);
        return;
    }
    let root = address(node);
    inspect(node, &mut |child| match child {
        Node::StmtClassMethod(method) => {
            walk(
                method.stmt.as_ref(),
                &array_params(method.params.as_deref()),
                &Names::new(),
                rewrites,
            );
            false
        }
        Node::StmtFunction(function) => {
            let arrays = array_params(function.params.as_deref());
            walk_statements(function.stmts.as_deref(), &arrays, &Names::new(), rewrites);
            false
        }
        Node::ExprClosure(closure) => {
            let arrays = array_params(closure.params.as_deref());
            walk_statements(closure.stmts.as_deref(), &arrays, &Names::new(), rewrites);
            false
        }
        Node::ExprArrowFunction(arrow) => {
            walk(
                arrow.expr.as_ref(),
                &array_params(arrow.params.as_deref()),
                &Names::new(),
                rewrites,
            );
            false
        }
        Node::StmtStmtList(list) => {
            walk_statements(list.stmts.as_deref(), arrays, non_empty, rewrites);
            false
        }
        Node::StmtIf(if_statement) => {
            walk(if_statement.cond.as_ref(), arrays, non_empty, rewrites);
            let proven = proven_non_empty(if_statement.cond.as_ref(), true, arrays);
            walk(if_statement.stmt.as_ref(), arrays, &union(non_empty, &proven), rewrites);
            for else_if in if_statement.else_if.iter().flatten() {
                walk(Some(else_if), arrays, non_empty, rewrites);
            }
            walk(if_statement.r#else.as_ref(), arrays, non_empty, rewrites);
            false
        }
        Node::StmtWhile(_) | Node::StmtDo(_) | Node::StmtFor(_) | Node::StmtForeach(_) => {
            if address(child) == root {
                return true;
            }
            // a later iteration runs after the loop body's own writes
            walk(Some(child), arrays, &without_written(non_empty, child), rewrites);
            false
        }
        Node::ExprFunctionCall(call) => {
            if is_rewritable(call, non_empty) {
                rewrites.insert(address(child));
            }
            true
        }
        _ => true,
    });
}

/// Walks a statement list in order, so an early-exit guard such as
/// `if ($items === []) { return; }` proves the array non-empty for the
/// statements after it, until one of them writes the variable.
fn walk_statements(statements: Option<&[Node<'_>]>, arrays: &Names, non_empty: &Names, rewrites: &mut HashSet<usize>) {
    let mut current = non_empty.clone();
    for statement in statements.unwrap_or_default() {
        current = without_written(&current, statement);
        walk(Some(statement), arrays, &current, rewrites);
        if let Node::StmtIf(if_statement) = statement
            && if_statement.else_if.as_deref().unwrap_or_default().is_empty()
            && if_statement.r#else.is_none()
            && always_exits(if_statement.stmt.as_ref())
        {
            current = union(&current, &proven_non_empty(if_statement.cond.as_ref(), false, arrays));
        }
    }
}

/// Names the parameters natively typed `array`; a nullable, null-defaulting
/// or variadic one is left out.
fn array_params(params: Option<&[Node<'_>]>) -> Names {
    let mut names = Names::new();
    for param in params.unwrap_or_default() {
        let Node::Parameter(param) = param else {
            continue;
        };
        if param.variadic_tkn.is_some() || !param.r#type.as_ref().is_some_and(arraydoc::is_array_type) {
            continue;
        }
        if param
            .default_value
            .as_ref()
            .is_some_and(|value| funccall::is_constant(value, "null"))
        {
            continue;
        }
        let name = arraydoc::variable_name(param.var.as_ref());
        if !name.is_empty() {
            names.insert(name.to_string());
        }
    }
    names
}

/// Names the array variables the condition proves non-empty when it evaluates to truth.
fn proven_non_empty(condition: Option<&Node<'_>>, truth: bool, arrays: &Names) -> Names {
    let mut names = Names::new();
    if let Some(condition) = condition {
        collect_non_empty(condition, truth, arrays, &mut names);
    }
    names
}

fn collect_non_empty(condition: &Node<'_>, truth: bool, arrays: &Names, names: &mut Names) {
    let mut add = |expr: Option<&Node<'_>>| {
        let name = arraydoc::variable_name(expr);
        if !name.is_empty() && arrays.contains(name) {
            names.insert(name.to_string());
        }
    };
    match condition {
        Node::ExprBrackets(brackets) => {
            if let Some(expr) = &brackets.expr {
                collect_non_empty(expr, truth, arrays, names);
            }
        }
        Node::ExprBooleanNot(not) => {
            if let Some(expr) = &not.expr {
                collect_non_empty(expr, !truth, arrays, names);
            }
        }
        Node::ExprBinaryBooleanAnd(and) if truth => collect_both(&and.left, &and.right, truth, arrays, names),
        Node::ExprBinaryLogicalAnd(and) if truth => collect_both(&and.left, &and.right, truth, arrays, names),
        Node::ExprBinaryBooleanOr(or) if !truth => collect_both(&or.left, &or.right, truth, arrays, names),
        Node::ExprBinaryLogicalOr(or) if !truth => collect_both(&or.left, &or.right, truth, arrays, names),
        Node::ExprVariable(_) if truth => add(Some(condition)),
        Node::ExprEmpty(empty) if !truth => add(empty.expr.as_ref()),
        Node::ExprBinaryIdentical(binary) if !truth => add(empty_compared_operand(&binary.left, &binary.right)),
        Node::ExprBinaryEqual(binary) if !truth => add(empty_compared_operand(&binary.left, &binary.right)),
        Node::ExprBinaryNotIdentical(binary) if truth => add(empty_compared_operand(&binary.left, &binary.right)),
        Node::ExprBinaryNotEqual(binary) if truth => add(empty_compared_operand(&binary.left, &binary.right)),
        // count($items) > 0
        Node::ExprBinaryGreater(binary) if truth && is_int(&binary.right, "0") => add(counted_variable(&binary.left)),
        // count($items) >= 1
        Node::ExprBinaryGreaterOrEqual(binary) if truth && is_int(&binary.right, "1") => {
            add(counted_variable(&binary.left))
        }
        // 0 < count($items), or a false count($items) < 1
        Node::ExprBinarySmaller(binary) => {
            if truth && is_int(&binary.left, "0") {
                add(counted_variable(&binary.right));
            }
            if !truth && is_int(&binary.right, "1") {
                add(counted_variable(&binary.left));
            }
        }
        _ => {}
    }
}

fn collect_both<'a>(left: &Option<Node<'a>>, right: &Option<Node<'a>>, truth: bool, arrays: &Names, names: &mut Names) {
    for side in [left, right].into_iter().flatten() {
        collect_non_empty(side, truth, arrays, names);
    }
}

fn is_int(expr: &Option<Node<'_>>, value: &str) -> bool {
    expr.as_ref().is_some_and(|expr| is_int_literal(expr, value))
}

/// The variable compared against an empty array or a zero `count()`, as in
/// `$items === []` or `count($items) === 0`.
fn empty_compared_operand<'t, 'a>(left: &'t Option<Node<'a>>, right: &'t Option<Node<'a>>) -> Option<&'t Node<'a>> {
    let (left, right) = (left.as_ref()?, right.as_ref()?);
    for (operand, other) in [(left, right), (right, left)] {
        if is_empty_array(other) {
            return Some(operand);
        }
        if is_int_literal(other, "0")
            && let Some(counted) = counted_variable_of(operand)
        {
            return Some(counted);
        }
    }
    None
}

fn is_empty_array(expr: &Node<'_>) -> bool {
    let Node::ExprArray(array) = expr else {
        return false;
    };
    !array
        .items
        .iter()
        .flatten()
        .any(|item| matches!(item, Node::ExprArrayItem(item) if item.val.is_some()))
}

fn counted_variable<'t, 'a>(expr: &'t Option<Node<'a>>) -> Option<&'t Node<'a>> {
    counted_variable_of(expr.as_ref()?)
}

/// The argument of `count($items)`.
fn counted_variable_of<'t, 'a>(expr: &'t Node<'a>) -> Option<&'t Node<'a>> {
    first_argument(funccall::named(expr, "count", 1)?)
}

fn first_argument<'t, 'a>(call: &'t ExprFunctionCall<'a>) -> Option<&'t Node<'a>> {
    match call.args.as_deref()?.first()? {
        Node::Argument(argument) => argument.expr.as_ref(),
        _ => None,
    }
}

/// Whether a guard body ends by leaving the statement list.
fn always_exits(body: Option<&Node<'_>>) -> bool {
    let Some(mut last) = body else {
        return false;
    };
    if let Node::StmtStmtList(list) = last {
        let Some(statement) = list.stmts.as_deref().unwrap_or_default().last() else {
            return false;
        };
        last = statement;
    }
    match last {
        Node::StmtReturn(_) | Node::StmtThrow(_) | Node::StmtContinue(_) | Node::StmtBreak(_) => true,
        Node::StmtExpression(statement) => matches!(statement.expr, Some(Node::ExprThrow(_) | Node::ExprExit(_))),
        _ => false,
    }
}

/// Drops the variables the node may empty: any write, an unset of one of its
/// items, or a hand-over to a call that may take it by reference.
fn without_written(non_empty: &Names, node: &Node<'_>) -> Names {
    non_empty
        .iter()
        .filter(|name| !methodreturn::is_written(node, name) && !emptied_in_place(node, name))
        .cloned()
        .collect()
}

fn emptied_in_place(node: &Node<'_>, name: &str) -> bool {
    let mut found = false;
    inspect(node, &mut |child| {
        match child {
            Node::StmtUnset(unset) => {
                for variable in unset.vars.iter().flatten() {
                    if let Node::ExprArrayDimFetch(dim_fetch) = variable
                        && arraydoc::variable_name(dim_fetch.var.as_ref()) == name
                    {
                        found = true;
                    }
                }
            }
            Node::ExprFunctionCall(call) => {
                if funccall::named(child, "array_keys", 1).is_some() || funccall::named(child, "count", 1).is_some() {
                    return true;
                }
                found = found || passes_variable(call.args.as_deref(), name);
            }
            Node::ExprMethodCall(call) => found = found || passes_variable(call.args.as_deref(), name),
            Node::ExprNullsafeMethodCall(call) => found = found || passes_variable(call.args.as_deref(), name),
            Node::ExprStaticCall(call) => found = found || passes_variable(call.args.as_deref(), name),
            Node::ExprNew(new) => found = found || passes_variable(new.args.as_deref(), name),
            _ => {}
        }
        !found
    });
    found
}

fn passes_variable(args: Option<&[Node<'_>]>, name: &str) -> bool {
    args.unwrap_or_default()
        .iter()
        .any(|argument| matches!(argument, Node::Argument(argument) if arraydoc::variable_name(argument.expr.as_ref()) == name))
}

fn union(left: &Names, right: &Names) -> Names {
    left.union(right).cloned().collect()
}

/// Whether an expression natively holds at least one item: a non-empty array
/// literal, or an array variable a guard has proven non-empty.
fn is_non_empty(expr: &Node<'_>, non_empty: &Names) -> bool {
    match expr {
        Node::ExprVariable(_) => {
            let name = arraydoc::variable_name(Some(expr));
            !name.is_empty() && non_empty.contains(name)
        }
        Node::ExprArray(array) => {
            array.items.iter().flatten().any(
                |item| matches!(item, Node::ExprArrayItem(item) if item.val.is_some() && item.ellipsis_tkn.is_none()),
            )
        }
        _ => false,
    }
}

/// The function a pointer function over `array_keys()` becomes.
fn new_name(name: &str) -> Option<&'static str> {
    match name.to_ascii_lowercase().as_str() {
        "current" | "reset" => Some("array_key_first"),
        "end" => Some("array_key_last"),
        _ => None,
    }
}

/// The `array_keys($items)` call a pointer function wraps.
fn array_keys_argument<'t, 'a>(call: &'t ExprFunctionCall<'a>) -> Option<&'t ExprFunctionCall<'a>> {
    let Some([Node::Argument(argument)]) = call.args.as_deref() else {
        return None;
    };
    funccall::named(argument.expr.as_ref()?, "array_keys", 1)
}

fn is_rewritable(call: &ExprFunctionCall<'_>, non_empty: &Names) -> bool {
    if call.args.as_deref().unwrap_or_default().len() != 1 {
        return false;
    }
    let Some(part) = funccall::single_name_part(call.function.as_ref()) else {
        return false;
    };
    if new_name(text(part.value)).is_none() {
        return false;
    }
    let Some(Node::Argument(argument)) = call.args.as_deref().and_then(<[_]>::first) else {
        return false;
    };
    if argument.name.is_some() || argument.variadic_tkn.is_some() {
        return false;
    }
    // array_keys() with a search value returns only the matching keys
    let Some(array_keys) = array_keys_argument(call) else {
        return false;
    };
    if !first_argument(array_keys).is_some_and(|items| is_non_empty(items, non_empty)) {
        return false;
    }
    let leading = argument.expr.as_ref().and_then(leading_token);
    token_comments(leading).is_empty()
        && token_comments(array_keys.open_parenthesis_tkn).is_empty()
        && token_comments(array_keys.close_parenthesis_tkn).is_empty()
}

/// Turns `current(array_keys($items))` into `array_key_first($items)` in
/// place, reusing the outer call so its position and parentheses stay.
fn rewrite<'a>(arena: &'a Arena, call: &mut ExprFunctionCall<'a>) {
    let Some(name) = funccall::single_name_part(call.function.as_ref()).and_then(|part| new_name(text(part.value)))
    else {
        return;
    };
    let Some(Node::Argument(argument)) = call.args.as_mut().and_then(|args| args.first_mut()) else {
        return;
    };
    let Some(Node::ExprFunctionCall(array_keys)) = argument.expr.as_mut() else {
        return;
    };
    let leading = array_keys
        .function
        .as_ref()
        .and_then(leading_token)
        .and_then(|token| token.free_floating);
    let args = array_keys.args.take();
    let separators = array_keys.separator_tkns.take();
    call.args = args;
    call.separator_tkns = separators;
    if let Some(first) = call.args.as_mut().and_then(|args| args.first_mut()) {
        set_leading_trivia(arena, first, leading);
    }
    funccall::rename(arena, call, name);
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn rewrites_an_array_parameter_after_an_early_return_guard() {
        assert_rule(
            &ArrayKeysToKeyFirstLast::default(),
            "<?php\nfunction run(array $items) {\n    if ($items === []) {\n        return null;\n    }\n    return [current(array_keys($items)), end(array_keys($items))];\n}",
            "<?php\nfunction run(array $items) {\n    if ($items === []) {\n        return null;\n    }\n    return [array_key_first($items), array_key_last($items)];\n}",
        );
    }

    #[test]
    fn rewrites_inside_a_non_empty_guard() {
        assert_rule(
            &ArrayKeysToKeyFirstLast::default(),
            "<?php\nfunction run(array $items) { if (count($items) > 0) { return reset(array_keys($items)); } }",
            "<?php\nfunction run(array $items) { if (count($items) > 0) { return array_key_first($items); } }",
        );
    }

    #[test]
    fn keeps_a_docblock_only_non_empty_array_parameter() {
        let source = "<?php\n/** @param non-empty-array $items */\nfunction run(array $items) { return current(array_keys($items)); }";
        assert_rule(&ArrayKeysToKeyFirstLast::default(), source, source);
    }

    #[test]
    fn keeps_an_untyped_parameter_behind_a_guard() {
        let source =
            "<?php\nfunction run($items) { if (empty($items)) { return; } return current(array_keys($items)); }";
        assert_rule(&ArrayKeysToKeyFirstLast::default(), source, source);
    }

    #[test]
    fn keeps_a_guarded_parameter_written_after_the_guard() {
        let source = "<?php\nfunction run(array $items) { if (!$items) { return; } array_pop($items); return current(array_keys($items)); }";
        assert_rule(&ArrayKeysToKeyFirstLast::default(), source, source);
    }

    #[test]
    fn rewrites_a_non_empty_array_literal() {
        assert_rule(
            &ArrayKeysToKeyFirstLast::default(),
            "<?php $key = reset(array_keys(['a' => 1]));",
            "<?php $key = array_key_first(['a' => 1]);",
        );
    }

    #[test]
    fn keeps_an_array_not_known_to_hold_an_item() {
        let source = "<?php $key = (string) current(array_keys($items));";
        assert_rule(&ArrayKeysToKeyFirstLast::default(), source, source);
    }

    #[test]
    fn keeps_a_guarded_parameter_reassigned_after_the_guard() {
        let source = "<?php\nfunction run(array $items) { if ($items === []) { return; } $items = []; return current(array_keys($items)); }";
        assert_rule(&ArrayKeysToKeyFirstLast::default(), source, source);
    }

    #[test]
    fn keeps_a_strict_comparison() {
        let source = "<?php if (current(array_keys($items)) === false) { run(); }";
        assert_rule(&ArrayKeysToKeyFirstLast::default(), source, source);
    }

    #[test]
    fn keeps_array_keys_with_a_search_value() {
        let source = "<?php $key = (string) current(array_keys([1], 'value'));";
        assert_rule(&ArrayKeysToKeyFirstLast::default(), source, source);
    }

    #[test]
    fn keeps_key_of_array_keys() {
        let source = "<?php $key = (string) key(array_keys([1]));";
        assert_rule(&ArrayKeysToKeyFirstLast::default(), source, source);
    }

    #[test]
    fn keeps_a_spread() {
        let source = "<?php $key = (string) current(...array_keys($items));";
        assert_rule(&ArrayKeysToKeyFirstLast::default(), source, source);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php $key = (string) current(array_keys($items));";
        assert_rule(&ArrayKeysToKeyFirstLast::new(Some(Version::new(7, 2))), source, source);
    }
}
