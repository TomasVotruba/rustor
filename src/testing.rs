//! Helpers for rule tests.

use php_parser::ast::Arena;
use php_parser::version::Version;
use php_parser::visitor::printer::Printer;
use php_parser::{Config, parse};

use crate::rector::{FileContext, Rule};

/// Parses the source as PHP 8.3, applies the rule and prints the tree back.
pub fn apply_and_print(rule: &dyn Rule, source: &str) -> String {
    apply_and_print_as(rule, source, Version::new(8, 3))
}

/// Like [`apply_and_print`], parsing the source as the given PHP version.
pub fn apply_and_print_as(rule: &dyn Rule, source: &str, version: Version) -> String {
    let arena = Arena::new();
    let config = Config { version: Some(version) };
    let result = parse(&arena, source.as_bytes(), config).expect("supported version");
    assert!(result.errors.is_empty(), "parse errors: {:?}", result.errors);
    let mut root = result.root.expect("root node");

    let context = FileContext::new(&arena, &mut root);
    let before = print_bytes(&root);
    let maybe_changed = rule.apply(&mut root, &context);
    let after = print_bytes(&root);
    assert!(
        maybe_changed || after == before,
        "{} changed the tree but returned false",
        rule.name()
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

/// Parses `<?php {expression};` as PHP 8.3, names resolved, and hands the
/// expression to f.
pub fn with_expression<R>(expression: &str, f: impl FnOnce(&php_parser::ast::Node<'_>) -> R) -> R {
    with_root(&format!("<?php {expression};"), |_, root| {
        let php_parser::ast::Node::Root(file) = root else {
            panic!("root node");
        };
        match file.stmts.as_deref() {
            Some([php_parser::ast::Node::StmtExpression(statement), ..]) => {
                f(statement.expr.as_ref().expect("expression"))
            }
            _ => panic!("expression statement"),
        }
    })
}

/// Parses the source as PHP 8.3, names resolved, and hands the arena and the
/// root to f.
pub fn with_root<R>(source: &str, f: impl for<'a> FnOnce(&'a Arena, &mut php_parser::ast::Node<'a>) -> R) -> R {
    let arena = Arena::new();
    let config = Config {
        version: Some(Version::new(8, 3)),
    };
    let result = parse(&arena, source.as_bytes(), config).expect("supported version");
    assert!(result.errors.is_empty(), "parse errors: {:?}", result.errors);
    let mut root = result.root.expect("root node");
    FileContext::new(&arena, &mut root);
    f(&arena, &mut root)
}

/// Prints a tree back to source.
pub fn print(node: &php_parser::ast::Node<'_>) -> String {
    let mut printer = Printer::new(Vec::new());
    printer.print(node).expect("print");
    String::from_utf8(printer.into_inner()).expect("utf-8")
}
