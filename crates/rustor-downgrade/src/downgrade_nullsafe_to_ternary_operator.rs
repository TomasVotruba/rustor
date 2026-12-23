//! Replaces the nullsafe operator `?->`, which PHP 8.0 added, with a ternary on an assigned variable.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use php_parser::ast::{Arena, ExprMethodCall, ExprPropertyFetch, ExprVariable, IntoNode, Node};
use php_parser::token::TokenId;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::node_id;
use rustor_base::rule::internal::nodewalk::{leading_token, replace_with_parent, set_leading_trivia};
use rustor_base::rule::internal::precedence;
use rustor_base::rule::internal::snippet::parse_expression;
use rustor_base::rule::internal::tokens;

/// Converts nullsafe chains into ternaries.
#[derive(Default)]
pub struct DowngradeNullsafeToTernaryOperator;

impl Rule for DowngradeNullsafeToTernaryOperator {
    fn name(&self) -> &'static str {
        "downgrade-nullsafe-to-ternary-operator"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["?->"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let counter = Cell::new(0);
        // whether each picked chain top needs brackets, by node id
        let picked = RefCell::new(HashMap::new());
        let mut changed = false;
        replace_with_parent(
            root,
            &mut |child, parent| {
                if !is_link(child) || is_link_of(parent, child) || is_guarded_context(parent, child) {
                    return false;
                }
                if nullsafe_depth(child).is_none() {
                    return false;
                }
                picked
                    .borrow_mut()
                    .insert(node_id(child), precedence::needs_brackets(parent, precedence::TERNARY));
                true
            },
            &mut |node| {
                let bracketed = picked.borrow_mut().remove(&node_id(node))?;
                let top = std::mem::replace(node, ExprVariable::default().node(arena));
                match convert(arena, top, &counter) {
                    Ok(ternary) if bracketed => {
                        changed = true;
                        Some(precedence::wrap(arena, ternary))
                    }
                    Ok(ternary) => {
                        changed = true;
                        Some(ternary)
                    }
                    Err(top) => {
                        *node = top;
                        None
                    }
                }
            },
        );
        changed
    }
}

/// Rewrites the chain topped by top around its topmost nullsafe link, converting the receiver below it the same
/// way. Gives the chain back when it holds no nullsafe link.
fn convert<'a>(arena: &'a Arena, mut top: Node<'a>, counter: &Cell<usize>) -> Result<Node<'a>, Node<'a>> {
    let Some(depth) = nullsafe_depth(&top) else {
        return Err(top);
    };
    let number = counter.get() + 1;
    let name = format!("$nullsafeVariable{number}");
    let Some(mut ternary) = parse_expression(arena, &format!("({name} = null) ? {name} : null")) else {
        return Err(top);
    };
    counter.set(number);

    let leading_trivia = leading_token(&top).and_then(|leading| leading.free_floating);
    if leading_token(&top).is_some() {
        set_leading_trivia(arena, &mut top, None);
    }

    let mut nullsafe = if depth == 0 {
        None
    } else {
        link_at(&mut top, depth - 1)
            .and_then(link_var_mut)
            .and_then(Option::take)
    };
    let nullsafe_node = match nullsafe.as_mut() {
        Some(node) => node,
        None => &mut top,
    };
    let receiver = link_var_mut(nullsafe_node).and_then(Option::take);
    let mut receiver = receiver.map(|receiver| match convert(arena, receiver, counter) {
        Ok(converted) => converted,
        Err(receiver) => receiver,
    });
    if let Some(receiver) = receiver.as_mut()
        && leading_token(receiver).is_some()
    {
        set_leading_trivia(arena, receiver, tokens::whitespace(arena, " "));
    }

    let Node::ExprTernary(typed) = &mut ternary else {
        return Err(top);
    };
    if let Some(Node::ExprBrackets(brackets)) = typed.cond.as_mut()
        && let Some(Node::ExprAssign(assign)) = brackets.expr.as_mut()
    {
        assign.expr = receiver;
    }
    let variable = typed.if_true.take();
    let mut if_true = match nullsafe {
        None => plain_link(arena, top, variable),
        Some(nullsafe) => {
            let plain = plain_link(arena, nullsafe, variable);
            if let Some(slot) = link_at(&mut top, depth - 1).and_then(link_var_mut) {
                *slot = Some(plain);
            }
            top
        }
    };
    if leading_token(&if_true).is_some() {
        set_leading_trivia(arena, &mut if_true, tokens::whitespace(arena, " "));
    }
    typed.if_true = Some(if_true);
    if leading_token(&ternary).is_some() {
        set_leading_trivia(arena, &mut ternary, leading_trivia);
    }
    Ok(ternary)
}

/// How many plain links sit above the topmost nullsafe link of the chain, none when the chain has no nullsafe
/// link.
fn nullsafe_depth(top: &Node<'_>) -> Option<usize> {
    let mut node = Some(top);
    let mut depth = 0;
    while let Some(link) = node.filter(|node| is_link(node)) {
        if is_nullsafe(link) {
            return Some(depth);
        }
        depth += 1;
        node = link_var(link);
    }
    None
}

/// The link the given number of steps down the chain.
fn link_at<'t, 'a>(top: &'t mut Node<'a>, depth: usize) -> Option<&'t mut Node<'a>> {
    let mut node = top;
    for _ in 0..depth {
        node = link_var_mut(node)?.as_mut()?;
    }
    Some(node)
}

fn is_link(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::ExprMethodCall(_)
            | Node::ExprPropertyFetch(_)
            | Node::ExprNullsafeMethodCall(_)
            | Node::ExprNullsafePropertyFetch(_)
    )
}

