//! The fold shared by is-iterable and is-countable: `is_array($x) || $x instanceof Traversable`
//! and its Countable twin each became a single built-in check.

use php_parser::ast::{Arena, ExprFunctionCall, ExprInstanceOf, IntoNode, Name, Node};
use php_parser::visitor::nsresolver::resolved_name;

use super::funccall;
use super::nodeutil::name_part;
use super::nodewalk::{self, for_each_token, leading_token, token_comments, token_text};
use super::sideeffect;

/// The `function($x)` call a `||` of `is_array($x)` and `$x instanceof className`, in either order,
/// stands for. The checked expression must be pure, and a comment past the leading trivia would be lost.
pub fn fold<'a>(arena: &'a Arena, node: &mut Node<'a>, class_name: &str, function: &str) -> Option<Node<'a>> {
    let call_on_left = {
        let Node::ExprBinaryBooleanOr(boolean_or) = &*node else {
            return None;
        };
        let (left, right) = (boolean_or.left.as_ref()?, boolean_or.right.as_ref()?);
        let (call, instance_of, call_on_left) = match operands(left, right) {
            Some((call, instance_of)) => (call, instance_of, true),
            None => {
                let (call, instance_of) = operands(right, left)?;
                (call, instance_of, false)
            }
        };

        let resolved = instance_of.class.as_ref().and_then(resolved_name).unwrap_or_default();
        if !resolved
            .strip_prefix('\\')
            .unwrap_or(resolved)
            .eq_ignore_ascii_case(class_name)
        {
            return None;
        }
        let Some(Node::Argument(argument)) = call.args.as_deref()?.first() else {
            return None;
        };
        let checked = argument.expr.as_ref()?;
        let instance_expr = instance_of.expr.as_ref()?;
        if token_text(checked) != token_text(instance_expr) || !sideeffect::pure(Some(checked)) {
            return None;
        }
        call_on_left
    };

    let leading = leading_token(node)?;
    let mut comments = String::new();
    for_each_token(node, &mut |token| {
        if !std::ptr::eq(token, leading) {
            comments.push_str(&token_comments(Some(token)));
        }
    });
    if !comments.is_empty() {
        return None;
    }
    let leading_trivia = leading.free_floating;

    let Node::ExprBinaryBooleanOr(boolean_or) = node else {
        return None;
    };
    let mut call = if call_on_left {
        boolean_or.left.take()?
    } else {
        boolean_or.right.take()?
    };
    if let Node::ExprFunctionCall(function_call) = &mut call {
        // Rector builds a new unqualified name, dropping a leading backslash
        let mut parts = php_parser::ast::Vec::new_in(arena);
        parts.push(name_part(arena, function, None));
        function_call.function = Some(
            Name {
                parts: Some(parts),
                ..Default::default()
            }
            .node(arena),
        );
    }
    nodewalk::set_leading_trivia(arena, &mut call, leading_trivia);
    Some(call)
}

fn operands<'t, 'a>(
    first: &'t Node<'a>,
    second: &'t Node<'a>,
) -> Option<(&'t ExprFunctionCall<'a>, &'t ExprInstanceOf<'a>)> {
    let call = funccall::named(first, "is_array", 1)?;
    let Node::ExprInstanceOf(instance_of) = second else {
        return None;
    };
    Some((call, instance_of))
}
