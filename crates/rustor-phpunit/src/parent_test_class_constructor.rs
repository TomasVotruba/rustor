//! Gives a test case helper that PHPUnit does not load itself a constructor
//! passing a name to TestCase, whose constructor requires one from PHPUnit 10
//! on.

use std::sync::Arc;

use php_parser::ast::{Node, StmtClass, Vec};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classmember::parse_members;
use rustor_base::rule::internal::docblock::{class_leading_token, count_tags, doc_comment};
use rustor_base::rule::internal::nodeutil::{has_attribute, has_modifier_in, identifier_name, text};
use rustor_base::rule::internal::nodewalk::{indentation, inspect_mut};
use rustor_base::rule::internal::phpunit::{TestClasses, is_test_method};

const GROUP_ATTRIBUTE: &str = "PHPUnit\\Framework\\Attributes\\Group";

/// Adds `public function __construct() { parent::__construct(static::class); }`
/// to a concrete class extending a test case. A `*Test` or `*TestCase` class,
/// a class with a test method, as PHPUnit passes its name to the constructor,
/// a class in a group, as PHPUnit runs it, and a class with a constructor of
/// its own are left alone.
#[derive(Default)]
pub struct ParentTestClassConstructor {
    class_registry: Option<Arc<Registry>>,
}

impl ParentTestClassConstructor {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for ParentTestClassConstructor {
    fn name(&self) -> &'static str {
        "parent-test-class-constructor"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let indent = format!("{}    ", indentation(node));
            let Node::StmtClass(class) = node else {
                return true;
            };
            if !test_classes.is_test_case(class) || should_skip(class) {
                return true;
            }
            let statements = class.stmts.get_or_insert_with(|| Vec::new_in(arena));
            let after_traits = statements
                .iter()
                .rposition(|statement| matches!(statement, Node::StmtTraitUse(_)))
                .map_or(0, |position| position + 1);
            let code = format!(
                "\n{indent}public function __construct()\n{indent}{{\n{indent}    \
                 parent::__construct(static::class);\n{indent}}}"
            );
            let Some(members) = parse_members(arena, &code) else {
                return true;
            };
            for (offset, member) in members.into_iter().enumerate() {
                statements.insert(after_traits + offset, member);
            }
            changed = true;
            true
        });
        changed
    }
}

fn should_skip(class: &StmtClass<'_>) -> bool {
    let Some(Node::Identifier(name)) = &class.name else {
        return true;
    };
    let name = text(name.value);
    if name.ends_with("Test") || name.ends_with("TestCase") {
        return true;
    }
    let is_abstract = has_modifier_in(class.modifiers.as_deref(), "abstract");
    if is_abstract {
        return true;
    }
    if has_group(class) {
        return true;
    }
    class.stmts.iter().flatten().any(|statement| {
        matches!(statement, Node::StmtClassMethod(method)
            if is_test_method(method)
                || identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("__construct")))
    })
}

/// Whether the class is marked `#[Group]` or tagged `@group`.
fn has_group(class: &StmtClass<'_>) -> bool {
    has_attribute(class.attr_groups.as_deref().unwrap_or_default(), GROUP_ATTRIBUTE)
        || doc_comment(class_leading_token(class)).is_some_and(|(_, comment)| count_tags(comment, "@group") > 0)
}

#[cfg(test)]
mod tests {
    use super::ParentTestClassConstructor;
    use rustor_base::testing::assert_rule;

    #[test]
    fn adds_a_constructor_to_a_test_case_helper() {
        assert_rule(
            &ParentTestClassConstructor::default(),
            r"<?php
use PHPUnit\Framework\TestCase;
final class MockingHelper extends TestCase
{
}",
            r"<?php
use PHPUnit\Framework\TestCase;
final class MockingHelper extends TestCase
{
    public function __construct()
    {
        parent::__construct(static::class);
    }
}",
        );
    }

    #[test]
    fn adds_the_constructor_ahead_of_the_members() {
        assert_rule(
            &ParentTestClassConstructor::default(),
            r"<?php
namespace App {
    final class MockingHelper extends \PHPUnit\Framework\TestCase
    {
        public function mock()
        {
        }
    }
}",
            r"<?php
namespace App {
    final class MockingHelper extends \PHPUnit\Framework\TestCase
    {
        public function __construct()
        {
            parent::__construct(static::class);
        }
        public function mock()
        {
        }
    }
}",
        );
    }

    #[test]
    fn adds_the_constructor_after_trait_uses() {
        assert_rule(
            &ParentTestClassConstructor::default(),
            r"<?php
final class MockingHelper extends \PHPUnit\Framework\TestCase
{
    use SomeTrait;

    public function mock()
    {
    }
}",
            r"<?php
final class MockingHelper extends \PHPUnit\Framework\TestCase
{
    use SomeTrait;
    public function __construct()
    {
        parent::__construct(static::class);
    }

    public function mock()
    {
    }
}",
        );
    }

    #[test]
    fn leaves_a_class_with_a_test_method_untouched() {
        let source = r"<?php
final class Summary_taxes_test extends \PHPUnit\Framework\TestCase
{
    public function testTotal()
    {
    }
}
final class AttributeCheck extends \PHPUnit\Framework\TestCase
{
    #[\PHPUnit\Framework\Attributes\Test]
    public function total()
    {
    }
}";
        assert_rule(&ParentTestClassConstructor::default(), source, source);
    }

    #[test]
    fn leaves_a_class_in_a_group_untouched() {
        let source = r"<?php
use PHPUnit\Framework\Attributes\Group;
use PHPUnit\Framework\TestCase;
#[Group('unit')]
final class UnitGroupFixture extends TestCase
{
}
/**
 * @group unit
 */
final class AnnotatedGroupFixture extends TestCase
{
}";
        assert_rule(&ParentTestClassConstructor::default(), source, source);
    }

    #[test]
    fn leaves_tests_abstract_classes_and_classes_with_a_constructor_untouched() {
        let source = r"<?php
use PHPUnit\Framework\TestCase;
final class SomeTest extends TestCase
{
}
abstract class AbstractHelper extends TestCase
{
}
final class Helper extends TestCase
{
    public function __construct()
    {
        parent::__construct('name');
    }
}";
        assert_rule(&ParentTestClassConstructor::default(), source, source);
    }
}
