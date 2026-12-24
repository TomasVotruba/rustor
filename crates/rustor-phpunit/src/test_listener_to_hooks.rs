//! Turns a PHPUnit `TestListener` into the PHPUnit 9 hook interfaces: empty
//! listener methods go, the others become `execute*` hook methods.

use php_parser::ast::{Arena, Node, Parameter, StmtClass, StmtClassMethod, Vec};
use php_parser::token::TokenId;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::blankline;
use rustor_base::rule::internal::methodparam::add_type;
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, identifier, identifier_name, move_leading_trivia};
use rustor_base::rule::internal::nodewalk::{inspect_mut, remove_statements, set_leading_trivia};
use rustor_base::rule::internal::tokens;
use rustor_base::rule::internal::variablescope::{count_variable, has_hidden_access};

const TEST_LISTENER: &str = "PHPUnit\\Framework\\TestListener";

/// A listener method, the hook replacing it, and how its parameters change.
struct Hook {
    listener_method: &'static str,
    interface: &'static str,
    method: &'static str,
    signature: Signature,
}

/// The parameters of a listener method against those of its hook.
#[derive(Clone, Copy)]
enum Signature {
    /// `(Test $test, X $e, float $time)` to `(string $test, string $message, float $time)`.
    Outcome,
    /// `(Test $test)` to `(string $test)`.
    Test,
    /// `(Test $test, float $time)` to `(string $test, float $time)`.
    TestWithTime,
    /// `(TestSuite $suite)` to `()`.
    Suite,
}

const HOOKS: &[Hook] = &[
    hook(
        "addIncompleteTest",
        "AfterIncompleteTestHook",
        "executeAfterIncompleteTest",
        Signature::Outcome,
    ),
    hook(
        "addRiskyTest",
        "AfterRiskyTestHook",
        "executeAfterRiskyTest",
        Signature::Outcome,
    ),
    hook(
        "addSkippedTest",
        "AfterSkippedTestHook",
        "executeAfterSkippedTest",
        Signature::Outcome,
    ),
    hook(
        "addError",
        "AfterTestErrorHook",
        "executeAfterTestError",
        Signature::Outcome,
    ),
    hook(
        "addFailure",
        "AfterTestFailureHook",
        "executeAfterTestFailure",
        Signature::Outcome,
    ),
    hook(
        "addWarning",
        "AfterTestWarningHook",
        "executeAfterTestWarning",
        Signature::Outcome,
    ),
    hook("startTest", "BeforeTestHook", "executeBeforeTest", Signature::Test),
    hook("endTest", "AfterTestHook", "executeAfterTest", Signature::TestWithTime),
    hook(
        "startTestSuite",
        "BeforeFirstTestHook",
        "executeBeforeFirstTest",
        Signature::Suite,
    ),
    hook(
        "endTestSuite",
        "AfterLastTestHook",
        "executeAfterLastTest",
        Signature::Suite,
    ),
];

const fn hook(
    listener_method: &'static str,
    interface: &'static str,
    method: &'static str,
    signature: Signature,
) -> Hook {
    Hook {
        listener_method,
        interface,
        method,
        signature,
    }
}

/// Refactors a class implementing `TestListener` to the hook interfaces. The
/// hooks pass the test as a string and no suite, so a method whose body reads
/// a parameter the hook no longer passes keeps the whole class as it is.
pub struct TestListenerToHooks;

impl Rule for TestListenerToHooks {
    fn name(&self) -> &'static str {
        "test-listener-to-hooks"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClass(class) = node
                && implements_test_listener(class)
                && let Some(hooks) = convertible_hooks(class)
            {
                refactor(arena, class, &hooks);
                changed = true;
            }
            true
        });
        changed
    }
}

fn implements_test_listener(class: &StmtClass<'_>) -> bool {
    class.implements.iter().flatten().any(is_test_listener)
}

fn is_test_listener(name: &Node<'_>) -> bool {
    resolved_name(name).is_some_and(|resolved| resolved.eq_ignore_ascii_case(TEST_LISTENER))
}

