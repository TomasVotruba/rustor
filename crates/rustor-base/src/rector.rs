//! Applies AST refactoring rules to parsed PHP source.

use std::cell::RefCell;
use std::collections::HashSet;
use std::path::Path;
use std::rc::Rc;

use php_parser::ast::{Arena, Node};
use php_parser::visitor::nsresolver::resolve_names;

use crate::classsignature::Collector;
use crate::rule::internal::docclass::ClassHierarchy;
use crate::rule::internal::flow::TypeMap;
use crate::rule::internal::nativetype::{Facts, FactsKey, Narrowings};
use crate::rule::internal::nodeutil::node_id;
use crate::rule::internal::types::{FileTypes, TypeCache, Types};

/// A single AST refactoring. Rules mutate the tree in place.
pub trait Rule: Send + Sync {
    /// Identifies the rule on the command line and in reports.
    fn name(&self) -> &'static str;

    /// Lowercase words the printed file holds whenever the rule may change it, any one of them, matched
    /// case-insensitively. A file holding none is skipped. Empty runs the rule on every file.
    fn needles(&self) -> &'static [&'static str] {
        &[]
    }

    /// Runs the refactoring over the root, mutating it in place.
    /// Returns false only when the tree surely stayed unchanged, true when it may have changed.
    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool;

    /// Runs only the parts ported from these Rector rules, short class names, when rector.php picks some of the
    /// Rector rules the rule ports.
    fn only_rector_rules(&mut self, _rector_rules: &[String]) {}
}

/// What every rule applied to one file shares: the arena new nodes and tokens
/// go to and the file path. Building it resolves the names of the file, stored on the nodes.
pub struct FileContext<'a> {
    pub arena: &'a Arena,
    /// The file the root was parsed from; None when unknown.
    pub path: Option<&'a Path>,
    /// The types of the tree as it is, by the signatures they were read with.
    types: RefCell<Vec<(Source, TypeCache)>>,
    /// The facts of the native type resolvers of the tree as it is.
    native_facts: RefCell<Vec<(FactsKey, Rc<Facts>)>>,
    /// The narrowings of the native type resolvers of the tree as it is, by root address.
    native_narrowings: RefCell<Vec<(usize, Rc<Narrowings>)>>,
    /// The type nodes Rector builds as a class name, by address: it reads no type there until the next run.
    class_named_types: RefCell<HashSet<usize>>,
    /// The statements put in place of another one, by node id: php-parser prints one as inserted, without the blank
    /// lines ahead, once the statements after it go too.
    replacements: RefCell<HashSet<usize>>,
}

/// The signatures the types of a file are read with.
#[derive(Clone, Copy, PartialEq)]
enum Source {
    None,
    /// What the file itself declares.
    File,
    /// What the file itself declares, read as code before PHP 8.0.
    FileBeforePhp80,
    /// A collector, by its address.
    Project(usize),
}

impl Source {
    fn of(signatures: &Collector) -> Self {
        Source::Project(std::ptr::from_ref(signatures).addr())
    }
}

impl<'a> FileContext<'a> {
    pub fn new(arena: &'a Arena, root: &mut Node<'a>) -> Self {
        resolve_names(arena, root);
        FileContext {
            arena,
            path: None,
            types: RefCell::default(),
            native_facts: RefCell::default(),
            native_narrowings: RefCell::default(),
            class_named_types: RefCell::default(),
            replacements: RefCell::default(),
        }
    }

    /// Notes a statement a rule put in place of another one.
    pub fn mark_replacement(&self, statement: &Node<'_>) {
        self.replacements.borrow_mut().insert(node_id(statement));
    }

    /// Whether a rule put the statement in place of another one in this run.
    pub fn is_replacement(&self, statement: &Node<'_>) -> bool {
        self.replacements.borrow().contains(&node_id(statement))
    }

    /// Notes a keyword type a rule added where Rector builds a class name of it, as `new Name('array')`.
    pub fn mark_class_named_type(&self, type_node: &Node<'_>) {
        if let Node::Identifier(identifier) = type_node {
            self.class_named_types
                .borrow_mut()
                .insert(std::ptr::from_ref(&**identifier) as usize);
        }
    }

    /// Whether the type was added in this run as a class name, which Rector's docblock rules read as `mixed`.
    pub fn is_class_named_type(&self, type_node: &Node<'_>) -> bool {
        matches!(type_node, Node::Identifier(identifier)
            if self.class_named_types.borrow().contains(&(std::ptr::from_ref(&**identifier) as usize)))
    }

    /// A context for the root of the file at path.
    pub fn for_path(arena: &'a Arena, root: &mut Node<'a>, path: &'a Path) -> Self {
        FileContext {
            path: Some(path),
            ..FileContext::new(arena, root)
        }
    }

    /// The type of every expression the flow pass proves, walked once and shared by the rules until one changes the
    /// tree. A rule reads it before its own changes.
    pub fn types(&self, root: &Node<'_>, signatures: Option<&Collector>) -> Rc<TypeMap> {
        let source = signatures.map_or(Source::None, Source::of);
        Rc::clone(self.file_types(source, FileTypes::of(root, signatures)).flow())
    }

    /// Like [`Self::types`], with the signatures the file declares itself, for a rule that knows nothing of the
    /// project around it.
    pub fn file_types_alone(&self, root: &Node<'_>) -> Rc<TypeMap> {
        Rc::clone(self.file_types(Source::File, FileTypes::alone(root)).flow())
    }

