//! Links a class to its test: a class `App\Foo` whose test class
//! `App\FooTest`, `Tests\App\FooTest`, `App\Tests\FooTest` (or the `Test`
//! namespace variants) is declared in the file gains `@see \App\FooTest` in its
//! docblock. A class with any `@see` naming a class-like value is skipped.

use std::collections::HashMap;

use php_parser::ast::{Node, StmtClass};
use php_parser::visitor::classresolver::Registry;
use php_parser::visitor::nsresolver::attributes_resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::{
    add_tags, class_leading_token, class_leading_token_mut, doc_comment, parse_tag_line,
};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};

/// Adds the `@see` tags.
pub struct AddSeeTestAnnotation;

impl Rule for AddSeeTestAnnotation {
    fn name(&self) -> &'static str {
        "add-see-test-annotation"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let tags = see_tags(root);
        if tags.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            if let Node::StmtClass(class) = node
                && let Some(tag) = tags.get(&address(class))
            {
                add_tags(context.arena, class_leading_token_mut(class), &[tag]);
            }
            true
        });
        true
    }
}

/// The `@see` tag each class should gain, by class address.
fn see_tags(root: &Node<'_>) -> HashMap<usize, String> {
    let mut registry = Registry::new();
    registry.collect_with_resolved_names(root);
    let mut tags = HashMap::new();
    inspect(root, &mut |node| {
        let Node::StmtClass(class) = node else {
            return true;
        };
        if class.name.is_none() {
            return true;
        }
        let Some(class_name) = attributes_resolved_name(&class.attributes) else {
            return true;
        };
        if class_name.ends_with("Test") {
            return true;
        }
        if doc_comment(class_leading_token(class)).is_some_and(|(_, comment)| has_class_see(comment)) {
            return true;
        }
        if let Some(candidate) = test_class_names(class_name)
            .into_iter()
            .find(|name| registry.is_unique(name))
        {
            tags.insert(address(class), format!("@see \\{}", candidate.trim_start_matches('\\')));
        }
        true
    });
    tags
}

fn address(class: &StmtClass<'_>) -> usize {
    class as *const _ as usize
}

/// The names the test of a class may have, in the order Rector tries them.
fn test_class_names(class_name: &str) -> Vec<String> {
    let parts: Vec<&str> = class_name.split('\\').collect();
    let mut names = Vec::with_capacity(1 + 2 * parts.len());
    names.push(format!("{class_name}Test"));
    for index in 0..parts.len() {
        for segment in ["Tests", "Test"] {
            let mut candidate = parts[..index].to_vec();
            candidate.push(segment);
            candidate.extend_from_slice(&parts[index..]);
            names.push(format!("{}Test", candidate.join("\\")));
        }
    }
    names
}

fn has_class_see(comment: &str) -> bool {
    comment.split('\n').any(|line| {
        if !parse_tag_line(line).is_some_and(|tag| tag.name == "@see") {
            return false;
        }
        let Some(start) = line.find("@see") else {
            return false;
        };
        let value = line[start + "@see".len()..].trim();
        let value = value.strip_suffix("*/").unwrap_or(value).trim();
        value.split_whitespace().next().is_some_and(is_class_like)
    })
}

/// `^\\?[A-Za-z_][A-Za-z0-9_]*(\\[A-Za-z_][A-Za-z0-9_]*)*$`
fn is_class_like(value: &str) -> bool {
    let value = value.strip_prefix('\\').unwrap_or(value);
    value.split('\\').all(|part| {
        let mut bytes = part.bytes();
        bytes
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic() || first == b'_')
            && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
    })
}

#[cfg(test)]
mod tests {
    use super::AddSeeTestAnnotation;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&AddSeeTestAnnotation, source, expected);
    }

    #[test]
    fn appends_to_a_docblock() {
        check(
            r"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddSeeTestAnnotationRector\Fixture;

/**
 * This is here
 */
class AddToDocBlock
{
}

class AddToDocBlockTest extends \PHPUnit\Framework\TestCase
{
}",
            r"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddSeeTestAnnotationRector\Fixture;

/**
 * This is here
 * @see \Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddSeeTestAnnotationRector\Fixture\AddToDocBlockTest
 */
class AddToDocBlock
{
}

class AddToDocBlockTest extends \PHPUnit\Framework\TestCase
{
}",
        );
    }

    #[test]
    fn appends_after_another_tag() {
        check(
            r"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddSeeTestAnnotationRector\Fixture;

/**
 * @doto àreprendre et refactorer
 */
class SurroundedDoc
{
}

class SurroundedDocTest extends \PHPUnit\Framework\TestCase
{
}",
            r"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddSeeTestAnnotationRector\Fixture;

/**
 * @doto àreprendre et refactorer
 * @see \Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddSeeTestAnnotationRector\Fixture\SurroundedDocTest
 */
class SurroundedDoc
{
}

class SurroundedDocTest extends \PHPUnit\Framework\TestCase
{
}",
        );
    }

    #[test]
    fn skips() {
        let sources = [
            r"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddSeeTestAnnotationRector\Fixture;

/**
 * @see \Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddSeeTestAnnotationRector\Source\SomeExistingTest
 */
class SkipExisting
{
}",
            r"<?php

/**
 * 2 classes here on purpose to test that the rector will not add a @see annotation to the first class, because it already has one.
 */
namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddSeeTestAnnotationRector\Fixture;

/**
 * @see SkipExistingShortSeeTest
 */
class SkipExistingShortSee
{
}

class SkipExistingShortSeeTest extends \PHPUnit\Framework\TestCase
{
}",
            r"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddSeeTestAnnotationRector\Fixture;

/**
 * This is here
 */
class SkipDifferentNamespace
{
}",
            r"<?php

namespace Rector\PHPUnit\Tests\CodeQuality\Rector\Class_\AddSeeTestAnnotationRector\Fixture;

class SomeTest extends \PHPUnit\Framework\TestCase
{
}",
        ];
        for source in sources {
            check(source, source);
        }
    }

    #[test]
    fn creates_a_docblock_for_a_tests_namespace_test() {
        check(
            r"<?php

namespace App\Service {
    final class Mailer
    {
    }
}

namespace App\Tests\Service {
    final class MailerTest extends \PHPUnit\Framework\TestCase
    {
    }
}",
            r"<?php

namespace App\Service {
    /**
     * @see \App\Tests\Service\MailerTest
     */
    final class Mailer
    {
    }
}

namespace App\Tests\Service {
    final class MailerTest extends \PHPUnit\Framework\TestCase
    {
    }
}",
        );
    }
}