fn listener_hook(method: &StmtClassMethod<'_>) -> Option<&'static Hook> {
    let name = identifier_name(method.name.as_ref())?;
    HOOKS
        .iter()
        .find(|hook| hook.listener_method.eq_ignore_ascii_case(name))
}

/// Whether the listener method has no statement, so it can go.
fn is_empty(method: &StmtClassMethod<'_>) -> bool {
    match &method.stmt {
        Some(Node::StmtStmtList(body)) => body.stmts.as_deref().unwrap_or_default().is_empty(),
        Some(_) => false,
        None => true,
    }
}

/// The hooks the class turns into, in method order, or None when a non-empty
/// listener method cannot become its hook safely.
fn convertible_hooks(class: &StmtClass<'_>) -> Option<std::vec::Vec<&'static Hook>> {
    let mut hooks = std::vec::Vec::new();
    for statement in class.stmts.iter().flatten() {
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        let Some(hook) = listener_hook(method) else {
            continue;
        };
        if is_empty(method) {
            continue;
        }
        if !is_convertible(method, hook.signature) {
            return None;
        }
        hooks.push(hook);
    }
    Some(hooks)
}

fn is_convertible(method: &StmtClassMethod<'_>, signature: Signature) -> bool {
    let Some(body) = &method.stmt else {
        return false;
    };
    let parameters = method.params.as_deref().unwrap_or_default();
    let (count, dropped) = match signature {
        Signature::Outcome => (3, 2),
        Signature::Test => (1, 1),
        Signature::TestWithTime => (2, 1),
        Signature::Suite => (1, 1),
    };
    if parameters.len() != count || has_hidden_access(body) {
        return false;
    }
    parameters.iter().enumerate().all(|(index, parameter)| {
        let Node::Parameter(parameter) = parameter else {
            return false;
        };
        if !is_plain(parameter) {
            return false;
        }
        index >= dropped || variable_name(parameter).is_some_and(|name| count_variable(body, name) == 0)
    })
}

/// A by-value, non-variadic parameter without a default or promotion.
fn is_plain(parameter: &Parameter<'_>) -> bool {
    parameter.ampersand_tkn.is_none()
        && parameter.variadic_tkn.is_none()
        && parameter.default_value.is_none()
        && parameter.modifiers.as_deref().unwrap_or_default().is_empty()
}

fn variable_name<'a>(parameter: &Parameter<'a>) -> Option<&'a str> {
    match &parameter.var {
        Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()),
        _ => None,
    }
}

fn refactor<'a>(arena: &'a Arena, class: &mut StmtClass<'a>, hooks: &[&'static Hook]) {
    if let Some(statements) = &mut class.stmts {
        let count = statements.len();
        remove_statements(
            arena,
            statements,
            &mut |statement| matches!(statement, Node::StmtClassMethod(method) if listener_hook(method).is_some() && is_empty(method)),
        );
        for statement in statements.iter_mut() {
            if let Node::StmtClassMethod(method) = statement
                && let Some(hook) = listener_hook(method)
            {
                to_hook_method(arena, method, hook);
            }
        }
        // Rector prints the members afresh once one is gone
        if statements.len() != count {
            blankline::collapse(arena, statements, &mut class.close_curly_bracket_tkn);
        }
    }
    rewrite_implements(arena, class, hooks);
}

fn to_hook_method<'a>(arena: &'a Arena, method: &mut StmtClassMethod<'a>, hook: &Hook) {
    if let Some(name) = &mut method.name {
        let mut renamed = identifier(arena, TokenId::T_STRING, hook.method);
        move_leading_trivia(arena, name, &mut renamed);
        *name = renamed;
    }
    if matches!(hook.signature, Signature::Suite) {
        method.params = Some(Vec::new_in(arena));
        method.separator_tkns = None;
        return;
    }
    let string_typed = match hook.signature {
        Signature::Outcome => 2,
        _ => 1,
    };
    for parameter in method.params.iter_mut().flatten().take(string_typed) {
        if let Node::Parameter(parameter) = parameter {
            type_as_string(arena, parameter);
        }
    }
}

fn type_as_string<'a>(arena: &'a Arena, parameter: &mut Parameter<'a>) {
    match &mut parameter.r#type {
        Some(old_type) => {
            let mut string_type = identifier(arena, TokenId::T_STRING, "string");
            move_leading_trivia(arena, old_type, &mut string_type);
            *old_type = string_type;
        }
        None => add_type(arena, parameter, "string"),
    }
}

/// Drops `TestListener` from the implemented interfaces and adds the hooks,
/// dropping the `implements` keyword when nothing is left.
fn rewrite_implements<'a>(arena: &'a Arena, class: &mut StmtClass<'a>, hooks: &[&'static Hook]) {
    let mut interfaces: std::vec::Vec<Node<'a>> = class
        .implements
        .take()
        .into_iter()
        .flatten()
        .filter(|name| !is_test_listener(name))
        .collect();
    for hook in hooks {
        let interface = format!("PHPUnit\\Runner\\{}", hook.interface);
        let implemented = interfaces
            .iter()
            .any(|name| resolved_name(name).is_some_and(|resolved| resolved.eq_ignore_ascii_case(&interface)));
        if !implemented {
            interfaces.push(fully_qualified_name(arena, &interface, None));
        }
    }

    if interfaces.is_empty() {
        class.implements_tkn = None;
        class.implements_separator_tkns = None;
        return;
    }
    let mut implements = Vec::with_capacity_in(interfaces.len(), arena);
    let mut separators = Vec::new_in(arena);
    for (index, mut interface) in interfaces.into_iter().enumerate() {
        if index > 0 {
            separators.push(tokens::char_token(arena, b','));
        }
        set_leading_trivia(arena, &mut interface, tokens::whitespace(arena, " "));
        implements.push(interface);
    }
    class.implements = Some(implements);
    class.implements_separator_tkns = Some(separators);
}

