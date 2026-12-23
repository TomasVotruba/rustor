//! Helpers for rule tests.

use std::path::Path;

use php_parser::ast::Arena;
use php_parser::version::Version;
use php_parser::visitor::printer::Printer;
use php_parser::{Config, parse};

pub use rustor_types::testing::{print, with_expression, with_root};

use crate::classresolver::Registry;
use crate::classsignature::Collector;
use crate::rector::{FileContext, Rule, holds_needle};

/// Parses the source as PHP 8.3, applies the rule and prints the tree back.
pub fn apply_and_print(rule: &dyn Rule, source: &str) -> String {
    apply_and_print_as(rule, source, Version::new(8, 3))
}

/// Like [`apply_and_print`], parsing the source as the given PHP version.
pub fn apply_and_print_as(rule: &dyn Rule, source: &str, version: Version) -> String {
    apply_and_print_in(rule, source, version, None)
}

/// Like [`apply_and_print`], for a source read from the file at path.
pub fn apply_and_print_at(rule: &dyn Rule, source: &str, path: &Path) -> String {
    apply_and_print_in(rule, source, Version::new(8, 3), Some(path))
}

fn apply_and_print_in(rule: &dyn Rule, source: &str, version: Version, path: Option<&Path>) -> String {
    let arena = Arena::new();
    let config = Config { version: Some(version) };
    let result = parse(&arena, source.as_bytes(), config).expect("supported version");
    assert!(result.errors.is_empty(), "parse errors: {:?}", result.errors);
    let mut root = result.root.expect("root node");

    let context = match path {
        Some(path) => FileContext::for_path(&arena, &mut root, path),
        None => FileContext::new(&arena, &mut root),
    };
    let before = print_bytes(&root);
    let maybe_changed = rule.apply(&mut root, &context);
    let after = print_bytes(&root);
    assert!(
        maybe_changed || after == before,
        "{} changed the tree but returned false",
        rule.name()
    );
    assert!(
        after == before || holds_needle(&before.to_ascii_lowercase(), rule.needles()),
        "{} changed a file holding none of its needles {:?}",
        rule.name(),
        rule.needles()
    );
    String::from_utf8(after).expect("utf-8")
}

fn print_bytes(root: &php_parser::ast::Node<'_>) -> Vec<u8> {
    let mut printer = Printer::new(Vec::new());
    printer.print(root).expect("print");
    printer.into_inner()
}

pub fn assert_rule(rule: &dyn Rule, source: &str, expected: &str) {
    let actual = apply_and_print(rule, source);
    assert_eq!(actual, expected, "\nexpected:\n{expected}\n\ngot:\n{actual}");
}

/// Like [`assert_rule`], parsing the source as the given PHP version, as a
/// test of a rule for newer syntax needs.
pub fn assert_rule_as(rule: &dyn Rule, version: Version, source: &str, expected: &str) {
    let actual = apply_and_print_as(rule, source, version);
    assert_eq!(actual, expected, "\nexpected:\n{expected}\n\ngot:\n{actual}");
}

/// The class hierarchy the sources declare, each parsed as PHP 8.3 with names resolved.
pub fn registry(sources: &[&str]) -> Registry {
    let mut registry = Registry::new();
    for source in sources {
        with_root(source, |_, root| registry.collect(root));
    }
    registry
}

/// The signatures the sources declare, each parsed as PHP 8.3 with names resolved.
pub fn collector(sources: &[&str]) -> Collector {
    let mut collector = Collector::new();
    for source in sources {
        with_root(source, |_, root| collector.collect(root));
    }
    collector
}
