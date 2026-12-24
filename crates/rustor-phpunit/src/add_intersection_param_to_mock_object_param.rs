//! Documents which class a bare `MockObject` parameter mocks. When every call
//! to a private method of a PHPUnit test case passes a `createMock(Foo::class)`
//! mock at that position, directly or through a variable assigned once, the
//! method gains `@param \Foo&\PHPUnit\Framework\MockObject\MockObject $name`.
//!
//! Call sites inside closures count too; a method reached any other way (a
//! callable, a string naming it, a used trait) and a variable the method writes
//! or exposes any other way are declined.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Node, StmtClass, StmtClassMethod};
use php_parser::visitor::nsresolver::resolved_name;
use php_parser::visitor::walk::for_each_child;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::is_first_class_callable;
use rustor_base::rule::internal::docblock::{
    add_tags, doc_comment, method_leading_token, method_leading_token_mut, parse_tag_line,
};
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier_name};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::phpstring::decode;
use rustor_base::rule::internal::phpunit::{MOCK_OBJECT_CLASS, TestClasses};
use rustor_base::rule::internal::variablescope::has_hidden_access;

/// The classes one call passes per argument position, empty where the
/// argument is not a provable mock.
type CallSite = std::vec::Vec<String>;

/// Adds the intersection @param tags.
#[derive(Default)]
pub struct AddIntersectionParamToMockObjectParam {
    class_registry: Option<Arc<Registry>>,
}

impl AddIntersectionParamToMockObjectParam {
    /// Judges test cases by the project-wide class hierarchy.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for AddIntersectionParamToMockObjectParam {
    fn name(&self) -> &'static str {
        "add-intersection-param-to-mock-object-param"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            if !test_classes.is_test_case(class) {
                return false;
            }
            let documented = class_tags(class);
            let Some(statements) = class.stmts.as_mut() else {
                return false;
            };
            for (index, tags) in documented {
                if let Some(Node::StmtClassMethod(method)) = statements.get_mut(index) {
                    changed |= add_tags(arena, method_leading_token_mut(method), &tags);
                }
            }
            false
        });
        changed
    }
}

/// The tags to add per method index of the class.
fn class_tags(class: &StmtClass<'_>) -> std::vec::Vec<(usize, std::vec::Vec<String>)> {
    let statements = class.stmts.as_deref().unwrap_or_default();
    if statements
        .iter()
        .any(|statement| matches!(statement, Node::StmtTraitUse(_)))
    {
        return std::vec::Vec::new();
    }
    let mut targets: HashMap<String, (usize, &StmtClassMethod<'_>)> = HashMap::new();
    for (index, statement) in statements.iter().enumerate() {
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        if !has_modifier(method, "private") || !matches!(method.stmt, Some(Node::StmtStmtList(_))) {
            continue;
        }
        if method.params.iter().flatten().any(is_bare_mock_object_param) {
            let name = identifier_name(method.name.as_ref()).unwrap_or_default();
            targets.insert(name.to_lowercase(), (index, &**method));
        }
    }
    if targets.is_empty() {
        return std::vec::Vec::new();
    }
    let target_names: HashSet<String> = targets.keys().cloned().collect();
    let (call_sites, unsafe_names) = collect_call_sites(class, &target_names);
    let mut documented = std::vec::Vec::new();
    for (name, (index, method)) in &targets {
        if unsafe_names.contains(name) {
            continue;
        }
        let tags = method_tags(
            method,
            call_sites.get(name).map(std::vec::Vec::as_slice).unwrap_or_default(),
        );
        if !tags.is_empty() {
            documented.push((*index, tags));
        }
    }
    documented.sort_by_key(|(index, _)| *index);
    documented
}

fn method_tags(method: &StmtClassMethod<'_>, sites: &[CallSite]) -> std::vec::Vec<String> {
    let mut tags = std::vec::Vec::new();
    if sites.is_empty() {
        return tags;
    }
    let mut documented = HashSet::new();
    if let Some((_, comment)) = doc_comment(method_leading_token(method)) {
        for line in comment.split('\n') {
            if let Some(tag) = parse_tag_line(line).filter(|tag| tag.name == "@param") {
                documented.insert(tag.variable_name().to_string());
            }
        }
    }
    for (position, param) in method.params.iter().flatten().enumerate() {
        let Node::Parameter(parameter) = param else {
            continue;
        };
        if !is_bare_mock_object_param(param) {
            continue;
        }
        let name = variable_name(parameter.var.as_ref());
        if name.is_empty() || documented.contains(name) {
            continue;
        }
        let mut mocked_class = "";
        for site in sites {
            let Some(class) = site.get(position) else {
                continue;
            };
            if class.is_empty() || (!mocked_class.is_empty() && mocked_class != class) {
                mocked_class = "";
                break;
            }
            mocked_class = class;
        }
        if !mocked_class.is_empty() {
            tags.push(format!("@param \\{mocked_class}&\\{MOCK_OBJECT_CLASS} {name}"));
        }
    }
    tags
}

/// What a walk over the class's method bodies gathers.
struct Collected<'m> {
    targets: &'m HashSet<String>,
    call_sites: HashMap<String, std::vec::Vec<CallSite>>,
    unsafe_names: HashSet<String>,
}

