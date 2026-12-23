//! Rewrites `new (expr)` and `instanceof (expr)`, which PHP 8.0 added, into
//! forms older versions parse - port of Rector's
//! DowngradeArbitraryExpressionsSupportRector.
//!
//! A variable, array or property read only loses its parentheses; any other
//! expression moves into a `$className` variable assigned on the line before.
//! Unlike Rector, an expression that only runs conditionally, or after a side
//! effect it would now precede, is not moved.

use std::collections::HashSet;

use php_parser::ast::{Arena, Node};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::{self, node_id};
use rustor_base::rule::internal::nodewalk::{
    clone, expression_statements, inspect, inspect_mut, leading_token, rewrite_statements, set_leading_trivia,
};
use rustor_base::rule::internal::sideeffect;
use rustor_base::rule::internal::snippet::parse_expression;
use rustor_base::rule::internal::tokens;

/// Takes the parentheses off an arbitrary `new` or `instanceof` class.
pub struct DowngradeArbitraryExpressionsSupport;

impl Rule for DowngradeArbitraryExpressionsSupport {
    fn name(&self) -> &'static str {
        "downgrade-arbitrary-expressions-support"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["new", "instanceof"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut taken = downgrade::variable_names(root);
        let mut changed = false;
        rewrite_statements(root, &mut |statements| {
            let mut index = 0;
            while index < statements.len() {
                let statement = &mut statements[index];
                let Some(hoisted) = refactor(arena, statement, &mut taken, &mut changed) else {
                    index += 1;
                    continue;
                };
                let Node::StmtExpression(typed) = &*statement else {
                    index += 1;
                    continue;
                };
                let Some(expr) = typed.expr.as_ref().map(|expr| clone(arena, expr)) else {
                    index += 1;
                    continue;
                };
                let replacements = expression_statements(arena, vec![hoisted, expr], statement);
                let count = replacements.len();
                statements.remove(index);
                for (offset, replacement) in replacements.into_iter().enumerate() {
                    statements.insert(index + offset, replacement);
                }
                index += count;
            }
        });
        changed
    }
}

/// Rewrites an expression statement in place and returns an expression to
/// run in a statement before it, if any. Sets changed when it rewrote a class.
fn refactor<'a>(
    arena: &'a Arena,
    statement: &mut Node<'a>,
    taken: &mut HashSet<String>,
    changed: &mut bool,
) -> Option<Node<'a>> {
    let Node::StmtExpression(statement) = statement else {
        return None;
    };
    let expr = statement.expr.as_mut()?;
    let root_id = node_id(expr);
    let conditional = conditional_nodes(expr);
    let mut has_assigns = false;
    let mut first_instanceof = None;
    visit_outside_closures(expr, &mut |node| match node {
        Node::ExprAssign(_) => has_assigns = true,
        Node::ExprInstanceOf(_) => {
            first_instanceof.get_or_insert(node_id(node));
        }
        _ => {}
    });

    let mut hoisted = None;
    let mut done = false;
    inspect_mut(expr, &mut |node| {
        if done || matches!(node, Node::ExprClosure(_) | Node::ExprArrowFunction(_)) {
            return false;
        }
        let id = node_id(node);
        if has_assigns {
            let Node::ExprAssign(assign) = node else {
                return true;
            };
            let Some(owner) = assign.expr.as_mut() else {
                return true;
            };
            let Some(class) = class_slot(owner) else {
                return true;
            };
            // an impure class expression may move only ahead of nothing else
            let first = id == root_id && assign.var.as_ref().is_some_and(is_plain_target);
            let unsafe_move = conditional.contains(&id) || (!first && !sideeffect::free(class_expr(class)));
            if let Some(Some(expression)) = rewrite_class(arena, owner, unsafe_move, taken, changed) {
                hoisted = Some(expression);
                done = true;
            }
            return !done;
        }
        if first_instanceof != Some(id) {
            return true;
        }
        let Node::ExprInstanceOf(instanceof) = &*node else {
            return true;
        };
        let Some(class) = instanceof.class.as_ref() else {
            return true;
        };
        let unsafe_move = conditional.contains(&id) || !sideeffect::free(class_expr(class));
        hoisted = rewrite_class(arena, node, unsafe_move, taken, changed).flatten();
        done = true;
        false
    });
    hoisted
}

