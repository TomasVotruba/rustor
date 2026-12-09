//! Applies AST refactoring rules to parsed PHP source.

use std::path::Path;

use php_parser::ast::{Arena, Node};
use php_parser::visitor::nsresolver::resolve_names;

/// A single AST refactoring. Rules mutate the tree in place.
pub trait Rule: Send + Sync {
    /// Identifies the rule on the command line and in reports.
    fn name(&self) -> &'static str;

    /// Runs the refactoring over the root, mutating it in place.
    /// Returns false only when the tree surely stayed unchanged, true when it may have changed.
    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool;
}

/// What every rule applied to one file shares: the arena new nodes and tokens
/// go to and the file path. Building it resolves the names of the file, stored on the nodes.
pub struct FileContext<'a> {
    pub arena: &'a Arena,
    /// The file the root was parsed from; None when unknown.
    pub path: Option<&'a Path>,
}

impl<'a> FileContext<'a> {
    pub fn new(arena: &'a Arena, root: &mut Node<'a>) -> Self {
        resolve_names(arena, root);
        FileContext { arena, path: None }
    }

    /// A context for the root of the file at path.
    pub fn for_path(arena: &'a Arena, root: &mut Node<'a>, path: &'a Path) -> Self {
        FileContext {
            path: Some(path),
            ..FileContext::new(arena, root)
        }
    }
}

/// An ordered set of rules.
pub struct Rector {
    rules: Vec<Box<dyn Rule>>,
}

impl Rector {
    pub fn new(rules: Vec<Box<dyn Rule>>) -> Self {
        Rector { rules }
    }

    pub fn rules(&self) -> &[Box<dyn Rule>] {
        &self.rules
    }

    /// Applies every rule to the root, in registration order.
    pub fn process<'a>(&self, arena: &'a Arena, root: &mut Node<'a>) {
        let context = FileContext::new(arena, root);
        for rule in &self.rules {
            rule.apply(root, &context);
        }
    }

    /// Applies every rule to the file at path and returns the names of those that changed the
    /// tree, in the order they fired, judged by comparing the printed tree
    /// before and after each rule. The source is what the root prints before any rule,
    /// print_into replaces the buffer contents with the printed root. Rules skipped tells true are left out.
    pub fn process_tracked<'a>(
        &self,
        arena: &'a Arena,
        root: &mut Node<'a>,
        path: &'a Path,
        source: &[u8],
        print_into: &dyn Fn(&Node<'a>, &mut Vec<u8>),
        skipped: &dyn Fn(&str) -> bool,
    ) -> Vec<&'static str> {
        let context = FileContext::for_path(arena, root, path);
        let mut previous = source.to_vec();
        let mut current = Vec::with_capacity(source.len());
        let mut changed_by_rules = Vec::new();
        for rule in &self.rules {
            if skipped(rule.name()) || !rule.apply(root, &context) {
                continue;
            }
            print_into(root, &mut current);
            if current != previous {
                changed_by_rules.push(rule.name());
                std::mem::swap(&mut previous, &mut current);
            }
        }
        changed_by_rules
    }
}
