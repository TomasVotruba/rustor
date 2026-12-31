//! Turns `createStub()` into `createMock()` when a test calls `expects()` on the created object: deprecated on a stub
//! since PHPUnit 11.0, an undefined method since 12.0.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Arena, Node, StmtClass};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classmember::methods;
use rustor_base::rule::internal::docblock::{count_tags, doc_comment, property_leading_token_mut, update};
use rustor_base::rule::internal::localcallee::is_this;
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, has_modifier, identifier_name};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, leading_token};
use rustor_base::rule::internal::phpunit::{
    MOCK_OBJECT_CLASS, STUB_CLASS, TestClasses, call_name, find_property, is_test_case_call, method_statements,
    rename_call, variable_name,
};

use crate::mock_object_var_to_stub::replace_var_types;

/// Ports Rector's CreateStubWithExpectsToCreateMockRector.
#[derive(Default)]
pub struct CreateStubWithExpectsToCreateMock {
    class_registry: Option<Arc<Registry>>,
}

impl CreateStubWithExpectsToCreateMock {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

/// What a variable or property is assigned, by its name, and the names `expects()` is called on.
#[derive(Default)]
struct Usage<'a> {
    /// The address of the createStub() call for each assignment, none for another value.
    assigned: HashMap<&'a str, Vec<Option<usize>>>,
    expected: HashSet<&'a str>,
}

impl<'a> Usage<'a> {
    fn collect(&mut self, node: &Node<'a>, name_of: &dyn Fn(&Node<'a>) -> Option<&'a str>) {
        match node {
            Node::ExprAssign(assign) => {
                if let Some(name) = assign.var.as_ref().and_then(name_of) {
                    let value = assign.expr.as_ref().and_then(create_stub_call);
                    self.assigned.entry(name).or_default().push(value);
                }
            }
            Node::ExprMethodCall(call) => {
                if call_name(node).is_some_and(|name| name.eq_ignore_ascii_case("expects"))
                    && let Some(name) = call.var.as_ref().and_then(name_of)
                {
                    self.expected.insert(name);
                }
            }
            _ => {}
        }
    }

    /// The names assigned exactly once, with a stub `expects()` is called on.
    fn stubs_with_expects(&self) -> impl Iterator<Item = (&'a str, usize)> {
        self.expected
            .iter()
            .filter_map(|name| match self.assigned.get(name)?.as_slice() {
                [Some(call)] => Some((*name, *call)),
                _ => None,
            })
    }
}

impl Rule for CreateStubWithExpectsToCreateMock {
    fn name(&self) -> &'static str {
        "create-stub-with-expects-to-create-mock"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["createstub"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let mut calls = HashSet::new();
        let mut properties = HashSet::new();
        test_classes.each(root, &mut |class| collect_class(class, &mut calls, &mut properties));
        if calls.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            match node {
                Node::ExprMethodCall(_) | Node::ExprStaticCall(_) => {
                    if call_key(node).is_some_and(|key| calls.contains(&key)) {
                        rename_call(arena, node, "createMock");
                    }
                }
                Node::StmtPropertyList(list) if properties.contains(&(&**list as *const _ as usize)) => {
                    if let Some(type_node) = &mut list.r#type {
                        mock_type(arena, type_node);
                    }
                    if let Some(carrier) = property_leading_token_mut(list)
                        && let Some((doc_index, comment)) = doc_comment(Some(carrier))
                        && count_tags(comment, "@var") == 1
                    {
                        let updated = replace_var_types(comment, MOCK_OBJECT_CLASS, &is_stub_member);
                        if updated != comment {
                            update(arena, carrier, doc_index, &updated);
                        }
                    }
                }
                _ => {}
            }
            true
        });
        true
    }
}

/// Collects the createStub() calls to rename and the properties they are stored in. A static method is left out, as
/// createMock() is not static.
fn collect_class(class: &StmtClass<'_>, calls: &mut HashSet<usize>, properties: &mut HashSet<usize>) {
    let mut property_usage = Usage::default();
    for method in methods(class) {
        if has_modifier(method, "static") {
            continue;
        }
        let mut variable_usage = Usage::default();
        for statement in method_statements(method) {
            inspect(statement, &mut |node| {
                if matches!(node, Node::ExprClosure(_) | Node::StmtFunction(_) | Node::StmtClass(_)) {
                    return false;
                }
                variable_usage.collect(node, &variable_name);
                property_usage.collect(node, &own_property_name);
                true
            });
        }
        calls.extend(variable_usage.stubs_with_expects().map(|(_, call)| call));
    }
    for (name, call) in property_usage.stubs_with_expects() {
        calls.insert(call);
        if let Some(list) = find_property(class, name) {
            properties.insert(list as *const _ as usize);
        }
    }
}

/// The name of a `$this->name` fetch.
fn own_property_name<'a>(node: &Node<'a>) -> Option<&'a str> {
    let Node::ExprPropertyFetch(fetch) = node else {
        return None;
    };
    if !is_this(fetch.var.as_ref()) {
        return None;
    }
    identifier_name(fetch.prop.as_ref()).filter(|name| !name.starts_with('$'))
}

