use std::collections::{HashMap, HashSet};

use php_parser::ast::Node;
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use crate::rule::internal::nodewalk::inspect;

use super::data_provider::data_provider_names;

/// Records project-wide each class's parent and the data providers its tests
/// name, so a subclass can tell which of its methods feed a test it inherits.
/// Class names are kept lowercased, without a leading `\`.
#[derive(Debug, Default)]
pub struct DataProviderCollector {
    parents: HashMap<String, String>,
    providers: HashMap<String, HashSet<String>>,
    seen: HashMap<String, usize>,
}

impl DataProviderCollector {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records every named class declared under a root whose names are resolved.
    pub fn collect(&mut self, root: &Node<'_>) {
        inspect(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            if class.name.is_none() {
                return true;
            }
            let Some(name) = attributes_resolved_name(&class.attributes) else {
                return true;
            };
            let key = normalize_class_name(name);
            *self.seen.entry(key.clone()).or_default() += 1;
            if let Some(extends) = &class.extends {
                let parent = resolved_name(extends).unwrap_or_default();
                self.parents.insert(key.clone(), normalize_class_name(parent));
            }
            self.providers.insert(key, data_provider_names(class));
            true
        });
    }

    /// Folds in a collector of files that come after the ones collected here.
    pub fn merge(&mut self, other: DataProviderCollector) {
        self.parents.extend(other.parents);
        self.providers.extend(other.providers);
        for (key, count) in other.seen {
            *self.seen.entry(key).or_default() += count;
        }
    }

    /// The providers the tests of the class's ancestors name, lowercased; none
    /// when an ancestor is declared twice.
    pub fn inherited_provider_names(&self, class_name: &str) -> Option<HashSet<String>> {
        let mut names = HashSet::new();
        let mut visited = HashSet::new();
        let mut current = self.parents.get(&normalize_class_name(class_name));
        while let Some(class) = current.filter(|class| !class.is_empty() && visited.insert(class.as_str())) {
            if self.seen.get(class).is_some_and(|count| *count > 1) {
                return None;
            }
            names.extend(self.providers.get(class).into_iter().flatten().cloned());
            current = self.parents.get(class);
        }
        Some(names)
    }

    /// The lowercased parent names of the class, nearest first, as far as the collected classes reach.
    pub fn ancestors(&self, class_name: &str) -> std::vec::Vec<String> {
        let mut ancestors = std::vec::Vec::new();
        let mut current = self.parents.get(&normalize_class_name(class_name));
        while let Some(class) = current.filter(|class| !class.is_empty() && !ancestors.contains(*class)) {
            ancestors.push(class.clone());
            current = self.parents.get(class);
        }
        ancestors
    }
}

fn normalize_class_name(name: &str) -> String {
    name.strip_prefix('\\').unwrap_or(name).to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::DataProviderCollector;
    use crate::testing::with_root;

    #[test]
    fn inherits_provider_names() {
        let source = "<?php
abstract class BaseTest extends TestCase {
    /** @dataProvider provideCases */
    public function test() {}
}
class FooTest extends BaseTest {}";
        let mut collector = DataProviderCollector::new();
        with_root(source, |_, root| collector.collect(root));
        let names = collector.inherited_provider_names("FooTest").expect("unique ancestors");
        assert!(names.contains("providecases"));
        assert!(
            collector
                .inherited_provider_names("BaseTest")
                .expect("no ancestors")
                .is_empty()
        );
    }
}