fn is_nullsafe(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::ExprNullsafeMethodCall(_) | Node::ExprNullsafePropertyFetch(_)
    )
}

fn link_var<'t, 'a>(node: &'t Node<'a>) -> Option<&'t Node<'a>> {
    match node {
        Node::ExprMethodCall(link) => link.var.as_ref(),
        Node::ExprPropertyFetch(link) => link.var.as_ref(),
        Node::ExprNullsafeMethodCall(link) => link.var.as_ref(),
        Node::ExprNullsafePropertyFetch(link) => link.var.as_ref(),
        _ => None,
    }
}

fn link_var_mut<'t, 'a>(node: &'t mut Node<'a>) -> Option<&'t mut Option<Node<'a>>> {
    match node {
        Node::ExprMethodCall(link) => Some(&mut link.var),
        Node::ExprPropertyFetch(link) => Some(&mut link.var),
        Node::ExprNullsafeMethodCall(link) => Some(&mut link.var),
        Node::ExprNullsafePropertyFetch(link) => Some(&mut link.var),
        _ => None,
    }
}

/// Whether node is the object a chain link reads from, so it is not the top of its chain.
fn is_link_of(parent: &Node<'_>, node: &Node<'_>) -> bool {
    is_link(parent) && link_var(parent).is_some_and(|var| node_id(var) == node_id(node))
}

/// Whether node sits where only a variable may stand: `isset()`, `empty()`, `unset()` or the target of an
/// assignment.
fn is_guarded_context(parent: &Node<'_>, node: &Node<'_>) -> bool {
    match parent {
        Node::ExprIsset(_) | Node::ExprEmpty(_) | Node::StmtUnset(_) | Node::ExprAssignReference(_) => true,
        Node::ExprAssign(assign) => assign.var.as_ref().is_some_and(|var| node_id(var) == node_id(node)),
        _ => false,
    }
}

/// Turns a nullsafe link into a plain one reading from variable.
fn plain_link<'a>(arena: &'a Arena, mut nullsafe: Node<'a>, variable: Option<Node<'a>>) -> Node<'a> {
    let operator = |original: Option<&'a php_parser::token::Token<'a>>| {
        let token = tokens::token(arena, TokenId::T_OBJECT_OPERATOR, "->");
        Some(tokens::with_trivia(
            arena,
            token,
            original.and_then(|original| original.free_floating),
        ))
    };
    match &mut nullsafe {
        Node::ExprNullsafeMethodCall(link) => ExprMethodCall {
            var: variable,
            object_operator_tkn: operator(link.object_operator_tkn),
            open_curly_bracket_tkn: link.open_curly_bracket_tkn,
            method: link.method.take(),
            close_curly_bracket_tkn: link.close_curly_bracket_tkn,
            open_parenthesis_tkn: link.open_parenthesis_tkn,
            args: link.args.take(),
            separator_tkns: link.separator_tkns.take(),
            close_parenthesis_tkn: link.close_parenthesis_tkn,
            ..Default::default()
        }
        .node(arena),
        Node::ExprNullsafePropertyFetch(link) => ExprPropertyFetch {
            var: variable,
            object_operator_tkn: operator(link.object_operator_tkn),
            open_curly_bracket_tkn: link.open_curly_bracket_tkn,
            prop: link.prop.take(),
            close_curly_bracket_tkn: link.close_curly_bracket_tkn,
            ..Default::default()
        }
        .node(arena),
        _ => nullsafe,
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeNullsafeToTernaryOperator;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(
            &DowngradeNullsafeToTernaryOperator,
            Version::new(8, 4),
            source,
            expected,
        );
    }

    #[test]
    fn method_and_property_links() {
        check(
            "<?php

class Fixture
{
    public function run($booking)
    {
        // with argument
        $dateAsString = $booking->getStartDate($args1)?->asDateTimeString($arg2);

        $dateAsString = $booking->getStartDate?->asDateTimeString;
    }
}",
            "<?php

class Fixture
{
    public function run($booking)
    {
        // with argument
        $dateAsString = ($nullsafeVariable1 = $booking->getStartDate($args1)) ? $nullsafeVariable1->asDateTimeString($arg2) : null;

        $dateAsString = ($nullsafeVariable2 = $booking->getStartDate) ? $nullsafeVariable2->asDateTimeString : null;
    }
}",
        );
    }

    #[test]
    fn multiple_nullsafe_links() {
        check(
            "<?php

$result = $object->multiple($args1)?->call($args2)?->otherCall($args3);",
            "<?php

$result = ($nullsafeVariable1 = ($nullsafeVariable2 = $object->multiple($args1)) ? $nullsafeVariable2->call($args2) : null) ? $nullsafeVariable1->otherCall($args3) : null;",
        );
    }

    #[test]
    fn short_circuit_carries_the_whole_chain() {
        check(
            "<?php

return $this->clock?->now()->format('U.u')->value;",
            "<?php

return ($nullsafeVariable1 = $this->clock) ? $nullsafeVariable1->now()->format('U.u')->value : null;",
        );
    }

    #[test]
    fn wraps_operand_of_a_tighter_operator() {
        check(
            "<?php

echo $user?->name . '!';",
            "<?php

echo (($nullsafeVariable1 = $user) ? $nullsafeVariable1->name : null) . '!';",
        );
    }

    #[test]
    fn skip_isset_and_plain_chains() {
        let source = "<?php

isset($user?->name);
$user->name()->value;";
        check(source, source);
    }
}
