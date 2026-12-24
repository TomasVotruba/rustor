//! Inlines a mock that is created, never configured and passed once as an
//! argument: `$mock = $this->createMock(Foo::class); $this->run($mock);`
//! becomes `$this->run($this->createMock(Foo::class));`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Arena, Argument, Node, StmtClass};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier_name};
use rustor_base::rule::internal::nodewalk::{
    clone, inspect, inspect_mut, leading_token, remove_statements, rewrite_statements, set_leading_trivia, token_text,
};
use rustor_base::rule::internal::phpunit::{TestClasses, variable_name};
use rustor_base::rule::internal::variablescope::has_hidden_access;

/// The TestCase methods besides assertions whose arguments Rector keeps a
/// mock variable for.
const TEST_CASE_METHODS: [&str; 13] = [
    "createmock",
    "atleast",
    "atleastonce",
    "once",
    "never",
    "any",
    "exactly",
    "atmost",
    "throwexception",
    "expectexception",
    "expectexceptionmessage",
    "expectexceptioncode",
    "expectexceptionmessagematches",
];

/// Inlines bare createMock() assignments into their single use.
#[derive(Default)]
pub struct BareCreateMockAssignToDirectUse {
    class_registry: Option<Arc<Registry>>,
}

impl BareCreateMockAssignToDirectUse {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for BareCreateMockAssignToDirectUse {
    fn name(&self) -> &'static str {
        "bare-create-mock-assign-to-direct-use"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["createmock"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let abstract_classes = abstract_class_names(root);
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            if !test_classes.is_test_case(class) {
                return true;
            }
            let mut plan = plan_class(arena, class, &abstract_classes);
            if plan.removed.is_empty() {
                return true;
            }
            for statement in class.stmts.iter_mut().flatten() {
                let Node::StmtClassMethod(method) = statement else {
                    continue;
                };
                let Some(body) = method.stmt.as_mut() else {
                    continue;
                };
                inspect_mut(body, &mut |node| {
                    if let Node::Argument(argument) = node
                        && let Some(create_mock) = plan.replacements.remove(&key(&**argument))
                    {
                        argument.expr = Some(create_mock);
                        changed = true;
                    }
                    true
                });
                rewrite_statements(body, &mut |statements| {
                    if statements
                        .iter()
                        .any(|statement| plan.removed.contains(&statement_key(statement)))
                    {
                        changed = true;
                        remove_statements(arena, statements, &mut |statement| {
                            plan.removed.contains(&statement_key(statement))
                        });
                    }
                });
            }
            true
        });
        changed
    }
}

/// The edits decided for one class: the assignments to drop, and the
/// createMock() call each using argument takes, both known by address.
#[derive(Default)]
struct Plan<'a> {
    removed: HashSet<usize>,
    replacements: HashMap<usize, Node<'a>>,
}

fn key<T>(node: &T) -> usize {
    node as *const T as usize
}

fn statement_key(statement: &Node<'_>) -> usize {
    match statement {
        Node::StmtExpression(expression) => key(&**expression),
        _ => 0,
    }
}

/// The short names, lowercased, of the abstract classes declared in the file.
fn abstract_class_names(root: &Node<'_>) -> HashSet<String> {
    let mut names = HashSet::new();
    inspect(root, &mut |node| {
        let Node::StmtClass(class) = node else {
            return true;
        };
        let Some(name) = &class.name else {
            return true;
        };
        if class
            .modifiers
            .iter()
            .flatten()
            .any(|modifier| token_text(modifier).eq_ignore_ascii_case("abstract"))
        {
            names.insert(token_text(name).to_lowercase());
        }
        true
    });
    names
}

fn plan_class<'a>(arena: &'a Arena, class: &StmtClass<'a>, abstract_classes: &HashSet<String>) -> Plan<'a> {
    let mut plan = Plan::default();
    for statement in class.stmts.iter().flatten() {
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        if has_modifier(method, "static") {
            continue;
        }
        let Some(body @ Node::StmtStmtList(list)) = &method.stmt else {
            continue;
        };
        plan_list(
            arena,
            list.stmts.as_deref().unwrap_or_default(),
            body,
            abstract_classes,
            &mut plan,
        );
        inspect(body, &mut |node| match node {
            Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtClass(_) | Node::StmtFunction(_) => false,
            Node::StmtForeach(foreach) => {
                if let Some(Node::StmtStmtList(list)) = &foreach.stmt {
                    plan_list(
                        arena,
                        list.stmts.as_deref().unwrap_or_default(),
                        body,
                        abstract_classes,
                        &mut plan,
                    );
                }
                true
            }
            _ => true,
        });
    }
    plan
}

