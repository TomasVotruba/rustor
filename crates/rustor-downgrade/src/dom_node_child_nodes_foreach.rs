//! Guards `foreach ($node->childNodes ...)` on a DOMNode with `?? []`: before
//! PHP 8.0 the property may be null.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{ExprArray, ExprBinaryCoalesce, IntoNode, Node};
use php_parser::token::TokenId;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::node_id;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::scope;
use rustor_base::rule::internal::tokens::{char_token, token, whitespace, with_trivia};
use rustor_base::rule::internal::types::Types;

/// DOMNode and its built-in subclasses, which the registry does not know.
const DOM_NODE_CLASSES: [&str; 14] = [
    "DOMNode",
    "DOMAttr",
    "DOMCharacterData",
    "DOMCdataSection",
    "DOMComment",
    "DOMDocument",
    "DOMDocumentFragment",
    "DOMDocumentType",
    "DOMElement",
    "DOMEntity",
    "DOMEntityReference",
    "DOMNotation",
    "DOMProcessingInstruction",
    "DOMText",
];

/// Coalesces a DOMNode's childNodes iterated by foreach to an empty array.
#[derive(Default)]
pub struct DomNodeChildNodesForeach {
    class_registry: Option<Arc<Registry>>,
}

impl DomNodeChildNodesForeach {
    /// Resolves DOMNode subclasses declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        DomNodeChildNodesForeach {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for DomNodeChildNodesForeach {
    fn name(&self) -> &'static str {
        "downgrade-dom-node-child-nodes-foreach"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["childnodes"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut guarded = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let resolver = context.object_types(tree, self.class_registry.as_deref());
            scope::walk(tree, &mut |node, scope| {
                let Node::StmtForeach(foreach) = node else {
                    return;
                };
                let Some(Node::ExprPropertyFetch(fetch)) = foreach.expr.as_ref() else {
                    return;
                };
                if identifier_name(fetch.prop.as_ref()) != Some("childNodes") {
                    return;
                }
                let Some(types) = fetch.var.as_ref().and_then(|var| resolver.object_types(var, scope)) else {
                    return;
                };
                if all_dom_nodes(&resolver, &types) {
                    guarded.insert(node_id(node));
                }
            });
        }
        if guarded.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if !guarded.contains(&node_id(node)) {
                return true;
            }
            let Node::StmtForeach(foreach) = node else {
                return true;
            };
            changed = true;
            let fetch = foreach.expr.take();
            foreach.expr = Some(
                ExprBinaryCoalesce {
                    left: fetch,
                    op_tkn: Some(with_trivia(
                        arena,
                        token(arena, TokenId::T_COALESCE, "??"),
                        whitespace(arena, " "),
                    )),
                    right: Some(
                        ExprArray {
                            open_bracket_tkn: Some(with_trivia(arena, char_token(arena, b'['), whitespace(arena, " "))),
                            close_bracket_tkn: Some(char_token(arena, b']')),
                            ..Default::default()
                        }
                        .node(arena),
                    ),
                    ..Default::default()
                }
                .node(arena),
            );
            true
        });
        changed
    }
}

fn all_dom_nodes(resolver: &Types<'_>, types: &[String]) -> bool {
    !types.is_empty()
        && types.iter().all(|name| {
            DOM_NODE_CLASSES
                .iter()
                .any(|dom_node_class| resolver.is_subtype(name, dom_node_class))
        })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::version::Version;

    use super::DomNodeChildNodesForeach;
    use rustor_base::classresolver::Registry;
    use rustor_base::testing::{assert_rule_as, with_root};

    fn check(source: &str, expected: &str) {
        let mut registry = Registry::new();
        with_root(source, |_, root| registry.collect(root));
        assert_rule_as(
            &DomNodeChildNodesForeach::with_registry(Arc::new(registry)),
            Version::new(8, 0),
            source,
            expected,
        );
    }

    #[test]
    fn coalesces_child_nodes_of_a_dom_node_parameter() {
        check(
            "<?php\nfunction run(\\DOMNode $node)\n{\n    foreach ($node->childNodes as $childNode) {\n        echo $childNode->nodeValue;\n    }\n}",
            "<?php\nfunction run(\\DOMNode $node)\n{\n    foreach ($node->childNodes ?? [] as $childNode) {\n        echo $childNode->nodeValue;\n    }\n}",
        );
    }

    #[test]
    fn coalesces_child_nodes_of_a_dom_element_and_a_dom_node_subclass() {
        check(
            "<?php\nclass MyNode extends \\DOMElement {}\nfunction run(\\DOMElement $element, MyNode $node)\n{\n    foreach ($element->childNodes as $childNode) {}\n    foreach ($node->childNodes as $childNode) {}\n}",
            "<?php\nclass MyNode extends \\DOMElement {}\nfunction run(\\DOMElement $element, MyNode $node)\n{\n    foreach ($element->childNodes ?? [] as $childNode) {}\n    foreach ($node->childNodes ?? [] as $childNode) {}\n}",
        );
    }

    #[test]
    fn keeps_an_already_coalesced_foreach_and_other_properties() {
        check(
            "<?php\nfunction run(\\DOMNode $node)\n{\n    foreach ($node->childNodes ?? [] as $childNode) {}\n    foreach ($node->attributes as $attribute) {}\n}",
            "<?php\nfunction run(\\DOMNode $node)\n{\n    foreach ($node->childNodes ?? [] as $childNode) {}\n    foreach ($node->attributes as $attribute) {}\n}",
        );
    }

    #[test]
    fn keeps_objects_that_are_no_dom_node_or_unknown() {
        check(
            "<?php\nfunction run(SomeChildAware $aware, $unknown)\n{\n    foreach ($aware->childNodes as $childNode) {}\n    foreach ($unknown->childNodes as $childNode) {}\n}",
            "<?php\nfunction run(SomeChildAware $aware, $unknown)\n{\n    foreach ($aware->childNodes as $childNode) {}\n    foreach ($unknown->childNodes as $childNode) {}\n}",
        );
    }
}
