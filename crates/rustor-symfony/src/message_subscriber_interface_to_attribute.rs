//! Replaces MessageSubscriberInterface, deprecated in Symfony 6.2, with an #[AsMessageHandler] attribute on each
//! handling method.

use php_parser::ast::{ExprArray, Node, StmtClass, StmtClassMethod};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{name_text, text};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::phpstring;
use rustor_base::rule::internal::symfony::{
    MESSAGE_SUBSCRIBER_INTERFACE, add_as_message_handler, implements_directly, print_node, remove_implements, rename,
};

/// The attribute argument of a subscriber option.
fn option_argument(key: &str) -> Option<&'static str> {
    match key {
        "bus" => Some("bus"),
        "priority" => Some("priority"),
        "from_transport" | "fromTransport" => Some("fromTransport"),
        _ => None,
    }
}

/// Reads the yields of `getHandledMessages()`, puts `#[AsMessageHandler]` with the yielded options on each handling
/// method, renames `__invoke()` to `handle<Message>()` like Rector, then drops the method and the interface.
///
/// The class stays untouched unless every statement of getHandledMessages() is a yield it understands and every
/// handling method exists, so no handler is lost.
#[derive(Default)]
pub struct MessageSubscriberInterfaceToAttribute;

impl MessageSubscriberInterfaceToAttribute {
    pub fn new() -> Self {
        MessageSubscriberInterfaceToAttribute
    }
}

/// A handling method, by its index among the class statements.
struct Handler {
    index: usize,
    rename: Option<String>,
    arguments: Vec<String>,
}

impl Rule for MessageSubscriberInterfaceToAttribute {
    fn name(&self) -> &'static str {
        "message-subscriber-interface-to-attribute"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            if !implements_directly(class, MESSAGE_SUBSCRIBER_INTERFACE) {
                return true;
            }
            let Some(handled_messages) = find_method(class, "getHandledMessages") else {
                return true;
            };
            let Some(handlers) = read_handlers(class, handled_messages) else {
                return true;
            };
            let Some(statements) = class.stmts.as_mut() else {
                return true;
            };
            changed = true;
            for handler in handlers {
                let Some(method) = statements.get_mut(handler.index) else {
                    continue;
                };
                if let Some(name) = &handler.rename
                    && let Node::StmtClassMethod(typed) = method
                    && let Some(identifier) = typed.name.as_mut()
                {
                    rename(arena, identifier, name);
                }
                add_as_message_handler(arena, method, &handler.arguments.join(", "));
            }
            statements.remove(handled_messages);
            remove_implements(arena, class, MESSAGE_SUBSCRIBER_INTERFACE);
            true
        });
        changed
    }
}

fn read_handlers(class: &StmtClass<'_>, handled_messages: usize) -> Option<Vec<Handler>> {
    let Some(Node::StmtClassMethod(method)) = class.stmts.as_deref()?.get(handled_messages) else {
        return None;
    };
    let Some(Node::StmtStmtList(body)) = method.stmt.as_ref() else {
        return None;
    };
    let statements = body.stmts.as_deref().unwrap_or_default();
    if statements.is_empty() {
        return None;
    }
    let mut handlers = Vec::new();
    let mut renamed = false;
    for statement in statements {
        let Node::StmtExpression(expression) = statement else {
            return None;
        };
        let Some(Node::ExprYield(yielded)) = expression.expr.as_ref() else {
            return None;
        };
        let Some(key) = yielded.key.as_ref() else {
            let message_name = class_constant_short_name(yielded.val.as_ref());
            let invoke = find_method(class, "__invoke");
            let rename = format!("handle{}", message_name.clone().unwrap_or_default());
            let (Some(_), false, Some(invoke), None) = (message_name, renamed, invoke, find_method(class, &rename))
            else {
                return None;
            };
            renamed = true;
            handlers.push(Handler {
                index: invoke,
                rename: Some(rename),
                arguments: Vec::new(),
            });
            continue;
        };
        class_constant_short_name(Some(key))?;
        let Some(Node::ExprArray(options)) = yielded.val.as_ref() else {
            return None;
        };
        let (method_name, arguments) = read_options(options)?;
        let index = find_method(class, &method_name)?;
        handlers.push(Handler {
            index,
            rename: None,
            arguments,
        });
    }
    Some(handlers)
}

