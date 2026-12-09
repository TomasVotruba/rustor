//! Replaces a string cast of a TranslatableMessage, deprecated in Symfony 7.4, with getMessage().

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodeutil::move_leading_trivia;
use rustor_base::rule::internal::nodewalk::replace;
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::precedence::wrap;
use rustor_base::rule::internal::snippet::parse_expression;
use rustor_base::rule::internal::symfony::is_instance_of;

const TRANSLATABLE_MESSAGE_CLASS: &str = "Symfony\\Component\\Translation\\TranslatableMessage";

/// Turns `(string) $message` into `$message->getMessage()`, on a value proven to be a TranslatableMessage.
#[derive(Default)]
pub struct TranslatableMessageStringCastToGetMessage {
    class_registry: Option<Arc<Registry>>,
}

impl TranslatableMessageStringCastToGetMessage {
    /// Sees subclasses of the message among the scanned files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        TranslatableMessageStringCastToGetMessage {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for TranslatableMessageStringCastToGetMessage {
    fn name(&self) -> &'static str {
        "translatable-message-string-cast-to-get-message"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut casts: HashSet<usize> = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                if let Node::ExprCastString(cast) = node
                    && cast
                        .expr
                        .as_ref()
                        .is_some_and(|expr| is_instance_of(&resolver, expr, scope, &[TRANSLATABLE_MESSAGE_CLASS]))
                {
                    casts.insert(node_address(node));
                }
            });
        }
        if casts.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        replace(root, &mut |node| {
            if !casts.contains(&node_address(node)) {
                return None;
            }
            let mut call = parse_expression(arena, "$message->getMessage()")?;
            let Node::ExprMethodCall(method_call) = &mut call else {
                return None;
            };
            let Node::ExprCastString(cast) = node else {
                return None;
            };
            let expr = cast.expr.take()?;
            changed = true;
            method_call.var = Some(dereferenceable(arena, expr));
            move_leading_trivia(arena, node, &mut call);
            Some(call)
        });
        changed
    }
}

/// Wraps an expression a method cannot be called on directly, such as a `new`, in brackets.
fn dereferenceable<'a>(arena: &'a php_parser::ast::Arena, expr: Node<'a>) -> Node<'a> {
    match expr {
        Node::ExprVariable(_)
        | Node::ExprPropertyFetch(_)
        | Node::ExprNullsafePropertyFetch(_)
        | Node::ExprStaticPropertyFetch(_)
        | Node::ExprMethodCall(_)
        | Node::ExprNullsafeMethodCall(_)
        | Node::ExprStaticCall(_)
        | Node::ExprFunctionCall(_)
        | Node::ExprArrayDimFetch(_)
        | Node::ExprBrackets(_) => expr,
        _ => wrap(arena, expr),
    }
}

#[cfg(test)]
mod tests {
    use super::TranslatableMessageStringCastToGetMessage;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&TranslatableMessageStringCastToGetMessage::default(), source, expected);
    }

    #[test]
    fn replaces_the_cast_with_get_message() {
        check(
            r#"<?php
use Symfony\Component\Translation\TranslatableMessage;
function run(TranslatableMessage $translatableMessage): string
{
    return (string) $translatableMessage;
}"#,
            r#"<?php
use Symfony\Component\Translation\TranslatableMessage;
function run(TranslatableMessage $translatableMessage): string
{
    return $translatableMessage->getMessage();
}"#,
        );
    }

    #[test]
    fn replaces_the_cast_of_a_new_message() {
        check(
            r#"<?php
use Symfony\Component\Translation\TranslatableMessage;
$text = (string) new TranslatableMessage('hello');"#,
            r#"<?php
use Symfony\Component\Translation\TranslatableMessage;
$text = (new TranslatableMessage('hello'))->getMessage();"#,
        );
    }

    #[test]
    fn leaves_another_object_untouched() {
        let source = r#"<?php
function run(\Stringable $stringable): string
{
    return (string) $stringable;
}"#;
        check(source, source);
    }

    #[test]
    fn leaves_an_untyped_value_untouched() {
        let source = r#"<?php
function run($message): string
{
    return (string) $message;
}"#;
        check(source, source);
    }
}
