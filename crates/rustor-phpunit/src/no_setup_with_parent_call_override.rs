//! Drops the `#[\Override]` attribute from a test case's setUp() or tearDown()
//! that already calls its parent: the `parent::setUp()` call says the same.
//! An abstract test case keeps it, as its method is the one the tests inherit.

use std::sync::Arc;

use php_parser::ast::{Arena, Attribute, AttributeGroup, Node, StmtClassMethod, Vec};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::blankline::collapse_tree;
use rustor_base::rule::internal::classscope::has_abstract_modifier;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token, set_leading_trivia, token_text};
use rustor_base::rule::internal::phpunit::TestClasses;

/// Removes #[\Override] from setUp()/tearDown() calling their parent.
#[derive(Default)]
pub struct NoSetupWithParentCallOverride {
    class_registry: Option<Arc<Registry>>,
}

impl NoSetupWithParentCallOverride {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for NoSetupWithParentCallOverride {
    fn name(&self) -> &'static str {
        "no-setup-with-parent-call-override"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            if has_abstract_modifier(class) || !test_classes.is_test_case(class) {
                return true;
            }
            for statement in class.stmts.iter_mut().flatten() {
                let Node::StmtClassMethod(method) = &*statement else {
                    continue;
                };
                if method.attr_groups.as_deref().unwrap_or_default().is_empty() {
                    continue;
                }
                let Some(name) = identifier_name(method.name.as_ref()) else {
                    continue;
                };
                if !name.eq_ignore_ascii_case("setUp") && !name.eq_ignore_ascii_case("tearDown") {
                    continue;
                }
                if has_parent_call(method, name) {
                    changed |= remove_override(arena, statement);
                }
            }
            true
        });
        changed
    }
}

/// Whether a top-level statement of the method calls `parent::<name>()`.
fn has_parent_call(method: &StmtClassMethod<'_>, name: &str) -> bool {
    let Some(Node::StmtStmtList(body)) = &method.stmt else {
        return false;
    };
    body.stmts.iter().flatten().any(|statement| {
        let Node::StmtExpression(expression) = statement else {
            return false;
        };
        let Some(Node::ExprStaticCall(call)) = &expression.expr else {
            return false;
        };
        let Some(class @ Node::Name(class_name)) = &call.class else {
            return false;
        };
        if class_name.parts.as_deref().unwrap_or_default().len() != 1
            || !token_text(class).eq_ignore_ascii_case("parent")
        {
            return false;
        }
        identifier_name(call.call.as_ref()).is_some_and(|called| called.eq_ignore_ascii_case(name))
    })
}

fn remove_override<'a>(arena: &'a Arena, node: &mut Node<'a>) -> bool {
    let Some(leading) = leading_token(node) else {
        return false;
    };
    let leading_trivia = leading.free_floating;
    let Node::StmtClassMethod(method) = node else {
        return false;
    };
    let mut changed = false;
    if let Some(groups) = method.attr_groups.as_mut() {
        for group in groups.iter_mut() {
            if let Node::AttributeGroup(group) = group
                && remove_from_group(arena, group)
            {
                changed = true;
            }
        }
        if !changed {
            return false;
        }
        groups.retain(|group| match group {
            Node::AttributeGroup(group) => !group.attrs.as_deref().unwrap_or_default().is_empty(),
            _ => true,
        });
    }
    if !changed {
        return false;
    }
    // Rector reprints the method, dropping the blank lines in its body
    collapse_tree(arena, node);

    // the new first token takes over the method's leading docblock and indent
    if leading_token(node).is_some_and(|new_leading| !std::ptr::eq(new_leading, leading)) {
        set_leading_trivia(arena, node, leading_trivia);
    }
    true
}

