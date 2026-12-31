//! Aligns the `@var` docblock of a test property already typed Stub: a
//! `MockObject` in the tag becomes `Stub` (PHPUnit 12).

use std::sync::Arc;

use php_parser::ast::Node;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::{count_tags, doc_comment, property_leading_token_mut, update};
use rustor_base::rule::internal::phpunit::{STUB_CLASS, TestClasses};

/// Replaces MockObject with Stub in the `@var` tag of Stub-typed properties.
#[derive(Default)]
pub struct MockObjectVarToStub {
    class_registry: Option<Arc<Registry>>,
}

impl MockObjectVarToStub {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for MockObjectVarToStub {
    fn name(&self) -> &'static str {
        "mock-object-var-to-stub"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["mockobject"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let mut changed = false;
        test_classes.each_mut(root, &mut |class_node| {
            let Node::StmtClass(class) = class_node else {
                return;
            };
            for statement in class.stmts.iter_mut().flatten() {
                let Node::StmtPropertyList(list) = statement else {
                    continue;
                };
                if !list.r#type.as_ref().is_some_and(is_stub_type) {
                    continue;
                }
                let Some(carrier) = property_leading_token_mut(list) else {
                    continue;
                };
                let Some((doc_index, comment)) = doc_comment(Some(carrier)) else {
                    continue;
                };
                if count_tags(comment, "@var") != 1 {
                    continue;
                }
                let updated = replace_var_types(comment, STUB_CLASS, &is_mock_object_member);
                if updated != comment {
                    update(context.arena, carrier, doc_index, &updated);
                    changed = true;
                }
            }
        });
        changed
    }
}

/// Swaps the members is_replaced accepts for the fully qualified class_name in
/// each `@var` tag whose type is a plain name or a union or intersection of
/// plain names, as `(@var\s+)([\\\w]+(?:[|&][\\\w]+)*)(\s|$)`.
pub(crate) fn replace_var_types(comment: &str, class_name: &str, is_replaced: &dyn Fn(&str) -> bool) -> String {
    let bytes = comment.as_bytes();
    let mut result = String::with_capacity(comment.len());
    let mut copied = 0;
    let mut search = 0;
    while let Some(found) = comment[search..].find("@var") {
        let start = search + found;
        let mut index = start + 4;
        while index < bytes.len() && is_space(bytes[index]) {
            index += 1;
        }
        let type_start = index;
        let type_end = type_end(bytes, type_start);
        let matched =
            index > start + 4 && type_end > type_start && (type_end == bytes.len() || is_space(bytes[type_end]));
        if !matched {
            search = start + 1;
            continue;
        }
        result.push_str(&comment[copied..type_start]);
        result.push_str(&replace_members(
            &comment[type_start..type_end],
            class_name,
            is_replaced,
        ));
        copied = type_end;
        search = (type_end + 1).min(bytes.len());
    }
    result.push_str(&comment[copied..]);
    result
}

/// The end of `[\\\w]+(?:[|&][\\\w]+)*` from start, start itself when nothing
/// matches.
fn type_end(bytes: &[u8], start: usize) -> usize {
    let mut index = start;
    let mut end = start;
    loop {
        let member_start = index;
        while index < bytes.len() && is_name_byte(bytes[index]) {
            index += 1;
        }
        if index == member_start {
            return end;
        }
        end = index;
        if index < bytes.len() && (bytes[index] == b'|' || bytes[index] == b'&') {
            index += 1;
        } else {
            return end;
        }
    }
}

fn is_name_byte(byte: u8) -> bool {
    byte == b'\\' || byte == b'_' || byte.is_ascii_alphanumeric()
}

fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | b'\x0c')
}

fn is_mock_object_member(member: &str) -> bool {
    member.rsplit('\\').next() == Some("MockObject")
}

