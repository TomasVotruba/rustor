//! Replaces dispatching a RedispatchMessage, deprecated in Symfony 8.2, with dispatching the message itself under a
//! TransportNamesStamp.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Argument, ExprMethodCall, IntoNode, Node};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::{positional_arguments, string_value};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodeutil::move_leading_trivia;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::snippet::parse_expression;
use rustor_base::rule::internal::symfony::{append_to_list, is_identifier, is_instance_of, is_name, set_leading};

const MESSAGE_BUS_INTERFACE: &str = "Symfony\\Component\\Messenger\\MessageBusInterface";
const REDISPATCH_MESSAGE_CLASS: &str = "Symfony\\Component\\Messenger\\Message\\RedispatchMessage";
const ENVELOPE_CLASS: &str = "Symfony\\Component\\Messenger\\Envelope";
const TRANSPORT_NAMES_STAMP_NAME: &str = "Symfony\\Component\\Messenger\\Stamp\\TransportNamesStamp";

/// Turns `$bus->dispatch(new RedispatchMessage($message, 'async'))` into
/// `$bus->dispatch($message, [new \...\TransportNamesStamp('async')])`, on a receiver proven to be a message bus.
/// Empty transport names mean the routed senders since Symfony 8.2, so only a non-empty string or array literal
/// moves.
#[derive(Default)]
pub struct RedispatchMessageToTransportNamesStamp {
    class_registry: Option<Arc<Registry>>,
}

impl RedispatchMessageToTransportNamesStamp {
    /// Sees implementations of the bus among the scanned files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        RedispatchMessageToTransportNamesStamp {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for RedispatchMessageToTransportNamesStamp {
    fn name(&self) -> &'static str {
        "redispatch-message-to-transport-names-stamp"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut calls = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                let Some((message, transport_names)) = redispatch_arguments(call) else {
                    return;
                };
                if !is_non_empty_literal(transport_names)
                    || !call
                        .var
                        .as_ref()
                        .is_some_and(|receiver| is_instance_of(&resolver, receiver, scope, &[MESSAGE_BUS_INTERFACE]))
                {
                    return;
                }
                if is_instance_of(&resolver, message, scope, &[ENVELOPE_CLASS]) {
                    return;
                }
                calls.insert(node_address(node));
            });
        }
        if calls.is_empty() {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if !calls.contains(&node_address(node)) {
                return true;
            }
            let Node::ExprMethodCall(call) = node else {
                return true;
            };
            let Some(mut stamps) = parse_expression(arena, &format!("[new \\{TRANSPORT_NAMES_STAMP_NAME}(null)]"))
            else {
                return true;
            };
            let Some(Node::Argument(argument)) = call.args.as_mut().and_then(|arguments| arguments.first_mut()) else {
                return true;
            };
            let Some(redispatch) = argument.expr.take() else {
                return true;
            };
            changed = true;
            let Node::ExprNew(redispatch_new) = redispatch else {
                argument.expr = Some(redispatch);
                return true;
            };
            let mut exprs = redispatch_new
                .args
                .iter_mut()
                .flatten()
                .filter_map(|argument| match argument {
                    Node::Argument(argument) => argument.expr.take(),
                    _ => None,
                });
            let (Some(mut message), Some(mut transport_names)) = (exprs.next(), exprs.next()) else {
                return true;
            };
            drop(exprs);
            set_leading(arena, &mut transport_names, None);
            if let Node::ExprArray(array) = &mut stamps
                && let Some(Node::ExprArrayItem(item)) = array.items.as_mut().and_then(|items| items.first_mut())
                && let Some(Node::ExprNew(stamp_new)) = item.val.as_mut()
                && let Some(Node::Argument(stamp_argument)) =
                    stamp_new.args.as_mut().and_then(|arguments| arguments.first_mut())
            {
                stamp_argument.expr = Some(transport_names);
            }
            move_leading_trivia(arena, &Node::ExprNew(redispatch_new), &mut message);
            argument.expr = Some(message);
            let stamps_argument = Argument {
                expr: Some(stamps),
                ..Default::default()
            }
            .node(arena);
            append_to_list(arena, &mut call.args, &mut call.separator_tkns, stamps_argument);
            true
        });
        changed
    }
}

