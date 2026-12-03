//! Helpers for rule tests.

use php_parser::ast::Arena;
use php_parser::version::Version;
use php_parser::visitor::printer::Printer;
use php_parser::{Config, parse};

use crate::rector::{FileContext, Rule};

/// Parses the source as PHP 8.3, applies the rule and prints the tree back.
pub fn apply_and_print(rule: &dyn Rule, source: &str) -> String {
    let arena = Arena::new();
    let config = Config {
        version: Some(Version::new(8, 3)),
    };
    let result = parse(&arena, source.as_bytes(), config).expect("supported version");
    assert!(result.errors.is_empty(), "parse errors: {:?}", result.errors);
    let mut root = result.root.expect("root node");

    let context = FileContext::new(&arena, &mut root);
    rule.apply(&mut root, &context);

    let mut printer = Printer::new(Vec::new());
    printer.print(&root).expect("print");
    String::from_utf8(printer.into_inner()).expect("utf-8")
}

pub fn assert_rule(rule: &dyn Rule, source: &str, expected: &str) {
    let actual = apply_and_print(rule, source);
    assert_eq!(actual, expected, "\nexpected:\n{expected}\n\ngot:\n{actual}");
}
