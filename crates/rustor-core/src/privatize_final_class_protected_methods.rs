//! Narrows a protected method to private inside a final class. A method stays
//! protected when an ancestor declares it protected or public, when an
//! ancestor or a used trait calls it by name, when a test mocks the class, and
//! when Laravel calls it on a model by convention.

use std::sync::Arc;

use php_parser::ast::{Arena, Node, StmtClass, StmtClassMethod};
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::memberaccess::{self, Kind};
use rustor_base::rule::internal::methodreturn::file_registry;
use rustor_base::rule::internal::mock;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::privatize::{has_modifier, privatize, remove_modifiers, visibility};

const LARAVEL_MODEL: &str = "Illuminate\\Database\\Eloquent\\Model";
const LARAVEL_CAST_ATTRIBUTE: &str = "Illuminate\\Database\\Eloquent\\Casts\\Attribute";
const LARAVEL_SCOPE_ATTRIBUTE: &str = "Illuminate\\Database\\Eloquent\\Attributes\\Scope";

/// Turns protected methods of a final class private.
#[derive(Default)]
pub struct PrivatizeFinalClassProtectedMethods {
    class_registry: Option<Arc<Registry>>,
    mock_collector: Option<Arc<mock::Collector>>,
    member_collector: Option<Arc<memberaccess::Collector>>,
}

impl PrivatizeFinalClassProtectedMethods {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves parent visibility against project-wide data; the mock collector
    /// leaves a mocked class alone and the member collector shows which methods
    /// ancestor and trait bodies call.
    pub fn with_registry(
        class_registry: Arc<Registry>,
        mock_collector: Arc<mock::Collector>,
        member_collector: Arc<memberaccess::Collector>,
    ) -> Self {
        PrivatizeFinalClassProtectedMethods {
            class_registry: Some(class_registry),
            mock_collector: Some(mock_collector),
            member_collector: Some(member_collector),
        }
    }
}

impl Rule for PrivatizeFinalClassProtectedMethods {
    fn name(&self) -> &'static str {
        "privatize-final-class-protected-methods"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let file_wide;
        let class_registry = match self.class_registry.as_deref() {
            Some(class_registry) => class_registry,
            None => {
                file_wide = file_registry(root);
                &file_wide
            }
        };
        let file_mocks;
        let mock_collector = match self.mock_collector.as_deref() {
            Some(mock_collector) => mock_collector,
            None => {
                let mut collector = mock::Collector::new();
                collector.collect(root);
                file_mocks = collector;
                &file_mocks
            }
        };
        let file_members;
        let member_collector = match self.member_collector.as_deref() {
            Some(member_collector) => member_collector,
            None => {
                let mut collector = memberaccess::Collector::new();
                collector.collect(root);
                file_members = collector;
                &file_members
            }
        };
        let privatizer = Privatizer {
            class_registry,
            mock_collector,
            member_collector,
        };
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClass(class) = node {
                changed |= privatizer.privatize_class(arena, class);
            }
            true
        });
        changed
    }
}

struct Privatizer<'r> {
    class_registry: &'r Registry,
    mock_collector: &'r mock::Collector,
    member_collector: &'r memberaccess::Collector,
}

impl Privatizer<'_> {
    fn privatize_class<'a>(&self, arena: &'a Arena, class: &mut StmtClass<'a>) -> bool {
        if class.name.is_none() || !has_modifier(class.modifiers.as_deref(), "final") {
            return false;
        }
        let Some(class_fqn) = attributes_resolved_name(&class.attributes) else {
            return false;
        };
        if !self.class_registry.is_unique(class_fqn) {
            return false;
        }
        // a test may configure a protected method on a mock, never a private one
        if self.mock_collector.is_mocked(class_fqn) {
            return false;
        }
        let has_parent = class.extends.is_some();
        let parent_fqn = class.extends.as_ref().and_then(resolved_name);
        let is_laravel_model = self.class_registry.is_subtype_of(class_fqn, LARAVEL_MODEL);
        let mut changed = false;

        for stmt in class.stmts.iter_mut().flatten() {
            let Node::StmtClassMethod(method) = stmt else {
                continue;
            };
            if visibility(method.modifiers.as_deref()) != "protected" {
                continue;
            }
            let Some(method_name) = identifier_name(method.name.as_ref()) else {
                continue;
            };
            let is_constructor = method_name.eq_ignore_ascii_case("__construct");

            // a trait body runs inside this class and may declare or call it
            let (touched, resolvable) = self
                .member_collector
                .trait_touches(class_fqn, Kind::Method, method_name);
            if touched || !resolvable {
                continue;
            }
            if is_laravel_model && self.is_laravel_model_method(method, method_name) {
                continue;
            }
            if has_parent {
                let Some(parent_fqn) = parent_fqn else {
                    continue;
                };
                // an ancestor may instantiate this class with `new static`, and
                // a parent:: call hints at an override
                if is_constructor || calls_parent(method) {
                    continue;
                }
                let (forced_visible, resolvable) = self.class_registry.inherits_visible_method(parent_fqn, method_name);
                if !resolvable || forced_visible {
                    continue;
                }
                let (touched, resolvable) =
                    self.member_collector
                        .ancestor_touches(class_fqn, Kind::Method, method_name);
                if touched || !resolvable {
                    continue;
                }
            }

            privatize(arena, method.modifiers.as_mut());
            changed = true;
            // PHP warns on a final private method; only a constructor may be both
            if !is_constructor {
                remove_modifiers(arena, method.modifiers.as_mut(), &|name| name == "final");
            }
        }
        changed
    }

    /// Whether Laravel calls the method of a model by convention: an accessor
    /// or mutator, a method returning a cast Attribute, a scope, or one marked
    /// `#[Scope]`.
    fn is_laravel_model_method(&self, method: &StmtClassMethod<'_>, method_name: &str) -> bool {
        if is_accessor_name(method_name) || method_name.len() > "scope".len() && method_name.starts_with("scope") {
            return true;
        }
        if method.return_type.as_ref().is_some_and(|return_type| {
            self.class_registry
                .is_subtype_of(resolved_name(return_type).unwrap_or_default(), LARAVEL_CAST_ATTRIBUTE)
        }) {
            return true;
        }
        method.attr_groups.iter().flatten().any(|group| {
            let Node::AttributeGroup(group) = group else {
                return false;
            };
            group.attrs.iter().flatten().any(|attribute| {
                matches!(attribute, Node::Attribute(attribute) if attribute
                    .name
                    .as_ref()
                    .and_then(resolved_name)
                    .unwrap_or_default()
                    .eq_ignore_ascii_case(LARAVEL_SCOPE_ATTRIBUTE))
            })
        })
    }
}

