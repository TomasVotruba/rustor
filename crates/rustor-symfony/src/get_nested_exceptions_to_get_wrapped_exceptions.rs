//! Replaces the HandlerFailedException `getNestedExceptions()` and `getNestedExceptionOfClass()` methods, removed in
//! Symfony 7.0, with `array_values()` of `getWrappedExceptions()`.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{ExprMethodCall, ExprVariable, IntoNode, Node};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::is_first_class_callable;
use rustor_base::rule::internal::nodeutil::{identifier_name, move_leading_trivia};
use rustor_base::rule::internal::nodewalk::{replace, set_leading_trivia};
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::snippet;
use rustor_base::rule::internal::symfony::{is_instance_of, rename};

const HANDLER_FAILED_EXCEPTION_CLASS: &str = "Symfony\\Component\\Messenger\\Exception\\HandlerFailedException";

/// Turns `$exception->getNestedExceptions()` into `array_values($exception->getWrappedExceptions())`, on a receiver
/// proven to be a HandlerFailedException.
#[derive(Default)]
pub struct GetNestedExceptionsToGetWrappedExceptions {
    class_registry: Option<Arc<Registry>>,
}

impl GetNestedExceptionsToGetWrappedExceptions {
    /// Sees subclasses of the exception among the scanned files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        GetNestedExceptionsToGetWrappedExceptions {
            class_registry: Some(class_registry),
        }
    }
}

fn call_address(call: &ExprMethodCall<'_>) -> usize {
    call as *const ExprMethodCall<'_> as usize
}

impl Rule for GetNestedExceptionsToGetWrappedExceptions {
    fn name(&self) -> &'static str {
        "get-nested-exceptions-to-get-wrapped-exceptions"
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
                if call.args.as_ref().is_some_and(|args| is_first_class_callable(args)) {
                    return;
                }
                let Some(name) = identifier_name(call.method.as_ref()) else {
                    return;
                };
                if !name.eq_ignore_ascii_case("getNestedExceptions")
                    && !name.eq_ignore_ascii_case("getNestedExceptionOfClass")
                {
                    return;
                }
                if call.var.as_ref().is_some_and(|receiver| {
                    is_instance_of(&resolver, receiver, scope, &[HANDLER_FAILED_EXCEPTION_CLASS])
                }) {
                    calls.insert(call_address(call));
                }
            });
        }
        if calls.is_empty() {
            return false;
        }
        let mut changed = false;
        replace(root, &mut |node| {
            let Node::ExprMethodCall(call) = node else {
                return None;
            };
            // the replacement wraps the call, so each call is replaced only once
            if !calls.remove(&call_address(call)) {
                return None;
            }
            changed = true;
            let mut wrapper = snippet::parse_expression(arena, "array_values(null)")?;
            if let Some(method) = call.method.as_mut() {
                rename(arena, method, "getWrappedExceptions");
            }
            let mut call = std::mem::replace(node, ExprVariable::default().node(arena));
            move_leading_trivia(arena, &call, &mut wrapper);
            set_leading_trivia(arena, &mut call, None);
            let Node::ExprFunctionCall(function_call) = &mut wrapper else {
                return None;
            };
            let Some(Node::Argument(argument)) = function_call.args.as_mut().and_then(|args| args.first_mut()) else {
                return None;
            };
            argument.expr = Some(call);
            Some(wrapper)
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn wraps_get_wrapped_exceptions_in_array_values() {
        assert_rule(
            &GetNestedExceptionsToGetWrappedExceptions::default(),
            "<?php
use Symfony\\Component\\Messenger\\Exception\\HandlerFailedException;
function run(HandlerFailedException $exception)
{
    $first = $exception->getNestedExceptions()[0];
    return $exception->getNestedExceptionOfClass(\\LogicException::class);
}",
            "<?php
use Symfony\\Component\\Messenger\\Exception\\HandlerFailedException;
function run(HandlerFailedException $exception)
{
    $first = array_values($exception->getWrappedExceptions())[0];
    return array_values($exception->getWrappedExceptions(\\LogicException::class));
}",
        );
    }

    #[test]
    fn leaves_a_receiver_of_another_type_untouched() {
        let source = "<?php
final class SkipOtherClass
{
    public function getNestedExceptions(): array
    {
        return [];
    }

    public function run(): array
    {
        return $this->getNestedExceptions();
    }
}";
        assert_rule(&GetNestedExceptionsToGetWrappedExceptions::default(), source, source);
    }

    #[test]
    fn leaves_an_untyped_receiver_untouched() {
        let source = "<?php
function run($exception)
{
    return $exception->getNestedExceptions();
}";
        assert_rule(&GetNestedExceptionsToGetWrappedExceptions::default(), source, source);
    }
}
