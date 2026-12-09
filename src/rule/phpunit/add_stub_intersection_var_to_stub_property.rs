//! Documents which class a `Stub` property stubs: a test case property typed
//! `Stub` that `setUp()` assigns `$this->createStub(Foo::class)` gains
//! `@var \PHPUnit\Framework\MockObject\Stub&\Foo`; without such a call, a bare
//! `@var Foo` tag becomes `@var \PHPUnit\Framework\MockObject\Stub&Foo`.

use php_parser::ast::Node;

use crate::rector::{FileContext, Rule};
use crate::rule::internal::mockpropertyvar::{self, Options};
use crate::rule::internal::nodewalk::inspect;
use crate::rule::internal::phpunit::{STUB_CLASS, extends_test_case};

/// Adds the intersection @var tags.
pub struct AddStubIntersectionVarToStubProperty;

impl Rule for AddStubIntersectionVarToStubProperty {
    fn name(&self) -> &'static str {
        "add-stub-intersection-var-to-stub-property"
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
        mockpropertyvar::apply(
            context.arena,
            root,
            &Options {
                double_class: STUB_CLASS,
                create_method: "createStub",
                var_tag_fallback: true,
            },
        );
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
            &AddStubIntersectionVarToStubProperty,
            r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddStubIntersectionVarToStubPropertyRector\Fixture;

use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    private \PHPUnit\Framework\MockObject\Stub $someServiceStub;

    protected function setUp(): void
    {
        $this->someServiceStub = $this->createStub(\stdClass::class);
    }
}"#,
            r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddStubIntersectionVarToStubPropertyRector\Fixture;

