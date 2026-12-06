//! Finds the variables passed to a function that provably still hold the literal (or new object) they were
//! assigned, so a rule can read such an argument like the value itself.

use std::collections::HashMap;

use php_parser::ast::{ExprVariable, Node};

use super::funccall;
use super::nodeutil::identifier_name;
use super::nodewalk::inspect;
use super::variablescope::{count_variable, has_hidden_access};

/// The call and the argument position a variable is read in.
struct CallShape<'s> {
    function: &'s str,
    argument_count: usize,
    argument_index: usize,
}

/// The key [`arguments`] maps a variable by.
pub fn address(variable: &ExprVariable<'_>) -> usize {
    std::ptr::from_ref(variable) as usize
}

/// Maps each variable, by [`address`], passed as the argument at argument_index of a call to the named
/// global function taking argument_count arguments to the value it holds. The variable is assigned a value
/// accept approves - a literal, or a `new` - as a `$name = <value>;` statement straight in its scope,
/// neither a parameter nor closure `use` nor mentioned in a statement before it, and read as the argument
/// of such calls in the statements after it up to the first one that mentions it any other way - a
/// reassignment, reference, `global` or closure `use`. A scope with hidden access such as `compact()` or
/// `$$name` is skipped.
///
/// Any function the file scope calls may write a file-level variable through `global`, so there every
/// statement after the assignment up to the last read has to make no call but the function's own.
pub fn arguments<'t, 'a>(
    root: &'t Node<'a>,
    function: &str,
    argument_count: usize,
    argument_index: usize,
    accept: &dyn Fn(&Node<'_>) -> bool,
) -> HashMap<usize, &'t Node<'a>> {
    let call = CallShape {
        function,
        argument_count,
        argument_index,
    };
    let mut known = HashMap::new();
    inspect(root, &mut |node| {
        match node {
            Node::Root(file) => {
                let statements = top_level_statements(file.stmts.as_deref().unwrap_or_default());
                collect(node, &statements, &call, accept, true, &mut known);
            }
            Node::StmtFunction(function) => {
                let statements: Vec<_> = function.stmts.iter().flatten().collect();
                collect(node, &statements, &call, accept, false, &mut known);
            }
            Node::StmtClassMethod(method) => {
                if let Some(Node::StmtStmtList(list)) = &method.stmt {
                    let statements: Vec<_> = list.stmts.iter().flatten().collect();
                    collect(node, &statements, &call, accept, false, &mut known);
                }
            }
            Node::ExprClosure(closure) => {
                let statements: Vec<_> = closure.stmts.iter().flatten().collect();
                collect(node, &statements, &call, accept, false, &mut known);
            }
            _ => {}
        }
        true
    });
    known
}

/// Flattens braced namespaces, which share the file's scope.
fn top_level_statements<'t, 'a>(statements: &'t [Node<'a>]) -> Vec<&'t Node<'a>> {
    let mut flattened = Vec::new();
    for statement in statements {
        if let Node::StmtNamespace(namespace) = statement
            && let Some(inner) = &namespace.stmts
        {
            flattened.extend(inner.iter());
            continue;
        }
        flattened.push(statement);
    }
    flattened
}

fn collect<'t, 'a>(
    scope: &Node<'_>,
    statements: &[&'t Node<'a>],
    call: &CallShape<'_>,
    accept: &dyn Fn(&Node<'_>) -> bool,
    file_scope: bool,
    known: &mut HashMap<usize, &'t Node<'a>>,
) {
    // the whole-scope checks run only once a candidate assignment turns up
    let mut scope_checked = false;
    for (index, statement) in statements.iter().enumerate() {
        let Some((name, literal)) = literal_assignment(statement, accept) else {
            continue;
        };
        if !scope_checked {
            if has_hidden_access(scope) || has_goto(scope) {
                return;
            }
            scope_checked = true;
        }

        // a parameter, a closure `use` or a mention before could hold a reference that writes it later
        if mention_count(&statements[..index], name) > 0
            || count_variable(scope, name) != mention_count(statements, name)
        {
            continue;
        }
        let mut reads = Vec::new();
        let mut last_read = index;
        for (later_index, later) in statements.iter().enumerate().skip(index + 1) {
            let statement_reads = argument_reads(later, call, name);
            // past the first other mention the value is no longer known
            if count_variable(later, name) != statement_reads.len() {
                break;
            }
            if !statement_reads.is_empty() {
                reads.extend(statement_reads);
                last_read = later_index;
            }
        }
        if reads.is_empty() {
            continue;
        }
        if file_scope && calls_other_function(&statements[index + 1..last_read + 1], call) {
            continue;
        }
        for variable in reads {
            known.insert(address(variable), literal);
        }
    }
}

/// Matches a `$name = <literal>;` statement whose literal accept approves.
fn literal_assignment<'t, 'a>(
    statement: &'t Node<'a>,
    accept: &dyn Fn(&Node<'_>) -> bool,
) -> Option<(&'a str, &'t Node<'a>)> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let Some(Node::ExprAssign(assign)) = &expression.expr else {
        return None;
    };
    let literal = assign.expr.as_ref()?;
    if !accept(literal) {
        return None;
    }
    let Some(Node::ExprVariable(variable)) = &assign.var else {
        return None;
    };
    Some((identifier_name(variable.name.as_ref())?, literal))
}

/// Whether the node opens a function or class body of its own.
fn is_nested_scope(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::ExprClosure(_)
            | Node::ExprArrowFunction(_)
            | Node::StmtFunction(_)
            | Node::StmtClass(_)
            | Node::StmtInterface(_)
            | Node::StmtTrait(_)
            | Node::StmtEnum(_)
    )
}

