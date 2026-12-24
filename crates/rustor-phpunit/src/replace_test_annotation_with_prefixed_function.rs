//! Turns a test method marked by a `@test` annotation into one named with the
//! `test` prefix, dropping the tag.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Arena, Node, StmtClassMethod};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::{doc_comment, method_leading_token, method_leading_token_mut, remove_tags};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::phpunit::{TestClasses, TestMethodRenamer};
use rustor_base::rule::internal::tokens;

/// Renames `@test` annotated methods to `test*` ones.
#[derive(Default)]
pub struct ReplaceTestAnnotationWithPrefixedFunction {
    class_registry: Option<Arc<Registry>>,
}

impl ReplaceTestAnnotationWithPrefixedFunction {
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for ReplaceTestAnnotationWithPrefixedFunction {
    fn name(&self) -> &'static str {
        "replace-test-annotation-with-prefixed-function"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["@test"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let renamed = renamed_methods(root, &test_classes);
        if renamed.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            let Node::StmtClassMethod(method) = node else {
                return true;
            };
            if !renamed.contains(&method_key(method)) {
                return true;
            }
            remove_tags(arena, method_leading_token_mut(method), |tag| tag.name == "@test");
            if let Some(name) = identifier_name(method.name.as_ref()) {
                let new_name = prefixed(name);
                rename_method(arena, method, &new_name);
            }
            false
        });
        true
    }
}

/// The methods to rename, known by address, decided before any edit since the
/// renamer reads the whole tree.
fn renamed_methods(root: &Node<'_>, test_classes: &TestClasses) -> HashSet<usize> {
    let mut renamer = None;
    let mut renamed = HashSet::new();
    inspect(root, &mut |node| {
        let Node::StmtClass(class) = node else {
            return true;
        };
        if !test_classes.is_test_case(class) {
            return true;
        }
        for statement in class.stmts.iter().flatten() {
            let Node::StmtClassMethod(method) = statement else {
                continue;
            };
            let Some(name) = identifier_name(method.name.as_ref()) else {
                continue;
            };
            if name.starts_with("test") {
                continue;
            }
            if !doc_comment(method_leading_token(method)).is_some_and(|(_, comment)| has_test_annotation(comment)) {
                continue;
            }
            let renamer = renamer.get_or_insert_with(|| TestMethodRenamer::new(root, None));
            if renamer.can_rename(class, name, &prefixed(name)) {
                renamed.insert(method_key(method));
            }
        }
        true
    });
    renamed
}

fn rename_method<'a>(arena: &'a Arena, method: &mut StmtClassMethod<'a>, name: &str) {
    let Some(Node::Identifier(identifier)) = &mut method.name else {
        return;
    };
    let value: &'a str = arena.alloc_str(name);
    identifier.value = Some(value.as_bytes());
    if let Some(token) = identifier.identifier_tkn {
        identifier.identifier_tkn = Some(tokens::with_value(arena, token, name));
    }
}

fn method_key(method: &StmtClassMethod<'_>) -> usize {
    method as *const _ as usize
}

fn prefixed(name: &str) -> String {
    let mut characters = name.chars();
    match characters.next() {
        Some(first) => format!("test{}{}", first.to_ascii_uppercase(), characters.as_str()),
        None => "test".to_string(),
    }
}

/// Whether a docblock line is a bare `@test` tag.
fn has_test_annotation(comment: &str) -> bool {
    comment
        .split('\n')
        .any(|line| matches!(line.trim(), "*@test" | "* @test"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn renames_an_annotated_test_and_drops_the_tag() {
        assert_rule(
            &ReplaceTestAnnotationWithPrefixedFunction::default(),
            "<?php class SomeTest extends \\PHPUnit\\Framework\\TestCase\n{\n    /**\n     *@test\n     */\n    public function onePlusOneShouldBeTwo()\n    {\n    }\n}",
            "<?php class SomeTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function testOnePlusOneShouldBeTwo()\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_the_rest_of_the_docblock() {
        assert_rule(
            &ReplaceTestAnnotationWithPrefixedFunction::default(),
            "<?php class SomeTest extends \\PHPUnit\\Framework\\TestCase\n{\n    /**\n     * @test\n     * @group slow\n     */\n    public function works()\n    {\n    }\n}",
            "<?php class SomeTest extends \\PHPUnit\\Framework\\TestCase\n{\n    /**\n     * @group slow\n     */\n    public function testWorks()\n    {\n    }\n}",
        );
    }

    #[test]
    fn skips_an_already_prefixed_method() {
        assert_rule(
            &ReplaceTestAnnotationWithPrefixedFunction::default(),
            "<?php class SomeTest extends \\PHPUnit\\Framework\\TestCase\n{\n    /**\n     * @test\n     */\n    public function testWorks()\n    {\n    }\n}",
            "<?php class SomeTest extends \\PHPUnit\\Framework\\TestCase\n{\n    /**\n     * @test\n     */\n    public function testWorks()\n    {\n    }\n}",
        );
    }

    #[test]
    fn skips_test_as_part_of_another_annotation() {
        assert_rule(
            &ReplaceTestAnnotationWithPrefixedFunction::default(),
            "<?php class SomeTest extends \\PHPUnit\\Framework\\TestCase\n{\n    /**\n     * @test-different-annotation\n     */\n    public function works()\n    {\n    }\n}",
            "<?php class SomeTest extends \\PHPUnit\\Framework\\TestCase\n{\n    /**\n     * @test-different-annotation\n     */\n    public function works()\n    {\n    }\n}",
        );
    }

    #[test]
    fn skips_a_method_another_test_depends_on() {
        assert_rule(
            &ReplaceTestAnnotationWithPrefixedFunction::default(),
            "<?php class SomeTest extends \\PHPUnit\\Framework\\TestCase\n{\n    /**\n     * @test\n     */\n    public function works()\n    {\n    }\n\n    /**\n     * @depends works\n     */\n    public function testMore()\n    {\n    }\n}",
            "<?php class SomeTest extends \\PHPUnit\\Framework\\TestCase\n{\n    /**\n     * @test\n     */\n    public function works()\n    {\n    }\n\n    /**\n     * @depends works\n     */\n    public function testMore()\n    {\n    }\n}",
        );
    }

    #[test]
    fn skips_a_class_another_class_extends() {
        assert_rule(
            &ReplaceTestAnnotationWithPrefixedFunction::default(),
            "<?php abstract class BaseTest extends \\PHPUnit\\Framework\\TestCase\n{\n    /**\n     * @test\n     */\n    public function works()\n    {\n    }\n}\nfinal class ChildTest extends BaseTest {}",
            "<?php abstract class BaseTest extends \\PHPUnit\\Framework\\TestCase\n{\n    /**\n     * @test\n     */\n    public function works()\n    {\n    }\n}\nfinal class ChildTest extends BaseTest {}",
        );
    }
}
