//! Turns getter calls into property fetches.

use crate::rector::FileContext;
use crate::rule::internal::scope;
use std::collections::HashMap;

use php_parser::ast::{ExprPropertyFetch, IntoNode, Node};
use php_parser::token::TokenId;

use crate::classresolver::Registry;
use crate::rule::internal::doctrine::node_address;
use crate::rule::internal::nodeutil::{self, identifier_name};
use crate::rule::internal::nodewalk::replace;

/// The property each getter of a class reads, keyed by fully qualified class name.
pub type PropertyByGetterByClass<'s> = &'s [(&'s str, &'s [(&'s str, &'s str)])];

/// Turns each argument-less `$object->getter()` call into a `$object->property` fetch, when the object is proven an
/// instance of exactly a class of property_by_getter_by_class - a subclass may override the getter - and the class
/// maps the getter to the property.
pub fn getters_to_properties<'a>(
    context: &FileContext<'a>,
    root: &mut Node<'a>,
    registry: Option<&Registry>,
    property_by_getter_by_class: PropertyByGetterByClass<'_>,
) {
    let mut properties: HashMap<usize, String> = HashMap::new();
    {
        let tree: &Node<'a> = root;
        let resolver = context.object_types(tree, registry);
        scope::walk(tree, &mut |node, scope| {
            let Node::ExprMethodCall(call) = node else {
                return;
            };
            if call.args.as_ref().is_some_and(|args| !args.is_empty()) {
                return;
            }
            let Some(getter) = identifier_name(call.method.as_ref()) else {
                return;
            };
            let Some(names) = call
                .var
                .as_ref()
                .and_then(|receiver| resolver.object_types(receiver, scope))
            else {
                return;
            };
            if names.is_empty() {
                return;
            }
            let mut property = "";
            for name in &names {
                let name = name.strip_prefix('\\').unwrap_or(name);
                let mut found = "";
                for (class, property_by_getter) in property_by_getter_by_class {
                    if name.eq_ignore_ascii_case(class) {
                        found = property_by_getter
                            .iter()
                            .find(|(own, _)| *own == getter)
                            .map_or("", |(_, property)| *property);
                    }
                }
                if found.is_empty() || (!property.is_empty() && property != found) {
                    return;
                }
                property = found;
            }
            properties.insert(node_address(node), property.to_string());
        });
    }
    if properties.is_empty() {
        return;
    }
    replace(root, &mut |node| {
        let property = properties.get(&node_address(node))?;
        let Node::ExprMethodCall(call) = node else {
            return None;
        };
        Some(
            ExprPropertyFetch {
                var: call.var.take(),
                object_operator_tkn: call.object_operator_tkn,
                prop: Some(nodeutil::identifier(context.arena, TokenId::T_STRING, property)),
                ..Default::default()
            }
            .node(context.arena),
        )
    });
}
