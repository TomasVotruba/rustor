//! Turns the `@requires` docblock tag of a PHPUnit test class or method into
//! the matching `#[Requires*]` attribute. A bare version gets the `>=` PHPUnit
//! reads into it. PHP 8.0+.
//!
//! Unlike Rector, a `@requires` of an unknown kind is kept instead of dropped,
//! and a qualified class gets a leading `\`, as PHPUnit reads it fully qualified.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Arena, Node};
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::phpunit::{
    DocTags, TestClasses, append_attributes, attribute, attribute_value, one_line_value, parse_attributes,
};

/// Moves `@requires` tags into attributes.
pub struct RequiresAnnotationToAttribute {
    pub php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
}

impl RequiresAnnotationToAttribute {
    pub const fn new(php_version: Option<Version>) -> Self {
        Self {
            php_version,
            class_registry: None,
        }
    }

    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for RequiresAnnotationToAttribute {
    fn name(&self) -> &'static str {
        "requires-annotation-to-attribute"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 0)))
        {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        test_classes.each_mut(root, &mut |class| changed |= refactor(arena, class));
        test_classes.each_test_method_mut(root, &mut |method| changed |= refactor(arena, method));
        changed
    }
}

/// Whether it changed the node.
fn refactor<'a>(arena: &'a Arena, node: &mut Node<'a>) -> bool {
    let Some(mut doc_tags) = DocTags::read(node) else {
        return false;
    };
    let tags: Vec<_> = doc_tags.named("requires").into_iter().cloned().collect();
    let mut texts = Vec::new();
    let mut seen = HashSet::new();
    for tag in &tags {
        let Some(value) = one_line_value(tag) else {
            continue;
        };
        let Some(text) = requirement_attribute(value) else {
            continue;
        };
        doc_tags.remove(tag);
        // Rector keys the attributes by the tag value
        if seen.insert(value.to_string()) {
            texts.push(text);
        }
    }
    if texts.is_empty() {
        return false;
    }
    let Some(groups) = parse_attributes(arena, &texts) else {
        return false;
    };
    doc_tags.write(arena, node);
    append_attributes(arena, node, groups);
    true
}

/// The attribute text a `@requires` value maps to.
fn requirement_attribute(value: &str) -> Option<String> {
    let (kind, rest) = value.split_once(' ')?;
    if rest.is_empty() {
        return None;
    }
    match kind {
        "PHP" | "PHPUnit" => {
            let rest = if rest.starts_with(|character: char| character.is_ascii_digit()) {
                format!(">= {rest}")
            } else {
                rest.to_string()
            };
            let name = if kind == "PHPUnit" {
                "RequiresPhpunit"
            } else {
                "RequiresPhp"
            };
            Some(attribute(name, &[attribute_value(&rest)]))
        }
        "OS" => Some(attribute("RequiresOperatingSystem", &[attribute_value(rest)])),
        "OSFAMILY" => Some(attribute("RequiresOperatingSystemFamily", &[attribute_value(rest)])),
        "function" => {
            let parts: Vec<&str> = rest.split("::").collect();
            match parts.as_slice() {
                [_] => Some(attribute("RequiresFunction", &[attribute_value(rest)])),
                [class, method] => Some(attribute(
                    "RequiresMethod",
                    &[
                        attribute_value(&format!("{}::class", fully_qualified(class))),
                        attribute_value(method),
                    ],
                )),
                _ => None,
            }
        }
        "extension" | "setting" => {
            let name = if kind == "setting" {
                "RequiresSetting"
            } else {
                "RequiresPhpExtension"
            };
            match rest.split_once(' ') {
                None => Some(attribute(name, &[attribute_value(rest)])),
                Some((first, second)) => Some(attribute(name, &[attribute_value(first), attribute_value(second)])),
            }
        }
        _ => None,
    }
}

fn fully_qualified(class_name: &str) -> String {
    if class_name.contains('\\') && !class_name.starts_with('\\') {
        return format!("\\{class_name}");
    }
    class_name.to_string()
}

#[cfg(test)]
mod tests {
    use super::RequiresAnnotationToAttribute;
    use rustor_base::testing::assert_rule;

    const RULE: RequiresAnnotationToAttribute = RequiresAnnotationToAttribute::new(None);

    #[test]
    fn requires_extension() {
        assert_rule(
            &RULE,
            r"<?php

use PHPUnit\Framework\TestCase;

/**
 * @requires extension mysqli
 * @requires extension mysqli >= 8.3.0
 */
final class BarController extends TestCase
{
}",
            r"<?php

use PHPUnit\Framework\TestCase;

#[\PHPUnit\Framework\Attributes\RequiresPhpExtension('mysqli')]
#[\PHPUnit\Framework\Attributes\RequiresPhpExtension('mysqli', '>= 8.3.0')]
final class BarController extends TestCase
{
}",
        );
    }

