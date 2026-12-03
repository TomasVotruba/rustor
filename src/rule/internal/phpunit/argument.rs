use php_parser::ast::{Argument, Node};

use crate::rule::internal::nodeutil::{identifier_name, name_text};

/// The argument a call passes for a parameter, matched by name when named and
/// by position otherwise, as php-parser's getArg() does.
pub fn argument<'t, 'a>(arguments: &'t [Node<'a>], name: &str, position: usize) -> Option<&'t Argument<'a>> {
    let index = argument_index(arguments, name, position)?;
    match &arguments[index] {
        Node::Argument(argument) => Some(argument),
        _ => None,
    }
}

/// Like [`argument`], for an argument to change.
pub fn argument_mut<'t, 'a>(
    arguments: &'t mut [Node<'a>],
    name: &str,
    position: usize,
) -> Option<&'t mut Argument<'a>> {
    let index = argument_index(arguments, name, position)?;
    match &mut arguments[index] {
        Node::Argument(argument) => Some(argument),
        _ => None,
    }
}

fn argument_index(arguments: &[Node<'_>], name: &str, position: usize) -> Option<usize> {
    arguments.iter().enumerate().find_map(|(index, argument)| {
        let Node::Argument(argument) = argument else {
            return None;
        };
        if argument.variadic_tkn.is_some() {
            return None;
        }
        if let Some(Node::Identifier(_)) = &argument.name {
            return (identifier_name(argument.name.as_ref()) == Some(name)).then_some(index);
        }
        (index == position).then_some(index)
    })
}

/// The lowercased name of a bare constant fetch, such as `true` or `null`.
pub fn constant_name(expr: &Node<'_>) -> Option<String> {
    let Node::ExprConstFetch(fetch) = expr else {
        return None;
    };
    match &fetch.r#const {
        Some(name @ (Node::Name(_) | Node::NameFullyQualified(_))) => Some(name_text(name).to_lowercase()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use php_parser::ast::Node;

    use super::{argument, constant_name};
    use crate::testing::with_expression;

    #[test]
    fn matches_named_then_positional_arguments() {
        with_expression("foo(1, b: 2)", |call| {
            let Node::ExprFunctionCall(call) = call else {
                panic!("call")
            };
            let arguments = call.args.as_deref().unwrap_or_default();
            assert!(argument(arguments, "a", 0).is_some());
            assert!(argument(arguments, "b", 1).is_some());
            assert!(argument(arguments, "c", 2).is_none());
        });
    }

    #[test]
    fn reads_constant_names() {
        with_expression("TRUE", |expr| assert_eq!(constant_name(expr).as_deref(), Some("true")));
        with_expression(r"\NULL", |expr| {
            assert_eq!(constant_name(expr).as_deref(), Some("null"))
        });
        with_expression("$value", |expr| assert_eq!(constant_name(expr), None));
    }
}
