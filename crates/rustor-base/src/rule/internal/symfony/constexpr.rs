//! Tells the expressions PHP accepts as attribute arguments.

use php_parser::ast::Node;

/// Whether PHP accepts the expression as an attribute argument the rules move one into: a string or number literal,
/// a heredoc without interpolation, a constant, a class constant, and concatenations.
pub fn is_constant_expression(expr: &Node<'_>) -> bool {
    match expr {
        Node::ScalarString(_) | Node::ScalarLnumber(_) | Node::ScalarDnumber(_) | Node::ExprConstFetch(_) => true,
        Node::ScalarHeredoc(heredoc) => heredoc
            .parts
            .iter()
            .flatten()
            .all(|part| matches!(part, Node::ScalarEncapsedStringPart(_))),
        Node::ExprClassConstFetch(fetch) => {
            matches!(fetch.r#const, Some(Node::Identifier(_)))
                && matches!(
                    fetch.class,
                    Some(Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_))
                )
        }
        Node::ExprBinaryConcat(concat) => {
            concat.left.as_ref().is_some_and(is_constant_expression)
                && concat.right.as_ref().is_some_and(is_constant_expression)
        }
        Node::ExprBrackets(brackets) => brackets.expr.as_ref().is_some_and(is_constant_expression),
        _ => false,
    }
}
