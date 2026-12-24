//! Inlines a stub property only ever passed along. A test case property typed
//! `Stub` that `setUp()` assigns `$this->createStub(Foo::class)`, and that is
//! otherwise only passed as a call argument or array item, is dropped: a
//! single use becomes `$this->createStub(\Foo::class)`, several uses in one
//! method share a `$fooStub` local assigned above the first.
//!
//! The property must be private (or the class final), the class use no trait,
//! and every method reading it be a test method, so no two methods share one
//! stub. A use inside a closure, an unpacked or by-reference use, and a local
//! name already taken make it decline.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{
    Arena, Argument, ExprAssign, ExprMethodCall, ExprVariable, IntoNode, Node, StmtClass, StmtClassMethod,
    StmtExpression, StmtPropertyList, StmtStmtList, Vec,
};
use php_parser::token::TokenId;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::{doc_comment, method_leading_token, parse_tag_line};
use rustor_base::rule::internal::nodeutil::{has_modifier_in, identifier, identifier_name, text};
use rustor_base::rule::internal::nodewalk::{
    indentation, inspect, inspect_mut, leading_token, remove_statements, set_leading_trivia,
};
use rustor_base::rule::internal::phpstring;
use rustor_base::rule::internal::phpunit::{STUB_CLASS, TestClasses, class_constant};
use rustor_base::rule::internal::tokens::{self, Trivia};

const TEST_ATTRIBUTE: &str = "PHPUnit\\Framework\\Attributes\\Test";

/// Inlines the stub properties.
#[derive(Default)]
pub struct InlineStubPropertyToCreateStubMethodCall {
    class_registry: Option<Arc<Registry>>,
}

impl InlineStubPropertyToCreateStubMethodCall {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for InlineStubPropertyToCreateStubMethodCall {
    fn name(&self) -> &'static str {
        "inline-stub-property-to-create-stub-method-call"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["createstub"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            if test_classes.is_test_case(class) {
                changed |= refactor_class(context.arena, class);
            }
            false
        });
        changed
    }
}

/// The uses of one property in one method: the class statement index of the
/// method, and the addresses of the passed property fetches.
struct MethodUses {
    method_index: usize,
    fetches: HashSet<usize>,
}

fn refactor_class<'a>(arena: &'a Arena, class: &mut StmtClass<'a>) -> bool {
    let mut set_up_index = None;
    for (index, statement) in class.stmts.iter().flatten().enumerate() {
        match statement {
            Node::StmtTraitUse(_) => return false,
            Node::StmtClassMethod(method)
                if identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("setUp")) =>
            {
                set_up_index = Some(index);
            }
            _ => {}
        }
    }
    let Some(set_up_index) = set_up_index else {
        return false;
    };
    let Some((stubs, assignments)) = set_up_body(class, set_up_index).map(set_up_stubs) else {
        return false;
    };

    let is_final = has_modifier_in(class.modifiers.as_deref(), "final");
    let mut removed = HashSet::new();
    let statement_count = class.stmts.as_ref().map_or(0, |statements| statements.len());
    for property_index in 0..statement_count {
        let Some(Node::StmtPropertyList(property_list)) = class.stmts.as_ref().and_then(|s| s.get(property_index))
        else {
            continue;
        };
        let modifiers = property_list.modifiers.as_deref();
        let Some([Node::StmtProperty(property)]) = property_list.props.as_deref() else {
            continue;
        };
        if has_modifier_in(modifiers, "static") || (!has_modifier_in(modifiers, "private") && !is_final) {
            continue;
        }
        let is_stub_type = property_list.r#type.as_ref().is_some_and(|type_node| {
            is_plain_name(type_node)
                && resolved_name(type_node)
                    .is_some_and(|name| name.trim_start_matches('\\').eq_ignore_ascii_case(STUB_CLASS))
        });
        if !is_stub_type || property.expr.is_some() {
            continue;
        }
        let name = variable_name(property.var.as_ref()).trim_start_matches('$').to_string();
        let Some(stubbed_class) = stubs.get(&name) else {
            continue;
        };
        if assignments.get(&name) != Some(&1) {
            continue;
        }
        let property_address = property_address(property_list);
        let Some(uses) = collect_uses(class, set_up_index, &name) else {
            continue;
        };
        if !inline_uses(arena, class, &uses, &name, stubbed_class) {
            continue;
        }
        removed.insert(property_address);
        if let Some(Node::StmtClassMethod(set_up)) = class.stmts.as_mut().and_then(|s| s.get_mut(set_up_index))
            && let Some(Node::StmtStmtList(body)) = &mut set_up.stmt
            && let Some(statements) = &mut body.stmts
        {
            remove_statements(arena, statements, &mut |statement| {
                stub_assignment(statement).is_some_and(|(assigned, _)| assigned == name)
            });
        }
    }
    if !removed.is_empty()
        && let Some(statements) = &mut class.stmts
    {
        remove_statements(
            arena,
            statements,
            &mut |statement| matches!(statement, Node::StmtPropertyList(list) if removed.contains(&property_address(list))),
        );
    }
    !removed.is_empty()
}