/// Calls visit for every node of the expression outside closures and arrow
/// functions.
fn visit_outside_closures<'a>(expr: &Node<'a>, visit: &mut dyn FnMut(&Node<'a>)) {
    inspect(expr, &mut |node| {
        visit(node);
        !matches!(node, Node::ExprClosure(_) | Node::ExprArrowFunction(_))
    });
}

/// The class of a `new` or `instanceof`.
fn class_slot<'t, 'a>(node: &'t Node<'a>) -> Option<&'t Node<'a>> {
    match node {
        Node::ExprNew(typed) => typed.class.as_ref(),
        Node::ExprInstanceOf(typed) => typed.class.as_ref(),
        _ => None,
    }
}

fn class_slot_mut<'t, 'a>(node: &'t mut Node<'a>) -> Option<&'t mut Option<Node<'a>>> {
    match node {
        Node::ExprNew(typed) => Some(&mut typed.class),
        Node::ExprInstanceOf(typed) => Some(&mut typed.class),
        _ => None,
    }
}

/// Rewrites the parenthesized class of a `new` or `instanceof`: none when it
/// did not, else the expression to hoist, if any. An expression that would
/// need hoisting is left alone when unsafe. Sets changed once it takes the class out.
fn rewrite_class<'a>(
    arena: &'a Arena,
    owner: &mut Node<'a>,
    unsafe_move: bool,
    taken: &mut HashSet<String>,
    changed: &mut bool,
) -> Option<Option<Node<'a>>> {
    let slot = class_slot_mut(owner)?;
    let class = slot.as_ref()?;
    if !matches!(class, Node::ExprBrackets(_)) {
        return None;
    }
    let inner = class_expr(class);
    let allowed = is_allowed(inner);
    if !allowed
        && (unsafe_move
            || (!matches!(inner, Node::ExprAssign(_) | Node::ExprAssignReference(_)) && is_assign_operation(inner)))
    {
        return None;
    }
    *changed = true;
    let mut inner = unwrap_brackets(slot.take()?)?;

    let mut hoisted = None;
    let mut replacement;
    if allowed {
        replacement = inner;
    } else {
        let mut expression = match &inner {
            Node::ExprAssign(assign) => {
                replacement = clone(arena, assign.var.as_ref()?);
                inner
            }
            Node::ExprAssignReference(assign) => {
                replacement = clone(arena, assign.var.as_ref()?);
                inner
            }
            _ => {
                let name = downgrade::counted_name("className", taken);
                taken.insert(name.clone());
                let Some(Node::ExprAssign(class_name_assign)) = parse_expression(arena, &format!("{name} = null"))
                else {
                    return None;
                };
                if leading_token(&inner).is_some() {
                    set_leading_trivia(arena, &mut inner, tokens::whitespace(arena, " "));
                }
                class_name_assign.expr = Some(inner);
                replacement = clone(arena, class_name_assign.var.as_ref()?);
                Node::ExprAssign(class_name_assign)
            }
        };
        if leading_token(&expression).is_some() {
            set_leading_trivia(arena, &mut expression, None);
        }
        hoisted = Some(expression);
    }
    if leading_token(&replacement).is_some() {
        set_leading_trivia(arena, &mut replacement, tokens::whitespace(arena, " "));
    }
    *class_slot_mut(owner)? = Some(replacement);
    if let Node::ExprNew(new) = owner
        && new.open_parenthesis_tkn.is_none()
    {
        new.open_parenthesis_tkn = Some(tokens::char_token(arena, b'('));
        new.close_parenthesis_tkn = Some(tokens::char_token(arena, b')'));
    }
    Some(hoisted)
}

/// Unwraps a parenthesized class expression.
fn class_expr<'t, 'a>(mut class: &'t Node<'a>) -> &'t Node<'a> {
    while let Node::ExprBrackets(brackets) = class {
        match brackets.expr.as_ref() {
            Some(expr) => class = expr,
            None => break,
        }
    }
    class
}