fn replace_members(type_text: &str, class_name: &str, is_replaced: &dyn Fn(&str) -> bool) -> String {
    let mut builder = String::with_capacity(type_text.len());
    let mut start = 0;
    for (index, byte) in type_text.bytes().chain(std::iter::once(0)).enumerate() {
        if index < type_text.len() && byte != b'|' && byte != b'&' {
            continue;
        }
        let member = &type_text[start..index];
        if is_replaced(member) {
            builder.push('\\');
            builder.push_str(class_name);
        } else {
            builder.push_str(member);
        }
        if index < type_text.len() {
            builder.push(byte as char);
        }
        start = index + 1;
    }
    builder
}

fn is_stub_type(type_node: &Node<'_>) -> bool {
    if let Node::Intersection(intersection) = type_node {
        return intersection.types.iter().flatten().any(is_stub_name);
    }
    is_stub_name(type_node)
}

fn is_stub_name(type_node: &Node<'_>) -> bool {
    if !matches!(type_node, Node::Name(_) | Node::NameFullyQualified(_)) {
        return false;
    }
    let resolved = resolved_name(type_node).unwrap_or_default();
    resolved
        .strip_prefix('\\')
        .unwrap_or(resolved)
        .eq_ignore_ascii_case(STUB_CLASS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn assert_unchanged(source: &str) {
        assert_rule(&MockObjectVarToStub::default(), source, source);
    }

    #[test]
    fn replaces_mock_object_in_a_union_var() {
        assert_rule(
            &MockObjectVarToStub::default(),
            r#"<?php
use PHPUnit\Framework\MockObject\MockObject;
use PHPUnit\Framework\TestCase;

final class UnionTypeTest extends TestCase
{
    /**
     * @var FieldModel|MockObject
     */
    private \PHPUnit\Framework\MockObject\Stub $leadFieldModel;
}"#,
            r#"<?php
use PHPUnit\Framework\MockObject\MockObject;
use PHPUnit\Framework\TestCase;

final class UnionTypeTest extends TestCase
{
    /**
     * @var FieldModel|\PHPUnit\Framework\MockObject\Stub
     */
    private \PHPUnit\Framework\MockObject\Stub $leadFieldModel;
}"#,
        );
    }

    #[test]
    fn replaces_mock_object_in_an_intersection_var() {
        assert_rule(
            &MockObjectVarToStub::default(),
            r#"<?php
use PHPUnit\Framework\MockObject\Stub;
use PHPUnit\Framework\TestCase;

final class IntersectionTypeTest extends TestCase
{
    /** @var FieldModel&\PHPUnit\Framework\MockObject\MockObject */
    private Stub&FieldModel $leadFieldModel;
}"#,
            r#"<?php
use PHPUnit\Framework\MockObject\Stub;
use PHPUnit\Framework\TestCase;

final class IntersectionTypeTest extends TestCase
{
    /** @var FieldModel&\PHPUnit\Framework\MockObject\Stub */
    private Stub&FieldModel $leadFieldModel;
}"#,
        );
    }

    #[test]
    fn skips_a_var_without_mock_object() {
        assert_unchanged(
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SkipNoMockObjectTest extends TestCase
{
    /**
     * @var FieldModel
     */
    private \PHPUnit\Framework\MockObject\Stub $leadFieldModel;
}"#,
        );
    }

    #[test]
    fn skips_a_property_not_typed_stub() {
        assert_unchanged(
            r#"<?php
use PHPUnit\Framework\TestCase;

final class SkipNonStubNativeTypeTest extends TestCase
{
    /**
     * @var FieldModel|MockObject
     */
    private \PHPUnit\Framework\MockObject\MockObject $leadFieldModel;
}"#,
        );
    }

    #[test]
    fn skips_a_class_that_is_no_test_case() {
        assert_unchanged(
            r#"<?php
final class SkipNonTestClass
{
    /**
     * @var FieldModel|MockObject
     */
    private \PHPUnit\Framework\MockObject\Stub $leadFieldModel;
}"#,
        );
    }
}