/// Plans moving each bare mock assignment of the list into the one argument
/// that uses it.
fn plan_list<'a>(
    arena: &'a Arena,
    statements: &[Node<'a>],
    method_body: &Node<'a>,
    abstract_classes: &HashSet<String>,
    plan: &mut Plan<'a>,
) {
    if statements.len() < 2 || has_hidden_access(method_body) {
        return;
    }
    for (index, statement) in statements.iter().enumerate() {
        let Some((name, create_mock)) = mock_assignment(statement, abstract_classes) else {
            continue;
        };
        let Some(argument) = single_argument_use(&statements[index + 1..], method_body, name) else {
            continue;
        };
        let mut create_mock = clone(arena, create_mock);
        if leading_token(&create_mock).is_some()
            && let Some(variable_leading) = argument.expr.as_ref().and_then(leading_token)
        {
            set_leading_trivia(arena, &mut create_mock, variable_leading.free_floating);
        }
        plan.replacements.insert(key(argument), create_mock);
        plan.removed.insert(statement_key(statement));
    }
}

/// Matches `$name = $this->createMock(Foo::class);` of a class not known to be
/// abstract.
fn mock_assignment<'t, 'a>(
    statement: &'t Node<'a>,
    abstract_classes: &HashSet<String>,
) -> Option<(&'a str, &'t Node<'a>)> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let Some(Node::ExprAssign(assign)) = &expression.expr else {
        return None;
    };
    let name = assign.var.as_ref().and_then(variable_name)?;
    if name == "this" {
        return None;
    }
    let call_node @ Node::ExprMethodCall(call) = assign.expr.as_ref()? else {
        return None;
    };
    if call.var.as_ref().and_then(variable_name) != Some("this") {
        return None;
    }
    if !identifier_name(call.method.as_ref()).is_some_and(|method| method.eq_ignore_ascii_case("createMock")) {
        return None;
    }
    let [Node::Argument(argument)] = call.args.as_deref().unwrap_or_default() else {
        return None;
    };
    if argument.name.is_some() || argument.variadic_tkn.is_some() {
        return None;
    }
    let class_name = class_constant(argument.expr.as_ref()?)?;
    let short_name = class_name.rsplit('\\').next().unwrap_or(class_name);
    if abstract_classes.contains(&short_name.to_lowercase()) {
        return None;
    }
    Some((name, call_node))
}

/// Reads `Foo::class`, the constant Rector resolves the mocked class from.
fn class_constant<'a>(expr: &Node<'a>) -> Option<&'a str> {
    let Node::ExprClassConstFetch(fetch) = expr else {
        return None;
    };
    if !identifier_name(fetch.r#const.as_ref()).is_some_and(|constant| constant.eq_ignore_ascii_case("class")) {
        return None;
    }
    let class = fetch.class.as_ref()?;
    if !matches!(
        class,
        Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_)
    ) {
        return None;
    }
    let resolved = resolved_name(class)?;
    if ["self", "static", "parent"]
        .iter()
        .any(|keyword| resolved.eq_ignore_ascii_case(keyword))
    {
        return None;
    }
    Some(resolved.strip_prefix('\\').unwrap_or(resolved))
}

/// The one place the variable is used after its assignment: a plain argument
/// of a method call, static call or `new` that is not a TestCase assertion.
/// Any other use keeps the variable.
fn single_argument_use<'t, 'a>(
    following: &'t [Node<'a>],
    method_body: &Node<'a>,
    name: &str,
) -> Option<&'t Argument<'a>> {
    // the assignment plus the one argument
    if count_variable(method_body, name) != 2 {
        return None;
    }
    let mut found = None;
    for statement in following {
        inspect(statement, &mut |node| {
            if found.is_some() {
                return false;
            }
            match node {
                Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtClass(_) | Node::StmtFunction(_) => {
                    return false;
                }
                Node::ExprMethodCall(call) => {
                    if !is_test_case_call(call.var.as_ref(), call.method.as_ref()) {
                        found = argument_named(call.args.as_deref(), name);
                    }
                }
                Node::ExprStaticCall(call) => {
                    if !is_test_case_call(call.class.as_ref(), call.call.as_ref()) {
                        found = argument_named(call.args.as_deref(), name);
                    }
                }
                Node::ExprNew(new) => found = argument_named(new.args.as_deref(), name),
                _ => {}
            }
            true
        });
        if found.is_some() {
            return found;
        }
    }
    None
}

