//! Removes configured interfaces from what classes implement and interfaces
//! extend, a port of Rector's RemoveInterfacesRector.

use std::collections::HashSet;

use php_parser::ast::{Arena, Node, Vec};
use php_parser::token::Token;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::paramremove::remove_items;

/// Drops the configured interfaces from implements and extends lists.
#[derive(Default)]
pub struct RemoveInterfaces {
    /// Keyed by the lowercased fully qualified name
    removed_interfaces: HashSet<String>,
}

impl RemoveInterfaces {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads the list of interface names to remove.
    pub fn configure(&mut self, configuration: &str) -> Result<(), String> {
        let interfaces: std::vec::Vec<String> =
            serde_json::from_str(configuration).map_err(|error| error.to_string())?;
        self.removed_interfaces = interfaces
            .iter()
            .map(|name| name.strip_prefix('\\').unwrap_or(name).to_lowercase())
            .collect();
        Ok(())
    }

    /// Drops the configured names from a list, and its keyword with the last
    /// of them. Returns whether any was dropped.
    fn remove_from<'a>(
        &self,
        arena: &'a Arena,
        names: &mut Option<Vec<'a, Node<'a>>>,
        separators: &mut Option<Vec<'a, &'a Token<'a>>>,
        keyword: &mut Option<&'a Token<'a>>,
    ) -> bool {
        let removed: std::vec::Vec<usize> = names
            .iter()
            .flatten()
            .enumerate()
            .filter(|(_, name)| {
                resolved_name(name).is_some_and(|resolved| self.removed_interfaces.contains(&resolved.to_lowercase()))
            })
            .map(|(index, _)| index)
            .collect();
        if removed.is_empty() {
            return false;
        }
        remove_items(arena, names, separators, &mut None, &removed);
        if names.as_ref().is_none_or(|names| names.is_empty()) {
            *names = None;
            *separators = None;
            *keyword = None;
        }
        true
    }
}

impl Rule for RemoveInterfaces {
    fn name(&self) -> &'static str {
        "remove-interfaces"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self.removed_interfaces.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            match node {
                Node::StmtClass(class) => {
                    changed |= self.remove_from(
                        arena,
                        &mut class.implements,
                        &mut class.implements_separator_tkns,
                        &mut class.implements_tkn,
                    )
                }
                Node::StmtInterface(interface) => {
                    changed |= self.remove_from(
                        arena,
                        &mut interface.extends,
                        &mut interface.extends_separator_tkns,
                        &mut interface.extends_tkn,
                    )
                }
                _ => {}
            }
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::RemoveInterfaces;
    use rustor_base::testing::assert_rule;

    const CONFIGURATION: &str = r#"["Source\\SomeInterface"]"#;

    fn check(source: &str, expected: &str) {
        let mut rule = RemoveInterfaces::new();
        rule.configure(CONFIGURATION).expect("configuration");
        assert_rule(&rule, source, expected);
    }

    #[test]
    fn removes_the_only_implemented_interface() {
        check(
            "<?php
namespace App;

use Source\\SomeInterface;

class SomeClass2 implements SomeInterface
{
}",
            "<?php
namespace App;

use Source\\SomeInterface;

class SomeClass2
{
}",
        );
    }

    #[test]
    fn keeps_the_other_implemented_interfaces() {
        check(
            "<?php
namespace App;

use Source\\SomeInterface;
use Source\\AnotherInterface;

class SomeClass implements SomeInterface, AnotherInterface
{
}",
            "<?php
namespace App;

use Source\\SomeInterface;
use Source\\AnotherInterface;

class SomeClass implements AnotherInterface
{
}",
        );
    }

    #[test]
    fn removes_an_interface_listed_last_fully_qualified() {
        check(
            "<?php class SomeClass implements Countable, \\Source\\SomeInterface {}",
            "<?php class SomeClass implements Countable {}",
        );
    }

    #[test]
    fn removes_an_extended_interface_from_an_interface() {
        check(
            "<?php
namespace App;

use Source\\SomeInterface;

interface RemoveFromInterface extends SomeInterface
{
}",
            "<?php
namespace App;

use Source\\SomeInterface;

interface RemoveFromInterface
{
}",
        );
    }

    #[test]
    fn skips_a_same_named_interface_of_another_namespace() {
        let source = "<?php namespace App; class SomeClass implements SomeInterface {}";
        check(source, source);
    }

    #[test]
    fn apply_without_configuration() {
        let source = "<?php class SomeClass implements \\Source\\SomeInterface {}";
        assert_rule(&RemoveInterfaces::new(), source, source);
    }
}
