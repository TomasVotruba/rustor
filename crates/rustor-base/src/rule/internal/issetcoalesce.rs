//! Collapses an `isset()` ternary testing one side-effect free expression and
//! returning that same expression into `??`:
//! `isset($row['name']) ? $row['name'] : 'anonymous'` becomes `$row['name'] ?? 'anonymous'`.
//! A nested isset ternary the same rule owns loses its redundant parentheses.

use php_parser::ast::{Arena, ExprBinaryCoalesce, IntoNode, Node};
use php_parser::token::TokenId;

use super::nodeutil::text;
use super::{nodewalk, sideeffect, tokens};

/// The coalescing expression an `isset()` ternary collapses to, or none for any
/// other node or for a tested expression accept rejects.
pub fn convert<'a>(arena: &'a Arena, node: &mut Node<'a>, accept: &dyn Fn(&Node<'_>) -> bool) -> Option<Node<'a>> {
    if !convertible(node, accept) {
        return None;
    }
    let Node::ExprTernary(ternary) = node else {
        return None;
    };
    let isset_trivia = match ternary.cond.as_ref() {
        Some(Node::ExprIsset(isset)) => isset.isset_tkn.map(|isset| isset.free_floating),
        _ => None,
    };
    let mut if_true = ternary.if_true.take()?;
    let if_false = ternary.if_false.take()?;

    // the ternary's leading trivia hangs on the dropped `isset`, and `??`
    // inherits the trivia of the `?` it stands in for
    if let Some(trivia) = isset_trivia {
        nodewalk::set_leading_trivia(arena, &mut if_true, trivia);
    }
    let mut coalesce_token = tokens::token(arena, TokenId::T_COALESCE, "??");
    if let Some(question) = ternary.question_tkn {
        coalesce_token = tokens::with_trivia(arena, coalesce_token, question.free_floating);
    }

    Some(
        ExprBinaryCoalesce {
            left: Some(if_true),
            op_tkn: Some(coalesce_token),
            right: Some(right_operand(arena, if_false, accept)),
            ..Default::default()
        }
        .node(arena),
    )
}

/// The else branch, without the parentheses around a nested isset ternary the
/// same rule collapses: `??` is right associative, so they are noise.
fn right_operand<'a>(arena: &'a Arena, if_false: Node<'a>, accept: &dyn Fn(&Node<'_>) -> bool) -> Node<'a> {
    let Node::ExprBrackets(brackets) = if_false else {
        return if_false;
    };
    if !brackets.expr.as_ref().is_some_and(|inner| convertible(inner, accept)) {
        return Node::ExprBrackets(brackets);
    }
    let Some(mut inner) = brackets.expr.take() else {
        return Node::ExprBrackets(brackets);
    };
    // the opening parenthesis carried the trivia printed before the inner expression
    if let Some(open) = brackets.open_parenthesis_tkn {
        nodewalk::set_leading_trivia(arena, &mut inner, open.free_floating);
    }
    inner
}

/// Whether [`convert`], given the same accept predicate, would collapse the node.
/// Whether node is an `isset()` ternary convert collapses.
pub fn convertible(node: &Node<'_>, accept: &dyn Fn(&Node<'_>) -> bool) -> bool {
    let Node::ExprTernary(ternary) = node else {
        return false;
    };
    let (Some(if_true), Some(_)) = (ternary.if_true.as_ref(), ternary.if_false.as_ref()) else {
        return false;
    };
    let Some(Node::ExprIsset(isset)) = ternary.cond.as_ref() else {
        return false;
    };
    let [tested] = isset.vars.as_deref().unwrap_or_default() else {
        return false;
    };
    accept(tested) && repeatable(tested) && nodewalk::token_text(tested) == nodewalk::token_text(if_true)
}

/// Whether reading the tested expression once instead of twice changes nothing: [`sideeffect::free`]
/// extended with `static::$name` and with a property named by such an expression, `$object->{$name}`.
fn repeatable(node: &Node<'_>) -> bool {
    match node {
        Node::ExprPropertyFetch(fetch) => {
            fetch
                .prop
                .as_ref()
                .is_some_and(|prop| matches!(prop, Node::Identifier(_)) || repeatable(prop))
                && fetch.var.as_ref().is_some_and(repeatable)
        }
        Node::ExprArrayDimFetch(fetch) => {
            fetch.dim.as_ref().is_none_or(repeatable) && fetch.var.as_ref().is_some_and(repeatable)
        }
        Node::ExprStaticPropertyFetch(fetch) => {
            sideeffect::free(node)
                || matches!(fetch.prop, Some(Node::ExprVariable(_)))
                    && matches!(&fetch.class, Some(Node::Identifier(class)) if text(class.value).eq_ignore_ascii_case("static"))
        }
        _ => sideeffect::free(node),
    }
}