fn property_address(property_list: &StmtPropertyList<'_>) -> usize {
    property_list as *const _ as usize
}

fn set_up_body<'t, 'a>(class: &'t StmtClass<'a>, set_up_index: usize) -> Option<&'t StmtStmtList<'a>> {
    match class.stmts.as_ref()?.get(set_up_index)? {
        Node::StmtClassMethod(method) => match &method.stmt {
            Some(Node::StmtStmtList(body)) => Some(body),
            _ => None,
        },
        _ => None,
    }
}

/// Maps each property a top-level `setUp()` statement assigns a
/// `->createStub(Foo::class)` stub to Foo, counting every assignment to it.
fn set_up_stubs(body: &StmtStmtList<'_>) -> (HashMap<String, String>, HashMap<String, usize>) {
    let mut stubs = HashMap::new();
    let mut assignments = HashMap::new();
    for statement in body.stmts.iter().flatten() {
        if let Some((name, stubbed_class)) = stub_assignment(statement) {
            *assignments.entry(name.clone()).or_insert(0) += 1;
            stubs.insert(name, stubbed_class);
        }
    }
    (stubs, assignments)
}

fn stub_assignment(statement: &Node<'_>) -> Option<(String, String)> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let Some(Node::ExprAssign(assign)) = &expression.expr else {
        return None;
    };
    let Some(Node::ExprPropertyFetch(fetch)) = &assign.var else {
        return None;
    };
    if variable_name(fetch.var.as_ref()) != "$this" {
        return None;
    }
    let name = identifier_name(fetch.prop.as_ref())?;
    let Some(Node::ExprMethodCall(call)) = &assign.expr else {
        return None;
    };
    if !identifier_name(call.method.as_ref()).is_some_and(|method| method.eq_ignore_ascii_case("createStub")) {
        return None;
    }
    let Some(Node::Argument(argument)) = call.args.as_deref()?.first() else {
        return None;
    };
    if argument.name.is_some() || argument.variadic_tkn.is_some() {
        return None;
    }
    let stubbed_class = class_value(argument.expr.as_ref()?)?;
    Some((name.to_string(), stubbed_class))
}

/// Walks one method body, counting the reads of the property and collecting
/// the slots that pass it along.
struct UseCollector<'n> {
    name: &'n str,
    total: usize,
    fetches: HashSet<usize>,
    /// Array items of a destructuring write rather than pass the property
    targets: HashSet<usize>,
}

