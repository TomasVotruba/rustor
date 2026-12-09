//! Turns a LogoutHandlerInterface implementation, which Symfony 5.1 deprecated, into a LogoutEvent subscriber.

use php_parser::ast::{Arena, Node, StmtClass, StmtClassMethod};
use php_parser::token::TokenId;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token};
use rustor_base::rule::internal::symfony::{
    EVENT_SUBSCRIBER_INTERFACE, get_subscribed_events_method, implement_event_subscriber, implements_directly,
    member_indent, on_logout_method,
};
use rustor_base::rule::internal::{blankline, localcallee, variablescope};

const LOGOUT_HANDLER_INTERFACE: &str = "Symfony\\Component\\Security\\Http\\Logout\\LogoutHandlerInterface";

/// The LogoutEvent getter providing a logout() parameter.
fn getter_by_parameter(name: &str) -> Option<&'static str> {
    match name {
        "$request" => Some("getRequest"),
        "$response" => Some("getResponse"),
        "$token" => Some("getToken"),
        _ => None,
    }
}

/// Swaps LogoutHandlerInterface for EventSubscriberInterface, turns
/// `logout(Request $request, Response $response, TokenInterface $token)` into
/// `onLogout(LogoutEvent $logoutEvent): void` - each used parameter read from the event first - and adds
/// getSubscribedEvents().
///
/// Only a class listing the interface itself changes, so the logout() it rewrites is its own.
#[derive(Default)]
pub struct LogoutHandlerToLogoutEventSubscriber;

impl LogoutHandlerToLogoutEventSubscriber {
    pub fn new() -> Self {
        LogoutHandlerToLogoutEventSubscriber
    }
}

impl Rule for LogoutHandlerToLogoutEventSubscriber {
    fn name(&self) -> &'static str {
        "logout-handler-to-logout-event-subscriber"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            if !implements_directly(class, LOGOUT_HANDLER_INTERFACE)
                || implements_directly(class, EVENT_SUBSCRIBER_INTERFACE)
                || localcallee::method(class, "onLogout").is_some()
                || localcallee::method(class, "getSubscribedEvents").is_some()
            {
                return true;
            }
            changed = true;
            if refactor(arena, class) {
                // Rector reprints the class without its blank lines
                blankline::collapse_tree(arena, node);
            }
            true
        });
        changed
    }
}

fn refactor<'a>(arena: &'a Arena, class: &mut StmtClass<'a>) -> bool {
    let indent = member_indent(class);
    let Some(get_subscribed_events) = get_subscribed_events_method(arena, &indent, "'onLogout'") else {
        return false;
    };

    for statement in class.stmts.iter_mut().flatten() {
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        if !identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("logout")) {
            continue;
        }
        let Some(assigns) = parameter_assigns(method) else {
            return false;
        };
        let leading = leading_whitespace(statement);
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        let Some(on_logout) = on_logout_method(arena, method, &leading, &assigns) else {
            return false;
        };
        *statement = on_logout;
    }

    implement_event_subscriber(arena, class, LOGOUT_HANDLER_INTERFACE);
    class
        .stmts
        .get_or_insert_with(|| php_parser::ast::Vec::new_in(arena))
        .push(get_subscribed_events);
    true
}

/// Reads each used request, response and token parameter from the event, in parameter order. A body using another
/// parameter, or reaching variables by a computed name, fails: the event cannot provide it.
fn parameter_assigns(method: &StmtClassMethod<'_>) -> Option<Vec<String>> {
    let body = method.stmt.as_ref()?;
    if variablescope::has_hidden_access(body) || variablescope::count_variable(body, "$logoutEvent") > 0 {
        return None;
    }
    let mut assigns = Vec::new();
    for parameter in method.params.iter().flatten() {
        let Node::Parameter(parameter) = parameter else {
            return None;
        };
        let Some(Node::ExprVariable(variable)) = parameter.var.as_ref() else {
            return None;
        };
        let name = identifier_name(variable.name.as_ref())?;
        if variablescope::count_variable(body, name) == 0 {
            continue;
        }
        let getter = getter_by_parameter(name)?;
        assigns.push(format!("{name} = $logoutEvent->{getter}();"));
    }
    Some(assigns)
}

/// The line breaks and indentation before a method, its docblock dropped along with the old signature.
fn leading_whitespace(method: &Node<'_>) -> String {
    leading_token(method)
        .and_then(|leading| leading.free_floating)
        .and_then(|trivia| {
            trivia
                .iter()
                .find(|item| item.id == TokenId::T_WHITESPACE)
                .map(|item| String::from_utf8_lossy(item.bytes()).into_owned())
        })
        .unwrap_or_else(|| "\n\n    ".to_string())
}

#[cfg(test)]
mod tests {
    use super::LogoutHandlerToLogoutEventSubscriber;
    use rustor_base::testing::assert_rule;

    #[test]
    fn turns_the_handler_into_a_subscriber() {
        assert_rule(
            &LogoutHandlerToLogoutEventSubscriber::new(),
            r#"<?php
use Symfony\Component\Security\Http\Logout\LogoutHandlerInterface;
final class SomeLogoutHandler implements LogoutHandlerInterface
{
    public function logout(Request $request, Response $response, TokenInterface $token)
    {
        $result = $request;
        $nextResult = $token;
    }
}"#,
            r#"<?php
use Symfony\Component\Security\Http\Logout\LogoutHandlerInterface;
final class SomeLogoutHandler implements \Symfony\Component\EventDispatcher\EventSubscriberInterface
{
    public function onLogout(\Symfony\Component\Security\Http\Event\LogoutEvent $logoutEvent): void
    {
        $request = $logoutEvent->getRequest();
        $token = $logoutEvent->getToken();
        $result = $request;
        $nextResult = $token;
    }
    /**
     * @return array<string, mixed>
     */
    public static function getSubscribedEvents(): array
    {
        return [\Symfony\Component\Security\Http\Event\LogoutEvent::class => 'onLogout'];
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_parameter_the_event_cannot_provide_untouched() {
        assert_rule(
            &LogoutHandlerToLogoutEventSubscriber::new(),
            r#"<?php
use Symfony\Component\Security\Http\Logout\LogoutHandlerInterface;
final class SomeLogoutHandler implements LogoutHandlerInterface
{
    public function logout(Request $httpRequest, Response $response, TokenInterface $token)
    {
        $result = $httpRequest;
    }
}"#,
            r#"<?php
use Symfony\Component\Security\Http\Logout\LogoutHandlerInterface;
final class SomeLogoutHandler implements LogoutHandlerInterface
{
    public function logout(Request $httpRequest, Response $response, TokenInterface $token)
    {
        $result = $httpRequest;
    }
}"#,
        );
    }
}
