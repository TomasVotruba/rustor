//! Replaces MessageHandlerInterface, deprecated in Symfony 6.2, with the #[AsMessageHandler] attribute.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Node, StmtClass};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodeutil::{has_attribute, text};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::objecttype::Resolver;
use rustor_base::rule::internal::phpstring;
use rustor_base::rule::internal::symfony::{
    AS_MESSAGE_HANDLER_ATTRIBUTE, MESSAGE_HANDLER_INTERFACE, add_as_message_handler, each_class, implements_directly,
    remove_implements,
};
use rustor_base::servicemap::{Attribute, Service, ServiceMap};

const MESSENGER_TAG: &str = "messenger.message_handler";

/// What a class gets.
enum Change {
    /// Drops the interface, adding the attribute unless the class is abstract.
    Interface { is_abstract: bool },
    /// Adds the attribute once per container handler service, with these arguments.
    Services(Vec<String>),
}

/// Drops `implements MessageHandlerInterface` and adds `#[AsMessageHandler]` to a handler class, also to one
/// inheriting the interface from a collected parent. An abstract class only loses the interface. A class registered
/// as a handler by tag in the Symfony container XML gets the attribute with the tag's options.
#[derive(Default)]
pub struct MessageHandlerInterfaceToAttribute {
    class_registry: Option<Arc<Registry>>,
    service_map: Option<Arc<ServiceMap>>,
}

impl MessageHandlerInterfaceToAttribute {
    /// Sees the interface through project-wide parents, and handlers tagged in the container.
    pub fn with_registry(class_registry: Option<Arc<Registry>>, service_map: Option<Arc<ServiceMap>>) -> Self {
        MessageHandlerInterfaceToAttribute {
            class_registry,
            service_map,
        }
    }
}

impl Rule for MessageHandlerInterfaceToAttribute {
    fn name(&self) -> &'static str {
        "message-handler-interface-to-attribute"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changes: HashMap<usize, Change> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            each_class(tree, &mut |class, class_name| {
                if has_attribute(
                    class.attr_groups.as_deref().unwrap_or_default(),
                    AS_MESSAGE_HANDLER_ATTRIBUTE,
                ) {
                    return;
                }
                let address = std::ptr::from_ref(&class.attributes) as usize;
                if !implements_directly(class, MESSAGE_HANDLER_INTERFACE)
                    && !resolver.is_subtype(class_name, MESSAGE_HANDLER_INTERFACE)
                {
                    let arguments = self.service_arguments(class_name);
                    if !arguments.is_empty() {
                        changes.insert(address, Change::Services(arguments));
                    }
                    return;
                }
                changes.insert(
                    address,
                    Change::Interface {
                        is_abstract: is_abstract(class),
                    },
                );
            });
        }
        if changes.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            let Some(change) = changes.get(&node_address(node)) else {
                return true;
            };
            match change {
                Change::Interface { is_abstract } => {
                    if let Node::StmtClass(class) = node {
                        remove_implements(arena, class, MESSAGE_HANDLER_INTERFACE);
                    }
                    if !is_abstract {
                        add_as_message_handler(arena, node, "");
                    }
                }
                Change::Services(arguments) => {
                    for arguments in arguments {
                        add_as_message_handler(arena, node, arguments);
                    }
                }
            }
            true
        });
        true
    }
}

impl MessageHandlerInterfaceToAttribute {
    /// The attribute arguments of each container handler service of the class whose tag handles it by __invoke,
    /// from the tag's options.
    fn service_arguments(&self, class_name: &str) -> Vec<String> {
        let Some(service_map) = self.service_map.as_deref() else {
            return Vec::new();
        };
        let class_name = class_name.strip_prefix('\\').unwrap_or(class_name);
        let mut all = Vec::new();
        for handler in service_map.services_by_tag(MESSENGER_TAG) {
            let handler_class = if handler.class.is_empty() {
                &handler.id
            } else {
                &handler.class
            };
            if !handler_class
                .strip_prefix('\\')
                .unwrap_or(handler_class)
                .eq_ignore_ascii_case(class_name)
            {
                continue;
            }
            let options = handler_options(handler);
            if option_value(&options, "method").is_some_and(|method| method != "__invoke") {
                continue;
            }
            all.push(attribute_arguments(&options));
        }
        all
    }
}

fn is_abstract(class: &StmtClass<'_>) -> bool {
    class
        .modifiers
        .iter()
        .flatten()
        .any(|modifier| matches!(modifier, Node::Identifier(identifier) if text(identifier.value) == "abstract"))
}

/// The data of the handler's last messenger tag, a truthy from_transport renamed to fromTransport and moved last, as
/// Rector's MessengerHelper does.
fn handler_options(handler: &Service) -> Vec<Attribute> {
    let mut options: Vec<Attribute> = Vec::new();
    for tag in &handler.tags {
        if tag.name == MESSENGER_TAG {
            options = tag.data.clone();
        }
    }
    let from_transport = match option_value(&options, "from_transport") {
        Some(value) if !value.is_empty() && value != "0" => value.to_string(),
        _ => return options,
    };
    let mut renamed: Vec<Attribute> = options
        .into_iter()
        .filter(|option| option.name != "from_transport")
        .collect();
    renamed.push(Attribute {
        name: "fromTransport".to_string(),
        value: from_transport,
    });
    renamed
}

fn option_value<'o>(options: &'o [Attribute], name: &str) -> Option<&'o str> {
    options
        .iter()
        .find(|option| option.name == name)
        .map(|option| option.value.as_str())
}

/// Renders the options as named arguments: a numeric value as a number, any other as a string, as Rector's
/// AttributeArrayNameInliner.
fn attribute_arguments(options: &[Attribute]) -> String {
    options
        .iter()
        .map(|option| format!("{}: {}", option.name, attribute_value(&option.value)))
        .collect::<Vec<_>>()
        .join(", ")
}