impl UseCollector<'_> {
    fn visit(&mut self, node: &Node<'_>, nested: bool) -> bool {
        match node {
            Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtClass(_) | Node::StmtFunction(_)
                if !nested =>
            {
                inspect(node, &mut |inner| std::ptr::eq(inner, node) || self.visit(inner, true));
                return false;
            }
            Node::ExprPropertyFetch(fetch) => self.count(identifier_name(fetch.prop.as_ref())),
            Node::ExprNullsafePropertyFetch(fetch) => self.count(identifier_name(fetch.prop.as_ref())),
            Node::ExprAssign(assign) => self.mark_targets(assign.var.as_ref()),
            Node::ExprAssignReference(assign) => self.mark_targets(assign.var.as_ref()),
            Node::StmtForeach(foreach) => {
                self.mark_targets(foreach.key.as_ref());
                self.mark_targets(foreach.var.as_ref());
            }
            Node::Argument(argument) => {
                if !nested
                    && argument.variadic_tkn.is_none()
                    && argument.ampersand_tkn.is_none()
                    && let Some(fetch) = this_fetch(argument.expr.as_ref(), self.name)
                {
                    self.fetches.insert(fetch);
                }
            }
            Node::ExprArrayItem(item) => {
                if !nested
                    && !self.targets.contains(&(&**item as *const _ as usize))
                    && item.ellipsis_tkn.is_none()
                    && item.ampersand_tkn.is_none()
                    && let Some(fetch) = this_fetch(item.val.as_ref(), self.name)
                {
                    self.fetches.insert(fetch);
                }
            }
            _ => {}
        }
        true
    }

    fn count(&mut self, property_name: Option<&str>) {
        if property_name.is_none_or(|property_name| property_name == self.name) {
            self.total += 1;
        }
    }

    fn mark_targets(&mut self, target: Option<&Node<'_>>) {
        let Some(target) = target else {
            return;
        };
        if !matches!(target, Node::ExprArray(_) | Node::ExprList(_)) {
            return;
        }
        inspect(target, &mut |node| {
            if let Node::ExprArrayItem(item) = node {
                self.targets.insert(&**item as *const _ as usize);
            }
            true
        });
    }
}

/// Finds every read of the property, grouped by method, or none when one is
/// not a plain argument or array item of a test method, or sits in a closure.
fn collect_uses(class: &StmtClass<'_>, set_up_index: usize, name: &str) -> Option<std::vec::Vec<MethodUses>> {
    let mut uses_by_method = std::vec::Vec::new();
    for (method_index, statement) in class.stmts.iter().flatten().enumerate() {
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        let Some(body) = &method.stmt else {
            continue;
        };
        let mut collector = UseCollector {
            name,
            total: 0,
            fetches: HashSet::new(),
            targets: HashSet::new(),
        };
        inspect(body, &mut |node| collector.visit(node, false));
        let mut total = collector.total;
        if method_index == set_up_index {
            // the assignment itself
            total = total.saturating_sub(1);
        }
        if total != collector.fetches.len() {
            return None;
        }
        if collector.fetches.is_empty() {
            continue;
        }
        if !is_test_method(method) {
            return None;
        }
        uses_by_method.push(MethodUses {
            method_index,
            fetches: collector.fetches,
        });
    }
    (!uses_by_method.is_empty()).then_some(uses_by_method)
}

