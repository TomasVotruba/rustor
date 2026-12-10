//! Finds the `$this->method()` calls an `if` condition proves truthy and its branch repeats before anything
//! else can run. PHPStan remembers the call's value until a side effect, so it types the repeat without null
//! and false.

use std::collections::HashSet;

use php_parser::ast::{ExprMethodCall, Node};
use php_parser::visitor::walk::for_each_child;

use super::callarg::is_first_class_callable;
use super::literalvalue::{self, Value};
use super::nodeutil::identifier_name;
use super::nodewalk::inspect;

/// The repeated calls, by node id, whose value the condition proved truthy.
pub fn truthy_repeated_calls(root: &Node<'_>) -> HashSet<usize> {
    let mut found = HashSet::new();
    inspect(root, &mut |node| {
        if let Node::StmtIf(if_statement) = node
            && let Some(key) = if_statement.cond.as_ref().and_then(last_conjunct).and_then(call_key)
            && let Some(first) = if_statement.stmt.as_ref().and_then(first_statement)
            && matches!(first, Node::StmtExpression(_) | Node::StmtReturn(_))
        {
            let mut ancestors = Vec::new();
            collect_repeats(first, &key, &mut ancestors, first, &mut found);
        }
        true
    });
    found
}

/// The method name, lowercased, and the literal arguments of a `$this->method(...)` call.
type CallKey = (String, Vec<Value>);

fn call_key(node: &Node<'_>) -> Option<CallKey> {
    let Node::ExprMethodCall(call) = node else {
        return None;
    };
    method_call_key(call)
}

fn method_call_key(call: &ExprMethodCall<'_>) -> Option<CallKey> {
    let Some(Node::ExprVariable(variable)) = call.var.as_ref() else {
        return None;
    };
    if identifier_name(variable.name.as_ref()) != Some("$this") {
        return None;
    }
    let method = identifier_name(call.method.as_ref())?;
    let arguments = call.args.as_deref().unwrap_or_default();
    if is_first_class_callable(arguments) {
        return None;
    }
    let mut values = Vec::new();
    for argument in arguments {
        let Node::Argument(argument) = argument else {
            return None;
        };
        if argument.name.is_some() || argument.variadic_tkn.is_some() || argument.ampersand_tkn.is_some() {
            return None;
        }
        values.push(literalvalue::from_expr(argument.expr.as_ref()?)?);
    }
    Some((method.to_lowercase(), values))
}

/// The condition part evaluated last, which holds whenever the branch runs: the condition or the last side
/// of an `&&` chain.
fn last_conjunct<'t, 'a>(condition: &'t Node<'a>) -> Option<&'t Node<'a>> {
    match condition {
        Node::ExprBrackets(brackets) => last_conjunct(brackets.expr.as_ref()?),
        Node::ExprBinaryBooleanAnd(and) => last_conjunct(and.right.as_ref()?),
        _ => Some(condition),
    }
}

fn first_statement<'t, 'a>(body: &'t Node<'a>) -> Option<&'t Node<'a>> {
    match body {
        Node::StmtStmtList(list) => list.stmts.as_deref()?.first(),
        _ => Some(body),
    }
}

/// Records the repeats of the call in statement that nothing with a side effect runs before.
fn collect_repeats<'t, 'a>(
    node: &'t Node<'a>,
    key: &CallKey,
    ancestors: &mut Vec<&'t Node<'a>>,
    statement: &'t Node<'a>,
    found: &mut HashSet<usize>,
) {
    match node {
        Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => return,
        Node::ExprMethodCall(call) if method_call_key(call).as_ref() == Some(key) => {
            if !runs_effect_before(statement, node, ancestors) {
                found.insert(node_id(node));
            }
            return;
        }
        _ => {}
    }
    ancestors.push(node);
    for_each_child(node, &mut |child| {
        collect_repeats(child, key, ancestors, statement, found)
    });
    ancestors.pop();
}

/// Whether statement holds a call, an assignment or another possible side effect that starts before the
/// repeat and is not one of its ancestors, which run after it.
fn runs_effect_before(statement: &Node<'_>, repeat: &Node<'_>, ancestors: &[&Node<'_>]) -> bool {
    let Some(start) = repeat.position().map(|position| position.start_pos) else {
        return true;
    };
    let ancestor_ids: HashSet<usize> = ancestors.iter().map(|ancestor| node_id(ancestor)).collect();
    let mut found = false;
    inspect(statement, &mut |node| {
        if node_id(node) == node_id(repeat) {
            return false;
        }
        if has_effect(node)
            && !ancestor_ids.contains(&node_id(node))
            && node.position().is_none_or(|position| position.start_pos < start)
        {
            found = true;
        }
        !found
    });
    found
}

fn has_effect(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::ExprFunctionCall(_)
            | Node::ExprMethodCall(_)
            | Node::ExprNullsafeMethodCall(_)
            | Node::ExprStaticCall(_)
            | Node::ExprNew(_)
            | Node::ExprAssign(_)
            | Node::ExprAssignReference(_)
            | Node::ExprAssignBitwiseAnd(_)
            | Node::ExprAssignBitwiseOr(_)
            | Node::ExprAssignBitwiseXor(_)
            | Node::ExprAssignCoalesce(_)
            | Node::ExprAssignConcat(_)
            | Node::ExprAssignDiv(_)
            | Node::ExprAssignMinus(_)
            | Node::ExprAssignMod(_)
            | Node::ExprAssignMul(_)
            | Node::ExprAssignPlus(_)
            | Node::ExprAssignPow(_)
            | Node::ExprAssignShiftLeft(_)
            | Node::ExprAssignShiftRight(_)
            | Node::ExprPreInc(_)
            | Node::ExprPreDec(_)
            | Node::ExprPostInc(_)
            | Node::ExprPostDec(_)
            | Node::ExprInclude(_)
            | Node::ExprEval(_)
            | Node::ExprExit(_)
            | Node::ExprPrint(_)
            | Node::ExprYield(_)
            | Node::ExprYieldFrom(_)
            | Node::ExprShellExec(_)
            | Node::ExprThrow(_)
    )
}

fn node_id(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::with_root;

    fn count(source: &str) -> usize {
        with_root(source, |_, root| truthy_repeated_calls(root).len())
    }

    #[test]
    fn finds_a_repeat_of_the_last_conjunct() {
        assert_eq!(
            count("<?php if ($a && $this->env('X')) { return (string) $this->env('X'); }"),
            1
        );
        assert_eq!(
            count("<?php if ($this->env('X')) { $b = trim((string) $this->env('X')); }"),
            1
        );
    }

    #[test]
    fn skips_other_conditions_and_later_statements() {
        assert_eq!(
            count("<?php if (!$this->env('X')) { return (string) $this->env('X'); }"),
            0
        );
        assert_eq!(
            count("<?php if ($this->env('X') && $a) { return (string) $this->env('X'); }"),
            0
        );
        assert_eq!(
            count("<?php if ($other->env('X')) { return (string) $other->env('X'); }"),
            0
        );
        assert_eq!(
            count("<?php if ($this->env($key)) { return (string) $this->env($key); }"),
            0
        );
        assert_eq!(
            count("<?php if ($this->env('X')) { $a = 1; return (string) $this->env('X'); }"),
            0
        );
        assert_eq!(
            count("<?php if ($this->env('X')) { return f(g(), $this->env('X')); }"),
            0
        );
        assert_eq!(
            count("<?php if ($this->env('X')) { return fn() => $this->env('X'); }"),
            0
        );
    }
}
