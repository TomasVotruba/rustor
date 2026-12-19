//! Helpers for tests.

use php_parser::ast::Arena;
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolve_names;
use php_parser::visitor::printer::Printer;
use php_parser::{Config, parse};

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
    resolve_names(&arena, &mut root);
    f(&arena, &mut root)
}

/// Prints a tree back to source.
pub fn print(node: &php_parser::ast::Node<'_>) -> String {
    let mut printer = Printer::new(Vec::new());
    printer.print(node).expect("print");
    String::from_utf8(printer.into_inner()).expect("utf-8")
}