/// The address of a `$this->createStub()` or `self::createStub()` call.
fn create_stub_call(node: &Node<'_>) -> Option<usize> {
    let key = call_key(node)?;
    let is_create_stub = call_name(node).is_some_and(|name| name.eq_ignore_ascii_case("createStub"));
    (is_create_stub && is_test_case_call(node, true)).then_some(key)
}

fn call_key(node: &Node<'_>) -> Option<usize> {
    match node {
        Node::ExprMethodCall(call) => Some(&**call as *const _ as usize),
        Node::ExprStaticCall(call) => Some(&**call as *const _ as usize),
        _ => None,
    }
}

/// Swaps the Stub name of the type for MockObject, in place for a nullable, union or intersection type.
fn mock_type<'a>(arena: &'a Arena, type_node: &mut Node<'a>) {
    match type_node {
        Node::Nullable(nullable) => {
            if let Some(expr) = &mut nullable.expr {
                mock_name(arena, expr);
            }
        }
        Node::Intersection(intersection) => {
            for member in intersection.types.iter_mut().flatten() {
                mock_name(arena, member);
            }
        }
        Node::Union(union) => {
            for member in union.types.iter_mut().flatten() {
                mock_name(arena, member);
            }
        }
        _ => mock_name(arena, type_node),
    }
}

fn mock_name<'a>(arena: &'a Arena, type_node: &mut Node<'a>) {
    if !matches!(type_node, Node::Name(_) | Node::NameFullyQualified(_)) {
        return;
    }
    let resolved = resolved_name(type_node).unwrap_or_default();
    let resolved = resolved.strip_prefix('\\').unwrap_or(resolved);
    if resolved.eq_ignore_ascii_case(STUB_CLASS) {
        let trivia = leading_token(type_node).and_then(|token| token.free_floating);
        *type_node = fully_qualified_name(arena, MOCK_OBJECT_CLASS, trivia);
    }
}

/// Whether a docblock type is `Stub`, spelled short or fully qualified.
fn is_stub_member(member: &str) -> bool {
    let member = member.trim_start_matches('\\');
    member == "Stub" || member == STUB_CLASS
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn assert_changed(source: &str, expected: &str) {
        assert_rule(&CreateStubWithExpectsToCreateMock::default(), source, expected);
    }

    fn test_case(body: &str) -> String {
        format!(
            "<?php\nuse PHPUnit\\Framework\\MockObject\\Stub;\nuse PHPUnit\\Framework\\TestCase;\n\nfinal class SomeTest extends TestCase\n{{\n{body}}}\n"
        )
    }

    #[test]
    fn changes_a_variable() {
        let source = test_case(
            r#"    public function test()
    {
        $user = $this->createStub(SomeUser::class);
        $user->expects($this->once())->method('getId')->willReturn(5);
    }

    public function testStatic()
    {
        $user = self::createStub(SomeUser::class);
        $user->expects(self::once())->method('getId');
    }
"#,
        );
        assert_changed(&source, &source.replace("createStub", "createMock"));
    }

    #[test]
    fn changes_a_property_with_its_type() {
        for (declaration, expected) in [
            (
                "private Stub $user;",
                "private \\PHPUnit\\Framework\\MockObject\\MockObject $user;",
            ),
            (
                "private SomeUser&Stub $user;",
                "private SomeUser&\\PHPUnit\\Framework\\MockObject\\MockObject $user;",
            ),
            (
                "private ?Stub $user = null;",
                "private ?\\PHPUnit\\Framework\\MockObject\\MockObject $user = null;",
            ),
            (
                "/**\n     * @var SomeUser&Stub\n     */\n    private $user;",
                "/**\n     * @var SomeUser&\\PHPUnit\\Framework\\MockObject\\MockObject\n     */\n    private $user;",
            ),
            ("private SomeUser $user;", "private SomeUser $user;"),
        ] {
            let source = test_case(&format!(
                r#"    {declaration}

    protected function setUp(): void
    {{
        $this->user = $this->createStub(SomeUser::class);
    }}

    public function test()
    {{
        $this->user->expects($this->once())->method('getId');
    }}
"#
            ));
            assert_changed(
                &source,
                &source
                    .replace(declaration, expected)
                    .replace("createStub", "createMock"),
            );
        }
    }

    #[test]
    fn skips_a_stub_without_expects() {
        let source = test_case(
            r#"    private Stub $user;

    protected function setUp(): void
    {
        $this->user = $this->createStub(SomeUser::class);
        $this->user->method('getId')->willReturn(5);
    }

    public function test()
    {
        $user = $this->createStub(SomeUser::class);
        $user->method('getId')->willReturn(5);
    }

    public function testAnother()
    {
        $user = $this->createMock(SomeUser::class);
        $user->expects($this->once())->method('getId');
    }
"#,
        );
        assert_changed(&source, &source);
    }

    #[test]
    fn skips_a_reassigned_variable_and_a_static_method() {
        let source = test_case(
            r#"    public function test()
    {
        $user = $this->createStub(SomeUser::class);
        $user = $this->createMock(SomeUser::class);
        $user->expects($this->once())->method('getId');
    }

    public static function createUser()
    {
        $user = self::createStub(SomeUser::class);
        $user->expects(self::once())->method('getId');
    }
"#,
        );
        assert_changed(&source, &source);
    }
}