/// Whether a call on `$this`, `self` or `static` is an assertion or another
/// TestCase helper.
fn is_test_case_call(receiver: Option<&Node<'_>>, method: Option<&Node<'_>>) -> bool {
    if receiver.and_then(variable_name).is_some_and(|name| name != "this") {
        return false;
    }
    if !matches!(receiver, Some(Node::ExprVariable(_))) {
        let text = receiver.map(token_text).unwrap_or_default().to_lowercase();
        if text != "self" && text != "static" {
            return false;
        }
    }
    let Some(name) = identifier_name(method) else {
        return false;
    };
    let lower = name.to_lowercase();
    lower.starts_with("assert") || TEST_CASE_METHODS.contains(&lower.as_str())
}

fn argument_named<'t, 'a>(arguments: Option<&'t [Node<'a>]>, name: &str) -> Option<&'t Argument<'a>> {
    arguments
        .unwrap_or_default()
        .iter()
        .find_map(|argument| match argument {
            Node::Argument(argument)
                if argument.variadic_tkn.is_none()
                    && argument.ampersand_tkn.is_none()
                    && argument.expr.as_ref().and_then(variable_name) == Some(name) =>
            {
                Some(&**argument)
            }
            _ => None,
        })
}

/// Counts every mention of the variable, nested closures included.
fn count_variable(node: &Node<'_>, name: &str) -> usize {
    let mut count = 0;
    inspect(node, &mut |child| {
        if variable_name(child) == Some(name) {
            count += 1;
        }
        true
    });
    count
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn inlines_a_bare_mock_passed_once() {
        let source = r"<?php
use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    public function test()
    {
        $someMock = $this->createMock(AnotherClass::class);
        $this->useMock($someMock);
    }
}";
        assert_rule(
            &BareCreateMockAssignToDirectUse::default(),
            source,
            r"<?php
use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    public function test()
    {
        $this->useMock($this->createMock(AnotherClass::class));
    }
}",
        );
    }

    #[test]
    fn inlines_a_bare_mock_into_a_new() {
        let source = r"<?php
final class SomeTest extends TestCase
{
    public function test()
    {
        $someMock = $this->createMock(AnotherClass::class);
        $anotherClass = new AnotherClass(1, 2, 3, $someMock);
    }
}";
        assert_rule(
            &BareCreateMockAssignToDirectUse::default(),
            source,
            r"<?php
final class SomeTest extends TestCase
{
    public function test()
    {
        $anotherClass = new AnotherClass(1, 2, 3, $this->createMock(AnotherClass::class));
    }
}",
        );
    }

    #[test]
    fn skips_a_mock_used_in_an_assertion() {
        let source = r"<?php
final class SkipIfAssert extends TestCase
{
    public function test()
    {
        $someMock = $this->createMock(AnotherClass::class);
        $anotherClass = new AnotherClass(1, 2, 3, $someMock);
        $this->assertSame($someMock, $anotherClass->getSomeMock());
    }
}";
        assert_rule(&BareCreateMockAssignToDirectUse::default(), source, source);
    }

    #[test]
    fn skips_a_mock_configured_or_passed_twice() {
        let source = r"<?php
final class SkipUsedAsMock extends TestCase
{
    public function test()
    {
        $someMock = $this->createMock(AnotherClass::class);
        $someMock->expects($this->atLeastOnce())->method('some');
        $this->useMock($someMock);

        $otherMock = $this->createMock(AnotherClass::class);
        $this->useMock($otherMock);
        $this->useMockAgain($otherMock);
    }
}";
        assert_rule(&BareCreateMockAssignToDirectUse::default(), source, source);
    }

    #[test]
    fn skips_a_mock_captured_by_a_closure() {
        let source = r"<?php
final class SkipIfUse extends TestCase
{
    public function test()
    {
        $someMock = $this->createMock(AnotherClass::class);
        $someClosure = function () use ($someMock) {
            return $someMock;
        };
    }
}";
        assert_rule(&BareCreateMockAssignToDirectUse::default(), source, source);
    }

    #[test]
    fn skips_a_mock_of_an_abstract_class() {
        let source = r"<?php
namespace App;

abstract class AbstractService
{
}

final class SkipAbstract extends TestCase
{
    public function test()
    {
        $someMock = $this->createMock(AbstractService::class);
        $this->useMock($someMock);
    }
}";
        assert_rule(&BareCreateMockAssignToDirectUse::default(), source, source);
    }
}