/// The variables of the given name a statement passes as the argument of the call, outside nested functions
/// and classes.
fn argument_reads<'t, 'a>(statement: &'t Node<'a>, call: &CallShape<'_>, name: &str) -> Vec<&'t ExprVariable<'a>> {
    let mut reads = Vec::new();
    inspect(statement, &mut |node| {
        if is_nested_scope(node) {
            return false;
        }
        let Some(function_call) = funccall::named(node, call.function, call.argument_count) else {
            return true;
        };
        let argument = function_call
            .args
            .as_deref()
            .and_then(|arguments| arguments.get(call.argument_index));
        if let Some(Node::Argument(argument)) = argument
            && let Some(Node::ExprVariable(variable)) = &argument.expr
            && identifier_name(variable.name.as_ref()) == Some(name)
        {
            reads.push(&**variable);
        }
        true
    });
    reads
}

/// Whether the statements call anything but the function - a function, method, static method, constructor
/// or exit - that could reach the file's variables.
fn calls_other_function(statements: &[&Node<'_>], call: &CallShape<'_>) -> bool {
    let mut found = false;
    for statement in statements {
        inspect(statement, &mut |node| {
            if is_nested_scope(node) {
                return false;
            }
            match node {
                Node::ExprFunctionCall(_) => {
                    if funccall::named(node, call.function, call.argument_count).is_none() {
                        found = true;
                    }
                }
                Node::ExprMethodCall(_)
                | Node::ExprNullsafeMethodCall(_)
                | Node::ExprStaticCall(_)
                | Node::ExprNew(_)
                | Node::ExprExit(_) => found = true,
                _ => {}
            }
            !found
        });
    }
    found
}

fn mention_count(statements: &[&Node<'_>], name: &str) -> usize {
    statements.iter().map(|statement| count_variable(statement, name)).sum()
}

/// Whether the scope holds a goto or label, which could jump around the assignment.
fn has_goto(scope: &Node<'_>) -> bool {
    let mut found = false;
    inspect(scope, &mut |node| {
        if matches!(node, Node::StmtGoto(_) | Node::StmtLabel(_)) {
            found = true;
        }
        !found
    });
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::with_root;

    fn known_arguments(source: &str) -> usize {
        with_root(source, |_, root| {
            let is_integer = |literal: &Node<'_>| matches!(literal, Node::ScalarLnumber(_));
            arguments(root, "chr", 1, 0, &is_integer).len()
        })
    }

    #[test]
    fn finds_a_file_level_read() {
        assert_eq!(known_arguments("<?php $code = 400; echo chr($code);"), 1);
    }

    #[test]
    fn finds_every_read_in_a_method() {
        assert_eq!(
            known_arguments(
                "<?php class Some { public function run() { $code = 400; log(); return chr($code) . chr($code); } }"
            ),
            2
        );
    }

    #[test]
    fn finds_the_read_in_a_closure() {
        assert_eq!(
            known_arguments("<?php $run = function () { $code = 400; return chr($code); };"),
            1
        );
    }

    #[test]
    fn skips_a_literal_accept_rejects() {
        assert_eq!(known_arguments("<?php $code = '400'; echo chr($code);"), 0);
    }

    #[test]
    fn skips_a_variable_read_outside_the_function() {
        assert_eq!(
            known_arguments("<?php function run() { $code = 400; echo $code; return chr($code); }"),
            0
        );
    }

    #[test]
    fn skips_a_variable_assigned_twice() {
        assert_eq!(
            known_arguments("<?php function run() { $code = 400; $code = 500; return chr($code); }"),
            0
        );
    }

    #[test]
    fn finds_the_reads_before_a_later_reassignment() {
        assert_eq!(
            known_arguments("<?php function run() { $code = 400; echo chr($code); $code = '5'; return chr($code); }"),
            1
        );
    }

    #[test]
    fn skips_a_read_after_a_reassignment_in_a_branch() {
        assert_eq!(
            known_arguments(
                "<?php function run($flag) { $code = 400; if ($flag) { $code = 'a'; } return chr($code); }"
            ),
            0
        );
    }

    #[test]
    fn skips_a_variable_referenced_before_the_assignment() {
        assert_eq!(
            known_arguments("<?php function run() { $alias = &$code; $code = 400; $alias = 'a'; return chr($code); }"),
            0
        );
    }

    #[test]
    fn skips_a_by_reference_parameter() {
        assert_eq!(
            known_arguments("<?php function run(&$code) { $code = 400; return chr($code); }"),
            0
        );
    }

    #[test]
    fn skips_a_variable_captured_by_a_closure() {
        assert_eq!(
            known_arguments(
                "<?php function run() { $code = 400; $read = function () use ($code) {}; return chr($code); }"
            ),
            0
        );
    }

    #[test]
    fn skips_a_scope_with_a_goto() {
        assert_eq!(
            known_arguments("<?php function run() { goto end; $code = 400; end: return chr($code); }"),
            0
        );
    }

    #[test]
    fn skips_a_file_level_read_after_a_method_call() {
        assert_eq!(
            known_arguments("<?php $code = 400; $logger->log(); echo chr($code);"),
            0
        );
    }

    #[test]
    fn skips_a_file_level_read_beside_another_call() {
        assert_eq!(known_arguments("<?php $code = 400; echo reset_code() . chr($code);"), 0);
    }
}
