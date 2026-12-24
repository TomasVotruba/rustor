//! Replaces a test's mock of a Doctrine entity or document with a real
//! instance: the createMock() becomes `new Entity()`, a mocked getter or isser
//! becomes a call of its setter with the configured value, a mocked setter is
//! dropped, and the variable loses its "Mock" suffix.
//!
//! A mock moves only when every step is proven: the class is collected, maps an
//! entity in its docblock, is not abstract and takes no constructor argument;
//! each mocked getter or isser has its setter declared, with willReturn() and
//! no with(); every configuration statement is a plain
//! expects()/method()/with()/willReturn() chain; and the variable is otherwise
//! only passed as an argument.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Arena, ExprNew, IntoNode, Node};
use php_parser::token::TokenId;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classscope;
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, identifier_name};
use rustor_base::rule::internal::nodewalk::{
    inspect, inspect_mut, leading_token, remove_statements, rewrite_statements,
};
use rustor_base::rule::internal::phpstring;
use rustor_base::rule::internal::phpunit::{
    TestClasses, call_name, call_positional_arguments, new_this_call, variable_name,
};
use rustor_base::rule::internal::tokens;
use rustor_base::rule::internal::variablescope::has_hidden_access;

/// Turns entity mocks into real instances.
#[derive(Default)]
pub struct EntityDocumentCreateMockToDirectNew {
    signatures: Option<Arc<Collector>>,
    class_registry: Option<Arc<Registry>>,
}

impl EntityDocumentCreateMockToDirectNew {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads the mocked classes from the project-wide collector.
    pub fn with_collector(signatures: Arc<Collector>) -> Self {
        Self {
            signatures: Some(signatures),
            class_registry: None,
        }
    }

    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

/// The edits decided for the file, every node known by address.
#[derive(Default)]
struct Plan {
    /// variable -> its new name, `$` included
    renames: HashMap<usize, String>,
    /// createMock() assignment -> the class to instantiate
    new_instances: HashMap<usize, String>,
    /// configuration statement -> the setter replacing it
    setters: HashMap<usize, String>,
    /// configuration statements to drop
    removed: HashSet<usize>,
}

/// One `$name = $this->createMock(Entity::class);` statement.
struct MockedEntity {
    name: String,
    class_name: String,
    assign: usize,
    assign_var: usize,
}

/// One statement configuring the mock: the setter that replaces it, or none
/// when the statement is dropped.
struct Configuration {
    statement: usize,
    root: usize,
    setter: Option<String>,
}

impl Rule for EntityDocumentCreateMockToDirectNew {
    fn name(&self) -> &'static str {
        "entity-document-create-mock-to-direct-new"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let Some(signatures) = self.signatures.as_deref() else {
            return false;
        };
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let mut plan = Plan::default();
        classscope::walk(root, &mut |node, scope| {
            let Node::StmtClassMethod(method) = node else {
                return true;
            };
            if !test_classes.in_test_case(scope) {
                return true;
            }
            if let Some(Node::StmtStmtList(body)) = &method.stmt
                && !has_hidden_access(node)
            {
                plan_method(signatures, node, body.stmts.as_deref().unwrap_or_default(), &mut plan);
            }
            false
        });
        if plan.new_instances.is_empty() {
            return false;
        }
        apply_plan(context.arena, root, &plan);
        true
    }
}

fn plan_method(signatures: &Collector, method: &Node<'_>, statements: &[Node<'_>], plan: &mut Plan) {
    let mut taken_names = variable_names(method);
    for mock in mocked_entities(signatures, statements) {
        let new_name = mock.name.replace("Mock", "");
        if new_name.is_empty() || (new_name != mock.name && taken_names.contains(&new_name)) {
            continue;
        }
        let Some(configurations) = configurations(signatures, statements, &mock) else {
            continue;
        };
        let Some(occurrences) = occurrences_only_as_arguments(method, &mock, &configurations) else {
            continue;
        };

        for configured in configurations {
            match configured.setter {
                Some(setter) => {
                    plan.setters.insert(configured.statement, setter);
                }
                None => {
                    plan.removed.insert(configured.statement);
                }
            }
        }
        plan.new_instances.insert(mock.assign, mock.class_name);
        for variable in occurrences {
            plan.renames.insert(variable, format!("${new_name}"));
        }
        taken_names.insert(new_name);
    }
}