/// Gathers every `$this->method(...)` call to a target method made anywhere in
/// the class, and marks the targets reached another way.
fn collect_call_sites(
    class: &StmtClass<'_>,
    targets: &HashSet<String>,
) -> (HashMap<String, std::vec::Vec<CallSite>>, HashSet<String>) {
    let mut collected = Collected {
        targets,
        call_sites: HashMap::new(),
        unsafe_names: HashSet::new(),
    };
    for statement in class.stmts.iter().flatten() {
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        let Some(body) = &method.stmt else {
            continue;
        };
        let mocks = mock_variables(method, body);
        walk(body, false, &mocks, &mut collected);
    }
    (collected.call_sites, collected.unsafe_names)
}

fn walk(node: &Node<'_>, nested: bool, mocks: &HashMap<String, String>, collected: &mut Collected<'_>) {
    let mut child_nested = nested;
    match node {
        // `$this` of an anonymous class is another object
        Node::StmtClass(_) => return,
        Node::ExprClosure(_) | Node::ExprArrowFunction(_) => child_nested = true,
        Node::ScalarString(literal) => {
            if let Some((decoded, _)) = decode(literal.value.unwrap_or_default()) {
                collected
                    .unsafe_names
                    .insert(String::from_utf8_lossy(&decoded).to_lowercase());
            }
        }
        Node::ExprStaticCall(call) => {
            if let Some(name) = identifier_name(call.call.as_ref()) {
                collected.unsafe_names.insert(name.to_lowercase());
            }
        }
        Node::ExprNullsafeMethodCall(call) => {
            if let Some(name) = identifier_name(call.method.as_ref()) {
                collected.unsafe_names.insert(name.to_lowercase());
            }
        }
        Node::ExprMethodCall(call) => match identifier_name(call.method.as_ref()) {
            // a computed name may reach any method
            None => collected.unsafe_names.extend(collected.targets.iter().cloned()),
            Some(name) => {
                let name = name.to_lowercase();
                if collected.targets.contains(&name) {
                    let arguments = call.args.as_deref().unwrap_or_default();
                    if variable_name(call.var.as_ref()) != "$this" || is_first_class_callable(arguments) {
                        collected.unsafe_names.insert(name);
                    } else {
                        let site = arguments
                            .iter()
                            .map(|argument| argument_class(argument, mocks, nested))
                            .collect();
                        collected.call_sites.entry(name).or_default().push(site);
                    }
                }
            }
        },
        _ => {}
    }
    for_each_child(node, &mut |child| walk(child, child_nested, mocks, collected));
}