/// Drops every Override attribute from the group, with the separator that
/// went with it.
fn remove_from_group<'a>(arena: &'a Arena, group: &mut AttributeGroup<'a>) -> bool {
    let Some(attrs) = group.attrs.as_mut() else {
        return false;
    };
    let mut changed = false;
    let mut index = 0;
    while index < attrs.len() {
        if !matches!(&attrs[index], Node::Attribute(attribute) if is_override(attribute)) {
            index += 1;
            continue;
        }
        changed = true;
        if index == 0
            && attrs.len() > 1
            && let Some(own) = leading_token(&attrs[0])
            && leading_token(&attrs[1]).is_some()
        {
            set_leading_trivia(arena, &mut attrs[1], own.free_floating);
        }
        attrs.remove(index);
        remove_separator(&mut group.separator_tkns, index);
    }
    changed
}

fn remove_separator<T>(separators: &mut Option<Vec<'_, T>>, index: usize) {
    let Some(separators) = separators.as_mut().filter(|separators| !separators.is_empty()) else {
        return;
    };
    let index = index.saturating_sub(1).min(separators.len() - 1);
    separators.remove(index);
}

fn is_override(attribute: &Attribute<'_>) -> bool {
    let Some(name) = &attribute.name else {
        return false;
    };
    let resolved = resolved_name(name).map_or_else(|| token_text(name), str::to_string);
    let resolved = resolved.trim();
    resolved
        .strip_prefix('\\')
        .unwrap_or(resolved)
        .eq_ignore_ascii_case("Override")
}

#[cfg(test)]
mod tests {
    use super::NoSetupWithParentCallOverride;
    use rustor_base::testing::assert_rule;

    #[test]
    fn drops_the_override_attribute_of_a_setup_calling_its_parent() {
        assert_rule(
            &NoSetupWithParentCallOverride::default(),
            r"<?php
use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    #[\Override]
    protected function setUp(): void
    {
        parent::setUp();

        $value = 100;
    }
}",
            r"<?php
use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    protected function setUp(): void
    {
        parent::setUp();
        $value = 100;
    }
}",
        );
    }

    #[test]
    fn keeps_the_docblock_and_other_attributes_of_teardown() {
        assert_rule(
            &NoSetupWithParentCallOverride::default(),
            r"<?php
use Override;

final class SomeTest extends TestCase
{
    /**
     * Cleans up.
     */
    #[Override, Before]
    protected function tearDown(): void
    {
        parent::tearDown();
    }
}",
            r"<?php
use Override;

final class SomeTest extends TestCase
{
    /**
     * Cleans up.
     */
    #[Before]
    protected function tearDown(): void
    {
        parent::tearDown();
    }
}",
        );
    }

    #[test]
    fn skips_a_setup_without_a_parent_call() {
        let source = r"<?php
final class SomeTest extends TestCase
{
    #[\Override]
    protected function setUp(): void
    {
        $value = 100;
    }
}";
        assert_rule(&NoSetupWithParentCallOverride::default(), source, source);
    }

    #[test]
    fn skips_an_abstract_test_case() {
        let source = r"<?php
use Illuminate\Foundation\Testing\TestCase as BaseTestCase;

abstract class TestCase extends BaseTestCase
{
    #[\Override]
    protected function setUp(): void
    {
        parent::setUp();

        $value = 100;
    }
}";
        assert_rule(&NoSetupWithParentCallOverride::default(), source, source);
    }

    #[test]
    fn skips_a_method_other_than_setup_or_teardown() {
        let source = r"<?php
final class SomeTest extends TestCase
{
    #[\Override]
    protected function testThat(): void
    {
        parent::testThat();
    }
}";
        assert_rule(&NoSetupWithParentCallOverride::default(), source, source);
    }

    #[test]
    fn skips_an_override_attribute_of_another_namespace() {
        let source = r"<?php
namespace App;

final class SomeTest extends TestCase
{
    #[Override]
    protected function setUp(): void
    {
        parent::setUp();
    }
}";
        assert_rule(&NoSetupWithParentCallOverride::default(), source, source);
    }
}
