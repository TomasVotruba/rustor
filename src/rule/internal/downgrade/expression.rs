//! Prints an expression as written and puts a new one in an old one's slot.

use php_parser::ast::{Arena, Node};
use php_parser::visitor::printer::{Printer, PrinterState};
use php_parser::visitor::walk::for_each_child;
use php_parser::visitor::walk_mut::for_each_child_mut;

use crate::rule::internal::nodewalk::{leading_token, set_leading_trivia};
use crate::rule::internal::precedence;
use crate::rule::internal::snippet::parse_expression;
use crate::rule::internal::tokens::Trivia;

pub use crate::rule::internal::tokens::whitespace;

/// Renders a node as PHP source, without its leading whitespace and comments.
pub fn source(node: &Node<'_>) -> String {
    let mut printer = Printer::new(std::vec::Vec::new()).with_state(PrinterState::Php);
    if printer.print(node).is_err() {
        return String::new();
    }
    let printed = printer.into_inner();
    let mut leading = std::vec::Vec::new();
    for trivia in leading_token(node)
        .and_then(|token| token.free_floating)
        .unwrap_or_default()
    {
        leading.extend_from_slice(trivia.bytes());
    }
    let body = printed.strip_prefix(leading.as_slice()).unwrap_or(&printed);
    String::from_utf8_lossy(body).trim().to_string()
}

/// What a replacement needs to know of the node holding the slot it goes in:
/// the operator level of that node and whether it dereferences the slot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Parent {
    level: Option<u8>,
    dereferences: bool,
}

impl Parent {
    /// No parent: the replacement goes in as is.
    pub const NONE: Parent = Parent {
        level: None,
        dereferences: false,
    };

    /// The parent holding child in one of its slots.
    pub fn of<'a>(parent: &Node<'a>, child: &Node<'a>) -> Parent {
        Parent {
            level: Some(precedence::level(parent)),
            dereferences: dereferences(parent, child),
        }
    }
}

/// Readies a replacement for the slot replaced sits in: it takes the leading
/// trivia over from replaced, and is parenthesized when the parent operator
/// would otherwise reach into it.
pub fn substitute<'a>(
    arena: &'a Arena,
    mut replacement: Node<'a>,
    replaced: &mut Node<'a>,
    parent: Parent,
) -> Node<'a> {
    if leading_token(&replacement).is_some() {
        let trivia: Trivia<'a> = leading_token(replaced).and_then(|token| token.free_floating);
        set_leading_trivia(arena, &mut replacement, trivia);
        if leading_token(replaced).is_some() {
            set_leading_trivia(arena, replaced, None);
        }
    }
    let level = precedence::level(&replacement);
    let Some(parent_level) = parent.level else {
        return replacement;
    };
    if level == precedence::PRIMARY {
        return replacement;
    }
    if (parent_level >= level && parent_level < precedence::PRIMARY) || parent.dereferences {
        return precedence::wrap(arena, replacement);
    }
    replacement
}

/// Whether parent reads a member, an offset or a call off child, which an
/// operator expression put there would have to be wrapped for.
fn dereferences<'a>(parent: &Node<'a>, child: &Node<'a>) -> bool {
    let slot = match parent {
        Node::ExprArrayDimFetch(typed) => typed.var.as_ref(),
        Node::ExprPropertyFetch(typed) => typed.var.as_ref(),
        Node::ExprNullsafePropertyFetch(typed) => typed.var.as_ref(),
        Node::ExprMethodCall(typed) => typed.var.as_ref(),
        Node::ExprNullsafeMethodCall(typed) => typed.var.as_ref(),
        Node::ExprStaticCall(typed) => typed.class.as_ref(),
        Node::ExprStaticPropertyFetch(typed) => typed.class.as_ref(),
        Node::ExprClassConstFetch(typed) => typed.class.as_ref(),
        Node::ExprFunctionCall(typed) => typed.function.as_ref(),
        _ => None,
    };
    slot.is_some_and(|slot| std::ptr::eq(slot, child))
}

/// Parses code and substitutes it for replaced; none when the code does not
/// parse.
pub fn replace_expression<'a>(
    arena: &'a Arena,
    code: &str,
    replaced: &mut Node<'a>,
    parent: Parent,
) -> Option<Node<'a>> {
    let replacement = parse_expression(arena, code)?;
    Some(substitute(arena, replacement, replaced, parent))
}

/// Sets the leading trivia of a node moved behind a new operator to a single
/// space.
pub fn lead_with_space<'a>(arena: &'a Arena, node: &mut Node<'a>) {
    if leading_token(node).is_some() {
        set_leading_trivia(arena, node, whitespace(arena, " "));
    }
}

/// Offers every child slot under root to replace, with what it needs to know
/// of the node holding the slot, writing back the node it returns, then
/// descends into whatever sits in the slot. The root itself is never offered.
pub fn replace_with_parent<'a>(
    root: &mut Node<'a>,
    replace: &mut dyn FnMut(&mut Node<'a>, Parent) -> Option<Node<'a>>,
) {
    let mut parents = std::vec::Vec::new();
    {
        let parent: &Node<'a> = root;
        for_each_child(parent, &mut |child| parents.push(Parent::of(parent, child)));
    }
    let mut index = 0;
    for_each_child_mut(root, &mut |child| {
        if let Some(&parent) = parents.get(index)
            && let Some(replacement) = replace(child, parent)
        {
            *child = replacement;
        }
        index += 1;
        replace_with_parent(child, replace);
    });
}

#[cfg(test)]
mod tests {
    use php_parser::ast::{Arena, Node};

    use super::{Parent, source, substitute};
    use crate::rule::internal::snippet::parse_expression;

    #[test]
    fn source_drops_the_leading_trivia() {
        let arena = Arena::new();
        let expr = parse_expression(&arena, "  foo( $a,  'b' )").expect("the expression to parse");
        assert_eq!(source(&expr), "foo( $a,  'b' )");
    }

    #[test]
    fn substitute_parenthesizes_where_the_parent_reaches_in() {
        let arena = Arena::new();
        let mut parent = parse_expression(&arena, "!$value").expect("parent");
        let replacement = parse_expression(&arena, "$a === $b").expect("replacement");
        let Node::ExprBooleanNot(not) = &mut parent else {
            panic!("boolean not");
        };
        let mut replaced = not.expr.take().expect("operand");
        not.expr = Some(parse_expression(&arena, "$value").expect("operand"));
        let slot = Parent::of(&parent, parent_operand(&parent));
        let wrapped = substitute(&arena, replacement, &mut replaced, slot);
        assert_eq!(source(&wrapped), "($a === $b)");

        let assignment = parse_expression(&arena, "$x = $value").expect("assignment");
        let replacement = parse_expression(&arena, "$a === $b").expect("replacement");
        let Node::ExprAssign(assign) = &assignment else {
            panic!("assignment");
        };
        let slot = Parent::of(&assignment, assign.expr.as_ref().expect("value"));
        let mut replaced = parse_expression(&arena, "$value").expect("value");
        let kept = substitute(&arena, replacement, &mut replaced, slot);
        assert_eq!(source(&kept), "$a === $b");
    }

    fn parent_operand<'t, 'a>(parent: &'t Node<'a>) -> &'t Node<'a> {
        match parent {
            Node::ExprBooleanNot(not) => not.expr.as_ref().expect("operand"),
            _ => panic!("boolean not"),
        }
    }
}
