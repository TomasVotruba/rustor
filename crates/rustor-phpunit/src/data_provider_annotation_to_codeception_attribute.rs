//! Turns the `@dataProvider` docblock tag of a Codeception test method into a
//! `#[\Codeception\Attribute\DataProvider]` attribute, as Codeception's loader
//! ignores the PHPUnit one. Requires PHP 8.0+.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Arena, Node};
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrineannotation::Tag;
use rustor_base::rule::internal::nodeutil::has_modifier;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::phpunit::{
    CODECEPTION_DATA_PROVIDER, DocTags, append_attributes, attribute_texts, first_word, is_codeception_test,
    parse_attributes, quoted_string,
};

/// Moves data provider tags of Codeception tests onto Codeception attributes.
#[derive(Default)]
pub struct DataProviderAnnotationToCodeceptionAttribute {
    pub php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
}

impl DataProviderAnnotationToCodeceptionAttribute {
    /// With the project's classes, to tell Codeception tests through their parents.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        Self {
            php_version: None,
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for DataProviderAnnotationToCodeceptionAttribute {
    fn name(&self) -> &'static str {
        "data-provider-annotation-to-codeception-attribute"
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
        let class_registry = self.class_registry.as_deref();
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            if !is_codeception_test(class, class_registry) {
                return true;
            }
            for statement in class.stmts.as_deref_mut().unwrap_or_default() {
                let is_public = matches!(&*statement, Node::StmtClassMethod(method)
                    if !has_modifier(method, "private") && !has_modifier(method, "protected"));
                if is_public {
                    changed |= refactor(arena, statement);
                }
            }
            true
        });
        changed
    }
}

fn refactor<'a>(arena: &'a Arena, method: &mut Node<'a>) -> bool {
    let Some(mut doc_tags) = DocTags::read(method) else {
        return false;
    };
    let tags: std::vec::Vec<Tag> = doc_tags.named("dataProvider").into_iter().cloned().collect();
    if tags.is_empty() {
        return false;
    }
    let Node::StmtClassMethod(typed) = &*method else {
        return false;
    };
    let mut existing: HashSet<String> = attribute_texts(typed.attr_groups.as_deref().unwrap_or_default())
        .into_iter()
        .collect();
    let mut texts = std::vec::Vec::new();
    for tag in &tags {
        let Some(value) = first_word(tag) else {
            return false;
        };
        // Codeception reads `Foo::method` from its single argument
        let text = format!(
            "\\{CODECEPTION_DATA_PROVIDER}({})",
            quoted_string(value.trim_matches(['(', ')']))
        );
        doc_tags.remove(tag);
        if existing.insert(text.clone()) {
            texts.push(text);
        }
    }
    let Some(groups) = parse_attributes(arena, &texts) else {
        return false;
    };
    doc_tags.write(arena, method);
    append_attributes(arena, method, groups);
    true
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::DataProviderAnnotationToCodeceptionAttribute;
    use rustor_base::classresolver::Registry;
    use rustor_base::testing::{assert_rule, with_root};

    const PROJECT_TEST_CASE: &str = r"<?php

namespace App\Tests;

abstract class ProjectTestCase extends \Codeception\Test\Unit
{
}";

    fn check(source: &str, expected: &str) {
        assert_rule(
            &DataProviderAnnotationToCodeceptionAttribute::default(),
            source,
            expected,
        );
    }

    #[test]
    fn fixture() {
        check(
            r"<?php

namespace App\Tests;

use Codeception\Test\Unit;

final class SomeTest extends Unit
{
    /**
     * @dataProvider provideData()
     */
    public function test(string $value): void
    {
    }

    public static function provideData(): array
    {
        return [['foo']];
    }
}",
            r"<?php

namespace App\Tests;

use Codeception\Test\Unit;

final class SomeTest extends Unit
{
    #[\Codeception\Attribute\DataProvider('provideData')]
    public function test(string $value): void
    {
    }

    public static function provideData(): array
    {
        return [['foo']];
    }
}",
        );
    }

    #[test]
    fn parent_test_case() {
        let mut registry = Registry::new();
        with_root(PROJECT_TEST_CASE, |_, root| registry.collect(root));
        assert_rule(
            &DataProviderAnnotationToCodeceptionAttribute::with_registry(Arc::new(registry)),
            r"<?php

namespace App\Tests;

final class ParentTestCase extends ProjectTestCase
{
    /**
     * @dataProvider provideData
     * @dataProvider Tests\Foo\ExternalProvider::barProvider
     * @throws \Exception
     */
    public function test(string $value): void
    {
    }
}",
            r"<?php

namespace App\Tests;

final class ParentTestCase extends ProjectTestCase
{
    /**
     * @throws \Exception
     */
    #[\Codeception\Attribute\DataProvider('provideData')]
    #[\Codeception\Attribute\DataProvider('Tests\Foo\ExternalProvider::barProvider')]
    public function test(string $value): void
    {
    }
}",
        );
    }

    #[test]
    fn skip_phpunit_test() {
        let source = r"<?php

use PHPUnit\Framework\TestCase;

final class SkipPHPUnitTest extends TestCase
{
    /**
     * @dataProvider provideData
     */
    public function test(string $value): void
    {
    }
}";
        check(source, source);
    }

    #[test]
    fn skip_unknown_parent_without_registry() {
        let source = r"<?php

namespace App\Tests;

final class SkipTest extends ProjectTestCase
{
    /**
     * @dataProvider provideData
     */
    public function test(string $value): void
    {
    }
}";
        check(source, source);
    }
}
