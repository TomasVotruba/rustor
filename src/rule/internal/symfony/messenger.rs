//! The Messenger handler contracts and the attribute replacing them.

use php_parser::ast::{Arena, Node};

use crate::rule::internal::doctrineannotation::{append_groups, parse_attribute};

pub const MESSAGE_HANDLER_INTERFACE: &str = "Symfony\\Component\\Messenger\\Handler\\MessageHandlerInterface";
pub const MESSAGE_SUBSCRIBER_INTERFACE: &str = "Symfony\\Component\\Messenger\\Handler\\MessageSubscriberInterface";
pub const AS_MESSAGE_HANDLER_ATTRIBUTE: &str = "Symfony\\Component\\Messenger\\Attribute\\AsMessageHandler";

/// Appends `#[\...\AsMessageHandler(arguments)]` on its own line above a class or method.
pub fn add_as_message_handler<'a>(arena: &'a Arena, node: &mut Node<'a>, arguments: &str) -> bool {
    let mut text = format!("\\{AS_MESSAGE_HANDLER_ATTRIBUTE}");
    if !arguments.is_empty() {
        text.push_str(&format!("({arguments})"));
    }
    let Some(group) = parse_attribute(arena, &text) else {
        return false;
    };
    append_groups(arena, node, vec![group]);
    true
}
