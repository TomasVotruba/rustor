//! Answers whether a function body may reach its local variables by a name
//! the parser cannot see, and how often it names one.

use php_parser::ast::Node;
use php_parser::visitor::walk::walk;

use super::funccall::single_name_part;
use super::nodeutil::{identifier_name, text};
use super::nodewalk::inspect;

/// Functions that read or write local variables by a runtime name.
const SCOPE_FUNCTIONS: &[&str] = &["compact", "extract", "get_defined_vars", "parse_str"];

/// Whether a subtree may touch a local variable without naming it: a
/// variable-variable, `compact()`, `extract()`, `get_defined_vars()`,
/// `parse_str()`, `eval` or an include.
pub fn has_hidden_access(node: &Node<'_>) -> bool {
    let mut found = false;
    walk(node, &mut |node| found |= is_hidden_access(node));
    found
}

/// Like [`has_hidden_access`], without the nested functions, closures and classes, which have their own scope.
pub fn has_hidden_access_in_scope(function: &Node<'_>) -> bool {
    let mut found = false;
    inspect(function, &mut |node| {
        found |= is_hidden_access(node);
        !found && (std::ptr::eq(node, function) || !is_scope(node))
    });
    found
}

fn is_hidden_access(node: &Node<'_>) -> bool {
    match node {
        Node::ExprVariable(variable) => !matches!(variable.name, Some(Node::Identifier(_))),
        Node::ScalarEncapsedStringVar(variable) => !matches!(variable.name, Some(Node::Identifier(_))),
        Node::ExprFunctionCall(call) => single_name_part(call.function.as_ref()).is_some_and(|part| {
            let name = text(part.value);
            // given a result array, `parse_str()` writes no local variable
            let writes_result =
                name.eq_ignore_ascii_case("parse_str") && call.args.as_ref().is_some_and(|args| args.len() > 1);
            !writes_result
                && SCOPE_FUNCTIONS
                    .iter()
                    .any(|function| name.eq_ignore_ascii_case(function))
        }),
        Node::ExprEval(_)
        | Node::ExprInclude(_)
        | Node::ExprIncludeOnce(_)
        | Node::ExprRequire(_)
        | Node::ExprRequireOnce(_) => true,
        _ => false,
    }
}

/// Whether the node has local variables of its own, or declares members that do.
pub fn is_scope(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::ExprClosure(_)
            | Node::ExprArrowFunction(_)
            | Node::StmtFunction(_)
            | Node::StmtClassMethod(_)
            | Node::StmtClass(_)
            | Node::StmtInterface(_)
            | Node::StmtTrait(_)
            | Node::StmtEnum(_)
    )
}

/// Counts the variables of the given name, `$` included, a subtree mentions,
/// nested closures and string interpolation among them.
pub fn count_variable(node: &Node<'_>, name: &str) -> usize {
    let mut count = 0;
    walk(node, &mut |node| match node {
        Node::ExprVariable(variable) if identifier_name(variable.name.as_ref()) == Some(name) => count += 1,
        // a `"${name}"` interpolation, named without the dollar
        Node::ScalarEncapsedStringVar(variable)
            if identifier_name(variable.name.as_ref()).is_some_and(|own| name.strip_prefix('$') == Some(own)) =>
        {
            count += 1
        }
        _ => {}
    });
    count
}
