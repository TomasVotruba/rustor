//! Drops calls on a Doctrine ORM Configuration that no longer do anything.

use std::collections::HashSet;

use php_parser::ast::Node;

use super::{CONFIGURATION_CLASS, arguments, is_instance, is_method, node_address};
use crate::classresolver::Registry;
use crate::rector::FileContext;
use crate::rule::internal::nodewalk::{remove_statements, rewrite_statements};
use crate::rule::internal::scope;
use crate::rule::internal::sideeffect::pure;

/// Drops each statement that only calls one of methods on a proven ORM
/// Configuration. A chained receiver, a used result or an argument that may
/// run code keeps the call.
pub fn remove_configuration_calls<'a>(
    context: &FileContext<'a>,
    root: &mut Node<'a>,
    class_registry: Option<&Registry>,
    methods: &[&str],
) {
    let mut removed = HashSet::new();
    {
        let tree: &Node<'a> = root;
        let resolver = context.object_types(tree, class_registry);
        scope::walk(tree, &mut |node, scope| {
            let Node::StmtExpression(statement) = node else {
                return;
            };
            let Some(Node::ExprMethodCall(call)) = &statement.expr else {
                return;
            };
            if !is_method(call, methods) || matches!(call.var, Some(Node::ExprMethodCall(_))) {
                return;
            }
            let Some(arguments) = arguments(call.args.as_deref()) else {
                return;
            };
            if !arguments.iter().all(|argument| pure(argument.expr.as_ref())) {
                return;
            }
            if call
                .var
                .as_ref()
                .is_some_and(|expr| is_instance(&resolver, expr, scope, CONFIGURATION_CLASS))
            {
                removed.insert(node_address(node));
            }
        });
    }
    if removed.is_empty() {
        return;
    }
    rewrite_statements(root, &mut |statements| {
        remove_statements(context.arena, statements, &mut |statement| {
            removed.contains(&node_address(statement))
        });
    });
}
