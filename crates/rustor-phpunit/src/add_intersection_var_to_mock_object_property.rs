//! Documents which class a `MockObject` property mocks - port of Rector's
//! AddIntersectionVarToMockObjectPropertyRector. A test case property typed
//! `MockObject` that `setUp()` assigns `$this->createMock(Foo::class)` gains
//! `@var \PHPUnit\Framework\MockObject\MockObject&\Foo`.

use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::mockpropertyvar::{self, Options};
use rustor_base::rule::internal::phpunit::{MOCK_OBJECT_CLASS, TestClasses};

/// Adds the intersection @var tags.
#[derive(Default)]
pub struct AddIntersectionVarToMockObjectProperty {
    class_registry: Option<Arc<Registry>>,
}

impl AddIntersectionVarToMockObjectProperty {
    /// Judges test cases by the project-wide class hierarchy.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for AddIntersectionVarToMockObjectProperty {
    fn name(&self) -> &'static str {
        "add-intersection-var-to-mock-object-property"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let options = Options {
            double_class: MOCK_OBJECT_CLASS,
            create_method: "createMock",
            var_tag_fallback: false,
        };
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        mockpropertyvar::apply(context.arena, root, &test_classes, &options)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn adds_a_var_tag() {
        assert_rule(
            &AddIntersectionVarToMockObjectProperty::default(),
            r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddIntersectionVarToMockObjectPropertyRector\Fixture;

use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    private \PHPUnit\Framework\MockObject\MockObject $someServiceMock;

    protected function setUp(): void
    {
        $this->someServiceMock = $this->createMock(\stdClass::class);
    }
}"#,
            r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddIntersectionVarToMockObjectPropertyRector\Fixture;

use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    /**
     * @var \PHPUnit\Framework\MockObject\MockObject&\stdClass
     */
    private \PHPUnit\Framework\MockObject\MockObject $someServiceMock;

    protected function setUp(): void
    {
        $this->someServiceMock = $this->createMock(\stdClass::class);
    }
}"#,
        );
    }

    #[test]
    fn overwrites_a_bare_var_tag() {
        assert_rule(
            &AddIntersectionVarToMockObjectProperty::default(),
            r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddIntersectionVarToMockObjectPropertyRector\Fixture;

use PHPUnit\Framework\TestCase;

final class OverwriteExistingVarTest extends TestCase
{
    /**
     * @var \PHPUnit\Framework\MockObject\MockObject
     */
    private \PHPUnit\Framework\MockObject\MockObject $someServiceMock;

    protected function setUp(): void
    {
        $this->someServiceMock = $this->createMock(\stdClass::class);
    }
}"#,
            r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddIntersectionVarToMockObjectPropertyRector\Fixture;

use PHPUnit\Framework\TestCase;

final class OverwriteExistingVarTest extends TestCase
{
    /**
     * @var \PHPUnit\Framework\MockObject\MockObject&\stdClass
     */
    private \PHPUnit\Framework\MockObject\MockObject $someServiceMock;

    protected function setUp(): void
    {
        $this->someServiceMock = $this->createMock(\stdClass::class);
    }
}"#,
        );
    }

    #[test]
    fn reads_a_static_createmock_call() {
        assert_rule(
            &AddIntersectionVarToMockObjectProperty::default(),
            r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddIntersectionVarToMockObjectPropertyRector\Fixture;

use PHPUnit\Framework\TestCase;

final class StaticCallTest extends TestCase
{
    private \PHPUnit\Framework\MockObject\MockObject $someServiceMock;

    protected function setUp(): void
    {
        $this->someServiceMock = self::createMock(\stdClass::class);
    }
}"#,
            r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddIntersectionVarToMockObjectPropertyRector\Fixture;

use PHPUnit\Framework\TestCase;

final class StaticCallTest extends TestCase
{
    /**
     * @var \PHPUnit\Framework\MockObject\MockObject&\stdClass
     */
    private \PHPUnit\Framework\MockObject\MockObject $someServiceMock;

    protected function setUp(): void
    {
        $this->someServiceMock = self::createMock(\stdClass::class);
    }
}"#,
        );
    }

    #[test]
    fn skips_an_existing_intersection() {
        assert_rule(
            &AddIntersectionVarToMockObjectProperty::default(),
            r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddIntersectionVarToMockObjectPropertyRector\Fixture;

use PHPUnit\Framework\TestCase;

final class SkipExistingIntersectionVarTest extends TestCase
{
    /**
     * @var \PHPUnit\Framework\MockObject\MockObject&\stdClass
     */
    private \PHPUnit\Framework\MockObject\MockObject $someServiceMock;

    protected function setUp(): void
    {
        $this->someServiceMock = $this->createMock(\stdClass::class);
    }
}"#,
            r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddIntersectionVarToMockObjectPropertyRector\Fixture;

use PHPUnit\Framework\TestCase;

final class SkipExistingIntersectionVarTest extends TestCase
{
    /**
     * @var \PHPUnit\Framework\MockObject\MockObject&\stdClass
     */
    private \PHPUnit\Framework\MockObject\MockObject $someServiceMock;

    protected function setUp(): void
    {
        $this->someServiceMock = $this->createMock(\stdClass::class);
    }
}"#,
        );
    }

    #[test]
    fn skips_a_non_test_class() {
        assert_rule(
            &AddIntersectionVarToMockObjectProperty::default(),
            r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddIntersectionVarToMockObjectPropertyRector\Fixture;

final class SkipNonTestClass
{
    private \PHPUnit\Framework\MockObject\MockObject $someServiceMock;

    protected function setUp(): void
    {
        $this->someServiceMock = $this->createMock(\stdClass::class);
    }
}"#,
            r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddIntersectionVarToMockObjectPropertyRector\Fixture;

final class SkipNonTestClass
{
    private \PHPUnit\Framework\MockObject\MockObject $someServiceMock;

    protected function setUp(): void
    {
        $this->someServiceMock = $this->createMock(\stdClass::class);
    }
}"#,
        );
    }

    #[test]
    fn skips_a_stub_property() {
        assert_rule(
            &AddIntersectionVarToMockObjectProperty::default(),
            r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddIntersectionVarToMockObjectPropertyRector\Fixture;

use PHPUnit\Framework\TestCase;

final class SkipStubPropertyTest extends TestCase
{
    private \PHPUnit\Framework\MockObject\Stub $someServiceMock;

    protected function setUp(): void
    {
        $this->someServiceMock = $this->createMock(\stdClass::class);
    }
}"#,
            r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddIntersectionVarToMockObjectPropertyRector\Fixture;

use PHPUnit\Framework\TestCase;

final class SkipStubPropertyTest extends TestCase
{
    private \PHPUnit\Framework\MockObject\Stub $someServiceMock;

    protected function setUp(): void
    {
        $this->someServiceMock = $this->createMock(\stdClass::class);
    }
}"#,
        );
    }

    #[test]
    fn skips_a_property_written_outside_setup() {
        assert_rule(
            &AddIntersectionVarToMockObjectProperty::default(),
            r#"<?php

use PHPUnit\Framework\TestCase;

final class SkipReassignedTest extends TestCase
{
    private \PHPUnit\Framework\MockObject\MockObject $someServiceMock;

    protected function setUp(): void
    {
        $this->someServiceMock = $this->createMock(\stdClass::class);
    }

    public function testThat(): void
    {
        $this->someServiceMock = $this->createMock(\DateTime::class);
    }
}"#,
            r#"<?php

use PHPUnit\Framework\TestCase;

final class SkipReassignedTest extends TestCase
{
    private \PHPUnit\Framework\MockObject\MockObject $someServiceMock;

    protected function setUp(): void
    {
        $this->someServiceMock = $this->createMock(\stdClass::class);
    }

    public function testThat(): void
    {
        $this->someServiceMock = $this->createMock(\DateTime::class);
    }
}"#,
        );
    }

    #[test]
    fn skips_a_protected_property_of_an_open_class() {
        assert_rule(
            &AddIntersectionVarToMockObjectProperty::default(),
            r#"<?php

use PHPUnit\Framework\TestCase;

class SkipOpenTest extends TestCase
{
    protected \PHPUnit\Framework\MockObject\MockObject $someServiceMock;

    protected function setUp(): void
    {
        $this->someServiceMock = $this->createMock(\stdClass::class);
    }
}"#,
            r#"<?php

use PHPUnit\Framework\TestCase;

class SkipOpenTest extends TestCase
{
    protected \PHPUnit\Framework\MockObject\MockObject $someServiceMock;

    protected function setUp(): void
    {
        $this->someServiceMock = $this->createMock(\stdClass::class);
    }
}"#,
        );
    }
}
