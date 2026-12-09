//! Documents which class a `MockObject` property mocks - port of Rector's
//! AddIntersectionVarToMockObjectPropertyRector. A test case property typed
//! `MockObject` that `setUp()` assigns `$this->createMock(Foo::class)` gains
//! `@var \PHPUnit\Framework\MockObject\MockObject&\Foo`.

use php_parser::ast::Node;

use crate::rector::{FileContext, Rule};
use crate::rule::internal::mockpropertyvar::{self, Options};
use crate::rule::internal::nodewalk::inspect;
use crate::rule::internal::phpunit::{MOCK_OBJECT_CLASS, extends_test_case};

/// Adds the intersection @var tags.
pub struct AddIntersectionVarToMockObjectProperty;

impl Rule for AddIntersectionVarToMockObjectProperty {
    fn name(&self) -> &'static str {
        "add-intersection-var-to-mock-object-property"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut has_test_case = false;
        inspect(root, &mut |node| {
            has_test_case |= matches!(node, Node::StmtClass(class) if extends_test_case(class));
            !has_test_case
        });
        if !has_test_case {
            return false;
        }
        let options = Options {
            double_class: MOCK_OBJECT_CLASS,
            create_method: "createMock",
            var_tag_fallback: false,
        };
        mockpropertyvar::apply(context.arena, root, &options);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::assert_rule;

    #[test]
    fn adds_a_var_tag() {
        assert_rule(
            &AddIntersectionVarToMockObjectProperty,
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
            &AddIntersectionVarToMockObjectProperty,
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
            &AddIntersectionVarToMockObjectProperty,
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
            &AddIntersectionVarToMockObjectProperty,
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
            &AddIntersectionVarToMockObjectProperty,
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
            &AddIntersectionVarToMockObjectProperty,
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
            &AddIntersectionVarToMockObjectProperty,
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
            &AddIntersectionVarToMockObjectProperty,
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
