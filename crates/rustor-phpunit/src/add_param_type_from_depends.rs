//! Types the parameter of a test that depends on another - port of Rector's
//! AddParamTypeFromDependsRector. A public test case method with a single
//! untyped parameter and `@depends test` (or `#[Depends('test')]`) takes the
//! return type `test()` declares, the value PHPUnit passes in.
//!
//! Beyond Rector it declines a method with a data provider (whose values come
//! first), several dependencies, a `void`, `never` or `static` return type,
//! and a method an ancestor declares or a subclass may redeclare.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Node, StmtClassMethod};
use php_parser::visitor::classresolver::Registry;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classmember::{inherits_method, may_be_overridden};
use rustor_base::rule::internal::docblock::{doc_comment, method_leading_token, parse_tag_line};
use rustor_base::rule::internal::localcallee;
use rustor_base::rule::internal::methodparam::{add_type, is_typeable};
use rustor_base::rule::internal::methodreturn::type_text;
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier_name};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::phpstring::decode;
use rustor_base::rule::internal::phpunit::TestClasses;

const ATTRIBUTE_PREFIX: &str = "PHPUnit\\Framework\\Attributes\\";

/// Markers passing values ahead of the dependency's.
const PROVIDER_MARKERS: [&str; 4] = ["dataprovider", "testwith", "dataproviderexternal", "testwithjson"];

/// Types the depending parameters.
#[derive(Default)]
pub struct AddParamTypeFromDepends {
    class_registry: Option<Arc<classresolver::Registry>>,
}