/// Matches `^[gs]et.+Attribute$`.
fn is_accessor_name(method_name: &str) -> bool {
    let bytes = method_name.as_bytes();
    bytes.len() > "getAttribute".len()
        && (bytes[0] == b'g' || bytes[0] == b's')
        && &bytes[1..3] == b"et"
        && method_name.ends_with("Attribute")
}

/// Whether the method body makes a `parent::` call.
fn calls_parent(method: &StmtClassMethod<'_>) -> bool {
    let Some(body) = &method.stmt else {
        return false;
    };
    let mut found = false;
    inspect(body, &mut |node| {
        if let Node::ExprStaticCall(call) = node
            && let Some(Node::Name(name)) = &call.class
            && let Some([Node::NamePart(part)]) = name.parts.as_deref()
            && text(part.value).eq_ignore_ascii_case("parent")
        {
            found = true;
        }
        !found
    });
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&PrivatizeFinalClassProtectedMethods::new(), source, expected);
    }

    #[test]
    fn narrows_a_protected_method_of_a_final_class_to_private() {
        check(
            r"<?php
final class Handler
{
    protected function run()
    {
    }
}",
            r"<?php
final class Handler
{
    private function run()
    {
    }
}",
        );
    }

    #[test]
    fn keeps_the_leading_indentation_and_preserves_a_static_modifier() {
        check(
            r"<?php
final class Handler
{
    protected static function run()
    {
    }
}",
            r"<?php
final class Handler
{
    private static function run()
    {
    }
}",
        );
    }

    #[test]
    fn leaves_a_non_final_class_untouched() {
        let source = r"<?php
class Handler
{
    protected function run()
    {
    }
}";
        check(source, source);
    }

    #[test]
    fn leaves_public_and_private_methods_untouched() {
        let source = r"<?php
final class Handler
{
    public function run()
    {
    }

    private function help()
    {
    }
}";
        check(source, source);
    }

    #[test]
    fn keeps_a_protected_method_that_overrides_a_protected_parent_method() {
        let source = r"<?php
class ParentHandler
{
    protected function run()
    {
    }
}

final class Handler extends ParentHandler
{
    protected function run()
    {
    }
}";
        check(source, source);
    }

    #[test]
    fn narrows_when_the_parent_declares_the_method_private_imposing_no_constraint() {
        check(
            r"<?php
class ParentHandler
{
    private function run()
    {
    }
}

final class Handler extends ParentHandler
{
    protected function run()
    {
    }
}",
            r"<?php
class ParentHandler
{
    private function run()
    {
    }
}

final class Handler extends ParentHandler
{
    private function run()
    {
    }
}",
        );
    }

    #[test]
    fn narrows_a_method_the_parent_does_not_declare_at_all() {
        check(
            r"<?php
class ParentHandler
{
    protected function other()
    {
    }
}

final class Handler extends ParentHandler
{
    protected function run()
    {
    }
}",
            r"<?php
class ParentHandler
{
    protected function other()
    {
    }
}

final class Handler extends ParentHandler
{
    private function run()
    {
    }
}",
        );
    }

    #[test]
    fn keeps_a_method_that_calls_parent_as_rector_does() {
        let source = r"<?php
class ParentHandler
{
}

final class Handler extends ParentHandler
{
    protected function run()
    {
        parent::run();
    }
}";
        check(source, source);
    }

    #[test]
    fn keeps_every_protected_method_when_the_parent_lives_outside_the_collected_files() {
        let source = r"<?php
final class Handler extends \Vendor\BaseHandler
{
    protected function run()
    {
    }
}";
        check(source, source);
    }

    #[test]
    fn keeps_a_protected_method_overriding_a_grandparent_through_a_silent_parent() {
        let source = r"<?php
class GrandParentHandler
{
    protected function run()
    {
    }
}

class ParentHandler extends GrandParentHandler
{
}

final class Handler extends ParentHandler
{
    protected function run()
    {
    }
}";
        check(source, source);
    }

    #[test]
    fn keeps_setup_and_teardown_of_a_final_phpunit_test_case() {
        let source = r"<?php
final class HandlerTest extends \PHPUnit\Framework\TestCase
{
    protected function setUp(): void
    {
    }

    protected function tearDown(): void
    {
    }
}";
        check(source, source);
    }

    #[test]
    fn keeps_a_protected_method_of_a_class_mocked_in_the_same_files() {
        let source = r"<?php
final class Handler
{
    protected function run()
    {
    }
}

final class HandlerTest extends \PHPUnit\Framework\TestCase
{
    public function testRun(): void
    {
        $mock = $this->getMockBuilder(Handler::class)
            ->onlyMethods(['run'])
            ->getMock();
    }
}";
        check(source, source);
    }

    #[test]
    fn drops_the_final_modifier_which_a_private_method_cannot_carry() {
        check(
            r"<?php
final class Handler
{
    final protected function run()
    {
    }
}",
            r"<?php
final class Handler
{
    private function run()
    {
    }
}",
        );
    }

    #[test]
    fn keeps_the_final_modifier_on_a_private_constructor() {
        check(
            r"<?php
final class Handler
{
    final protected function __construct()
    {
    }
}",
            r"<?php
final class Handler
{
    final private function __construct()
    {
    }
}",
        );
    }

    #[test]
    fn keeps_a_constructor_protected_when_the_class_has_a_parent_that_may_instantiate_it() {
        let source = r"<?php
abstract class ParentHandler
{
    public static function create(): self
    {
        return new Handler();
    }
}

final class Handler extends ParentHandler
{
    protected function __construct()
    {
    }
}";
        check(source, source);
    }

    #[test]
    fn keeps_a_method_protected_when_the_parent_calls_it_without_declaring_it() {
        let source = r"<?php
abstract class ParentHandler
{
    public function handle()
    {
        $this->run();
    }
}

final class Handler extends ParentHandler
{
    protected function run()
    {
    }
}";
        check(source, source);
    }

    #[test]
    fn keeps_a_method_protected_when_a_used_trait_declares_or_calls_it() {
        let source = r"<?php
trait RoutesTrait
{
    abstract protected function configureRoutes();

    public function boot()
    {
        $this->configureRoutes();
    }
}

final class Kernel
{
    use RoutesTrait;

    protected function configureRoutes()
    {
    }
}";
        check(source, source);
    }

    #[test]
    fn keeps_methods_protected_when_the_used_trait_is_declared_elsewhere() {
        let source = r"<?php
final class Kernel
{
    use SomeExternalTrait;

    protected function configureRoutes()
    {
    }
}";
        check(source, source);
    }

    #[test]
    fn narrows_a_method_a_used_trait_never_touches() {
        check(
            r"<?php
trait HelperTrait
{
    public function help()
    {
    }
}

final class Kernel
{
    use HelperTrait;

    protected function run()
    {
    }
}",
            r"<?php
trait HelperTrait
{
    public function help()
    {
    }
}

final class Kernel
{
    use HelperTrait;

    private function run()
    {
    }
}",
        );
    }

    #[test]
    fn keeps_the_methods_laravel_calls_on_a_model_by_convention() {
        check(
            r"<?php
namespace Illuminate\Database\Eloquent;
abstract class Model
{
}
namespace App;
use Illuminate\Database\Eloquent\Casts\Attribute;
final class User extends \Illuminate\Database\Eloquent\Model
{
    protected function getNameAttribute() {}
    protected function scopeActive() {}
    protected function email(): Attribute {}
    #[\Illuminate\Database\Eloquent\Attributes\Scope]
    protected function verified() {}
    protected function helper() {}
}",
            r"<?php
namespace Illuminate\Database\Eloquent;
abstract class Model
{
}
namespace App;
use Illuminate\Database\Eloquent\Casts\Attribute;
final class User extends \Illuminate\Database\Eloquent\Model
{
    protected function getNameAttribute() {}
    protected function scopeActive() {}
    protected function email(): Attribute {}
    #[\Illuminate\Database\Eloquent\Attributes\Scope]
    protected function verified() {}
    private function helper() {}
}",
        );
    }
}