/// The class an argument provably mocks, or empty.
fn argument_class(argument: &Node<'_>, mocks: &HashMap<String, String>, nested: bool) -> String {
    let Node::Argument(argument) = argument else {
        return String::new();
    };
    if argument.name.is_some() || argument.variadic_tkn.is_some() {
        return String::new();
    }
    match &argument.expr {
        Some(variable @ Node::ExprVariable(_)) => {
            if nested {
                return String::new();
            }
            mocks.get(variable_name(Some(variable))).cloned().unwrap_or_default()
        }
        Some(expr) => create_mock_class(expr),
        None => String::new(),
    }
}

/// The variables of a method that hold a single `createMock()` result for the
/// whole body: assigned once from it, otherwise only read as an argument or a
/// call target, never a parameter.
fn mock_variables(method: &StmtClassMethod<'_>, body: &Node<'_>) -> HashMap<String, String> {
    let mut mocks = HashMap::new();
    if has_hidden_access(body) {
        return mocks;
    }
    let mut assigned: HashMap<String, String> = HashMap::new();
    let mut assign_count: HashMap<String, usize> = HashMap::new();
    let mut safe = HashSet::new();
    inspect(body, &mut |node| {
        match node {
            Node::ExprAssign(assign) => {
                if let Some(variable @ Node::ExprVariable(_)) = &assign.var {
                    let name = variable_name(Some(variable)).to_string();
                    *assign_count.entry(name.clone()).or_default() += 1;
                    assigned.insert(name, assign.expr.as_ref().map(create_mock_class).unwrap_or_default());
                    safe.insert(node_key(variable));
                }
            }
            Node::ExprMethodCall(call) => {
                if let Some(variable @ Node::ExprVariable(_)) = &call.var {
                    safe.insert(node_key(variable));
                }
            }
            Node::Argument(argument) => {
                if let Some(variable @ Node::ExprVariable(_)) = &argument.expr
                    && argument.variadic_tkn.is_none()
                {
                    safe.insert(node_key(variable));
                }
            }
            _ => {}
        }
        true
    });
    let mut unsafe_names: HashSet<String> = method
        .params
        .iter()
        .flatten()
        .filter_map(|param| match param {
            Node::Parameter(parameter) => Some(variable_name(parameter.var.as_ref()).to_string()),
            _ => None,
        })
        .collect();
    inspect(body, &mut |node| {
        if matches!(node, Node::ExprVariable(_)) && !safe.contains(&node_key(node)) {
            unsafe_names.insert(variable_name(Some(node)).to_string());
        }
        true
    });
    for (name, class_name) in assigned {
        if !class_name.is_empty() && assign_count.get(&name) == Some(&1) && !unsafe_names.contains(&name) {
            mocks.insert(name, class_name);
        }
    }
    mocks
}

/// The class a `createMock(Foo::class)` call mocks, or empty.
fn create_mock_class(expr: &Node<'_>) -> String {
    let (method, arguments) = match expr {
        Node::ExprMethodCall(call) => (call.method.as_ref(), call.args.as_deref().unwrap_or_default()),
        Node::ExprStaticCall(call) => (call.call.as_ref(), call.args.as_deref().unwrap_or_default()),
        _ => return String::new(),
    };
    if !identifier_name(method).is_some_and(|name| name.eq_ignore_ascii_case("createMock")) {
        return String::new();
    }
    let Some(Node::Argument(argument)) = arguments.first() else {
        return String::new();
    };
    if argument.name.is_some() || argument.variadic_tkn.is_some() {
        return String::new();
    }
    let Some(Node::ExprClassConstFetch(fetch)) = &argument.expr else {
        return String::new();
    };
    if !identifier_name(fetch.r#const.as_ref()).is_some_and(|constant| constant.eq_ignore_ascii_case("class")) {
        return String::new();
    }
    let Some(resolved) = fetch.class.as_ref().and_then(resolved_name) else {
        return String::new();
    };
    if ["self", "static", "parent"]
        .iter()
        .any(|keyword| resolved.eq_ignore_ascii_case(keyword))
    {
        return String::new();
    }
    resolved.strip_prefix('\\').unwrap_or(resolved).to_string()
}