impl AddParamTypeFromDepends {
    /// Judges test cases by the project-wide class hierarchy.
    pub fn with_class_registry(mut self, class_registry: Arc<classresolver::Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for AddParamTypeFromDepends {
    fn name(&self) -> &'static str {
        "add-param-type-from-depends"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["depends"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let types = parameter_types(root, &test_classes);
        if types.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClassMethod(method) = node else {
                return true;
            };
            if let Some(type_name) = types.get(&method_key(method))
                && let Some(Node::Parameter(parameter)) = method.params.as_deref_mut().and_then(<[Node<'a>]>::first_mut)
            {
                add_type(arena, parameter, type_name);
                changed = true;
            }
            false
        });
        changed
    }
}

/// The type for the parameter of each depending method, known by the
/// method's address, decided before any edit since the registry reads the
/// whole tree.
fn parameter_types(root: &Node<'_>, test_classes: &TestClasses) -> HashMap<usize, String> {
    let mut registry = Registry::new();
    registry.collect_with_resolved_names(root);
    let mut types = HashMap::new();
    inspect(root, &mut |node| {
        let Node::StmtClass(class) = node else {
            return true;
        };
        if !test_classes.is_test_case(class) {
            return false;
        }
        for statement in class.stmts.iter().flatten() {
            let Node::StmtClassMethod(method) = statement else {
                continue;
            };
            if !is_public(method) {
                continue;
            }
            let [Node::Parameter(parameter)] = method.params.as_deref().unwrap_or_default() else {
                continue;
            };
            if !is_typeable(parameter) {
                continue;
            }
            let Some(depended_name) = depended_method_name(method) else {
                continue;
            };
            let depended = localcallee::method(class, &depended_name);
            let Some(return_type) = depended.and_then(|depended| depended.return_type.as_ref()) else {
                continue;
            };
            let Some(type_name) = type_text(return_type) else {
                continue;
            };
            let bare = type_name.strip_prefix('?').unwrap_or(&type_name).to_lowercase();
            if matches!(bare.as_str(), "void" | "never" | "static") {
                continue;
            }
            let method_name = identifier_name(method.name.as_ref()).unwrap_or_default();
            if may_be_overridden(class, method_name, Some(&registry))
                || inherits_method(class, method_name, Some(&registry))
            {
                continue;
            }
            types.insert(method_key(method), type_name);
        }
        false
    });
    types
}

fn method_key(method: &StmtClassMethod<'_>) -> usize {
    method as *const _ as usize
}

/// The method of the single `@depends` tag or `#[Depends]` attribute,
/// declining a test fed by a data provider.
fn depended_method_name(method: &StmtClassMethod<'_>) -> Option<String> {
    let mut names = Vec::new();
    for group in method.attr_groups.iter().flatten() {
        let Node::AttributeGroup(group) = group else {
            continue;
        };
        for attribute in group.attrs.iter().flatten() {
            let Node::Attribute(attribute) = attribute else {
                continue;
            };
            let resolved = attribute.name.as_ref().and_then(resolved_name).unwrap_or_default();
            let resolved = resolved.strip_prefix('\\').unwrap_or(resolved);
            let Some(short_name) = resolved.strip_prefix(ATTRIBUTE_PREFIX) else {
                continue;
            };
            let short_name = short_name.to_lowercase();
            if PROVIDER_MARKERS.contains(&short_name.as_str()) {
                return None;
            }
            if !short_name.starts_with("depends") {
                continue;
            }
            let [Node::Argument(argument)] = attribute.args.as_deref().unwrap_or_default() else {
                return None;
            };
            if short_name != "depends" {
                return None;
            }
            let Some(Node::ScalarString(literal)) = &argument.expr else {
                return None;
            };
            let (value, _) = decode(literal.value.unwrap_or_default())?;
            names.push(String::from_utf8_lossy(&value).into_owned());
        }
    }

    if let Some((_, comment)) = doc_comment(method_leading_token(method)) {
        for line in comment.split('\n') {
            let Some(tag) = parse_tag_line(line) else {
                continue;
            };
            let tag_name = tag.name.strip_prefix('@').unwrap_or(&tag.name).to_lowercase();
            if PROVIDER_MARKERS.contains(&tag_name.as_str()) {
                return None;
            }
            if tag_name != "depends" {
                continue;
            }
            let after = line.find(&tag.name).map_or("", |index| &line[index + tag.name.len()..]);
            let after = after.trim();
            let fields: Vec<&str> = after.strip_suffix("*/").unwrap_or(after).split_whitespace().collect();
            let [field] = fields.as_slice() else {
                return None;
            };
            names.push((*field).to_string());
        }
    }

    let [name] = names.as_slice() else {
        return None;
    };
    let name = name.trim_matches(['(', ')']);
    (!name.is_empty()).then(|| name.to_string())
}

/// Whether a method is public, explicitly or by default.
fn is_public(method: &StmtClassMethod<'_>) -> bool {
    !has_modifier(method, "private") && !has_modifier(method, "protected")
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn types_from_depends() {
        let source = r"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddParamTypeFromDependsRector\Fixture;

use PHPUnit\Framework\TestCase;

final class SomeFileTest extends TestCase
{
    public function test(): \stdClass
    {
        return new \stdClass();
    }

    /**
     * @depends test
     */
    public function testWithDepends($value)
    {
    }
}";
        assert_rule(
            &AddParamTypeFromDepends::default(),
            source,
            r"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddParamTypeFromDependsRector\Fixture;

use PHPUnit\Framework\TestCase;

final class SomeFileTest extends TestCase
{
    public function test(): \stdClass
    {
        return new \stdClass();
    }

    /**
     * @depends test
     */
    public function testWithDepends(\stdClass $value)
    {
    }
}",
        );
    }

    #[test]
    fn types_from_depends_with_brackets() {
        let source = r"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddParamTypeFromDependsRector\Fixture;

use PHPUnit\Framework\TestCase;

final class DependsWithBrackets extends TestCase
{
    public function test(): \stdClass
    {
        return new \stdClass();
    }

    /**
     * @depends test()
     */
    public function testWithDepends($value)
    {
    }
}";
        assert_rule(
            &AddParamTypeFromDepends::default(),
            source,
            r"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddParamTypeFromDependsRector\Fixture;

use PHPUnit\Framework\TestCase;

final class DependsWithBrackets extends TestCase
{
    public function test(): \stdClass
    {
        return new \stdClass();
    }

    /**
     * @depends test()
     */
    public function testWithDepends(\stdClass $value)
    {
    }
}",
        );
    }

    #[test]
    fn types_from_depends_2() {
        let source = r"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddParamTypeFromDependsRector\Fixture;

use PHPUnit\Framework\Attributes\Depends;
use PHPUnit\Framework\TestCase;

final class SomeFileTest extends TestCase
{
    public function test(): \stdClass
    {
        return new \stdClass();
    }

    #[Depends('test')]
    public function testWithDepends($value)
    {
    }
}";
        assert_rule(
            &AddParamTypeFromDepends::default(),
            source,
            r"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddParamTypeFromDependsRector\Fixture;

use PHPUnit\Framework\Attributes\Depends;
use PHPUnit\Framework\TestCase;

final class SomeFileTest extends TestCase
{
    public function test(): \stdClass
    {
        return new \stdClass();
    }

    #[Depends('test')]
    public function testWithDepends(\stdClass $value)
    {
    }
}",
        );
    }

    #[test]
    fn skips_a_typed_param() {
        let source = r"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddParamTypeFromDependsRector\Fixture;

use PHPUnit\Framework\TestCase;

final class SkipKnownParam extends TestCase
{
    public function test(): \stdClass
    {
        return new \stdClass();
    }

    /**
     * @depends test
     */
    public function testWithDepends(\stdClass $value)
    {
    }
}";
        assert_rule(&AddParamTypeFromDepends::default(), source, source);
    }

    #[test]
    fn skips_without_depends() {
        let source = r"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddParamTypeFromDependsRector\Fixture;

use PHPUnit\Framework\TestCase;

final class SkipNoDepends extends TestCase
{
    public function test(): \stdClass
    {
        return new \stdClass();
    }

    public function testNoDepends($value)
    {
    }
}";
        assert_rule(&AddParamTypeFromDepends::default(), source, source);
    }

    #[test]
    fn skips_a_data_provider() {
        let source = r"<?php

use PHPUnit\Framework\TestCase;

final class SkipDataProviderTest extends TestCase
{
    public function test(): \stdClass
    {
        return new \stdClass();
    }

    /**
     * @depends test
     * @dataProvider provide
     */
    public function testWithDepends($value)
    {
    }
}";
        assert_rule(&AddParamTypeFromDepends::default(), source, source);
    }

    #[test]
    fn skips_a_void_return() {
        let source = r"<?php

use PHPUnit\Framework\TestCase;

final class SkipVoidTest extends TestCase
{
    public function test(): void
    {
        return new \stdClass();
    }

    /**
     * @depends test
     */
    public function testWithDepends($value)
    {
    }
}";
        assert_rule(&AddParamTypeFromDepends::default(), source, source);
    }

    #[test]
    fn skips_a_method_a_subclass_redeclares() {
        let source = r"<?php

use PHPUnit\Framework\TestCase;

class SkipOpenTest extends TestCase
{
    public function test(): \stdClass
    {
        return new \stdClass();
    }

    /**
     * @depends test
     */
    public function testWithDepends($value)
    {
    }
}

final class ChildTest extends SkipOpenTest
{
    public function testWithDepends($value)
    {
    }
}";
        assert_rule(&AddParamTypeFromDepends::default(), source, source);
    }
}
