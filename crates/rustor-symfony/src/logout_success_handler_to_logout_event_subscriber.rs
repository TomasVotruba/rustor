//! Turns a LogoutSuccessHandlerInterface implementation, which Symfony 5.1 deprecated, into a LogoutEvent
//! subscriber.

use php_parser::ast::{Arena, Node, StmtClass, StmtClassMethod};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodeutil::{identifier_name, move_leading_trivia};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, replace, replace_with_parent, set_leading_trivia};
use rustor_base::rule::internal::snippet::parse_expression;
use rustor_base::rule::internal::symfony::{
    EVENT_SUBSCRIBER_INTERFACE, get_subscribed_events_method, implement_event_subscriber, implements_directly,
    member_indent, on_logout_method, parse_statement,
};
use rustor_base::rule::internal::{blankline, localcallee, tokens, variablescope};

const LOGOUT_SUCCESS_HANDLER_INTERFACE: &str =
    "Symfony\\Component\\Security\\Http\\Logout\\LogoutSuccessHandlerInterface";

/// Swaps LogoutSuccessHandlerInterface for EventSubscriberInterface and moves `onLogoutSuccess(Request $request)` to
/// the end of the class as `onLogout(LogoutEvent $logoutEvent): void`: it returns early when a response is set
/// already, reads $request from the event and sets the response it used to return. A getSubscribedEvents() with
/// priority 64 is added.
///
/// Only a class listing the interface itself changes, and only when the rewrite keeps the method's meaning: the
/// response is returned once, as its last statement, and $request is only read.
#[derive(Default)]
pub struct LogoutSuccessHandlerToLogoutEventSubscriber;

impl LogoutSuccessHandlerToLogoutEventSubscriber {
    pub fn new() -> Self {
        LogoutSuccessHandlerToLogoutEventSubscriber
    }
}

impl Rule for LogoutSuccessHandlerToLogoutEventSubscriber {
    fn name(&self) -> &'static str {
        "logout-success-handler-to-logout-event-subscriber"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            if !implements_directly(class, LOGOUT_SUCCESS_HANDLER_INTERFACE)
                || implements_directly(class, EVENT_SUBSCRIBER_INTERFACE)
                || localcallee::method(class, "onLogout").is_some()
                || localcallee::method(class, "getSubscribedEvents").is_some()
            {
                return true;
            }
            changed = true;
            refactor(arena, class);
            true
        });
        changed
    }
}

fn refactor<'a>(arena: &'a Arena, class: &mut StmtClass<'a>) {
    let Some(index) = on_logout_success_method(class) else {
        return;
    };
    let indent = member_indent(class);
    let Some(statements) = class.stmts.as_mut() else {
        return;
    };
    let Some(Node::StmtClassMethod(method)) = statements.get_mut(index) else {
        return;
    };
    if !is_convertible(method) {
        return;
    }
    let Some(mut get_subscribed_events) = get_subscribed_events_method(arena, &indent, "['onLogout', 64]") else {
        return;
    };

    let Some(body) = method.stmt.as_mut() else {
        return;
    };
    if !replace_request(arena, body) {
        return;
    }
    if let Node::StmtStmtList(list) = body
        && let Some(last) = list.stmts.as_mut().and_then(|statements| statements.last_mut())
        && let Node::StmtReturn(returned) = last
        && returned.expr.is_some()
    {
        let Some(set_response) = set_response_statement(arena, last) else {
            return;
        };
        *last = set_response;
    }
    let Some(mut on_logout) = on_logout_method(
        arena,
        method,
        &format!("\n\n{indent}"),
        &["if ($logoutEvent->getResponse() !== null) {\n    return;\n}".to_string()],
    ) else {
        return;
    };

    implement_event_subscriber(arena, class, LOGOUT_SUCCESS_HANDLER_INTERFACE);
    // Rector appends the new methods, printed afresh, without blank lines
    for added in [&mut on_logout, &mut get_subscribed_events] {
        blankline::collapse_before(arena, added);
        blankline::collapse_tree(arena, added);
    }
    if let Some(statements) = class.stmts.as_mut() {
        statements.remove(index);
        statements.push(on_logout);
        statements.push(get_subscribed_events);
    }
}

/// The index of the class's onLogoutSuccess(), when it has a body.
fn on_logout_success_method(class: &StmtClass<'_>) -> Option<usize> {
    for (index, statement) in class.stmts.iter().flatten().enumerate() {
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        if identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("onLogoutSuccess")) {
            return matches!(method.stmt, Some(Node::StmtStmtList(_))).then_some(index);
        }
    }
    None
}

