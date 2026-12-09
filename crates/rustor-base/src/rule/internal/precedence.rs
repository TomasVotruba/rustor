//! Answers whether an expression can sit next to an operator without parentheses, so a rule swapping one
//! operator for another knows when the printed code would parse differently.

use php_parser::ast::{Arena, ExprBrackets, IntoNode, Node};

use super::nodewalk::{leading_token, set_leading_trivia};
use super::tokens;

// Levels follow the precedence table of the PHP grammar, loosest first.
pub const THROW: u8 = 1;
pub const ARROW_FUNCTION: u8 = 2;
pub const INCLUDE: u8 = 3;
pub const LOGICAL_OR: u8 = 4;
pub const LOGICAL_XOR: u8 = 5;
pub const LOGICAL_AND: u8 = 6;
pub const PRINT: u8 = 7;
pub const YIELD: u8 = 8;
pub const YIELD_FROM: u8 = 9;
pub const ASSIGN: u8 = 10;
pub const TERNARY: u8 = 11;
pub const COALESCE: u8 = 12;
pub const BOOLEAN_OR: u8 = 13;
pub const BOOLEAN_AND: u8 = 14;
pub const BITWISE_OR: u8 = 15;
pub const BITWISE_XOR: u8 = 16;
pub const BITWISE_AND: u8 = 17;
pub const EQUALITY: u8 = 18;
pub const RELATIONAL: u8 = 19;
pub const CONCAT: u8 = 20;
pub const SHIFT: u8 = 21;
pub const ADDITIVE: u8 = 22;
pub const MULTIPLICATIVE: u8 = 23;
pub const BOOLEAN_NOT: u8 = 24;
pub const INSTANCE_OF: u8 = 25;
pub const UNARY: u8 = 26;
pub const POW: u8 = 27;
pub const CLONE: u8 = 28;
/// An operand, or any node whose child slots are delimited.
pub const PRIMARY: u8 = 100;

/// The precedence level of an expression; anything that is not an operator - an operand, a statement, an
/// argument - is [`PRIMARY`].
pub fn level(node: &Node<'_>) -> u8 {
    match node {
        Node::ExprThrow(_) => THROW,
        Node::ExprArrowFunction(_) => ARROW_FUNCTION,
        Node::ExprInclude(_) | Node::ExprIncludeOnce(_) | Node::ExprRequire(_) | Node::ExprRequireOnce(_) => INCLUDE,
        Node::ExprBinaryLogicalOr(_) => LOGICAL_OR,
        Node::ExprBinaryLogicalXor(_) => LOGICAL_XOR,
        Node::ExprBinaryLogicalAnd(_) => LOGICAL_AND,
        Node::ExprPrint(_) => PRINT,
        Node::ExprYield(_) => YIELD,
        Node::ExprYieldFrom(_) => YIELD_FROM,
        Node::ExprAssign(_)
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
        | Node::ExprAssignShiftRight(_) => ASSIGN,
        Node::ExprTernary(_) => TERNARY,
        Node::ExprBinaryCoalesce(_) => COALESCE,
        Node::ExprBinaryBooleanOr(_) => BOOLEAN_OR,
        Node::ExprBinaryBooleanAnd(_) => BOOLEAN_AND,
        Node::ExprBinaryBitwiseOr(_) => BITWISE_OR,
        Node::ExprBinaryBitwiseXor(_) => BITWISE_XOR,
        Node::ExprBinaryBitwiseAnd(_) => BITWISE_AND,
        Node::ExprBinaryEqual(_)
        | Node::ExprBinaryNotEqual(_)
        | Node::ExprBinaryIdentical(_)
        | Node::ExprBinaryNotIdentical(_)
        | Node::ExprBinarySpaceship(_) => EQUALITY,
        Node::ExprBinarySmaller(_)
        | Node::ExprBinarySmallerOrEqual(_)
        | Node::ExprBinaryGreater(_)
        | Node::ExprBinaryGreaterOrEqual(_) => RELATIONAL,
        Node::ExprBinaryConcat(_) => CONCAT,
        Node::ExprBinaryShiftLeft(_) | Node::ExprBinaryShiftRight(_) => SHIFT,
        Node::ExprBinaryPlus(_) | Node::ExprBinaryMinus(_) => ADDITIVE,
        Node::ExprBinaryMul(_) | Node::ExprBinaryDiv(_) | Node::ExprBinaryMod(_) => MULTIPLICATIVE,
        Node::ExprBooleanNot(_) => BOOLEAN_NOT,
        Node::ExprInstanceOf(_) => INSTANCE_OF,
        Node::ExprBitwiseNot(_)
        | Node::ExprUnaryMinus(_)
        | Node::ExprUnaryPlus(_)
        | Node::ExprErrorSuppress(_)
        | Node::ExprCastArray(_)
        | Node::ExprCastBool(_)
        | Node::ExprCastDouble(_)
        | Node::ExprCastInt(_)
        | Node::ExprCastObject(_)
        | Node::ExprCastString(_)
        | Node::ExprCastUnset(_)
        | Node::ExprPreInc(_)
        | Node::ExprPreDec(_)
        | Node::ExprPostInc(_)
        | Node::ExprPostDec(_) => UNARY,
        Node::ExprBinaryPow(_) => POW,
        Node::ExprClone(_) => CLONE,
        _ => PRIMARY,
    }
}