#[cfg(test)]
mod tests {
    use super::TestListenerToHooks;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        let expected = if expected.is_empty() { source } else { expected };
        assert_rule(&TestListenerToHooks, source, expected);
    }

    #[test]
    fn turns_listener_methods_into_hooks() {
        check(
            r"<?php

namespace App\Tests;

use PHPUnit\Framework\AssertionFailedError;
use PHPUnit\Framework\Test;
use PHPUnit\Framework\TestListener;
use PHPUnit\Framework\TestSuite;
use PHPUnit\Framework\Warning;

final class BeforeListHook implements TestListener
{
    public function addError(Test $test, \Throwable $t, float $time): void
    {
    }

    public function addWarning(Test $test, Warning $e, float $time): void
    {
    }

    public function addFailure(Test $test, AssertionFailedError $e, float $time): void
    {
    }

    public function addIncompleteTest(Test $test, \Throwable $t, float $time): void
    {
    }

    public function addRiskyTest(Test $test, \Throwable $t, float $time): void
    {
    }

    public function addSkippedTest(Test $test, \Throwable $t, float $time): void
    {
    }

    public function startTestSuite(TestSuite $suite): void
    {
    }

    public function endTestSuite(TestSuite $suite): void
    {
    }

    public function startTest(Test $test): void
    {
        echo 'start test!';
    }

    public function endTest(Test $test, float $time): void
    {
        dump($time);
    }
}
",
            r"<?php

namespace App\Tests;

use PHPUnit\Framework\AssertionFailedError;
use PHPUnit\Framework\Test;
use PHPUnit\Framework\TestListener;
use PHPUnit\Framework\TestSuite;
use PHPUnit\Framework\Warning;

final class BeforeListHook implements \PHPUnit\Runner\BeforeTestHook, \PHPUnit\Runner\AfterTestHook
{
    public function executeBeforeTest(string $test): void
    {
        echo 'start test!';
    }
    public function executeAfterTest(string $test, float $time): void
    {
        dump($time);
    }
}
",
        );
    }

    #[test]
    fn clears_a_listener_with_only_empty_methods() {
        check(
            r"<?php

use PHPUnit\Framework\Test;
use PHPUnit\Framework\TestListener;
use PHPUnit\Framework\TestSuite;

final class SomeListener implements TestListener
{
    public function addError(Test $test, \Throwable $t, float $time): void
    {
    }

    public function startTestSuite(TestSuite $suite): void
    {
    }

    public function startTest(Test $test): void
    {
    }

    public function endTest(Test $test, float $time): void
    {
    }
}
",
            r"<?php

use PHPUnit\Framework\Test;
use PHPUnit\Framework\TestListener;
use PHPUnit\Framework\TestSuite;

final class SomeListener
{
}
",
        );
    }

    #[test]
    fn retypes_outcome_and_drops_suite_parameters() {
        check(
            r"<?php

final class SomeListener implements \PHPUnit\Framework\TestListener, \Countable
{
    public function addFailure(\PHPUnit\Framework\Test $test, \PHPUnit\Framework\AssertionFailedError $e, float $time): void
    {
        $this->failures += $time;
    }

    public function endTestSuite(\PHPUnit\Framework\TestSuite $suite): void
    {
        echo 'done';
    }
}
",
            r"<?php

final class SomeListener implements \Countable, \PHPUnit\Runner\AfterTestFailureHook, \PHPUnit\Runner\AfterLastTestHook
{
    public function executeAfterTestFailure(string $test, string $e, float $time): void
    {
        $this->failures += $time;
    }

    public function executeAfterLastTest(): void
    {
        echo 'done';
    }
}
",
        );
    }

    #[test]
    fn skips_a_listener_reading_the_test_object() {
        check(
            r"<?php

use PHPUnit\Framework\Test;
use PHPUnit\Framework\TestListener;

final class SomeListener implements TestListener
{
    public function addError(Test $test, \Throwable $t, float $time): void
    {
    }

    public function startTest(Test $test): void
    {
        echo $test->getName();
    }
}
",
            "",
        );
    }

    #[test]
    fn skips_a_listener_reading_the_exception() {
        check(
            r"<?php

final class SomeListener implements \PHPUnit\Framework\TestListener
{
    public function addError(\PHPUnit\Framework\Test $test, \Throwable $t, float $time): void
    {
        log($t->getMessage());
    }
}
",
            "",
        );
    }

    #[test]
    fn skips_a_listener_reading_the_suite() {
        check(
            r"<?php

final class SomeListener implements \PHPUnit\Framework\TestListener
{
    public function startTestSuite(\PHPUnit\Framework\TestSuite $suite): void
    {
        echo $suite->getName();
    }
}
",
            "",
        );
    }

    #[test]
    fn skips_a_class_not_implementing_the_listener() {
        check(
            r"<?php

final class SomeListener
{
    public function startTest(Test $test): void
    {
    }
}
",
            "",
        );
    }
}