    #[test]
    fn requires_function() {
        assert_rule(
            &RULE,
            r"<?php

use PHPUnit\Framework\TestCase;

final class RequiresFunction extends TestCase
{
    /**
     * @requires function someFunction
     * @requires function \some\className::someMethod
     */
    public function testWithRequires()
    {
    }
}",
            r"<?php

use PHPUnit\Framework\TestCase;

final class RequiresFunction extends TestCase
{
    #[\PHPUnit\Framework\Attributes\RequiresFunction('someFunction')]
    #[\PHPUnit\Framework\Attributes\RequiresMethod(\some\className::class, 'someMethod')]
    public function testWithRequires()
    {
    }
}",
        );
    }

    #[test]
    fn requires_os() {
        assert_rule(
            &RULE,
            r"<?php

use PHPUnit\Framework\TestCase;

/**
 * @requires OS Windows
 * @requires OSFAMILY Darwin
 */
class RequiresOS extends TestCase
{
}",
            r"<?php

use PHPUnit\Framework\TestCase;

#[\PHPUnit\Framework\Attributes\RequiresOperatingSystem('Windows')]
#[\PHPUnit\Framework\Attributes\RequiresOperatingSystemFamily('Darwin')]
class RequiresOS extends TestCase
{
}",
        );
    }

    #[test]
    fn requires_php() {
        assert_rule(
            &RULE,
            r"<?php

use PHPUnit\Framework\TestCase;

/**
 * @requires PHP 8.0
 */
class RequiresPHP extends TestCase
{
    /**
     * @requires PHP > 8.4
     */
    public function testWithRequires()
    {
    }
}",
            r"<?php

use PHPUnit\Framework\TestCase;

#[\PHPUnit\Framework\Attributes\RequiresPhp('>= 8.0')]
class RequiresPHP extends TestCase
{
    #[\PHPUnit\Framework\Attributes\RequiresPhp('> 8.4')]
    public function testWithRequires()
    {
    }
}",
        );
    }

    #[test]
    fn requires_phpunit() {
        assert_rule(
            &RULE,
            r"<?php

use PHPUnit\Framework\TestCase;

/**
 * @requires PHPUnit >= 10
 * @requires PHPUnit 5
 */
final class RequiresPHPUnit extends TestCase
{
}",
            r"<?php

use PHPUnit\Framework\TestCase;

#[\PHPUnit\Framework\Attributes\RequiresPhpunit('>= 10')]
#[\PHPUnit\Framework\Attributes\RequiresPhpunit('>= 5')]
final class RequiresPHPUnit extends TestCase
{
}",
        );
    }

    #[test]
    fn requires_setting() {
        assert_rule(
            &RULE,
            r"<?php

use PHPUnit\Framework\TestCase;

class RequiresSetting extends TestCase
{
    /**
     * @requires setting date.timezone Europe/Berlin
     */
    public function testWithRequires()
    {
    }
}",
            r"<?php

use PHPUnit\Framework\TestCase;

class RequiresSetting extends TestCase
{
    #[\PHPUnit\Framework\Attributes\RequiresSetting('date.timezone', 'Europe/Berlin')]
    public function testWithRequires()
    {
    }
}",
        );
    }

    #[test]
    fn keeps_an_unknown_requirement() {
        let source = r"<?php

final class RequiresUnknown extends \PHPUnit\Framework\TestCase
{
    /**
     * @requires something else
     */
    public function testWithRequires()
    {
    }
}";
        assert_rule(&RULE, source, source);
    }

    #[test]
    fn existing_attribute() {
        assert_rule(
            &RULE,
            r#"<?php

namespace Rector\PHPUnit\Tests\AnnotationsToAttributes\Rector\Class_\RequiresAnnotationWithValueToAttributeRector\Fixture;

use PHPUnit\Framework\Attributes\RequiresPhp;
use PHPUnit\Framework\TestCase;

final class ExistingAttribute extends TestCase
{
    public function testOne()
    {
    }

    public function testTwo()
    {
    }

    /**
     * @requires PHP > 8.4
     * @requires extension mbstring
     */
    #[RequiresPhp('> 8.4')]
    public function test()
    {
    }
}"#,
            r#"<?php

namespace Rector\PHPUnit\Tests\AnnotationsToAttributes\Rector\Class_\RequiresAnnotationWithValueToAttributeRector\Fixture;

use PHPUnit\Framework\Attributes\RequiresPhp;
use PHPUnit\Framework\TestCase;

final class ExistingAttribute extends TestCase
{
    public function testOne()
    {
    }

    public function testTwo()
    {
    }

    #[RequiresPhp('> 8.4')]
    #[\PHPUnit\Framework\Attributes\RequiresPhpExtension('mbstring')]
    public function test()
    {
    }
}"#,
        );
    }
}