fn unwrap_brackets(mut class: Node<'_>) -> Option<Node<'_>> {
    while let Node::ExprBrackets(brackets) = class {
        class = brackets.expr.take()?;
    }
    Some(class)
}

/// Whether older PHP takes the expression as a class name without
/// parentheses.
fn is_allowed(expr: &Node<'_>) -> bool {
    matches!(
        expr,
        Node::ExprVariable(_)
            | Node::ExprArrayDimFetch(_)
            | Node::ExprPropertyFetch(_)
            | Node::ExprStaticPropertyFetch(_)
    )
}

fn is_assign_operation(expr: &Node<'_>) -> bool {
    matches!(
        expr,
        Node::ExprAssignCoalesce(_)
            | Node::ExprAssignConcat(_)
            | Node::ExprAssignPlus(_)
            | Node::ExprAssignMinus(_)
            | Node::ExprAssignMul(_)
            | Node::ExprAssignDiv(_)
            | Node::ExprAssignMod(_)
            | Node::ExprAssignPow(_)
            | Node::ExprAssignBitwiseAnd(_)
            | Node::ExprAssignBitwiseOr(_)
            | Node::ExprAssignBitwiseXor(_)
            | Node::ExprAssignShiftLeft(_)
            | Node::ExprAssignShiftRight(_)
    )
}

/// Whether evaluating the expression has no side effect, so a hoisted class
/// expression may run before it.
fn is_plain_target(expr: &Node<'_>) -> bool {
    match expr {
        Node::ExprVariable(variable) => matches!(variable.name, Some(Node::Identifier(_))),
        Node::ExprPropertyFetch(fetch) => {
            matches!(fetch.prop, Some(Node::Identifier(_))) && fetch.var.as_ref().is_some_and(is_plain_target)
        }
        _ => false,
    }
}

/// The nodes, by [`node_id`], that run only on some evaluations of the
/// expression: everything behind a short-circuit operator, a ternary or match.
fn conditional_nodes(expr: &Node<'_>) -> HashSet<usize> {
    let mut conditional = HashSet::new();
    let mut mark_all = |node: Option<&Node<'_>>| {
        if let Some(node) = node {
            inspect(node, &mut |child| {
                conditional.insert(node_id(child));
                true
            });
        }
    };
    inspect(expr, &mut |node| {
        match node {
            Node::ExprBinaryBooleanAnd(typed) => mark_all(typed.right.as_ref()),
            Node::ExprBinaryBooleanOr(typed) => mark_all(typed.right.as_ref()),
            Node::ExprBinaryLogicalAnd(typed) => mark_all(typed.right.as_ref()),
            Node::ExprBinaryLogicalOr(typed) => mark_all(typed.right.as_ref()),
            Node::ExprBinaryCoalesce(typed) => mark_all(typed.right.as_ref()),
            Node::ExprAssignCoalesce(typed) => mark_all(typed.expr.as_ref()),
            Node::ExprTernary(typed) => {
                mark_all(typed.if_true.as_ref());
                mark_all(typed.if_false.as_ref());
            }
            Node::ExprMatch(_) => mark_all(Some(node)),
            _ => {}
        }
        true
    });
    conditional
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeArbitraryExpressionsSupport;
    use rustor_base::testing::assert_rule_as;

    #[test]
    fn applies() {
        let cases = [
            // new with expression
            (
                r#"<?php

function getObjectClassName() {
    return \stdClass::class;
}
$object = new (getObjectClassName());
$other = new (getObjectClassName())('stdClass');"#,
                r#"<?php

function getObjectClassName() {
    return \stdClass::class;
}
$className = getObjectClassName();
$object = new $className();
$className2 = getObjectClassName();
$other = new $className2('stdClass');"#,
            ),
            // variable and assignment
            (
                r#"<?php

$className = \stdClass::class;
$object = new ( $className );
$second = new ($assignHere = \stdClass::class);"#,
                r#"<?php

$className = \stdClass::class;
$object = new $className();
$assignHere = \stdClass::class;
$second = new $assignHere();"#,
            ),
            // instanceof expression
            (
                r#"<?php

$justInstanceof = new \stdClass();
var_dump($justInstanceof instanceof (\stdClass::class));"#,
                r#"<?php

$justInstanceof = new \stdClass();
$className = \stdClass::class;
var_dump($justInstanceof instanceof $className);"#,
            ),
            // skip conditional and plain class names
            (
                r#"<?php

$object = $ready && $x instanceof (getName());
$plain = new \stdClass();
var_dump($object instanceof $someClass);"#,
                r#"<?php

$object = $ready && $x instanceof (getName());
$plain = new \stdClass();
var_dump($object instanceof $someClass);"#,
            ),
        ];
        for (source, expected) in cases {
            assert_rule_as(
                &DowngradeArbitraryExpressionsSupport,
                Version::new(8, 4),
                source,
                expected,
            );
        }
    }
}
