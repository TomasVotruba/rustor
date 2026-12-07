//! Builds the members of a logout event subscriber.

use php_parser::ast::{Arena, Node, StmtClass, StmtClassMethod, Vec};

use super::constructorinjection::indentation_of_method;
use super::name::is_class_name;
use super::snippet::space;
use super::subscriber::EVENT_SUBSCRIBER_INTERFACE;
use crate::rule::internal::classmember::parse_members;
use crate::rule::internal::nodeutil::fully_qualified_name;
use crate::rule::internal::nodewalk::{indentation, set_leading_trivia};
use crate::rule::internal::tokens;

const LOGOUT_EVENT_CLASS: &str = "Symfony\\Component\\Security\\Http\\Event\\LogoutEvent";

/// Drops the interface from the implements clause and lists `\...\EventSubscriberInterface` last instead.
pub fn implement_event_subscriber<'a>(arena: &'a Arena, class: &mut StmtClass<'a>, replaced_interface: &str) {
    let mut implemented = Vec::new_in(arena);
    for name in class.implements.take().into_iter().flatten() {
        if !is_class_name(&name, replaced_interface) {
            implemented.push(name);
        }
    }
    implemented.push(fully_qualified_name(arena, EVENT_SUBSCRIBER_INTERFACE, None));
    let mut separators = Vec::new_in(arena);
    for (index, name) in implemented.iter_mut().enumerate() {
        if index > 0 {
            separators.push(tokens::char_token(arena, b','));
        }
        set_leading_trivia(arena, name, space(arena));
    }
    class.implements_separator_tkns = (!separators.is_empty()).then_some(separators);
    class.implements = Some(implemented);
}

/// Builds `public function onLogout(\...\LogoutEvent $logoutEvent): void` taking over the body of a replaced
/// method, the given statements written before the body's own. leading is the trivia the method starts with.
pub fn on_logout_method<'a>(
    arena: &'a Arena,
    replaced: &mut StmtClassMethod<'a>,
    leading: &str,
    statements: &[String],
) -> Option<Node<'a>> {
    let Some(Node::StmtStmtList(body)) = replaced.stmt.as_ref() else {
        return None;
    };
    let indent = indentation_of_method(replaced);
    let mut body_indent = format!("{indent}    ");
    if let Some(first) = body.stmts.as_deref().and_then(<[Node<'a>]>::first) {
        let statement_indent = indentation(first);
        if !statement_indent.is_empty() {
            body_indent = statement_indent;
        }
    }

    let mut code = format!("{leading}public function onLogout(\\{LOGOUT_EVENT_CLASS} $logoutEvent): void\n{indent}{{");
    for statement in statements {
        code.push_str(&format!(
            "\n{body_indent}{}",
            statement.replace('\n', &format!("\n{body_indent}"))
        ));
    }
    code.push_str(&format!("\n{indent}}}"));

    let mut members = parse_members(arena, &code)?;
    if members.len() != 1 {
        return None;
    }
    let mut method = members.pop()?;
    let Node::StmtClassMethod(built) = &mut method else {
        return None;
    };
    let Some(Node::StmtStmtList(new_body)) = built.stmt.as_mut() else {
        return None;
    };
    let Some(Node::StmtStmtList(body)) = replaced.stmt.as_mut() else {
        return None;
    };
    let own = body.stmts.take();
    new_body
        .stmts
        .get_or_insert_with(|| Vec::new_in(arena))
        .extend(own.into_iter().flatten());
    new_body.close_curly_bracket_tkn = body.close_curly_bracket_tkn;
    Some(method)
}

/// Builds the static getSubscribedEvents() mapping LogoutEvent to the given listener, `'onLogout'` or
/// `['onLogout', 64]`.
pub fn get_subscribed_events_method<'a>(arena: &'a Arena, indent: &str, listener: &str) -> Option<Node<'a>> {
    let code = format!(
        "\n\n{indent}/**\n{indent} * @return array<string, mixed>\n{indent} */\n{indent}public static function \
         getSubscribedEvents(): array\n{indent}{{\n{indent}    return [\\{LOGOUT_EVENT_CLASS}::class => \
         {listener}];\n{indent}}}"
    );
    let mut members = parse_members(arena, &code)?;
    if members.len() != 1 {
        return None;
    }
    members.pop()
}

/// The indentation of a class's members, four spaces when it declares none.
pub fn member_indent(class: &StmtClass<'_>) -> String {
    class
        .stmts
        .iter()
        .flatten()
        .map(indentation)
        .find(|indent| !indent.is_empty())
        .unwrap_or_else(|| "    ".to_string())
}