/// Defines the reads of the operand printed last in a binary or prefix operator tighter than `??` - the
/// operand a following operator could reach into.
macro_rules! right_operand {
    (right: [$($binary:ident),*], expr: [$($prefix:ident),*]) => {
        fn right_operand<'t, 'a>(node: &'t Node<'a>) -> Option<&'t Node<'a>> {
            match node {
                $(Node::$binary(typed) => typed.right.as_ref(),)*
                $(Node::$prefix(typed) => typed.expr.as_ref(),)*
                _ => None,
            }
        }

        fn right_operand_slot<'t, 'a>(node: &'t mut Node<'a>) -> Option<&'t mut Option<Node<'a>>> {
            match node {
                $(Node::$binary(typed) => Some(&mut typed.right),)*
                $(Node::$prefix(typed) => Some(&mut typed.expr),)*
                _ => None,
            }
        }
    };
}

right_operand!(
    right: [
        ExprBinaryBooleanOr,
        ExprBinaryBooleanAnd,
        ExprBinaryBitwiseOr,
        ExprBinaryBitwiseXor,
        ExprBinaryBitwiseAnd,
        ExprBinaryEqual,
        ExprBinaryNotEqual,
        ExprBinaryIdentical,
        ExprBinaryNotIdentical,
        ExprBinarySpaceship,
        ExprBinarySmaller,
        ExprBinarySmallerOrEqual,
        ExprBinaryGreater,
        ExprBinaryGreaterOrEqual,
        ExprBinaryConcat,
        ExprBinaryShiftLeft,
        ExprBinaryShiftRight,
        ExprBinaryPlus,
        ExprBinaryMinus,
        ExprBinaryMul,
        ExprBinaryDiv,
        ExprBinaryMod,
        ExprBinaryPow
    ],
    expr: [
        ExprBooleanNot,
        ExprBitwiseNot,
        ExprUnaryMinus,
        ExprUnaryPlus,
        ExprErrorSuppress,
        ExprCastArray,
        ExprCastBool,
        ExprCastDouble,
        ExprCastInt,
        ExprCastObject,
        ExprCastString,
        ExprCastUnset,
        ExprClone
    ]
);

/// Whether an expression stays one operand next to an operator of the given level: it and every operand
/// along its right edge bind tighter, so the operator cannot reach into it.
pub fn binds_tighter(node: &Node<'_>, operator_level: u8) -> bool {
    let mut node = node;
    loop {
        if level(node) <= operator_level {
            return false;
        }
        match right_operand(node) {
            Some(child) => node = child,
            None => return true,
        }
    }
}

/// Walks the right edge of an operand placed left of an operator of the given level and parenthesizes the
/// first operand binding no tighter than the operator, so `!$a = 1` followed by `&&` becomes `!($a = 1)`.
/// The operand itself may share the level when the operator is left associative. Returns the operand to
/// put in place of the original one.
pub fn wrap_loose_right_edge<'a>(
    arena: &'a Arena,
    mut operand: Node<'a>,
    operator_level: u8,
    left_associative: bool,
) -> Node<'a> {
    let operand_level = level(&operand);
    if operand_level < operator_level || (operand_level == operator_level && !left_associative) {
        return wrap(arena, operand);
    }

    let mut node = &mut operand;
    while let Some(slot) = right_operand_slot(node) {
        if slot.as_ref().is_some_and(|child| level(child) <= operator_level) {
            if let Some(child) = slot.take() {
                *slot = Some(wrap(arena, child));
            }
            break;
        }
        match slot {
            Some(child) => node = child,
            None => break,
        }
    }
    operand
}

/// Whether an expression of the given level, put in a child slot of parent, must be parenthesized to keep
/// its meaning.
pub fn needs_brackets(parent: &Node<'_>, expr_level: u8) -> bool {
    let parent_level = level(parent);
    parent_level >= expr_level && parent_level < PRIMARY
}

/// Puts parentheses around an expression, the opening one taking over its leading trivia.
pub fn wrap<'a>(arena: &'a Arena, mut expr: Node<'a>) -> Node<'a> {
    let mut open_parenthesis = tokens::char_token(arena, b'(');
    if let Some(leading) = leading_token(&expr) {
        open_parenthesis = tokens::with_trivia(arena, open_parenthesis, leading.free_floating);
        set_leading_trivia(arena, &mut expr, None);
    }
    ExprBrackets {
        open_parenthesis_tkn: Some(open_parenthesis),
        expr: Some(expr),
        close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
        ..Default::default()
    }
    .node(arena)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rule::internal::nodewalk::clone;
    use crate::testing::{print, with_expression, with_root};

    #[test]
    fn binds_tighter_follows_the_right_edge() {
        assert!(with_expression("$a . $b", |expr| binds_tighter(expr, BOOLEAN_AND)));
        assert!(!with_expression("$a . $b", |expr| binds_tighter(expr, CONCAT)));
        assert!(!with_expression("!$a = 1", |expr| binds_tighter(expr, BOOLEAN_AND)));
    }

    #[test]
    fn wrap_loose_right_edge_brackets_the_loose_operand() {
        let printed = with_root("<?php !$a = 1;", |arena, root| {
            let Node::Root(file) = root else {
                panic!("root node");
            };
            let Some([Node::StmtExpression(statement)]) = file.stmts.as_deref() else {
                panic!("expression statement");
            };
            let operand = clone(arena, statement.expr.as_ref().expect("expression"));
            print(&wrap_loose_right_edge(arena, operand, BOOLEAN_AND, true))
        });
        assert_eq!(printed, "<?php !($a = 1)");
    }
}
