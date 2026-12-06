//! Builds the calls the rules write in place of other expressions.

use php_parser::ast::{Arena, Argument, ExprMethodCall, IntoNode, Node, Vec};
use php_parser::token::TokenId;

use super::nodeutil;
use super::nodewalk::{leading_token, set_leading_trivia};
use super::tokens::{self, whitespace_only};

/// Builds `receiver->method(arguments)`.
pub fn method_call<'a>(
    arena: &'a Arena,
    receiver: Node<'a>,
    method: &str,
    arguments: std::vec::Vec<Node<'a>>,
) -> Node<'a> {
    let (args, separators) = argument_list(arena, arguments);
    ExprMethodCall {
        var: Some(receiver),
        object_operator_tkn: Some(tokens::token(arena, TokenId::T_OBJECT_OPERATOR, "->")),
        method: Some(nodeutil::identifier(arena, TokenId::T_STRING, method)),
        open_parenthesis_tkn: Some(tokens::char_token(arena, b'(')),
        args,
        separator_tkns: separators,
        close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
        ..Default::default()
    }
    .node(arena)
}

type ArgumentList<'a> = (
    Option<Vec<'a, Node<'a>>>,
    Option<Vec<'a, &'a php_parser::token::Token<'a>>>,
);

/// Wraps expressions as arguments separated by `, `. An expression moved from
/// another call keeps a comment before it, but its whitespace is normalized to
/// the new position.
fn argument_list<'a>(arena: &'a Arena, expressions: std::vec::Vec<Node<'a>>) -> ArgumentList<'a> {
    if expressions.is_empty() {
        return (None, None);
    }
    let mut arguments = Vec::new_in(arena);
    let mut separators = Vec::new_in(arena);
    for (index, mut expression) in expressions.into_iter().enumerate() {
        if index > 0 {
            separators.push(tokens::char_token(arena, b','));
        }
        if leading_token(&expression).is_some_and(|leading| whitespace_only(leading.free_floating)) {
            let trivia = if index > 0 {
                tokens::whitespace(arena, " ")
            } else {
                None
            };
            set_leading_trivia(arena, &mut expression, trivia);
        }
        arguments.push(
            Argument {
                expr: Some(expression),
                ..Default::default()
            }
            .node(arena),
        );
    }
    (Some(arguments), (!separators.is_empty()).then_some(separators))
}

/// The Carbon class the migration rules write.
pub const CARBON: &str = "Carbon\\Carbon";

/// Builds `\Class::method(arguments)`, its class name carrying the trivia.
pub fn static_call<'a>(
    arena: &'a Arena,
    class_name: &str,
    method: &str,
    trivia: tokens::Trivia<'a>,
    arguments: std::vec::Vec<Node<'a>>,
) -> Node<'a> {
    let (args, separators) = argument_list(arena, arguments);
    php_parser::ast::ExprStaticCall {
        class: Some(nodeutil::fully_qualified_name(arena, class_name, trivia)),
        double_colon_tkn: Some(tokens::token(arena, TokenId::T_PAAMAYIM_NEKUDOTAYIM, "::")),
        call: Some(nodeutil::identifier(arena, TokenId::T_STRING, method)),
        open_parenthesis_tkn: Some(tokens::char_token(arena, b'(')),
        args,
        separator_tkns: separators,
        close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
        ..Default::default()
    }
    .node(arena)
}

#[cfg(test)]
mod tests {
    use super::method_call;
    use crate::rule::internal::nodewalk::clone;
    use crate::testing::{print, with_root};
    use php_parser::ast::Node;

    fn build(source: &str, method: &str, argument_count: usize) -> String {
        with_root(source, |arena, root| {
            let Node::Root(file) = root else { panic!("root") };
            let Some([Node::StmtExpression(statement), ..]) = file.stmts.as_deref() else {
                panic!("expression statement")
            };
            let Some(Node::ExprFunctionCall(call)) = statement.expr.as_ref() else {
                panic!("call")
            };
            let arguments: Vec<_> = call.args.iter().flatten().take(argument_count).collect();
            let expressions = arguments
                .iter()
                .filter_map(|argument| match argument {
                    Node::Argument(argument) => argument.expr.as_ref().map(|expr| clone(arena, expr)),
                    _ => None,
                })
                .collect();
            let receiver = clone(arena, statement.expr.as_ref().expect("expression"));
            print(&method_call(arena, receiver, method, expressions))
        })
    }

    #[test]
    fn builds_call_without_arguments() {
        assert_eq!(build("<?php foo();", "atLeastOnce", 0), "<?php foo()->atLeastOnce()");
    }

    #[test]
    fn normalizes_argument_whitespace() {
        assert_eq!(
            build("<?php foo(\n    $a,\n    $b\n);", "with", 2),
            "<?php foo(\n    $a,\n    $b\n)->with($a, $b)"
        );
    }

    #[test]
    fn keeps_argument_comment() {
        assert_eq!(
            build("<?php foo(/* one */ $a);", "with", 1),
            "<?php foo(/* one */ $a)->with(/* one */ $a)"
        );
    }
}
