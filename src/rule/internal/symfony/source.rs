//! Prints nodes back as written.

use php_parser::ast::Node;
use php_parser::visitor::printer::{Printer, PrinterState};

/// Prints a node as written, its leading trivia included.
pub fn print_node(node: &Node<'_>) -> String {
    let mut printer = Printer::new(Vec::new()).with_state(PrinterState::Php);
    if printer.print(node).is_err() {
        return String::new();
    }
    String::from_utf8_lossy(&printer.into_inner()).into_owned()
}