/// The method name and the attribute arguments of an options array of literal values.
fn read_options(options: &ExprArray<'_>) -> Option<(String, Vec<String>)> {
    let mut method_name = String::new();
    let mut arguments = Vec::new();
    for item in options.items.iter().flatten() {
        let Node::ExprArrayItem(item) = item else {
            return None;
        };
        if item.key.is_none() && item.val.is_none() {
            continue;
        }
        let Some(Node::ScalarString(key_node)) = item.key.as_ref() else {
            return None;
        };
        let (key, _) = phpstring::decode(key_node.value.unwrap_or_default())?;
        let value = item.val.as_ref().filter(|value| is_literal(value))?;
        if key == b"method" {
            let Node::ScalarString(value_node) = value else {
                return None;
            };
            let (name, _) = phpstring::decode(value_node.value.unwrap_or_default())?;
            method_name = String::from_utf8_lossy(&name).into_owned();
            continue;
        }
        let argument_name = option_argument(std::str::from_utf8(&key).ok()?)?;
        arguments.push(format!("{argument_name}: {}", print_node(value).trim()));
    }
    (!method_name.is_empty()).then_some((method_name, arguments))
}

fn is_literal(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::ScalarString(_) | Node::ScalarLnumber(_) | Node::ScalarDnumber(_)
    )
}

/// The last part of the class a `Foo::class` names, as written.
fn class_constant_short_name(node: Option<&Node<'_>>) -> Option<String> {
    let Some(Node::ExprClassConstFetch(fetch)) = node else {
        return None;
    };
    let Some(Node::Identifier(constant)) = fetch.r#const.as_ref() else {
        return None;
    };
    if !text(constant.value).eq_ignore_ascii_case("class") {
        return None;
    }
    let name = name_text(fetch.class.as_ref()?);
    if name.is_empty() {
        return None;
    }
    Some(name.rsplit('\\').next().unwrap_or_default().to_string())
}

/// The index among the class statements of the method of the name.
fn find_method(class: &StmtClass<'_>, name: &str) -> Option<usize> {
    class
        .stmts
        .iter()
        .flatten()
        .position(|statement| matches!(statement, Node::StmtClassMethod(method) if method_named(method, name)))
}

fn method_named(method: &StmtClassMethod<'_>, name: &str) -> bool {
    matches!(method.name.as_ref(), Some(Node::Identifier(identifier)) if text(identifier.value).eq_ignore_ascii_case(name))
}

#[cfg(test)]
mod tests {
    use super::MessageSubscriberInterfaceToAttribute;
    use rustor_base::testing::assert_rule;

    #[test]
    fn moves_the_yielded_handlers_to_attributes() {
        assert_rule(
            &MessageSubscriberInterfaceToAttribute::new(),
            r#"<?php
use Symfony\Component\Messenger\Handler\MessageSubscriberInterface;

class SmsNotificationHandler implements MessageSubscriberInterface
{
    public function __invoke(SmsNotification $message)
    {
    }

    public function handleOther(OtherSmsNotification $message)
    {
    }

    public static function getHandledMessages(): iterable
    {
        // handle this message on __invoke
        yield SmsNotification::class;

        yield OtherSmsNotification::class => [
            'method' => 'handleOther',
            'priority' => 12,
            'bus' => 'messenger.bus.default',
        ];
    }
}"#,
            r#"<?php
use Symfony\Component\Messenger\Handler\MessageSubscriberInterface;

class SmsNotificationHandler
{
    #[\Symfony\Component\Messenger\Attribute\AsMessageHandler]
    public function handleSmsNotification(SmsNotification $message)
    {
    }

    #[\Symfony\Component\Messenger\Attribute\AsMessageHandler(priority: 12, bus: 'messenger.bus.default')]
    public function handleOther(OtherSmsNotification $message)
    {
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_subscriber_returning_an_array_untouched() {
        assert_rule(
            &MessageSubscriberInterfaceToAttribute::new(),
            r#"<?php
use Symfony\Component\Messenger\Handler\MessageSubscriberInterface;

class SmsNotificationHandler implements MessageSubscriberInterface
{
    public function __invoke(SmsNotification $message)
    {
    }

    public static function getHandledMessages(): iterable
    {
        return [SmsNotification::class];
    }
}"#,
            r#"<?php
use Symfony\Component\Messenger\Handler\MessageSubscriberInterface;

class SmsNotificationHandler implements MessageSubscriberInterface
{
    public function __invoke(SmsNotification $message)
    {
    }

    public static function getHandledMessages(): iterable
    {
        return [SmsNotification::class];
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_subscriber_yielding_to_a_missing_method_untouched() {
        assert_rule(
            &MessageSubscriberInterfaceToAttribute::new(),
            r#"<?php
use Symfony\Component\Messenger\Handler\MessageSubscriberInterface;

class SmsNotificationHandler implements MessageSubscriberInterface
{
    public static function getHandledMessages(): iterable
    {
        yield SmsNotification::class => ['method' => 'missing'];
    }
}"#,
            r#"<?php
use Symfony\Component\Messenger\Handler\MessageSubscriberInterface;

class SmsNotificationHandler implements MessageSubscriberInterface
{
    public static function getHandledMessages(): iterable
    {
        yield SmsNotification::class => ['method' => 'missing'];
    }
}"#,
        );
    }
}
