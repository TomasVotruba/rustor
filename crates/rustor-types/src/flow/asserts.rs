//! Narrows a variable by `assert()`, and bounds it by `assertInstanceOf()` of PHPUnit and `Assert::isInstanceOf()`
//! of webmozart.

use php_parser::ast::{Argument, Node};
use php_parser::visitor::nsresolver::resolved_name;

use super::{Flow, Place};
use crate::funccall::single_name_part;
use crate::nodeutil::{identifier_name, text};

impl<'a> Flow<'a, '_> {
    /// Applies the assertion a statement is, if any.
    pub(super) fn assertion(&mut self, expr: &Node<'a>) {
        let (method, arguments) = match expr {
            Node::ExprFunctionCall(call) => {
                let is_assert = single_name_part(call.function.as_ref())
                    .is_some_and(|part| text(part.value).eq_ignore_ascii_case("assert"));
                if is_assert
                    && let Some([Node::Argument(argument), ..]) = call.args.as_deref()
                    && let Some(condition) = &argument.expr
                {
                    self.assume(condition);
                }
                return;
            }
            Node::ExprMethodCall(call) if is_this(call.var.as_ref()) => (call.method.as_ref(), call.args.as_deref()),
            Node::ExprStaticCall(call) => (call.call.as_ref(), call.args.as_deref()),
            _ => return,
        };
        let Some([Node::Argument(first), Node::Argument(second), ..]) = arguments else {
            return;
        };
        let Some(method) = identifier_name(method) else {
            return;
        };
        if method.eq_ignore_ascii_case("assertInstanceOf") && !is_webmozart(expr) {
            self.assert_instance(first, second);
        } else if method.eq_ignore_ascii_case("isInstanceOf") && is_webmozart(expr) {
            // webmozart takes the value first, then the class
            self.assert_instance(second, first);
        }
    }

    fn assert_instance(&mut self, expected: &Argument<'a>, actual: &Argument<'a>) {
        if expected.name.is_some() || actual.name.is_some() || expected.variadic_tkn.is_some() {
            return;
        }
        let Some(Node::ExprClassConstFetch(fetch)) = &expected.expr else {
            return;
        };
        if !identifier_name(fetch.r#const.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("class")) {
            return;
        }
        // Rector runs PHPStan without the extensions reading these, so the exact type stays as it is
        let Some(Place::Variable(name)) = actual.expr.as_ref().and_then(Place::of) else {
            return;
        };
        let class = fetch.class.as_ref().and_then(|class| self.class_atom(class));
        if let Some(class) = class.filter(|_| self.facts.tracks_bound(name))
            && let Some(env) = &mut self.env
        {
            env.set_bound(name, Some(class.into()));
        }
    }
}

fn is_this(object: Option<&Node<'_>>) -> bool {
    matches!(object, Some(Node::ExprVariable(variable)) if identifier_name(variable.name.as_ref()) == Some("$this"))
}

fn is_webmozart(expr: &Node<'_>) -> bool {
    matches!(expr, Node::ExprStaticCall(call) if call.class.as_ref().and_then(resolved_name).is_some_and(|name| {
        name.trim_start_matches('\\').eq_ignore_ascii_case("Webmozart\\Assert\\Assert")
    }))
}