/// Replaces the uses method by method, after checking every method can take
/// the local a shared stub needs.
fn inline_uses<'a>(
    arena: &'a Arena,
    class: &mut StmtClass<'a>,
    uses_by_method: &[MethodUses],
    property_name: &str,
    stubbed_class: &str,
) -> bool {
    let mut local_name = format!("${property_name}");
    if !property_name.to_lowercase().ends_with("stub") {
        local_name.push_str("Stub");
    }
    let mut first_indexes = std::vec::Vec::with_capacity(uses_by_method.len());
    for uses in uses_by_method {
        let Some(Node::StmtClassMethod(method)) = class.stmts.as_ref().and_then(|s| s.get(uses.method_index)) else {
            return false;
        };
        let first_index = first_statement_index(method, &uses.fetches);
        if uses.fetches.len() > 1 && (mentions_variable(method, &local_name) || first_index.is_none()) {
            return false;
        }
        first_indexes.push(first_index);
    }
    for (uses, first_index) in uses_by_method.iter().zip(first_indexes) {
        let Some(Node::StmtClassMethod(method)) = class.stmts.as_mut().and_then(|s| s.get_mut(uses.method_index))
        else {
            continue;
        };
        let Some(body) = &mut method.stmt else {
            continue;
        };
        let shared = uses.fetches.len() > 1;
        inspect_mut(body, &mut |node| {
            let slot = match node {
                Node::Argument(argument) => &mut argument.expr,
                Node::ExprArrayItem(item) => &mut item.val,
                _ => return true,
            };
            let Some(Node::ExprPropertyFetch(fetch)) = slot else {
                return true;
            };
            if !uses.fetches.contains(&(&**fetch as *const _ as usize)) {
                return true;
            }
            if shared {
                let leading = slot
                    .as_ref()
                    .and_then(leading_token)
                    .and_then(|token| token.free_floating);
                *slot = Some(local_variable(arena, &local_name, leading));
            } else if let Some(this) = fetch.var.take() {
                *slot = Some(create_stub_call(arena, this, stubbed_class));
            }
            false
        });
        let (true, Some(index), Node::StmtStmtList(body)) = (shared, first_index, body) else {
            continue;
        };
        let Some(statements) = &mut body.stmts else {
            continue;
        };
        let indent = indentation(&statements[index]);
        let this = local_variable(arena, "$this", tokens::whitespace(arena, " "));
        let assignment = StmtExpression {
            expr: Some(
                ExprAssign {
                    var: Some(local_variable(
                        arena,
                        &local_name,
                        tokens::whitespace(arena, &format!("\n{indent}")),
                    )),
                    equal_tkn: Some(tokens::with_trivia(
                        arena,
                        tokens::char_token(arena, b'='),
                        tokens::whitespace(arena, " "),
                    )),
                    expr: Some(create_stub_call(arena, this, stubbed_class)),
                    ..Default::default()
                }
                .node(arena),
            ),
            semi_colon_tkn: Some(tokens::char_token(arena, b';')),
            ..Default::default()
        }
        .node(arena);
        statements.insert(index, assignment);
    }
    true
}

/// The index of the top-level statement holding the first use.
fn first_statement_index(method: &StmtClassMethod<'_>, fetches: &HashSet<usize>) -> Option<usize> {
    let Some(Node::StmtStmtList(body)) = &method.stmt else {
        return None;
    };
    body.stmts.iter().flatten().position(|statement| {
        let mut found = false;
        inspect(statement, &mut |node| {
            found = found
                || matches!(node, Node::ExprPropertyFetch(fetch) if fetches.contains(&(&**fetch as *const _ as usize)));
            !found
        });
        found
    })
}

fn mentions_variable(method: &StmtClassMethod<'_>, name: &str) -> bool {
    let in_params = method
        .params
        .iter()
        .flatten()
        .any(|param| matches!(param, Node::Parameter(parameter) if variable_name(parameter.var.as_ref()) == name));
    if in_params {
        return true;
    }
    let mut found = false;
    if let Some(body) = &method.stmt {
        inspect(body, &mut |node| {
            if let Node::ExprVariable(variable) = node
                && (!matches!(variable.name, Some(Node::Identifier(_))) || variable_name(Some(node)) == name)
            {
                found = true;
            }
            !found
        });
    }
    found
}