fn apply_plan<'a>(arena: &'a Arena, root: &mut Node<'a>, plan: &Plan) {
    inspect_mut(root, &mut |node| {
        match node {
            Node::ExprVariable(variable) => {
                if let Some(name) = plan.renames.get(&address(&**variable))
                    && let Some(Node::Identifier(identifier)) = &mut variable.name
                {
                    let token = match identifier.identifier_tkn {
                        Some(token) => tokens::with_value(arena, token, name),
                        None => tokens::token(arena, TokenId::T_VARIABLE, name),
                    };
                    identifier.identifier_tkn = Some(token);
                    identifier.value = token.value;
                }
            }
            Node::ExprAssign(assign) => {
                if let Some(class_name) = plan.new_instances.get(&address(&**assign))
                    && let Some(replaced) = &assign.expr
                {
                    assign.expr = Some(new_instance(arena, class_name, replaced));
                }
            }
            _ => {}
        }
        true
    });
    rewrite_statements(root, &mut |statements| {
        for statement in statements.iter_mut() {
            if let Node::StmtExpression(expression) = statement
                && let Some(setter) = plan.setters.get(&address(&**expression))
                && let Some(chain) = expression.expr.take()
            {
                expression.expr = Some(setter_call(arena, chain, setter));
            }
        }
        if statements
            .iter()
            .any(|statement| plan.removed.contains(&statement_key(statement)))
        {
            remove_statements(arena, statements, &mut |statement| {
                plan.removed.contains(&statement_key(statement))
            });
        }
    });
}

/// Turns `$root->...->willReturn($value)` into `$root->setter($value)`.
fn setter_call<'a>(arena: &'a Arena, chain: Node<'a>, setter: &str) -> Node<'a> {
    let mut value = None;
    let mut current = chain;
    while let Node::ExprMethodCall(call) = &mut current {
        if identifier_name(call.method.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("willReturn"))
            && let Some(Node::Argument(argument)) = call.args.as_mut().and_then(|arguments| arguments.first_mut())
        {
            value = argument.expr.take();
        }
        let Some(var) = call.var.take() else {
            break;
        };
        current = var;
    }
    let mut call = new_this_call(arena, setter, value.into_iter().collect());
    if let Node::ExprMethodCall(typed) = &mut call {
        typed.var = Some(current);
    }
    call
}

/// Builds `new \Entity()` in place of the replaced createMock().
fn new_instance<'a>(arena: &'a Arena, class_name: &str, replaced: &Node<'a>) -> Node<'a> {
    let leading = leading_token(replaced).and_then(|token| token.free_floating);
    ExprNew {
        new_tkn: Some(tokens::with_trivia(
            arena,
            tokens::token(arena, TokenId::T_NEW, "new"),
            leading,
        )),
        class: Some(fully_qualified_name(arena, class_name, tokens::whitespace(arena, " "))),
        open_parenthesis_tkn: Some(tokens::char_token(arena, b'(')),
        close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
        ..Default::default()
    }
    .node(arena)
}

fn address<T>(node: &T) -> usize {
    node as *const T as usize
}

fn statement_key(statement: &Node<'_>) -> usize {
    match statement {
        Node::StmtExpression(expression) => address(&**expression),
        _ => 0,
    }
}

fn variable_key(node: &Node<'_>) -> Option<usize> {
    match node {
        Node::ExprVariable(variable) => Some(address(&**variable)),
        _ => None,
    }
}