fn attribute_value(value: &str) -> String {
    if !is_numeric(value) {
        let quote = if value.contains('\'') && !value.contains('\n') {
            b'"'
        } else {
            b'\''
        };
        return String::from_utf8_lossy(&phpstring::encode(value.as_bytes(), quote)).into_owned();
    }
    let trimmed = value.trim();
    if let Ok(number) = trimmed.parse::<f64>()
        && number == number.trunc()
        && number.abs() < 9_223_372_036_854_775_808.0
    {
        return (number as i64).to_string();
    }
    trimmed.to_string()
}

fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

/// Whether the value matches `^\s*[+-]?(\d+(\.\d*)?|\.\d+)([eE][+-]?\d+)?\s*$`.
fn is_numeric(value: &str) -> bool {
    let bytes = value.as_bytes();
    let mut start = 0;
    let mut end = bytes.len();
    while start < end && is_space(bytes[start]) {
        start += 1;
    }
    while end > start && is_space(bytes[end - 1]) {
        end -= 1;
    }
    let bytes = &bytes[start..end];
    let mut index = 0;
    if matches!(bytes.first(), Some(b'+' | b'-')) {
        index += 1;
    }
    let digits = |from: usize| bytes[from..].iter().take_while(|byte| byte.is_ascii_digit()).count();
    let integer = digits(index);
    index += integer;
    if bytes.get(index) == Some(&b'.') {
        index += 1;
        let fraction = digits(index);
        if integer == 0 && fraction == 0 {
            return false;
        }
        index += fraction;
    } else if integer == 0 {
        return false;
    }
    if matches!(bytes.get(index), Some(b'e' | b'E')) {
        index += 1;
        if matches!(bytes.get(index), Some(b'+' | b'-')) {
            index += 1;
        }
        let exponent = digits(index);
        if exponent == 0 {
            return false;
        }
        index += exponent;
    }
    index == bytes.len()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::MessageHandlerInterfaceToAttribute;
    use rustor_base::servicemap::ServiceMap;
    use rustor_base::testing::assert_rule;

    #[test]
    fn replaces_the_interface_with_the_attribute() {
        assert_rule(
            &MessageHandlerInterfaceToAttribute::default(),
            r#"<?php
use Symfony\Component\Messenger\Handler\MessageHandlerInterface;

class SmsNotificationHandler implements MessageHandlerInterface
{
    public function __invoke(SmsNotification $message)
    {
    }
}"#,
            r#"<?php
use Symfony\Component\Messenger\Handler\MessageHandlerInterface;

#[\Symfony\Component\Messenger\Attribute\AsMessageHandler]
class SmsNotificationHandler
{
    public function __invoke(SmsNotification $message)
    {
    }
}"#,
        );
    }

    #[test]
    fn adds_the_attribute_below_an_existing_one_and_keeps_other_interfaces() {
        assert_rule(
            &MessageHandlerInterfaceToAttribute::default(),
            r#"<?php
use Symfony\Component\Messenger\Handler\MessageHandlerInterface;

#[\Acme\DemoAttribute]
class DemoSmsNotificationHandler implements MessageHandlerInterface, \Countable
{
}"#,
            r#"<?php
use Symfony\Component\Messenger\Handler\MessageHandlerInterface;

#[\Acme\DemoAttribute]
#[\Symfony\Component\Messenger\Attribute\AsMessageHandler]
class DemoSmsNotificationHandler implements \Countable
{
}"#,
        );
    }

    #[test]
    fn only_removes_the_interface_from_an_abstract_class_and_tags_its_child() {
        assert_rule(
            &MessageHandlerInterfaceToAttribute::default(),
            r#"<?php
use Symfony\Component\Messenger\Handler\MessageHandlerInterface;

abstract class AbstractHandler implements MessageHandlerInterface
{
}

class ChildHandler extends AbstractHandler
{
}"#,
            r#"<?php
use Symfony\Component\Messenger\Handler\MessageHandlerInterface;

abstract class AbstractHandler
{
}

#[\Symfony\Component\Messenger\Attribute\AsMessageHandler]
class ChildHandler extends AbstractHandler
{
}"#,
        );
    }

    #[test]
    fn leaves_a_class_with_the_attribute_untouched() {
        assert_rule(
            &MessageHandlerInterfaceToAttribute::default(),
            r#"<?php
use Symfony\Component\Messenger\Attribute\AsMessageHandler;

#[AsMessageHandler]
class SkipSmsNotificationHandler
{
}"#,
            r#"<?php
use Symfony\Component\Messenger\Attribute\AsMessageHandler;

#[AsMessageHandler]
class SkipSmsNotificationHandler
{
}"#,
        );
    }

    #[test]
    fn applies_with_container() {
        let service_map = ServiceMap::parse(
            r#"<container><services>
    <service id="App\SmsHandler">
        <tag name="messenger.message_handler" priority="10" from_transport="async"/>
    </service>
    <service id="manual.handler" class="App\MethodHandler">
        <tag name="messenger.message_handler" method="handle" from_transport=""/>
    </service>
</services></container>"#,
        )
        .expect("parse the container");
        assert_rule(
            &MessageHandlerInterfaceToAttribute::with_registry(None, Some(Arc::new(service_map))),
            r#"<?php
namespace App;

final class SmsHandler
{
}

final class MethodHandler
{
}"#,
            r#"<?php
namespace App;

#[\Symfony\Component\Messenger\Attribute\AsMessageHandler(priority: 10, fromTransport: 'async')]
final class SmsHandler
{
}

final class MethodHandler
{
}"#,
        );
    }
}
