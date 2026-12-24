//! Renames test methods to snake_case: `testSomeThing` becomes `test_some_thing`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::phpunit::{TestClasses, TestMethodRenamer, is_test_method};
use rustor_base::rule::internal::tokens;

/// Renames test methods to snake_case.
#[derive(Default)]
pub struct PreferTestsWithSnakeCase {
    class_registry: Option<Arc<Registry>>,
}

impl PreferTestsWithSnakeCase {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for PreferTestsWithSnakeCase {
    fn name(&self) -> &'static str {
        "prefer-tests-with-snake-case"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let renames = planned_renames(root, &test_classes);
        if renames.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            let Node::StmtClassMethod(method) = node else {
                return true;
            };
            let Some(new_name) = renames.get(&(&**method as *const _ as usize)) else {
                return true;
            };
            if let Some(Node::Identifier(name)) = &mut method.name {
                let value: &str = arena.alloc_str(new_name);
                name.value = Some(value.as_bytes());
                if let Some(token) = name.identifier_tkn {
                    name.identifier_tkn = Some(tokens::with_value(arena, token, new_name));
                }
            }
            true
        });
        true
    }
}

/// The new name of every test method to rename, keyed by its address.
fn planned_renames(root: &Node<'_>, test_classes: &TestClasses) -> HashMap<usize, String> {
    let mut renamer = None;
    let mut renames = HashMap::new();
    inspect(root, &mut |node| {
        let Node::StmtClass(class) = node else {
            return true;
        };
        if !test_classes.is_test_case(class) {
            return true;
        }
        // names taken by earlier renames in this class
        let mut taken = HashSet::new();
        for statement in class.stmts.iter().flatten() {
            let Node::StmtClassMethod(method) = statement else {
                continue;
            };
            if !is_test_method(method) {
                continue;
            }
            let Some(old_name) = identifier_name(method.name.as_ref()) else {
                continue;
            };
            let new_name = to_snake_case(old_name);
            if new_name == old_name {
                continue;
            }
            let renamer = renamer.get_or_insert_with(|| TestMethodRenamer::new(root, None));
            if taken.contains(&new_name.to_lowercase()) || !renamer.can_rename(class, old_name, &new_name) {
                continue;
            }
            taken.insert(new_name.to_lowercase());
            renames.insert(&**method as *const _ as usize, new_name);
        }
        true
    });
    renames
}

/// Puts a `_` before every upper-case letter but the first and lower-cases the result.
fn to_snake_case(value: &str) -> String {
    let mut snake = String::with_capacity(value.len() + 4);
    for (index, character) in value.char_indices() {
        if index > 0 && character.is_ascii_uppercase() {
            snake.push('_');
        }
        snake.push(character);
    }
    snake.to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::PreferTestsWithSnakeCase;
    use rustor_base::testing::assert_rule;

    #[test]
    fn renames_test_methods() {
        assert_rule(
            &PreferTestsWithSnakeCase::default(),
            "<?php final class RenameTest extends TestCase\n{\n    public function testMe()\n    {\n    }\n\n    public function testThisIsALongTestCase()\n    {\n    }\n}",
            "<?php final class RenameTest extends TestCase\n{\n    public function test_me()\n    {\n    }\n\n    public function test_this_is_a_long_test_case()\n    {\n    }\n}",
        );
    }

    #[test]
    fn renames_a_method_marked_by_the_test_attribute() {
        assert_rule(
            &PreferTestsWithSnakeCase::default(),
            "<?php use PHPUnit\\Framework\\Attributes\\Test;\nfinal class RenameTest extends TestCase\n{\n    #[Test]\n    public function someThing()\n    {\n    }\n}",
            "<?php use PHPUnit\\Framework\\Attributes\\Test;\nfinal class RenameTest extends TestCase\n{\n    #[Test]\n    public function some_thing()\n    {\n    }\n}",
        );
    }

    #[test]
    fn skips_a_name_another_method_already_has() {
        assert_rule(
            &PreferTestsWithSnakeCase::default(),
            "<?php final class SkipTest extends TestCase\n{\n    public function testMe()\n    {\n    }\n\n    public function test_me()\n    {\n    }\n}",
            "<?php final class SkipTest extends TestCase\n{\n    public function testMe()\n    {\n    }\n\n    public function test_me()\n    {\n    }\n}",
        );
    }

    #[test]
    fn skips_a_method_something_else_names() {
        assert_rule(
            &PreferTestsWithSnakeCase::default(),
            "<?php final class SkipTest extends TestCase\n{\n    public function testMe()\n    {\n    }\n\n    #[Depends('testMe')]\n    public function test_other()\n    {\n    }\n}",
            "<?php final class SkipTest extends TestCase\n{\n    public function testMe()\n    {\n    }\n\n    #[Depends('testMe')]\n    public function test_other()\n    {\n    }\n}",
        );
    }

    #[test]
    fn skips_a_non_public_method() {
        assert_rule(
            &PreferTestsWithSnakeCase::default(),
            "<?php final class SkipTest extends TestCase\n{\n    private function testMe()\n    {\n    }\n}",
            "<?php final class SkipTest extends TestCase\n{\n    private function testMe()\n    {\n    }\n}",
        );
    }
}
