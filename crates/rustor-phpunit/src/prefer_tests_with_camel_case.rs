//! Renames test methods to camelCase: `test_some_thing` becomes `testSomeThing`.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Node, StmtClassMethod};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::phpunit::{TestClasses, TestMethodRenamer, is_test_method};
use rustor_base::rule::internal::tokens;

/// Renames test methods to camelCase when nothing else names them.
#[derive(Default)]
pub struct PreferTestsWithCamelCase {
    class_registry: Option<Arc<Registry>>,
}

impl PreferTestsWithCamelCase {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for PreferTestsWithCamelCase {
    fn name(&self) -> &'static str {
        "prefer-tests-with-camel-case"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let renames = renames(root, &test_classes);
        if renames.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClassMethod(method) = node
                && let Some(new_name) = renames.get(&(&**method as *const StmtClassMethod<'_> as usize))
                && let Some(Node::Identifier(name)) = &mut method.name
            {
                let value: &'a str = arena.alloc_str(new_name);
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

/// The new name of each test method to rename, by the method's address.
fn renames(root: &Node<'_>, test_classes: &TestClasses) -> HashMap<usize, String> {
    let mut renamer: Option<TestMethodRenamer> = None;
    let mut renames = HashMap::new();
    inspect(root, &mut |node| {
        let Node::StmtClass(class) = node else {
            return true;
        };
        if !test_classes.is_test_case(class) {
            return true;
        }
        // names given earlier in the class, which it then declares
        let mut given: Vec<String> = Vec::new();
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
            let new_name = to_camel_case(old_name);
            if new_name == old_name || given.iter().any(|name| name.eq_ignore_ascii_case(&new_name)) {
                continue;
            }
            let renamer = renamer.get_or_insert_with(|| TestMethodRenamer::new(root, None));
            if !renamer.can_rename(class, old_name, &new_name) {
                continue;
            }
            given.push(new_name.clone());
            renames.insert(&**method as *const StmtClassMethod<'_> as usize, new_name);
        }
        true
    });
    renames
}

/// Drops each `_`, `-` and space and upper-cases the letter after it, keeping
/// the first letter lower-case.
fn to_camel_case(value: &str) -> String {
    let joined: String = value
        .split(['_', '-', ' '])
        .filter(|word| !word.is_empty())
        .map(|word| {
            let mut characters = word.chars();
            characters
                .next()
                .map(|first| first.to_uppercase().chain(characters).collect::<String>())
                .unwrap_or_default()
        })
        .collect();
    let mut characters = joined.chars();
    match characters.next() {
        Some(first) => first.to_lowercase().chain(characters).collect(),
        None => value.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::PreferTestsWithCamelCase;
    use rustor_base::testing::assert_rule;

    #[test]
    fn renames_test_methods() {
        assert_rule(
            &PreferTestsWithCamelCase::default(),
            "<?php final class RenameTest extends TestCase\n{\n    public function test_me()\n    {\n    }\n\n    public function test_this_is_a_long_test_case()\n    {\n    }\n}",
            "<?php final class RenameTest extends TestCase\n{\n    public function testMe()\n    {\n    }\n\n    public function testThisIsALongTestCase()\n    {\n    }\n}",
        );
    }

    #[test]
    fn renames_a_method_marked_by_the_test_attribute() {
        assert_rule(
            &PreferTestsWithCamelCase::default(),
            "<?php use PHPUnit\\Framework\\Attributes\\Test;\nfinal class RenameTest extends TestCase\n{\n    #[Test]\n    public function some_thing()\n    {\n    }\n}",
            "<?php use PHPUnit\\Framework\\Attributes\\Test;\nfinal class RenameTest extends TestCase\n{\n    #[Test]\n    public function someThing()\n    {\n    }\n}",
        );
    }

    #[test]
    fn skips() {
        let sources = [
            "<?php final class SkipTest extends TestCase\n{\n    public function test_me()\n    {\n    }\n\n    public function testMe()\n    {\n    }\n}",
            "<?php final class SkipTest extends TestCase\n{\n    public function test_me()\n    {\n    }\n\n    #[Depends('test_me')]\n    public function testOther()\n    {\n    }\n}",
            "<?php final class SkipTest extends TestCase\n{\n    private function test_me()\n    {\n    }\n}",
        ];
        for source in sources {
            assert_rule(&PreferTestsWithCamelCase::default(), source, source);
        }
    }
}
