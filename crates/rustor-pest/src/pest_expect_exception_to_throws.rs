//! Expects an exception of a test call with throws() - port of Rector's ExpectExceptionToThrowsRector.

use std::sync::Arc;

use php_parser::ast::{Arena, ExprMethodCall, Node, Vec as ArenaVec};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::{positional_arguments, string_value};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect_mut, set_leading_trivia};
use rustor_base::rule::internal::pest::{is_rooted_in_test_call_with_closure, rename_method};
use rustor_base::rule::internal::tokens;

const EXCEPTION: &str = "expectException";
const MESSAGE: &str = "expectExceptionMessage";

/// Turns `it(...)->expectException(X::class)->expectExceptionMessage('Oops')` into `it(...)->throws(X::class, 'Oops')`.
#[derive(Default)]
pub struct PestExpectExceptionToThrows {
    signatures: Option<Arc<Collector>>,
}

impl PestExpectExceptionToThrows {
    pub fn new() -> Self {
        Self::default()
    }

    /// Also knows the classes declared in other files.
    pub fn with_signatures(signatures: Arc<Collector>) -> Self {
        PestExpectExceptionToThrows {
            signatures: Some(signatures),
        }
    }
}

impl Rule for PestExpectExceptionToThrows {
    fn name(&self) -> &'static str {
        "pest-expect-exception-to-throws"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let native = Collector::new();
        let signatures = self.signatures.as_deref().unwrap_or(&native);
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::ExprMethodCall(call) = node
                && call.var.as_ref().is_some_and(is_rooted_in_test_call_with_closure)
            {
                changed |= merge(context.arena, call, signatures) || rename(context.arena, call, signatures);
            }
            true
        });
        changed
    }
}

/// Makes a single throws() of both calls next to each other, in any order.
fn merge<'a>(arena: &'a Arena, call: &mut ExprMethodCall<'a>, signatures: &Collector) -> bool {
    let Some(Node::ExprMethodCall(previous)) = call.var.as_ref() else {
        return false;
    };
    let is_message_last = match (only_value(call, EXCEPTION), only_value(previous, EXCEPTION)) {
        (None, Some(class)) if only_value(call, MESSAGE).is_some() && is_class(class, signatures) => true,
        (Some(class), None) if only_value(previous, MESSAGE).is_some() && is_class(class, signatures) => false,
        _ => return false,
    };
    let Some(mut argument) = call.args.as_mut().and_then(ArenaVec::pop) else {
        return false;
    };
    let Some(Node::ExprMethodCall(throws)) = call.var.take() else {
        return false;
    };
    if let Some(arguments) = throws.args.as_mut() {
        if is_message_last {
            set_leading_trivia(arena, &mut argument, tokens::whitespace(arena, " "));
            arguments.push(argument);
        } else {
            if let Some(message) = arguments.first_mut() {
                set_leading_trivia(arena, message, tokens::whitespace(arena, " "));
            }
            set_leading_trivia(arena, &mut argument, None);
            arguments.insert(0, argument);
        }
    }
    throws
        .separator_tkns
        .get_or_insert_with(|| ArenaVec::new_in(arena))
        .insert(0, tokens::char_token(arena, b','));
    rename_method(arena, throws, "throws");
    std::mem::swap(call, throws);
    true
}

fn rename<'a>(arena: &'a Arena, call: &mut ExprMethodCall<'a>, signatures: &Collector) -> bool {
    let is_convertible = only_value(call, EXCEPTION).is_some_and(|class| is_class(class, signatures))
        || only_value(call, MESSAGE).is_some_and(is_message);
    if is_convertible {
        rename_method(arena, call, "throws");
    }
    is_convertible
}

/// The value of the only argument of a call of the method.
fn only_value<'t, 'a>(call: &'t ExprMethodCall<'a>, name: &str) -> Option<&'t Node<'a>> {
    if !identifier_name(call.method.as_ref())?.eq_ignore_ascii_case(name) {
        return None;
    }
    let arguments = positional_arguments(call.args.as_deref()?)?;
    let [argument] = arguments[..] else {
        return None;
    };
    argument.expr.as_ref()
}

