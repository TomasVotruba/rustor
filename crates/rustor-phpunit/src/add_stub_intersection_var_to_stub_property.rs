//! Documents which class a `Stub` property stubs: a test case property typed
//! `Stub` that `setUp()` assigns `$this->createStub(Foo::class)` gains
//! `@var \PHPUnit\Framework\MockObject\Stub&\Foo`; without such a call, a bare
//! `@var Foo` tag becomes `@var \PHPUnit\Framework\MockObject\Stub&Foo`.

use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::mockpropertyvar::{self, Options};
use rustor_base::rule::internal::phpunit::{STUB_CLASS, TestClasses};

/// Adds the intersection @var tags.
#[derive(Default)]
pub struct AddStubIntersectionVarToStubProperty {
    class_registry: Option<Arc<Registry>>,
}

impl AddStubIntersectionVarToStubProperty {
    /// Judges test cases by the project-wide class hierarchy.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for AddStubIntersectionVarToStubProperty {
    fn name(&self) -> &'static str {
        "add-stub-intersection-var-to-stub-property"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["stub"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        mockpropertyvar::apply(
            context.arena,
            root,
            &test_classes,
            &Options {
                double_class: STUB_CLASS,
                create_method: "createStub",
                var_tag_fallback: true,
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn adds_a_var_tag() {
        assert_rule(
            &AddStubIntersectionVarToStubProperty::default(),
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
            &AddStubIntersectionVarToStubProperty::default(),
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
            &AddStubIntersectionVarToStubProperty::default(),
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
            &AddStubIntersectionVarToStubProperty::default(),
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
            &AddStubIntersectionVarToStubProperty::default(),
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
            &AddStubIntersectionVarToStubProperty::default(),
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
            &AddStubIntersectionVarToStubProperty::default(),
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
            &AddStubIntersectionVarToStubProperty::default(),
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