fn is_bare_mock_object_param(param: &Node<'_>) -> bool {
    let Node::Parameter(parameter) = param else {
        return false;
    };
    if parameter.variadic_tkn.is_some()
        || parameter.default_value.is_some()
        || variable_name(parameter.var.as_ref()).is_empty()
    {
        return false;
    }
    let Some(type_node @ (Node::Name(_) | Node::NameFullyQualified(_))) = &parameter.r#type else {
        return false;
    };
    resolved_name(type_node).is_some_and(|resolved| {
        resolved
            .strip_prefix('\\')
            .unwrap_or(resolved)
            .eq_ignore_ascii_case(MOCK_OBJECT_CLASS)
    })
}

/// The name, with `$`, of a plain variable, or empty.
fn variable_name<'a>(node: Option<&Node<'a>>) -> &'a str {
    match node {
        Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()).unwrap_or_default(),
        _ => "",
    }
}

fn node_key(node: &Node<'_>) -> usize {
    match node {
        Node::ExprVariable(variable) => &**variable as *const _ as usize,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::AddIntersectionParamToMockObjectParam;
    use rustor_base::testing::assert_rule;

    #[test]
    fn applies() {
        let cases = [
            (
                r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddIntersectionParamToMockObjectParamRector\Fixture;

use PHPUnit\Framework\MockObject\MockObject;
use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    public function test(): void
    {
        $someService = $this->createMock(\stdClass::class);
        $this->prepareServiceMock($someService);
    }

    private function prepareServiceMock(MockObject $someService): void
    {
        $someService->expects($this->once())
            ->method('getId');
    }
}"#,
                r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddIntersectionParamToMockObjectParamRector\Fixture;

use PHPUnit\Framework\MockObject\MockObject;
use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    public function test(): void
    {
        $someService = $this->createMock(\stdClass::class);
        $this->prepareServiceMock($someService);
    }

    /**
     * @param \stdClass&\PHPUnit\Framework\MockObject\MockObject $someService
     */
    private function prepareServiceMock(MockObject $someService): void
    {
        $someService->expects($this->once())
            ->method('getId');
    }
}"#,
            ),
            (
                r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddIntersectionParamToMockObjectParamRector\Fixture;

use PHPUnit\Framework\MockObject\MockObject;
use PHPUnit\Framework\TestCase;

final class DirectCreateMockArgTest extends TestCase
{
    public function test(): void
    {
        $this->prepareServiceMock($this->createMock(\stdClass::class));
    }

    private function prepareServiceMock(MockObject $someService): void
    {
        $someService->expects($this->once())
            ->method('getId');
    }
}"#,
                r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddIntersectionParamToMockObjectParamRector\Fixture;

use PHPUnit\Framework\MockObject\MockObject;
use PHPUnit\Framework\TestCase;

final class DirectCreateMockArgTest extends TestCase
{
    public function test(): void
    {
        $this->prepareServiceMock($this->createMock(\stdClass::class));
    }

    /**
     * @param \stdClass&\PHPUnit\Framework\MockObject\MockObject $someService
     */
    private function prepareServiceMock(MockObject $someService): void
    {
        $someService->expects($this->once())
            ->method('getId');
    }
}"#,
            ),
            (
                r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddIntersectionParamToMockObjectParamRector\Fixture;

use PHPUnit\Framework\TestCase;

final class SecondParamOnlyTest extends TestCase
{
    public function test(): void
    {
        $builder = self::createMock(\stdClass::class);

        $this->getEventListener(new \DateTime('now'), $builder);
    }

    private function getEventListener(\DateTime $dateTime, \PHPUnit\Framework\MockObject\MockObject $builder): void
    {
        $builder->expects($this->once())
            ->method('add');
    }
}"#,
                r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddIntersectionParamToMockObjectParamRector\Fixture;

use PHPUnit\Framework\TestCase;

final class SecondParamOnlyTest extends TestCase
{
    public function test(): void
    {
        $builder = self::createMock(\stdClass::class);

        $this->getEventListener(new \DateTime('now'), $builder);
    }

    /**
     * @param \stdClass&\PHPUnit\Framework\MockObject\MockObject $builder
     */
    private function getEventListener(\DateTime $dateTime, \PHPUnit\Framework\MockObject\MockObject $builder): void
    {
        $builder->expects($this->once())
            ->method('add');
    }
}"#,
            ),
            (
                r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddIntersectionParamToMockObjectParamRector\Fixture;

use PHPUnit\Framework\MockObject\MockObject;
use PHPUnit\Framework\TestCase;

final class SkipCreateStubTest extends TestCase
{
    public function test(): void
    {
        $someService = $this->createStub(\stdClass::class);
        $this->prepareServiceMock($someService);
    }

    private function prepareServiceMock(MockObject $someService): void
    {
        $someService->expects($this->once())
            ->method('getId');
    }
}"#,
                r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddIntersectionParamToMockObjectParamRector\Fixture;

use PHPUnit\Framework\MockObject\MockObject;
use PHPUnit\Framework\TestCase;

final class SkipCreateStubTest extends TestCase
{
    public function test(): void
    {
        $someService = $this->createStub(\stdClass::class);
        $this->prepareServiceMock($someService);
    }

    private function prepareServiceMock(MockObject $someService): void
    {
        $someService->expects($this->once())
            ->method('getId');
    }
}"#,
            ),
            (
                r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddIntersectionParamToMockObjectParamRector\Fixture;

use PHPUnit\Framework\MockObject\MockObject;
use PHPUnit\Framework\TestCase;

final class SkipDifferentMockedClassesTest extends TestCase
{
    public function testFirst(): void
    {
        $someService = $this->createMock(\stdClass::class);
        $this->prepareServiceMock($someService);
    }

    public function testSecond(): void
    {
        $someService = $this->createMock(\DateTime::class);
        $this->prepareServiceMock($someService);
    }

    private function prepareServiceMock(MockObject $someService): void
    {
        $someService->expects($this->once())
            ->method('getId');
    }
}"#,
                r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddIntersectionParamToMockObjectParamRector\Fixture;

use PHPUnit\Framework\MockObject\MockObject;
use PHPUnit\Framework\TestCase;

final class SkipDifferentMockedClassesTest extends TestCase
{
    public function testFirst(): void
    {
        $someService = $this->createMock(\stdClass::class);
        $this->prepareServiceMock($someService);
    }

    public function testSecond(): void
    {
        $someService = $this->createMock(\DateTime::class);
        $this->prepareServiceMock($someService);
    }

    private function prepareServiceMock(MockObject $someService): void
    {
        $someService->expects($this->once())
            ->method('getId');
    }
}"#,
            ),
            (
                r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddIntersectionParamToMockObjectParamRector\Fixture;

use PHPUnit\Framework\MockObject\MockObject;
use PHPUnit\Framework\TestCase;

final class SkipExistingParamDocTest extends TestCase
{
    public function test(): void
    {
        $someService = $this->createMock(\stdClass::class);
        $this->prepareServiceMock($someService);
    }

    /**
     * @param MockObject $someService
     */
    private function prepareServiceMock(MockObject $someService): void
    {
        $someService->expects($this->once())
            ->method('getId');
    }
}"#,
                r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddIntersectionParamToMockObjectParamRector\Fixture;

use PHPUnit\Framework\MockObject\MockObject;
use PHPUnit\Framework\TestCase;

final class SkipExistingParamDocTest extends TestCase
{
    public function test(): void
    {
        $someService = $this->createMock(\stdClass::class);
        $this->prepareServiceMock($someService);
    }

    /**
     * @param MockObject $someService
     */
    private function prepareServiceMock(MockObject $someService): void
    {
        $someService->expects($this->once())
            ->method('getId');
    }
}"#,
            ),
            (
                r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddIntersectionParamToMockObjectParamRector\Fixture;

use PHPUnit\Framework\MockObject\MockObject;
use PHPUnit\Framework\TestCase;

final class SkipPublicMethodTest extends TestCase
{
    public function test(): void
    {
        $someService = $this->createMock(\stdClass::class);
        $this->prepareServiceMock($someService);
    }

    public function prepareServiceMock(MockObject $someService): void
    {
        $someService->expects($this->once())
            ->method('getId');
    }
}"#,
                r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddIntersectionParamToMockObjectParamRector\Fixture;

use PHPUnit\Framework\MockObject\MockObject;
use PHPUnit\Framework\TestCase;

final class SkipPublicMethodTest extends TestCase
{
    public function test(): void
    {
        $someService = $this->createMock(\stdClass::class);
        $this->prepareServiceMock($someService);
    }

    public function prepareServiceMock(MockObject $someService): void
    {
        $someService->expects($this->once())
            ->method('getId');
    }
}"#,
            ),
            (
                r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddIntersectionParamToMockObjectParamRector\Fixture;

use PHPUnit\Framework\MockObject\MockObject;
use PHPUnit\Framework\TestCase;

final class SkipReassignedVariableTest extends TestCase
{
    public function test(): void
    {
        $someService = $this->createMock(\stdClass::class);
        $someService = $this->createMock(\DateTime::class);

        $this->prepareServiceMock($someService);
    }

    private function prepareServiceMock(MockObject $someService): void
    {
        $someService->expects($this->once())
            ->method('getId');
    }
}"#,
                r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddIntersectionParamToMockObjectParamRector\Fixture;

use PHPUnit\Framework\MockObject\MockObject;
use PHPUnit\Framework\TestCase;

final class SkipReassignedVariableTest extends TestCase
{
    public function test(): void
    {
        $someService = $this->createMock(\stdClass::class);
        $someService = $this->createMock(\DateTime::class);

        $this->prepareServiceMock($someService);
    }

    private function prepareServiceMock(MockObject $someService): void
    {
        $someService->expects($this->once())
            ->method('getId');
    }
}"#,
            ),
            (
                r#"<?php

use PHPUnit\Framework\MockObject\MockObject;
use PHPUnit\Framework\TestCase;

final class SkipClosureCallSiteTest extends TestCase
{
    public function test(): void
    {
        $this->prepareServiceMock($this->createMock(\stdClass::class));
        $callback = function () {
            $this->prepareServiceMock($this->createMock(\DateTime::class));
        };
    }

    private function prepareServiceMock(MockObject $someService): void
    {
    }
}"#,
                r#"<?php

use PHPUnit\Framework\MockObject\MockObject;
use PHPUnit\Framework\TestCase;

final class SkipClosureCallSiteTest extends TestCase
{
    public function test(): void
    {
        $this->prepareServiceMock($this->createMock(\stdClass::class));
        $callback = function () {
            $this->prepareServiceMock($this->createMock(\DateTime::class));
        };
    }

    private function prepareServiceMock(MockObject $someService): void
    {
    }
}"#,
            ),
            (
                r#"<?php

use PHPUnit\Framework\MockObject\MockObject;
use PHPUnit\Framework\TestCase;

final class SkipCallableTest extends TestCase
{
    public function test(): void
    {
        $this->prepareServiceMock($this->createMock(\stdClass::class));
        array_map([$this, 'prepareServiceMock'], [$this->createMock(\DateTime::class)]);
    }

    private function prepareServiceMock(MockObject $someService): void
    {
    }
}"#,
                r#"<?php

use PHPUnit\Framework\MockObject\MockObject;
use PHPUnit\Framework\TestCase;

final class SkipCallableTest extends TestCase
{
    public function test(): void
    {
        $this->prepareServiceMock($this->createMock(\stdClass::class));
        array_map([$this, 'prepareServiceMock'], [$this->createMock(\DateTime::class)]);
    }

    private function prepareServiceMock(MockObject $someService): void
    {
    }
}"#,
            ),
        ];
        for (source, expected) in cases {
            assert_rule(&AddIntersectionParamToMockObjectParam::default(), source, expected);
        }
    }
}
