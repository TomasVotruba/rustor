//! Tells whether the arguments of a mock configuring call can go with it.

use php_parser::ast::Node;

use crate::rule::internal::localcallee::is_this;
use crate::rule::internal::nodeutil::identifier_name;
use crate::rule::internal::sideeffect::pure;

/// The TestCase helpers that only build an invocation matcher or stub, so a
/// call to them can be dropped with the mock it configures.
const MATCHER_FACTORIES: [&str; 14] = [
    "any",
    "never",
    "once",
    "atLeastOnce",
    "atLeast",
    "atMost",
    "exactly",
    "returnValue",
    "returnArgument",
    "returnSelf",
    "returnValueMap",
    "returnCallback",
    "throwException",
    "onConsecutiveCalls",
];

/// Whether the arguments of a mock configuring call can be dropped with it:
/// each is pure or a `$this->once()`-like matcher factory call, passed by value.
pub fn droppable_mock_arguments(arguments: &[Node<'_>]) -> bool {
    arguments.iter().all(|argument| match argument {
        Node::Argument(argument) => {
            argument.variadic_tkn.is_none()
                && argument.ampersand_tkn.is_none()
                && droppable_mock_argument(argument.expr.as_ref())
        }
        _ => false,
    })
}

fn droppable_mock_argument(expression: Option<&Node<'_>>) -> bool {
    if pure(expression) {
        return true;
    }
    let Some(Node::ExprMethodCall(call)) = expression else {
        return false;
    };
    if !is_this(call.var.as_ref()) {
        return false;
    }
    identifier_name(call.method.as_ref()).is_some_and(|name| MATCHER_FACTORIES.contains(&name))
        && droppable_mock_arguments(call.args.as_deref().unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use php_parser::ast::Node;

    use super::droppable_mock_arguments;
    use crate::testing::with_expression;

    #[test]
    fn droppable_mock_arguments_cases() {
        let cases = [
            ("$mock->method('some', 100, Foo::class)", true),
            ("$mock->expects($this->once())", true),
            ("$mock->expects($this->exactly(2))", true),
            ("$mock->willReturn($this->build())", false),
            ("$mock->willReturn(new Foo())", false),
        ];
        for (call, droppable) in cases {
            with_expression(call, |expression| {
                let Node::ExprMethodCall(call_node) = expression else {
                    panic!("method call")
                };
                let arguments = call_node.args.as_deref().unwrap_or_default();
                assert_eq!(droppable_mock_arguments(arguments), droppable, "{call}");
            });
        }
    }
}
