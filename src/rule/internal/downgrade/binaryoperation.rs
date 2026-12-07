//! Tells a binary operator expression.

use php_parser::ast::Node;

/// Whether a node is a binary operator expression.
pub fn is_binary_operation(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::ExprBinaryBitwiseAnd(_)
            | Node::ExprBinaryBitwiseOr(_)
            | Node::ExprBinaryBitwiseXor(_)
            | Node::ExprBinaryBooleanAnd(_)
            | Node::ExprBinaryBooleanOr(_)
            | Node::ExprBinaryCoalesce(_)
            | Node::ExprBinaryConcat(_)
            | Node::ExprBinaryDiv(_)
            | Node::ExprBinaryEqual(_)
            | Node::ExprBinaryGreater(_)
            | Node::ExprBinaryGreaterOrEqual(_)
            | Node::ExprBinaryIdentical(_)
            | Node::ExprBinaryLogicalAnd(_)
            | Node::ExprBinaryLogicalOr(_)
            | Node::ExprBinaryLogicalXor(_)
            | Node::ExprBinaryMinus(_)
            | Node::ExprBinaryMod(_)
            | Node::ExprBinaryMul(_)
            | Node::ExprBinaryNotEqual(_)
            | Node::ExprBinaryNotIdentical(_)
            | Node::ExprBinaryPlus(_)
            | Node::ExprBinaryPow(_)
            | Node::ExprBinaryShiftLeft(_)
            | Node::ExprBinaryShiftRight(_)
            | Node::ExprBinarySmaller(_)
            | Node::ExprBinarySmallerOrEqual(_)
            | Node::ExprBinarySpaceship(_)
    )
}