/// The message and transport names of `->dispatch(new RedispatchMessage($message, $transportNames))`.
fn redispatch_arguments<'t, 'a>(call: &'t ExprMethodCall<'a>) -> Option<(&'t Node<'a>, &'t Node<'a>)> {
    if !is_identifier(call.method.as_ref(), "dispatch") {
        return None;
    }
    let arguments = positional_arguments(call.args.as_deref().unwrap_or_default())?;
    let [argument] = arguments.as_slice() else {
        return None;
    };
    let Some(Node::ExprNew(redispatch)) = argument.expr.as_ref() else {
        return None;
    };
    if !is_name(
        redispatch.class.as_ref().and_then(resolved_name).unwrap_or_default(),
        REDISPATCH_MESSAGE_CLASS,
    ) {
        return None;
    }
    let redispatch_arguments = positional_arguments(redispatch.args.as_deref().unwrap_or_default())?;
    let [message, transport_names] = redispatch_arguments.as_slice() else {
        return None;
    };
    Some((message.expr.as_ref()?, transport_names.expr.as_ref()?))
}

/// Reports a non-empty string literal, or an array literal with an item that is no spread.
fn is_non_empty_literal(expr: &Node<'_>) -> bool {
    if let Some(value) = string_value(expr) {
        return !value.is_empty();
    }
    let Node::ExprArray(array) = expr else {
        return false;
    };
    array
        .items
        .iter()
        .flatten()
        .any(|item| matches!(item, Node::ExprArrayItem(item) if item.val.is_some() && item.ellipsis_tkn.is_none()))
}

#[cfg(test)]
mod tests {
    use super::RedispatchMessageToTransportNamesStamp;
    use rustor_base::testing::assert_rule;

    #[test]
    fn dispatches_the_message_under_a_transport_names_stamp() {
        assert_rule(
            &RedispatchMessageToTransportNamesStamp::default(),
            "<?php
use Symfony\\Component\\Messenger\\Message\\RedispatchMessage;
use Symfony\\Component\\Messenger\\MessageBusInterface;
function run(MessageBusInterface $bus, object $message): void
{
    $bus->dispatch(new RedispatchMessage($message, 'async'));
    $bus->dispatch(new RedispatchMessage($message, ['async', 'sync']));
}",
            "<?php
use Symfony\\Component\\Messenger\\Message\\RedispatchMessage;
use Symfony\\Component\\Messenger\\MessageBusInterface;
function run(MessageBusInterface $bus, object $message): void
{
    $bus->dispatch($message, [new \\Symfony\\Component\\Messenger\\Stamp\\TransportNamesStamp('async')]);
    $bus->dispatch($message, [new \\Symfony\\Component\\Messenger\\Stamp\\TransportNamesStamp(['async', 'sync'])]);
}",
        );
    }

    #[test]
    fn leaves_empty_or_unknown_transport_names_untouched() {
        let source = "<?php
use Symfony\\Component\\Messenger\\Message\\RedispatchMessage;
use Symfony\\Component\\Messenger\\MessageBusInterface;
function run(MessageBusInterface $bus, object $message, string $transportName): void
{
    $bus->dispatch(new RedispatchMessage($message));
    $bus->dispatch(new RedispatchMessage($message, ''));
    $bus->dispatch(new RedispatchMessage($message, []));
    $bus->dispatch(new RedispatchMessage($message, $transportName));
}";
        assert_rule(&RedispatchMessageToTransportNamesStamp::default(), source, source);
    }

    #[test]
    fn leaves_another_receiver_and_extra_stamps_untouched() {
        let source = "<?php
use Symfony\\Component\\Messenger\\Message\\RedispatchMessage;
use Symfony\\Component\\Messenger\\MessageBusInterface;
function run(SomeScheduler $scheduler, MessageBusInterface $bus, object $message): void
{
    $scheduler->dispatch(new RedispatchMessage($message, 'async'));
    $bus->dispatch(new RedispatchMessage($message, 'async'), []);
}";
        assert_rule(&RedispatchMessageToTransportNamesStamp::default(), source, source);
    }

    #[test]
    fn leaves_an_envelope_untouched() {
        let source = "<?php
use Symfony\\Component\\Messenger\\Envelope;
use Symfony\\Component\\Messenger\\Message\\RedispatchMessage;
use Symfony\\Component\\Messenger\\MessageBusInterface;
function run(MessageBusInterface $bus, Envelope $envelope): void
{
    $bus->dispatch(new RedispatchMessage($envelope, 'async'));
}";
        assert_rule(&RedispatchMessageToTransportNamesStamp::default(), source, source);
    }
}
