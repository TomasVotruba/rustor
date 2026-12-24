//! Rewrites a test method's `@return Event|MockObject` docblock to
//! `@return Event&MockObject`: a mock is both the mocked class and the mock,
//! never one of them.

use std::sync::Arc;

use php_parser::ast::{Arena, Node, StmtClassMethod};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::phpunit::TestClasses;

/// The spellings Rector recognizes as a mock member.
const MOCK_TYPES: [&str; 4] = [
    "PHPUnit\\Framework\\MockObject\\MockObject",
    "MockObject",
    "PHPUnit\\Framework\\MockObject\\Stub",
    "Stub",
];

/// Types that cannot be a member of an intersection.
const BUILTIN_TYPES: [&str; 22] = [
    "null", "mixed", "void", "never", "false", "true", "bool", "boolean", "int", "integer", "float", "double",
    "string", "array", "iterable", "callable", "object", "resource", "self", "static", "parent", "$this",
];

/// Turns mock unions in test method @return tags into intersections.
#[derive(Default)]
pub struct ChangeMockObjectReturnUnionToIntersection {
    class_registry: Option<Arc<Registry>>,
}

impl ChangeMockObjectReturnUnionToIntersection {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for ChangeMockObjectReturnUnionToIntersection {
    fn name(&self) -> &'static str {
        "change-mock-object-return-union-to-intersection"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["mockobject", "stub"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClass(class) = node
                && test_classes.is_test_case(class)
            {
                for statement in class.stmts.iter_mut().flatten() {
                    if let Node::StmtClassMethod(method) = statement {
                        changed |= rewrite_return_tag(arena, method);
                    }
                }
            }
            true
        });
        changed
    }
}

fn rewrite_return_tag<'a>(arena: &'a Arena, method: &mut StmtClassMethod<'a>) -> bool {
    let Some(carrier) = docblock::method_leading_token_mut(method) else {
        return false;
    };
    let Some((doc_index, comment)) = docblock::doc_comment(Some(carrier)) else {
        return false;
    };
    if docblock::count_tags(comment, "@return") != 1 {
        return false;
    }
    let mut lines: Vec<String> = comment.split('\n').map(str::to_string).collect();
    for index in 0..lines.len() {
        let Some(tag) = docblock::parse_return_line(&lines[index]) else {
            continue;
        };
        let Some(intersection) = to_intersection(&tag.r#type) else {
            return false;
        };
        lines[index] = lines[index].replacen(&tag.r#type, &intersection, 1);
        docblock::update(arena, carrier, doc_index, &lines.join("\n"));
        return true;
    }
    false
}

/// Joins a union of plain class names holding a mock member with `&`; any
/// other type is left alone.
fn to_intersection(type_text: &str) -> Option<String> {
    let members: Vec<&str> = type_text.split('|').collect();
    if members.len() < 2 {
        return None;
    }
    let mut has_mock = false;
    for member in &members {
        if !is_class_name(member) || BUILTIN_TYPES.contains(&member.to_lowercase().as_str()) {
            return None;
        }
        if MOCK_TYPES.contains(&member.strip_prefix('\\').unwrap_or(member)) {
            has_mock = true;
        }
    }
    has_mock.then(|| members.join("&"))
}

/// Whether the text is a plain, optionally fully qualified, class name.
fn is_class_name(text: &str) -> bool {
    let text = text.strip_prefix('\\').unwrap_or(text);
    text.split('\\').all(|segment| {
        let mut chars = segment.chars();
        chars
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
            && chars.all(|each| each.is_ascii_alphanumeric() || each == '_')
    })
}

#[cfg(test)]
mod tests {
    use super::ChangeMockObjectReturnUnionToIntersection;
    use rustor_base::testing::assert_rule;

    #[test]
    fn turns_a_mock_object_union_into_an_intersection() {
        let source = r#"<?php
use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    /**
     * @return Event|\PHPUnit\Framework\MockObject\MockObject
     */
    private function createEvent(): \PHPUnit\Framework\MockObject\MockObject
    {
        return $this->createMock(Event::class);
    }
}"#;
        assert_rule(
            &ChangeMockObjectReturnUnionToIntersection::default(),
            source,
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    /**
     * @return Event&\PHPUnit\Framework\MockObject\MockObject
     */
    private function createEvent(): \PHPUnit\Framework\MockObject\MockObject
    {
        return $this->createMock(Event::class);
    }
}"#,
        );
    }

    #[test]
    fn turns_a_stub_union_into_an_intersection() {
        let source = r#"<?php
final class StubTest extends TestCase
{
    /**
     * @return Event|Stub some stub
     */
    private function createEvent(): Stub
    {
        return $this->createStub(Event::class);
    }
}"#;
        assert_rule(
            &ChangeMockObjectReturnUnionToIntersection::default(),
            source,
            r#"<?php
final class StubTest extends TestCase
{
    /**
     * @return Event&Stub some stub
     */
    private function createEvent(): Stub
    {
        return $this->createStub(Event::class);
    }
}"#,
        );
    }

    #[test]
    fn skips_a_union_without_a_mock() {
        let source = r#"<?php
final class SkipNonMockUnionTest extends TestCase
{
    /**
     * @return Event|Campaign
     */
    private function resolve()
    {
        return $this->createEvent();
    }
}"#;
        assert_rule(&ChangeMockObjectReturnUnionToIntersection::default(), source, source);
    }

    #[test]
    fn skips_a_nullable_mock_union() {
        let source = r#"<?php
final class SkipNullableTest extends TestCase
{
    /**
     * @return Event|MockObject|null
     */
    private function resolve()
    {
        return $this->event;
    }
}"#;
        assert_rule(&ChangeMockObjectReturnUnionToIntersection::default(), source, source);
    }

    #[test]
    fn skips_a_class_that_is_not_a_test_case() {
        let source = r#"<?php
final class SkipNonTestClass
{
    /**
     * @return Event|\PHPUnit\Framework\MockObject\MockObject
     */
    private function createEvent()
    {
        return $this->createMock(Event::class);
    }
}"#;
        assert_rule(&ChangeMockObjectReturnUnionToIntersection::default(), source, source);
    }
}
