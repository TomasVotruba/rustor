//! Names function calls the way Rector's node name resolver does: the target
//! of a `use function` import, otherwise the name as written.

use php_parser::ast::{ExprFunctionCall, Node};
use php_parser::visitor::nsresolver::resolved_name;

use super::nodeutil::text;
use super::nodewalk::inspect;

/// Hands visit every function call with a literal name, along with that name;
/// a call through a variable or closure has none and is left out.
pub fn calls<'t, 'a>(root: &'t Node<'a>, visit: &mut dyn FnMut(&'t ExprFunctionCall<'a>, String)) {
    let Node::Root(root_node) = root else {
        return;
    };
    let mut inspect_in = |node: &'t Node<'a>, namespace: &str| {
        inspect(node, &mut |child| {
            if let Node::ExprFunctionCall(call) = child
                && let Some(function) = call.function.as_ref()
                && let Some(name) = call_name(function, namespace)
            {
                visit(call, name);
            }
            true
        });
    };

    let mut namespace = String::new();
    for statement in root_node.stmts.iter().flatten() {
        let Node::StmtNamespace(namespace_node) = statement else {
            inspect_in(statement, &namespace);
            continue;
        };
        namespace = namespace_node.name.as_ref().map(join_parts).unwrap_or_default();
        for child in namespace_node.stmts.iter().flatten() {
            inspect_in(child, &namespace);
        }
    }
}

fn call_name(name_node: &Node<'_>, namespace: &str) -> Option<String> {
    let written = join_parts(name_node);
    match name_node {
        Node::NameFullyQualified(_) => (!written.is_empty()).then_some(written),
        Node::NameRelative(_) => resolved_name(name_node).map(str::to_string),
        Node::Name(_) => {
            // the namespace resolver falls back to the current namespace, which
            // Rector leaves to the runtime; any other resolution is an import
            let fallback = if namespace.is_empty() {
                written.clone()
            } else {
                format!("{namespace}\\{written}")
            };
            if let Some(resolved) = resolved_name(name_node)
                && !resolved.eq_ignore_ascii_case(&fallback)
            {
                return Some(resolved.to_string());
            }
            (!written.is_empty()).then_some(written)
        }
        _ => None,
    }
}

fn join_parts(name_node: &Node<'_>) -> String {
    let parts = match name_node {
        Node::Name(name) => name.parts.as_deref(),
        Node::NameFullyQualified(name) => name.parts.as_deref(),
        Node::NameRelative(name) => name.parts.as_deref(),
        _ => None,
    };
    let mut values = Vec::new();
    for part in parts.unwrap_or_default() {
        let Node::NamePart(name_part) = part else {
            return String::new();
        };
        values.push(text(name_part.value));
    }
    values.join("\\")
}