/// Finds the top-level createMock() assignments of a collected, instantiable
/// entity class.
fn mocked_entities(signatures: &Collector, statements: &[Node<'_>]) -> Vec<MockedEntity> {
    let mut mocks = Vec::new();
    for statement in statements {
        let Node::StmtExpression(expression) = statement else {
            continue;
        };
        let Some(Node::ExprAssign(assign)) = &expression.expr else {
            continue;
        };
        let Some(var) = &assign.var else {
            continue;
        };
        let Some(name) = variable_name(var).filter(|name| *name != "this") else {
            continue;
        };
        let Some(call @ Node::ExprMethodCall(typed)) = &assign.expr else {
            continue;
        };
        if typed.var.as_ref().and_then(variable_name) != Some("this") {
            continue;
        }
        if !call_name(call).is_some_and(|method| method.eq_ignore_ascii_case("createMock")) {
            continue;
        }
        let Some(arguments) = call_positional_arguments(call) else {
            continue;
        };
        let [argument] = arguments.as_slice() else {
            continue;
        };
        let Some(class_name) = argument.expr.as_ref().and_then(class_constant) else {
            continue;
        };
        if !signatures.is_entity_document(&class_name) || !signatures.is_instantiable_without_arguments(&class_name) {
            continue;
        }
        let Some(assign_var) = variable_key(var) else {
            continue;
        };
        mocks.push(MockedEntity {
            name: name.to_string(),
            class_name,
            assign: address(&**assign),
            assign_var,
        });
    }
    mocks
}

/// Reads the class of `Foo::class`.
fn class_constant(expr: &Node<'_>) -> Option<String> {
    let Node::ExprClassConstFetch(fetch) = expr else {
        return None;
    };
    if !identifier_name(fetch.r#const.as_ref()).is_some_and(|constant| constant.eq_ignore_ascii_case("class")) {
        return None;
    }
    let class = fetch.class.as_ref()?;
    if !matches!(class, Node::Name(_) | Node::NameFullyQualified(_)) {
        return None;
    }
    let resolved = resolved_name(class)?;
    let resolved = resolved.strip_prefix('\\').unwrap_or(resolved);
    if ["self", "static", "parent"]
        .iter()
        .any(|keyword| resolved.eq_ignore_ascii_case(keyword))
    {
        return None;
    }
    Some(resolved.to_string())
}

/// Reads every top-level statement that configures the mock. None when one
/// does more than expects(), method(), with() and willReturn(), or mocks a
/// method that has no proven setter replacement.
fn configurations(signatures: &Collector, statements: &[Node<'_>], mock: &MockedEntity) -> Option<Vec<Configuration>> {
    let mut configurations = Vec::new();
    for statement in statements {
        let Node::StmtExpression(expression) = statement else {
            continue;
        };
        let Some((chain, root)) = expression.expr.as_ref().and_then(method_chain) else {
            continue;
        };
        if variable_name(root) != Some(mock.name.as_str()) {
            continue;
        }
        let setter = configuration(signatures, &chain, &mock.class_name)?;
        configurations.push(Configuration {
            statement: address(&**expression),
            root: variable_key(root)?,
            setter,
        });
    }
    Some(configurations)
}

/// Unwinds `$root->a()->b()->c()` into its calls, innermost first.
fn method_chain<'t, 'a>(expr: &'t Node<'a>) -> Option<(Vec<&'t Node<'a>>, &'t Node<'a>)> {
    let mut chain = Vec::new();
    let mut current = expr;
    while let Node::ExprMethodCall(call) = current {
        chain.insert(0, current);
        current = call.var.as_ref()?;
    }
    if chain.is_empty() || !matches!(current, Node::ExprVariable(_)) {
        return None;
    }
    Some((chain, current))
}

/// The setter replacing a configuration chain, none to drop it; None when the
/// chain is not proven.
fn configuration(signatures: &Collector, chain: &[&Node<'_>], class_name: &str) -> Option<Option<String>> {
    let mut calls: HashMap<String, &Node<'_>> = HashMap::new();
    for call in chain {
        let name = call_name(call)?.to_lowercase();
        if !matches!(
            name.as_str(),
            "expects" | "method" | "with" | "willreturn" | "willreturnself"
        ) {
            return None;
        }
        if calls.insert(name, call).is_some() {
            return None;
        }
    }
    let mocked_method = mocked_method_name(calls.get("method").copied())?;

    if has_prefix_word(&mocked_method, "set") {
        return Some(None);
    }
    if calls.contains_key("with") || calls.contains_key("willreturnself") {
        return None;
    }
    let will_return = calls.get("willreturn")?;
    let setter_candidates = if has_prefix_word(&mocked_method, "get") {
        vec![format!("set{}", &mocked_method[3..])]
    } else if has_prefix_word(&mocked_method, "is") {
        vec![
            format!("set{}", upper_first(&mocked_method)),
            format!("set{}", &mocked_method[2..]),
        ]
    } else {
        return None;
    };
    let value = call_positional_arguments(will_return)?;
    if value.len() != 1 {
        return None;
    }
    setter_candidates
        .into_iter()
        .find(|setter| is_setter(signatures, class_name, setter))
        .map(Some)
}

/// Reads the literal name of `->method('name')`.
fn mocked_method_name(call: Option<&Node<'_>>) -> Option<String> {
    let arguments = call_positional_arguments(call?)?;
    let [argument] = arguments.as_slice() else {
        return None;
    };
    let Some(Node::ScalarString(literal)) = &argument.expr else {
        return None;
    };
    let (name, _) = phpstring::decode(literal.value.unwrap_or_default())?;
    String::from_utf8(name).ok()
}

/// Whether the class has a public, non-static method of the name that takes
/// one argument.
fn is_setter(signatures: &Collector, class_name: &str, setter_name: &str) -> bool {
    let Some(method) = signatures.method(class_name, setter_name) else {
        return false;
    };
    let Some((first, rest)) = method.params.split_first() else {
        return false;
    };
    if method.visibility != "public" || method.is_static || method.is_abstract {
        return false;
    }
    rest.iter().all(|param| param.has_default || param.variadic) && !first.variadic && !first.by_reference
}

/// Whether a camel-case name opens with the word, such as getName for get.
fn has_prefix_word(name: &str, word: &str) -> bool {
    match name.as_bytes().get(word.len()) {
        Some(&next) => name.starts_with(word) && char::from(next).is_uppercase(),
        None => false,
    }
}

fn upper_first(name: &str) -> String {
    let mut characters = name.chars();
    match characters.next() {
        Some(first) => first.to_uppercase().chain(characters).collect(),
        None => String::new(),
    }
}

/// Every mention of the mock variable in the method, when each is the
/// assignment, the root of a configuration statement or a plain argument of a
/// call.
fn occurrences_only_as_arguments(
    method: &Node<'_>,
    mock: &MockedEntity,
    configurations: &[Configuration],
) -> Option<Vec<usize>> {
    let mut allowed: HashSet<usize> = HashSet::from([mock.assign_var]);
    allowed.extend(configurations.iter().map(|configured| configured.root));
    inspect(method, &mut |node| {
        if let Node::Argument(argument) = node
            && argument.variadic_tkn.is_none()
            && argument.ampersand_tkn.is_none()
            && let Some(expr) = &argument.expr
            && variable_name(expr) == Some(mock.name.as_str())
            && let Some(key) = variable_key(expr)
        {
            allowed.insert(key);
        }
        true
    });

    let mut occurrences = Vec::new();
    let mut valid = true;
    inspect(method, &mut |node| {
        if variable_name(node) == Some(mock.name.as_str())
            && let Some(key) = variable_key(node)
        {
            valid = valid && allowed.contains(&key);
            occurrences.push(key);
        }
        valid
    });
    valid.then_some(occurrences)
}

/// The names of every variable the method mentions.
fn variable_names(method: &Node<'_>) -> HashSet<String> {
    let mut names = HashSet::new();
    inspect(method, &mut |node| {
        if let Some(name) = variable_name(node) {
            names.insert(name.to_string());
        }
        true
    });
    names
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::EntityDocumentCreateMockToDirectNew;
    use rustor_base::classsignature::Collector;
    use rustor_base::testing::{assert_rule, with_root};

    const ENTITIES: &str = r#"<?php
namespace App\Entity;

/**
 * @ORM\Entity
 */
class Table
{
    private bool $locked = false;
    private string $name = '';

    public function setLocked(bool $locked): void
    {
        $this->locked = $locked;
    }

    public function isLocked(): bool
    {
        return $this->locked;
    }

    public function getName(): string
    {
        return $this->name;
    }

    public function getColor(): string
    {
        return 'red';
    }
}

/**
 * @ORM\Entity
 */
class Chair
{
    public function __construct(Table $table)
    {
    }
}

class Service
{
}"#;

    fn rule() -> EntityDocumentCreateMockToDirectNew {
        let mut signatures = Collector::new();
        with_root(ENTITIES, |_, root| signatures.collect(root));
        EntityDocumentCreateMockToDirectNew::with_collector(Arc::new(signatures))
    }

    #[test]
    fn turns_the_entity_mock_into_an_instance_with_setter_calls() {
        assert_rule(
            &rule(),
            r#"<?php
use App\Entity\Table;
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $tableMock = $this->createMock(Table::class);

        $tableMock->expects(self::once())
            ->method('isLocked')
            ->willReturn(true);

        $tableMock->method('setLocked')
            ->with(false)
            ->willReturnSelf();

        $this->service->lock($tableMock);
    }
}"#,
            r#"<?php
use App\Entity\Table;
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $table = new \App\Entity\Table();

        $table->setLocked(true);

        $this->service->lock($table);
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_mock_alone_when_a_step_is_not_proven() {
        let source = r#"<?php
use App\Entity\Table;
use App\Entity\Chair;
use App\Entity\Service;
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function testNoSetter()
    {
        $tableMock = $this->createMock(Table::class);
        $tableMock->method('getName')->willReturn('first');
    }

    public function testCallback()
    {
        $tableMock = $this->createMock(Table::class);
        $tableMock->method('isLocked')->willReturnCallback(fn () => true);
    }

    public function testOtherUse()
    {
        $tableMock = $this->createMock(Table::class);
        $this->assertTrue($tableMock->isLocked());
    }

    public function testNameTaken()
    {
        $table = 1;
        $tableMock = $this->createMock(Table::class);
    }

    public function testConstructorArgument()
    {
        $chairMock = $this->createMock(Chair::class);
    }

    public function testNotEntity()
    {
        $serviceMock = $this->createMock(Service::class);
    }

    public function testUnknownClass()
    {
        $userMock = $this->createMock(User::class);
    }
}"#;
        assert_rule(&rule(), source, source);
    }
}
