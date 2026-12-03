use std::collections::HashSet;

use php_parser::ast::{Node, StmtClass};
use php_parser::visitor::classresolver::Registry;
use php_parser::visitor::nsresolver::attributes_resolved_name;
use php_parser::visitor::printer::Printer;

use crate::rule::internal::nodeutil::identifier_name;
use crate::rule::internal::nodewalk::inspect;

/// Decides whether a test method can take a new name without breaking a
/// caller: nothing in the file but the declaration names it (a call, a
/// callable string, a `@depends`), the class declares no method of the new
/// name and no class extends it.
#[derive(Debug)]
pub struct TestMethodRenamer {
    source: String,
    /// The classes of the file declared once and extended by none.
    leaf_classes: HashSet<String>,
}

impl TestMethodRenamer {
    /// Prints root once to search it. Without a registry the file alone is the
    /// project.
    pub fn new(root: &Node<'_>, class_registry: Option<&Registry<'_, '_>>) -> Self {
        let mut printer = Printer::new(std::vec::Vec::new());
        let source = match printer.print(root) {
            Ok(()) => String::from_utf8_lossy(&printer.into_inner()).into_owned(),
            Err(_) => String::new(),
        };
        let leaf_classes = match class_registry {
            Some(registry) => leaf_classes(root, registry),
            None => {
                let mut registry = Registry::new();
                registry.collect_with_resolved_names(root);
                leaf_classes(root, &registry)
            }
        };
        TestMethodRenamer { source, leaf_classes }
    }

    /// Whether the method old_name of class may become new_name.
    pub fn can_rename(&self, class: &StmtClass<'_>, old_name: &str, new_name: &str) -> bool {
        let Some(class_fqn) = attributes_resolved_name(&class.attributes) else {
            return false;
        };
        if !self.leaf_classes.contains(class_fqn) {
            return false;
        }
        let declares_new_name = class.stmts.iter().flatten().any(|statement| {
            matches!(statement, Node::StmtClassMethod(method)
                if identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case(new_name)))
        });
        !declares_new_name && word_mentions(&self.source, old_name, 2) == 1
    }
}

fn leaf_classes(root: &Node<'_>, registry: &Registry<'_, '_>) -> HashSet<String> {
    let extended = registry.extended_class_names();
    let mut classes = HashSet::new();
    inspect(root, &mut |node| {
        if let Node::StmtClass(class) = node
            && let Some(class_fqn) = attributes_resolved_name(&class.attributes)
            && registry.is_unique(class_fqn)
            && !extended.contains(class_fqn)
        {
            classes.insert(class_fqn.to_string());
        }
        true
    });
    classes
}

/// Counts, up to limit, the case-insensitive mentions of word in source that
/// stand between word boundaries, as `(?i)\bword\b` finds them.
fn word_mentions(source: &str, word: &str, limit: usize) -> usize {
    let haystack = source.as_bytes();
    let needle = word.as_bytes();
    if needle.is_empty() {
        return 0;
    }
    let is_word = |byte: Option<&u8>| byte.is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_');
    let boundary = |at: usize| {
        let before = at.checked_sub(1).and_then(|index| haystack.get(index));
        is_word(before) != is_word(haystack.get(at))
    };
    let mut count = 0;
    let mut position = 0;
    while count < limit && position + needle.len() <= haystack.len() {
        let end = position + needle.len();
        if haystack[position..end].eq_ignore_ascii_case(needle) && boundary(position) && boundary(end) {
            count += 1;
            position = end;
        } else {
            position += 1;
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use php_parser::ast::Node;

    use super::TestMethodRenamer;
    use crate::testing::with_root;

    #[test]
    fn renames_only_unmentioned_methods_of_leaf_classes() {
        let cases = [
            (
                "<?php final class FooTest extends TestCase { public function test_me() {} }",
                true,
            ),
            (
                "<?php final class FooTest extends TestCase { public function test_me() {} public function testMe() {} }",
                false,
            ),
            (
                "<?php final class FooTest extends TestCase { public function test_me() {} public function testOther() { $this->test_me(); } }",
                false,
            ),
            (
                "<?php class FooTest extends TestCase { public function test_me() {} } class BarTest extends FooTest {}",
                false,
            ),
        ];
        for (source, expected) in cases {
            let can_rename = with_root(source, |_, root| {
                let renamer = TestMethodRenamer::new(root, None);
                let Node::Root(file) = &*root else { panic!("root") };
                let Some(Node::StmtClass(class)) = file.stmts.as_deref().unwrap_or_default().first() else {
                    panic!("class");
                };
                renamer.can_rename(class, "test_me", "testMe")
            });
            assert_eq!(can_rename, expected, "{source}");
        }
    }
}
