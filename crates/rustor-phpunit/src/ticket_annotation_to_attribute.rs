//! Turns the `@ticket` docblock tag of a PHPUnit test class or method into a
//! `#[Ticket]` attribute. PHP 8.0+.

use std::sync::Arc;

use php_parser::ast::{Arena, Node};
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::phpunit::{
    DocTags, TestClasses, append_unique_attributes, attribute, one_line_value, parse_attributes, quoted_string,
};

/// Moves `@ticket` tags to `#[Ticket]` attributes.
pub struct TicketAnnotationToAttribute {
    pub php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
}

impl TicketAnnotationToAttribute {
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

impl Rule for TicketAnnotationToAttribute {
    fn name(&self) -> &'static str {
        "ticket-annotation-to-attribute"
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

/// Whether the node changed.
fn refactor<'a>(arena: &'a Arena, node: &mut Node<'a>) -> bool {
    let Some(mut doc_tags) = DocTags::read(node) else {
        return false;
    };
    let mut texts = Vec::new();
    let tags: Vec<_> = doc_tags.named("ticket").into_iter().cloned().collect();
    for tag in &tags {
        let Some(value) = one_line_value(tag) else {
            return false;
        };
        texts.push(attribute("Ticket", &[quoted_string(value)]));
        doc_tags.remove(tag);
    }
    if texts.is_empty() {
        return false;
    }
    let Some(groups) = parse_attributes(arena, &texts) else {
        return false;
    };
    doc_tags.write(arena, node);
    append_unique_attributes(arena, node, groups);
    true
}

#[cfg(test)]
mod tests {
    use super::TicketAnnotationToAttribute;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&TicketAnnotationToAttribute::new(None), source, expected);
    }

    #[test]
    fn some_class() {
        check(
            r"<?php

use PHPUnit\Framework\TestCase;

/**
 * @ticket 123
 */
final class SomeTest extends TestCase
{
}",
            r"<?php

use PHPUnit\Framework\TestCase;

#[\PHPUnit\Framework\Attributes\Ticket('123')]
final class SomeTest extends TestCase
{
}",
        );
    }

    #[test]
    fn converts_a_method_ticket() {
        check(
            r"<?php

final class SomeTest extends \PHPUnit\Framework\TestCase
{
    /**
     * Checks the bug.
     *
     * @ticket GH-42
     */
    public function testBug(): void
    {
    }
}",
            r"<?php

final class SomeTest extends \PHPUnit\Framework\TestCase
{
    /**
     * Checks the bug.
     */
    #[\PHPUnit\Framework\Attributes\Ticket('GH-42')]
    public function testBug(): void
    {
    }
}",
        );
    }

    #[test]
    fn skips_a_class_that_is_no_test_case() {
        let source = r"<?php

/**
 * @ticket 123
 */
final class SomeService
{
}";
        check(source, source);
    }

    #[test]
    fn existing_attribute() {
        check(
            r#"<?php

namespace Rector\PHPUnit\Tests\AnnotationsToAttributes\Rector\Class_\TicketAnnotationToAttributeRector\Fixture;

use PHPUnit\Framework\Attributes\Ticket;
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
     * @ticket 123
     * @ticket 456
     */
    #[Ticket('123')]
    public function test()
    {
    }
}"#,
            r#"<?php

namespace Rector\PHPUnit\Tests\AnnotationsToAttributes\Rector\Class_\TicketAnnotationToAttributeRector\Fixture;

use PHPUnit\Framework\Attributes\Ticket;
use PHPUnit\Framework\TestCase;

final class ExistingAttribute extends TestCase
{
    public function testOne()
    {
    }

    public function testTwo()
    {
    }

    #[Ticket('123')]
    #[\PHPUnit\Framework\Attributes\Ticket('456')]
    public function test()
    {
    }
}"#,
        );
    }
}