    /// Answers the type questions of a rule: the classes of an object and how they relate, with the hierarchy and the
    /// signatures of the project. A rule asks before its own changes.
    pub fn object_types<'r>(&self, root: &'r Node<'_>, hierarchy: Option<&'r impl ClassHierarchy>) -> Types<'r> {
        let hierarchy = hierarchy.map(|hierarchy| hierarchy as &dyn ClassHierarchy);
        let file = match hierarchy.and_then(ClassHierarchy::signatures) {
            Some(signatures) => self.file_types(Source::of(signatures), FileTypes::of(root, Some(signatures))),
            None => self.file_types(Source::File, FileTypes::alone(root)),
        };
        Types::new(file, hierarchy)
    }

    /// Like [`Self::object_types`], for a rule that knows nothing of the project around the file.
    pub fn file_object_types<'r>(&self, root: &'r Node<'_>) -> Types<'r> {
        Types::new(self.file_types(Source::File, FileTypes::alone(root)), None)
    }

    /// Like [`Self::file_object_types`], typing the native functions as PHPStan's `getType` does before PHP 8.0:
    /// it leaves out those whose return type 8.0 changed. `getNativeType` reads the PHP 8 signatures on every
    /// version, so only a rule porting a `getType` read asks here, for a project before PHP 8.0.
    pub fn file_object_types_before_php80<'r>(&self, root: &'r Node<'_>) -> Types<'r> {
        let types = FileTypes::alone(root).before_php80(true);
        Types::new(self.file_types(Source::FileBeforePhp80, types), None)
    }

    /// The types, walked into the cache of their source.
    fn file_types<'r>(&self, source: Source, types: FileTypes<'r>) -> FileTypes<'r> {
        let mut cached = self.types.borrow_mut();
        if let Some((_, cache)) = cached.iter().find(|(known, _)| *known == source) {
            return types.with_cache(cache.clone());
        }
        cached.push((source, types.cache().clone()));
        types
    }

    /// The facts of a native type resolver, built by build unless cached.
    pub(crate) fn native_facts(&self, key: FactsKey, build: impl FnOnce() -> Rc<Facts>) -> Rc<Facts> {
        if let Some((_, facts)) = self.native_facts.borrow().iter().find(|(known, _)| *known == key) {
            return Rc::clone(facts);
        }
        let facts = build();
        self.native_facts.borrow_mut().push((key, Rc::clone(&facts)));
        facts
    }

    /// The narrowings of a native type resolver, built by build unless cached.
    pub(crate) fn native_narrowings(&self, root: usize, build: impl FnOnce() -> Narrowings) -> Rc<Narrowings> {
        if let Some((_, narrowings)) = self.native_narrowings.borrow().iter().find(|(known, _)| *known == root) {
            return Rc::clone(narrowings);
        }
        let narrowings = Rc::new(build());
        self.native_narrowings.borrow_mut().push((root, Rc::clone(&narrowings)));
        narrowings
    }

    /// Applies a rule and forgets the types once it may have changed the tree.
    fn apply(&self, rule: &dyn Rule, root: &mut Node<'a>) -> bool {
        let maybe_changed = rule.apply(root, self);
        if maybe_changed {
            self.types.borrow_mut().clear();
            self.native_facts.borrow_mut().clear();
            self.native_narrowings.borrow_mut().clear();
        }
        maybe_changed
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
            context.apply(rule.as_ref(), root);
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
        let mut lowercase = source.to_ascii_lowercase();
        let mut current = Vec::with_capacity(source.len());
        let mut changed_by_rules = Vec::new();
        for rule in &self.rules {
            if skipped(rule.name()) || !holds_needle(&lowercase, rule.needles()) || !context.apply(rule.as_ref(), root)
            {
                continue;
            }
            print_into(root, &mut current);
            if current != previous {
                changed_by_rules.push(rule.name());
                std::mem::swap(&mut previous, &mut current);
                lowercase.clone_from(&previous);
                lowercase.make_ascii_lowercase();
                // the nodes the rule added have no resolved names yet
                resolve_names(arena, root);
            }
        }
        changed_by_rules
    }
}

/// Whether the lowercase source holds one of the needles, true for none.
pub fn holds_needle(lowercase: &[u8], needles: &[&str]) -> bool {
    needles.is_empty()
        || needles
            .iter()
            .any(|needle| memchr::memmem::find(lowercase, needle.as_bytes()).is_some())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use php_parser::{Config, parse};

    use super::*;

    struct Counting(Arc<AtomicUsize>);

    impl Rule for Counting {
        fn name(&self) -> &'static str {
            "counting"
        }

        fn needles(&self) -> &'static [&'static str] {
            &["strlen"]
        }

        fn apply<'a>(&self, _root: &mut Node<'a>, _context: &FileContext<'a>) -> bool {
            self.0.fetch_add(1, Ordering::Relaxed);
            false
        }
    }

    fn calls(source: &str) -> usize {
        let calls = Arc::new(AtomicUsize::new(0));
        let rector = Rector::new(vec![Box::new(Counting(Arc::clone(&calls)))]);
        let arena = Arena::new();
        let mut root = parse(&arena, source.as_bytes(), Config::default())
            .expect("parse")
            .root
            .expect("root");
        rector.process_tracked(
            &arena,
            &mut root,
            Path::new("a.php"),
            source.as_bytes(),
            &|_, _| {},
            &|_| false,
        );
        calls.load(Ordering::Relaxed)
    }

    #[test]
    fn skips_rule_when_file_holds_none_of_its_needles() {
        assert_eq!(calls("<?php echo count($a);\n"), 0);
        assert_eq!(calls("<?php echo STRLEN($a);\n"), 1);
    }

    #[test]
    fn holds_needle_of_none_or_any() {
        assert!(holds_needle(b"<?php", &[]));
        assert!(holds_needle(b"<?php strlen($a);", &["count", "strlen"]));
        assert!(!holds_needle(b"<?php count($a);", &["strlen"]));
    }
}
