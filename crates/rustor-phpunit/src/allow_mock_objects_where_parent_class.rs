//! Marks a Symfony TypeTestCase `#[AllowMockObjectsWithoutExpectations]`, since
//! its parent builds mocks the test sets no expectations on, which PHPUnit 12.5
//! reports.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Node, StmtClass};
use php_parser::version::Version;
use php_parser::visitor::classresolver::Registry;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::has_attribute;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::phpunit::{
    ALLOW_MOCK_OBJECTS_WITHOUT_EXPECTATIONS_ATTRIBUTE, TestClasses, add_class_attribute,
};

const TYPE_TEST_CASE_CLASS: &str = "Symfony\\Component\\Form\\Test\\TypeTestCase";

/// Adds the attribute to every TypeTestCase subclass, reading the parent chain
/// through the classes of the file. Attributes need PHP 8.
#[derive(Default)]
pub struct AllowMockObjectsWhereParentClass {
    pub php_version: Option<Version>,
    class_registry: Option<Arc<classresolver::Registry>>,
}

impl AllowMockObjectsWhereParentClass {
    pub fn new(php_version: Option<Version>) -> Self {
        AllowMockObjectsWhereParentClass {
            php_version,
            class_registry: None,
        }
    }

    /// Judges test cases by the project-wide class hierarchy.
    pub fn with_class_registry(mut self, class_registry: Arc<classresolver::Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for AllowMockObjectsWhereParentClass {
    fn name(&self) -> &'static str {
        "allow-mock-objects-where-parent-class"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 0)))
        {
            return false;
        }
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let marked = type_test_cases(root, &test_classes);
        if marked.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            if let Node::StmtClass(class) = node
                && marked.contains(&(&**class as *const StmtClass<'_> as usize))
            {
                add_class_attribute(context.arena, class, ALLOW_MOCK_OBJECTS_WITHOUT_EXPECTATIONS_ATTRIBUTE);
            }
            true
        });
        true
    }
}

/// The addresses of the test case classes extending TypeTestCase that lack the
/// attribute.
fn type_test_cases(root: &Node<'_>, test_classes: &TestClasses) -> HashSet<usize> {
    let mut registry = Registry::new();
    registry.collect_with_resolved_names(root);
    let mut marked = HashSet::new();
    inspect(root, &mut |node| {
        if let Node::StmtClass(class) = node
            && test_classes.is_test_case(class)
            && !has_attribute(
                class.attr_groups.as_deref().unwrap_or_default(),
                ALLOW_MOCK_OBJECTS_WITHOUT_EXPECTATIONS_ATTRIBUTE,
            )
            && is_type_test_case(class, &registry)
        {
            marked.insert(&**class as *const StmtClass<'_> as usize);
        }
        true
    });
    marked
}

fn is_type_test_case(class: &StmtClass<'_>, registry: &Registry<'_, '_>) -> bool {
    let parent = class.extends.as_ref().and_then(resolved_name).unwrap_or_default();
    let parent = parent.strip_prefix('\\').unwrap_or(parent);
    if parent.eq_ignore_ascii_case(TYPE_TEST_CASE_CLASS) {
        return true;
    }
    !parent.is_empty() && registry.is_subtype_of(parent, TYPE_TEST_CASE_CLASS)
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::AllowMockObjectsWhereParentClass;
    use rustor_base::testing::assert_rule;

    fn rule() -> AllowMockObjectsWhereParentClass {
        AllowMockObjectsWhereParentClass::new(Some(Version::new(8, 2)))
    }

    #[test]
    fn adds_the_attribute_to_a_type_test_case() {
        assert_rule(
            &rule(),
            r"<?php

namespace App\Tests;

use Symfony\Component\Form\Test\TypeTestCase;

final class SomeClass extends TypeTestCase
{
    private \PHPUnit\Framework\MockObject\MockObject $someMock;
}",
            r"<?php

namespace App\Tests;

use Symfony\Component\Form\Test\TypeTestCase;

#[\PHPUnit\Framework\Attributes\AllowMockObjectsWithoutExpectations]
final class SomeClass extends TypeTestCase
{
    private \PHPUnit\Framework\MockObject\MockObject $someMock;
}",
        );
    }

    #[test]
    fn adds_the_attribute_through_a_scanned_base_test_case() {
        assert_rule(
            &rule(),
            r"<?php

namespace App\Tests;

abstract class AbstractFormTestCase extends \Symfony\Component\Form\Test\TypeTestCase
{
}

final class SomeTest extends AbstractFormTestCase
{
}",
            r"<?php

namespace App\Tests;

#[\PHPUnit\Framework\Attributes\AllowMockObjectsWithoutExpectations]
abstract class AbstractFormTestCase extends \Symfony\Component\Form\Test\TypeTestCase
{
}

#[\PHPUnit\Framework\Attributes\AllowMockObjectsWithoutExpectations]
final class SomeTest extends AbstractFormTestCase
{
}",
        );
    }

    #[test]
    fn skips_a_constraint_validator_test_case() {
        let source = r"<?php

namespace App\Tests;

use Symfony\Component\Validator\Test\ConstraintValidatorTestCase;

abstract class IntermediateConstraintValidatorBase extends ConstraintValidatorTestCase
{
}

final class SkipViaIntermediate extends IntermediateConstraintValidatorBase
{
}";
        assert_rule(&rule(), source, source);
    }

    #[test]
    fn skips_a_class_already_carrying_the_attribute() {
        let source = r"<?php
use PHPUnit\Framework\Attributes\AllowMockObjectsWithoutExpectations;
use Symfony\Component\Form\Test\TypeTestCase;

#[AllowMockObjectsWithoutExpectations]
final class SkipFilled extends TypeTestCase
{
}";
        assert_rule(&rule(), source, source);
    }
}
