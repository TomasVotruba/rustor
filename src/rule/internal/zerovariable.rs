//! Finds the reads of a local variable that provably holds the integer `0`, so a rule can treat such
//! a read like the literal itself.

use std::collections::HashSet;

use php_parser::ast::Node;

use super::nodeutil::{identifier_name, text};
use super::nodewalk;
use super::variablescope;

/// Every variable read under root, by the address of its attributes, that can only see `0`: the
/// function body assigns `$name = 0;` as a top-level statement, reads it once in a later statement
/// outside any nested function, and names it nowhere else.
pub fn reads(root: &Node<'_>) -> HashSet<usize> {
    let mut reads = HashSet::new();
    nodewalk::inspect(root, &mut |node| {
        let Some(statements) = body_statements(node) else {
            return true;
        };
        if variablescope::has_hidden_access(node) {
            return true;
        }
        for (index, statement) in statements.iter().enumerate() {
            let Some(name) = zero_assignment(statement) else {
                continue;
            };
            if variablescope::count_variable(node, name) != 2 {
                continue;
            }
            if let Some(read) = single_read(&statements[index + 1..], name) {
                reads.insert(read);
            }
        }
        true
    });
    reads
}

/// The statements of a named function, method or closure body.
fn body_statements<'t, 'a>(node: &'t Node<'a>) -> Option<&'t [Node<'a>]> {
    match node {
        Node::StmtFunction(function) => Some(function.stmts.as_deref().unwrap_or_default()),
        Node::ExprClosure(closure) => Some(closure.stmts.as_deref().unwrap_or_default()),
        Node::StmtClassMethod(method) => match &method.stmt {
            Some(Node::StmtStmtList(body)) => Some(body.stmts.as_deref().unwrap_or_default()),
            _ => None,
        },
        _ => None,
    }
}

/// The variable name a `$name = 0;` statement assigns.
fn zero_assignment<'a>(statement: &Node<'a>) -> Option<&'a str> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let Some(Node::ExprAssign(assign)) = &expression.expr else {
        return None;
    };
    let Some(Node::ScalarLnumber(number)) = &assign.expr else {
        return None;
    };
    if text(number.value) != "0" {
        return None;
    }
    let Some(Node::ExprVariable(variable)) = &assign.var else {
        return None;
    };
    identifier_name(variable.name.as_ref())
}

/// The one variable of the given name the statements mention, without looking into nested functions
/// or classes, which have scopes of their own.
fn single_read(statements: &[Node<'_>], name: &str) -> Option<usize> {
    let mut found = std::vec::Vec::new();
    for statement in statements {
        nodewalk::inspect(statement, &mut |node| match node {
            Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => false,
            Node::ExprVariable(variable) => {
                if identifier_name(variable.name.as_ref()) == Some(name) {
                    found.push(std::ptr::from_ref(node.attributes()) as usize);
                }
                true
            }
            _ => true,
        });
    }
    match found.as_slice() {
        [read] => Some(*read),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::reads;
    use crate::testing::with_root;

    fn check(source: &str, expected: usize) {
        with_root(source, |_, root| assert_eq!(reads(root).len(), expected, "{source}"));
    }

    #[test]
    fn finds_the_read_in_a_method() {
        check(
            "<?php class Some { public function run() { $offset = 0; return $offset; } }",
            1,
        );
    }

    #[test]
    fn finds_the_read_in_a_closure() {
        check("<?php $run = function () { $offset = 0; return $offset; };", 1);
    }

    #[test]
    fn skips_a_variable_read_twice() {
        check("<?php function run() { $offset = 0; return $offset + $offset; }", 0);
    }

    #[test]
    fn skips_a_variable_taken_by_reference() {
        check(
            "<?php function run() { $offset = 0; $alias = &$offset; return $offset; }",
            0,
        );
    }

    #[test]
    fn skips_a_variable_set_to_another_value() {
        check("<?php function run() { $offset = '0'; return $offset; }", 0);
    }

    #[test]
    fn skips_a_variable_variable_scope() {
        check(
            "<?php function run($name) { $offset = 0; $$name = 1; return $offset; }",
            0,
        );
    }
}