/// Accepts a body with no nested function scope, no computed variable access, no interpolated $request and no
/// $logoutEvent of its own, returning a value only as its last statement, its only used parameter being $request.
fn is_convertible(method: &StmtClassMethod<'_>) -> bool {
    let Some(body @ Node::StmtStmtList(list)) = method.stmt.as_ref() else {
        return false;
    };
    if variablescope::has_hidden_access(body) || variablescope::count_variable(body, "$logoutEvent") > 0 {
        return false;
    }
    for parameter in method.params.iter().flatten() {
        let Node::Parameter(parameter) = parameter else {
            return false;
        };
        let Some(Node::ExprVariable(variable)) = parameter.var.as_ref() else {
            return false;
        };
        let Some(name) = identifier_name(variable.name.as_ref()) else {
            return false;
        };
        if name != "$request" && variablescope::count_variable(body, name) > 0 {
            return false;
        }
    }

    let last_return = list.stmts.as_deref().and_then(<[Node<'_>]>::last);
    let mut convertible = true;
    inspect(body, &mut |node| {
        match node {
            Node::ExprClosure(_)
            | Node::ExprArrowFunction(_)
            | Node::StmtFunction(_)
            | Node::StmtClass(_)
            | Node::ExprList(_) => convertible = false,
            Node::StmtReturn(returned)
                if returned.expr.is_some()
                    && !last_return.is_some_and(|last| node_address(last) == node_address(node)) =>
            {
                convertible = false
            }
            // "$request" cannot interpolate a method call
            Node::ScalarEncapsed(_) | Node::ScalarHeredoc(_) if variablescope::count_variable(node, "$request") > 0 => {
                convertible = false
            }
            _ => {}
        }
        convertible
    });
    convertible
}

/// Turns every `$request` read into `$logoutEvent->getRequest()`, failing without a change on a write.
fn replace_request<'a>(arena: &'a Arena, body: &mut Node<'a>) -> bool {
    let mut written = false;
    replace_with_parent(
        body,
        &mut |node, parent| {
            if is_request(node) && writes(node, parent) {
                written = true;
            }
            false
        },
        &mut |_| None,
    );
    if written {
        return false;
    }
    replace(body, &mut |node| {
        if !is_request(node) {
            return None;
        }
        let mut get_request = parse_expression(arena, "$logoutEvent->getRequest()")?;
        move_leading_trivia(arena, node, &mut get_request);
        Some(get_request)
    });
    true
}

fn is_request(node: &Node<'_>) -> bool {
    matches!(node, Node::ExprVariable(variable) if identifier_name(variable.name.as_ref()) == Some("$request"))
}

/// Whether the parent holds the node where a method call result cannot stand: an assigned or incremented variable,
/// a by-reference one, isset(), unset() and the like.
fn writes(node: &Node<'_>, parent: &Node<'_>) -> bool {
    let target = match parent {
        Node::ExprAssignReference(_)
        | Node::ExprPreInc(_)
        | Node::ExprPreDec(_)
        | Node::ExprPostInc(_)
        | Node::ExprPostDec(_)
        | Node::ExprIsset(_)
        | Node::StmtUnset(_)
        | Node::StmtGlobal(_)
        | Node::StmtStaticVar(_)
        | Node::StmtForeach(_)
        | Node::StmtCatch(_) => return true,
        Node::ExprArrayItem(item) => return item.ampersand_tkn.is_some(),
        Node::Argument(argument) => return argument.ampersand_tkn.is_some(),
        Node::ExprAssign(typed) => &typed.var,
        Node::ExprAssignBitwiseAnd(typed) => &typed.var,
        Node::ExprAssignBitwiseOr(typed) => &typed.var,
        Node::ExprAssignBitwiseXor(typed) => &typed.var,
        Node::ExprAssignCoalesce(typed) => &typed.var,
        Node::ExprAssignConcat(typed) => &typed.var,
        Node::ExprAssignDiv(typed) => &typed.var,
        Node::ExprAssignMinus(typed) => &typed.var,
        Node::ExprAssignMod(typed) => &typed.var,
        Node::ExprAssignMul(typed) => &typed.var,
        Node::ExprAssignPlus(typed) => &typed.var,
        Node::ExprAssignPow(typed) => &typed.var,
        Node::ExprAssignShiftLeft(typed) => &typed.var,
        Node::ExprAssignShiftRight(typed) => &typed.var,
        _ => return false,
    };
    target
        .as_ref()
        .is_some_and(|held| node_address(held) == node_address(node))
}

/// Builds `$logoutEvent->setResponse($response);` standing in for `return $response;`.
fn set_response_statement<'a>(arena: &'a Arena, statement: &mut Node<'a>) -> Option<Node<'a>> {
    let Node::StmtReturn(returned) = statement else {
        return None;
    };
    let mut built = parse_statement(arena, "$logoutEvent->setResponse(null);")?;
    let Node::StmtExpression(expression) = &mut built else {
        return None;
    };
    let Some(Node::ExprMethodCall(call)) = expression.expr.as_mut() else {
        return None;
    };
    let Some(Node::Argument(argument)) = call.args.as_mut().and_then(|arguments| arguments.first_mut()) else {
        return None;
    };
    let mut returned_expr = returned.expr.take()?;
    set_leading_trivia(arena, &mut returned_expr, None);
    argument.expr = Some(returned_expr);
    expression.semi_colon_tkn = Some(
        returned
            .semi_colon_tkn
            .unwrap_or_else(|| tokens::char_token(arena, b';')),
    );
    let trivia = returned.return_tkn.and_then(|token| token.free_floating);
    set_leading_trivia(arena, &mut built, trivia);
    Some(built)
}

#[cfg(test)]
mod tests {
    use super::LogoutSuccessHandlerToLogoutEventSubscriber;
    use rustor_base::testing::assert_rule;

    #[test]
    fn turns_the_handler_into_a_subscriber() {
        assert_rule(
            &LogoutSuccessHandlerToLogoutEventSubscriber::new(),
            r#"<?php
use Symfony\Component\Security\Http\Logout\LogoutSuccessHandlerInterface;
final class SimpleLogoutSuccessHandler implements LogoutSuccessHandlerInterface
{
    private $httpUtils;
    public function onLogoutSuccess(Request $request)
    {
        $response = $this->httpUtils->createRedirectResponse($request, 'some_url');
        return $response;
    }
}"#,
            r#"<?php
use Symfony\Component\Security\Http\Logout\LogoutSuccessHandlerInterface;
final class SimpleLogoutSuccessHandler implements \Symfony\Component\EventDispatcher\EventSubscriberInterface
{
    private $httpUtils;
    public function onLogout(\Symfony\Component\Security\Http\Event\LogoutEvent $logoutEvent): void
    {
        if ($logoutEvent->getResponse() !== null) {
            return;
        }
        $response = $this->httpUtils->createRedirectResponse($logoutEvent->getRequest(), 'some_url');
        $logoutEvent->setResponse($response);
    }
    /**
     * @return array<string, mixed>
     */
    public static function getSubscribedEvents(): array
    {
        return [\Symfony\Component\Security\Http\Event\LogoutEvent::class => ['onLogout', 64]];
    }
}"#,
        );
    }

    #[test]
    fn leaves_an_early_return_and_a_written_request_untouched() {
        assert_rule(
            &LogoutSuccessHandlerToLogoutEventSubscriber::new(),
            r#"<?php
use Symfony\Component\Security\Http\Logout\LogoutSuccessHandlerInterface;
final class EarlyReturn implements LogoutSuccessHandlerInterface
{
    public function onLogoutSuccess(Request $request)
    {
        if ($request->isXmlHttpRequest()) {
            return new Response();
        }
        return new RedirectResponse('/');
    }
}
final class WrittenRequest implements LogoutSuccessHandlerInterface
{
    public function onLogoutSuccess(Request $request)
    {
        $request = $request->duplicate();
        return new RedirectResponse($request->getUri());
    }
}"#,
            r#"<?php
use Symfony\Component\Security\Http\Logout\LogoutSuccessHandlerInterface;
final class EarlyReturn implements LogoutSuccessHandlerInterface
{
    public function onLogoutSuccess(Request $request)
    {
        if ($request->isXmlHttpRequest()) {
            return new Response();
        }
        return new RedirectResponse('/');
    }
}
final class WrittenRequest implements LogoutSuccessHandlerInterface
{
    public function onLogoutSuccess(Request $request)
    {
        $request = $request->duplicate();
        return new RedirectResponse($request->getUri());
    }
}"#,
        );
    }
}