/// Builds `$this->createStub(\Foo::class)` on the given `$this`.
fn create_stub_call<'a>(arena: &'a Arena, this: Node<'a>, stubbed_class: &str) -> Node<'a> {
    let mut arguments = Vec::new_in(arena);
    arguments.push(
        Argument {
            expr: Some(class_constant(arena, stubbed_class)),
            ..Default::default()
        }
        .node(arena),
    );
    ExprMethodCall {
        var: Some(this),
        object_operator_tkn: Some(tokens::token(arena, TokenId::T_OBJECT_OPERATOR, "->")),
        method: Some(identifier(arena, TokenId::T_STRING, "createStub")),
        open_parenthesis_tkn: Some(tokens::char_token(arena, b'(')),
        args: Some(arguments),
        separator_tkns: Some(Vec::new_in(arena)),
        close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
        ..Default::default()
    }
    .node(arena)
}

fn local_variable<'a>(arena: &'a Arena, name: &str, leading: Trivia<'a>) -> Node<'a> {
    let mut variable = ExprVariable {
        name: Some(identifier(arena, TokenId::T_VARIABLE, name)),
        ..Default::default()
    }
    .node(arena);
    set_leading_trivia(arena, &mut variable, leading);
    variable
}

/// The class a `Foo::class` fetch or a string literal names.
fn class_value(expr: &Node<'_>) -> Option<String> {
    match expr {
        Node::ExprClassConstFetch(fetch) => {
            let class = fetch.class.as_ref()?;
            if !identifier_name(fetch.r#const.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("class"))
                || !is_plain_name(class)
            {
                return None;
            }
            let resolved = resolved_name(class)?;
            if matches!(resolved.to_lowercase().as_str(), "self" | "static" | "parent") {
                return None;
            }
            Some(resolved.trim_start_matches('\\').to_string())
        }
        Node::ScalarString(literal) => {
            let (decoded, _) = phpstring::decode(literal.value.unwrap_or_default())?;
            let decoded = String::from_utf8(decoded).ok()?;
            (!decoded.is_empty()).then(|| decoded.strip_prefix('\\').unwrap_or(&decoded).to_string())
        }
        _ => None,
    }
}

/// Whether PHPUnit runs the method as a test: public and named `test*`, or
/// marked `#[Test]` or `@test`.
fn is_test_method(method: &StmtClassMethod<'_>) -> bool {
    let modifiers = method.modifiers.as_deref();
    if ["private", "protected", "static"]
        .iter()
        .any(|name| has_modifier_in(modifiers, name))
    {
        return false;
    }
    if identifier_name(method.name.as_ref()).is_some_and(|name| name.starts_with("test")) {
        return true;
    }
    let by_attribute = method.attr_groups.iter().flatten().any(|group| {
        let Node::AttributeGroup(group) = group else {
            return false;
        };
        group.attrs.iter().flatten().any(|attribute| {
            matches!(attribute, Node::Attribute(attribute)
                if attribute.name.as_ref().and_then(resolved_name)
                    .is_some_and(|name| name.trim_start_matches('\\').eq_ignore_ascii_case(TEST_ATTRIBUTE)))
        })
    });
    by_attribute
        || doc_comment(method_leading_token(method)).is_some_and(|(_, comment)| {
            comment
                .split('\n')
                .any(|line| parse_tag_line(line).is_some_and(|tag| tag.name == "@test"))
        })
}

/// The address of a `$this->name` fetch.
fn this_fetch(expr: Option<&Node<'_>>, name: &str) -> Option<usize> {
    let Some(Node::ExprPropertyFetch(fetch)) = expr else {
        return None;
    };
    (variable_name(fetch.var.as_ref()) == "$this" && identifier_name(fetch.prop.as_ref()) == Some(name))
        .then_some(&**fetch as *const _ as usize)
}

fn is_plain_name(node: &Node<'_>) -> bool {
    matches!(node, Node::Name(_) | Node::NameFullyQualified(_))
}

fn variable_name<'a>(node: Option<&Node<'a>>) -> &'a str {
    match node {
        Some(Node::ExprVariable(variable)) => match &variable.name {
            Some(Node::Identifier(identifier)) => text(identifier.value),
            _ => "",
        },
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::InlineStubPropertyToCreateStubMethodCall;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&InlineStubPropertyToCreateStubMethodCall::default(), source, expected);
    }

    #[test]
    fn inlines_a_single_use() {
        check(
            r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\InlineStubPropertyToCreateStubMethodCallRector\Fixture;

use PHPUnit\Framework\TestCase;
use PHPUnit\Framework\MockObject\Stub;
use Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\InlineStubPropertyToCreateStubMethodCallRector\Source\NotRelevantClass;

final class InlineStubOnlyProperty extends TestCase
{
    private Stub $someStub;

    protected function setUp(): void
    {
        $this->someStub = $this->createStub(NotRelevantClass::class);
    }

    public function testAnother()
    {
        $anotherObject = new NotRelevantClass($this->someStub);
    }
}"#,
            r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\InlineStubPropertyToCreateStubMethodCallRector\Fixture;

use PHPUnit\Framework\TestCase;
use PHPUnit\Framework\MockObject\Stub;
use Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\InlineStubPropertyToCreateStubMethodCallRector\Source\NotRelevantClass;

final class InlineStubOnlyProperty extends TestCase
{
    protected function setUp(): void
    {
    }

    public function testAnother()
    {
        $anotherObject = new NotRelevantClass($this->createStub(\Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\InlineStubPropertyToCreateStubMethodCallRector\Source\NotRelevantClass::class));
    }
}"#,
        );
    }

    #[test]
    fn inlines_an_array_item() {
        check(
            r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\InlineStubPropertyToCreateStubMethodCallRector\Fixture;

use PHPUnit\Framework\TestCase;
use PHPUnit\Framework\MockObject\Stub;
use Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\InlineStubPropertyToCreateStubMethodCallRector\Source\NotRelevantClass;

final class HandleArrayItem extends TestCase
{
    private Stub $someStub;

    protected function setUp(): void
    {
        $this->someStub = $this->createStub(NotRelevantClass::class);
    }

    public function testAnother()
    {
        $anotherObject = new NotRelevantClass($this->someStub);
    }

    public function testArrayItems()
    {
        $anotherObject = $this->getMockBuilder(NotRelevantClass::class)
            ->setConstructorArgs([$this->someStub]);
    }
}"#,
            r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\InlineStubPropertyToCreateStubMethodCallRector\Fixture;

use PHPUnit\Framework\TestCase;
use PHPUnit\Framework\MockObject\Stub;
use Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\InlineStubPropertyToCreateStubMethodCallRector\Source\NotRelevantClass;

final class HandleArrayItem extends TestCase
{
    protected function setUp(): void
    {
    }

    public function testAnother()
    {
        $anotherObject = new NotRelevantClass($this->createStub(\Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\InlineStubPropertyToCreateStubMethodCallRector\Source\NotRelevantClass::class));
    }

    public function testArrayItems()
    {
        $anotherObject = $this->getMockBuilder(NotRelevantClass::class)
            ->setConstructorArgs([$this->createStub(\Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\InlineStubPropertyToCreateStubMethodCallRector\Source\NotRelevantClass::class)]);
    }
}"#,
        );
    }

    #[test]
    fn shares_a_local_between_uses() {
        check(
            r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\InlineStubPropertyToCreateStubMethodCallRector\Fixture;

use PHPUnit\Framework\TestCase;
use PHPUnit\Framework\MockObject\Stub;
use Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\InlineStubPropertyToCreateStubMethodCallRector\Source\NotRelevantClass;

final class InlineUsedInCalls extends TestCase
{
    private Stub $someStub;

    protected function setUp(): void
    {
        $this->someStub = $this->createStub(NotRelevantClass::class);
    }

    public function testAnother()
    {
        $anotherObject = new NotRelevantClass($this->someStub);

        $this->runThis($this->someStub);
    }

    private function runThis($object)
    {
    }
}"#,
            r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\InlineStubPropertyToCreateStubMethodCallRector\Fixture;

use PHPUnit\Framework\TestCase;
use PHPUnit\Framework\MockObject\Stub;
use Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\InlineStubPropertyToCreateStubMethodCallRector\Source\NotRelevantClass;

final class InlineUsedInCalls extends TestCase
{
    protected function setUp(): void
    {
    }

    public function testAnother()
    {
        $someStub = $this->createStub(\Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\InlineStubPropertyToCreateStubMethodCallRector\Source\NotRelevantClass::class);
        $anotherObject = new NotRelevantClass($someStub);

        $this->runThis($someStub);
    }

    private function runThis($object)
    {
    }
}"#,
        );
    }

    #[test]
    fn suffixes_the_local_name() {
        check(
            r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\InlineStubPropertyToCreateStubMethodCallRector\Fixture;

use PHPUnit\Framework\TestCase;
use PHPUnit\Framework\MockObject\Stub;
use Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\InlineStubPropertyToCreateStubMethodCallRector\Source\NotRelevantClass;

final class ReuseVariableOnMultipleUses extends TestCase
{
    private Stub $formatter;

    protected function setUp(): void
    {
        $this->formatter = $this->createStub(NotRelevantClass::class);
    }

    public function testAnother()
    {
        $handler = new NotRelevantClass($this->formatter);

        $this->assertSame(spl_object_id($this->formatter), spl_object_id($handler));
    }
}"#,
            r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\InlineStubPropertyToCreateStubMethodCallRector\Fixture;

use PHPUnit\Framework\TestCase;
use PHPUnit\Framework\MockObject\Stub;
use Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\InlineStubPropertyToCreateStubMethodCallRector\Source\NotRelevantClass;

final class ReuseVariableOnMultipleUses extends TestCase
{
    protected function setUp(): void
    {
    }

    public function testAnother()
    {
        $formatterStub = $this->createStub(\Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\InlineStubPropertyToCreateStubMethodCallRector\Source\NotRelevantClass::class);
        $handler = new NotRelevantClass($formatterStub);

        $this->assertSame(spl_object_id($formatterStub), spl_object_id($handler));
    }
}"#,
        );
    }

    #[test]
    fn skips_a_configured_stub() {
        let source = r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\InlineStubPropertyToCreateStubMethodCallRector\Fixture;

use PHPUnit\Framework\TestCase;
use PHPUnit\Framework\MockObject\Stub;
use Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\InlineStubPropertyToCreateStubMethodCallRector\Source\NotRelevantClass;

final class SkipIfUsed extends TestCase
{
    private Stub $someStub;

    protected function setUp(): void
    {
        $this->someStub = $this->createStub(NotRelevantClass::class);
    }

    public function testAnother()
    {
        $someCall = $this->someStub->method('some_method');

        $anotherObject = new NotRelevantClass($this->someStub);
    }
}"#;
        check(source, source);
    }

    #[test]
    fn skips_a_use_in_a_helper_method() {
        let source = r#"<?php

use PHPUnit\Framework\TestCase;
use PHPUnit\Framework\MockObject\Stub;

final class SkipHelperTest extends TestCase
{
    private Stub $someStub;

    protected function setUp(): void
    {
        $this->someStub = $this->createStub(Foo::class);
    }

    public function testAnother()
    {
        $this->assertSame($this->someStub, $this->build());
    }

    private function build()
    {
        return new Foo($this->someStub);
    }
}"#;
        check(source, source);
    }

    #[test]
    fn skips_a_use_in_a_closure() {
        let source = r#"<?php

use PHPUnit\Framework\TestCase;
use PHPUnit\Framework\MockObject\Stub;

final class SkipClosureTest extends TestCase
{
    private Stub $someStub;

    protected function setUp(): void
    {
        $this->someStub = $this->createStub(Foo::class);
    }

    public function testAnother()
    {
        $factory = fn () => new Foo($this->someStub);
    }
}"#;
        check(source, source);
    }
}