/// throws() takes an interface or a missing class for a message.
fn is_class(value: &Node<'_>, signatures: &Collector) -> bool {
    let Node::ExprClassConstFetch(fetch) = value else {
        return false;
    };
    identifier_name(fetch.r#const.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("class"))
        && fetch
            .class
            .as_ref()
            .and_then(resolved_name)
            .is_some_and(|class| signatures.is_class(class))
}

/// throws() takes a message that is also a class name for the class.
fn is_message(value: &Node<'_>) -> bool {
    string_value(value).is_some_and(|message| {
        message
            .iter()
            .any(|byte| byte.is_ascii() && !byte.is_ascii_alphanumeric() && !matches!(byte, b'_' | b'\\'))
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::PestExpectExceptionToThrows;
    use rustor_base::testing::{assert_rule, collector};

    #[test]
    fn throws_a_class_or_a_message() {
        assert_rule(
            &PestExpectExceptionToThrows::new(),
            r"<?php
it('throws a class', function () {
})->expectException(RuntimeException::class);
test('throws a message', fn () => run())->expectExceptionMessage('No fake responses left');
it('throws in a chain', function () {
})->group('unit')->expectException(\LogicException::class)->skipOnWindows();",
            r"<?php
it('throws a class', function () {
})->throws(RuntimeException::class);
test('throws a message', fn () => run())->throws('No fake responses left');
it('throws in a chain', function () {
})->group('unit')->throws(\LogicException::class)->skipOnWindows();",
        );
    }

    #[test]
    fn merges_a_class_and_a_message() {
        assert_rule(
            &PestExpectExceptionToThrows::new(),
            "<?php
it('throws both', function () {
})->expectException(RuntimeException::class)->expectExceptionMessage('Oops');
it('throws both, message first', function () {
})->expectExceptionMessage('Oops')->expectException(RuntimeException::class);
it('throws both on own lines', function () {
})
    ->expectException(RuntimeException::class)
    ->expectExceptionMessage($message)
    ->group('unit');",
            "<?php
it('throws both', function () {
})->throws(RuntimeException::class, 'Oops');
it('throws both, message first', function () {
})->throws(RuntimeException::class, 'Oops');
it('throws both on own lines', function () {
})
    ->throws(RuntimeException::class, $message)
    ->group('unit');",
        );
    }

    #[test]
    fn keeps_an_interface_next_to_a_message() {
        assert_rule(
            &PestExpectExceptionToThrows::new(),
            "<?php
it('throws both', function () {
})->expectException(Throwable::class)->expectExceptionMessage('Not supported');",
            "<?php
it('throws both', function () {
})->expectException(Throwable::class)->throws('Not supported');",
        );
    }

    #[test]
    fn knows_the_classes_of_other_files() {
        let signatures = collector(&["<?php
namespace App;
class AppException extends \\Exception {}
interface AppFailure extends \\Throwable {}"]);
        assert_rule(
            &PestExpectExceptionToThrows::with_signatures(Arc::new(signatures)),
            "<?php
use App\\AppException;
use App\\AppFailure;
it('throws', function () {
})->expectException(AppException::class);
it('throws', function () {
})->expectException(AppFailure::class);",
            "<?php
use App\\AppException;
use App\\AppFailure;
it('throws', function () {
})->throws(AppException::class);
it('throws', function () {
})->expectException(AppFailure::class);",
        );
    }

    #[test]
    fn leaves_other_calls_untouched() {
        let source = "<?php
it('throws an interface', function () {
})->expectException(Throwable::class);
it('throws a missing class', function () {
})->expectException(SomeMissingException::class);
it('throws a variable', function () {
})->expectException($exceptionClass);
it('throws a class name', function () {
})->expectExceptionMessage('RuntimeException');
it('throws an empty message', function () {
})->expectExceptionMessage('');
it('throws a message variable', function () {
})->expectExceptionMessage($message);
it('sets the expectation inside', function () {
    $this->expectException(RuntimeException::class);
    test()->expectException(RuntimeException::class);
});
it('is a high order test')->expectException(RuntimeException::class);
$builder->expectException(RuntimeException::class);";
        assert_rule(&PestExpectExceptionToThrows::new(), source, source);
    }
}