use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{
    /**
     * @var \PHPUnit\Framework\MockObject\Stub&\stdClass
     */
    private \PHPUnit\Framework\MockObject\Stub $someServiceStub;

    protected function setUp(): void
    {
        $this->someServiceStub = $this->createStub(\stdClass::class);
    }
}"#,
        );
    }

    #[test]
    fn intersects_a_bare_var_class() {
        assert_rule(
            &AddStubIntersectionVarToStubProperty,
            r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddStubIntersectionVarToStubPropertyRector\Fixture;

use PHPUnit\Framework\TestCase;

final class BareVarWithoutSetupTest extends TestCase
{
    /**
     * @var FormBuilderInterface
     */
    private \PHPUnit\Framework\MockObject\Stub $formBuilder;
}"#,
            r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddStubIntersectionVarToStubPropertyRector\Fixture;

use PHPUnit\Framework\TestCase;

final class BareVarWithoutSetupTest extends TestCase
{
    /**
     * @var \PHPUnit\Framework\MockObject\Stub&FormBuilderInterface
     */
    private \PHPUnit\Framework\MockObject\Stub $formBuilder;
}"#,
        );
    }

    #[test]
    fn overwrites_a_bare_var_tag() {
        assert_rule(
            &AddStubIntersectionVarToStubProperty,
            r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddStubIntersectionVarToStubPropertyRector\Fixture;

use PHPUnit\Framework\TestCase;

final class OverwriteExistingVarTest extends TestCase
{
    /**
     * @var \stdClass
     */
    private \PHPUnit\Framework\MockObject\Stub $someServiceStub;

    protected function setUp(): void
    {
        $this->someServiceStub = $this->createStub(\stdClass::class);
    }
}"#,
            r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddStubIntersectionVarToStubPropertyRector\Fixture;

use PHPUnit\Framework\TestCase;

final class OverwriteExistingVarTest extends TestCase
{
    /**
     * @var \PHPUnit\Framework\MockObject\Stub&\stdClass
     */
    private \PHPUnit\Framework\MockObject\Stub $someServiceStub;

    protected function setUp(): void
    {
        $this->someServiceStub = $this->createStub(\stdClass::class);
    }
}"#,
        );
    }

    #[test]
    fn reads_a_static_createstub_call() {
        assert_rule(
            &AddStubIntersectionVarToStubProperty,
            r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddStubIntersectionVarToStubPropertyRector\Fixture;

use PHPUnit\Framework\TestCase;

final class StaticCallTest extends TestCase
{
    private \PHPUnit\Framework\MockObject\Stub $someServiceStub;

    protected function setUp(): void
    {
        $this->someServiceStub = self::createStub(\stdClass::class);
    }
}"#,
            r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddStubIntersectionVarToStubPropertyRector\Fixture;

use PHPUnit\Framework\TestCase;

final class StaticCallTest extends TestCase
{
    /**
     * @var \PHPUnit\Framework\MockObject\Stub&\stdClass
     */
    private \PHPUnit\Framework\MockObject\Stub $someServiceStub;

    protected function setUp(): void
    {
        $this->someServiceStub = self::createStub(\stdClass::class);
    }
}"#,
        );
    }

    #[test]
    fn skips_an_existing_intersection() {
        assert_rule(
            &AddStubIntersectionVarToStubProperty,
            r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddStubIntersectionVarToStubPropertyRector\Fixture;

use PHPUnit\Framework\TestCase;

final class SkipExistingIntersectionVarTest extends TestCase
{
    /**
     * @var \PHPUnit\Framework\MockObject\Stub&\stdClass
     */
    private \PHPUnit\Framework\MockObject\Stub $someServiceStub;

    protected function setUp(): void
    {
        $this->someServiceStub = $this->createStub(\stdClass::class);
    }
}"#,
            r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddStubIntersectionVarToStubPropertyRector\Fixture;

use PHPUnit\Framework\TestCase;

final class SkipExistingIntersectionVarTest extends TestCase
{
    /**
     * @var \PHPUnit\Framework\MockObject\Stub&\stdClass
     */
    private \PHPUnit\Framework\MockObject\Stub $someServiceStub;

    protected function setUp(): void
    {
        $this->someServiceStub = $this->createStub(\stdClass::class);
    }
}"#,
        );
    }

    #[test]
    fn skips_a_mockobject_property() {
        assert_rule(
            &AddStubIntersectionVarToStubProperty,
            r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddStubIntersectionVarToStubPropertyRector\Fixture;

use PHPUnit\Framework\TestCase;

final class SkipMockObjectPropertyTest extends TestCase
{
    private \PHPUnit\Framework\MockObject\MockObject $someServiceMock;

    protected function setUp(): void
    {
        $this->someServiceMock = $this->createStub(\stdClass::class);
    }
}"#,
            r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddStubIntersectionVarToStubPropertyRector\Fixture;

use PHPUnit\Framework\TestCase;

final class SkipMockObjectPropertyTest extends TestCase
{
    private \PHPUnit\Framework\MockObject\MockObject $someServiceMock;

    protected function setUp(): void
    {
        $this->someServiceMock = $this->createStub(\stdClass::class);
    }
}"#,
        );
    }

    #[test]
    fn skips_a_var_naming_stub() {
        assert_rule(
            &AddStubIntersectionVarToStubProperty,
            r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddStubIntersectionVarToStubPropertyRector\Fixture;

use PHPUnit\Framework\MockObject\Stub;
use PHPUnit\Framework\TestCase;

final class SkipStubShortNameVarTest extends TestCase
{
    /**
     * @var Stub
     */
    private \PHPUnit\Framework\MockObject\Stub $formBuilder;
}"#,
            r#"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddStubIntersectionVarToStubPropertyRector\Fixture;

use PHPUnit\Framework\MockObject\Stub;
use PHPUnit\Framework\TestCase;

final class SkipStubShortNameVarTest extends TestCase
{
    /**
     * @var Stub
     */
    private \PHPUnit\Framework\MockObject\Stub $formBuilder;
}"#,
        );
    }

    #[test]
    fn skips_a_scalar_var_tag() {
        assert_rule(
            &AddStubIntersectionVarToStubProperty,
            r#"<?php

use PHPUnit\Framework\TestCase;

final class SkipScalarVarTest extends TestCase
{
    /**
     * @var string
     */
    private \PHPUnit\Framework\MockObject\Stub $formBuilder;
}"#,
            r#"<?php

use PHPUnit\Framework\TestCase;

final class SkipScalarVarTest extends TestCase
{
    /**
     * @var string
     */
    private \PHPUnit\Framework\MockObject\Stub $formBuilder;
}"#,
        );
    }
}
