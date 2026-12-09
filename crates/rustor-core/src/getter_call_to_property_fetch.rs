//! Rewrites a call to a trivial local getter, `$this->getName()`, into a
//! direct property fetch, `$this->name`, whenever the getter's whole body is a
//! single `return $this->name;` and no subclass can override it: the getter is
//! private, or its class is final or anonymous.

use std::collections::HashMap;

use php_parser::ast::{Arena, ExprPropertyFetch, IntoNode, Node, StmtClass, StmtClassMethod};
use php_parser::token::TokenId;
use php_parser::visitor::walk_mut::{for_each_child_mut, walk_mut};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::localcallee::is_this;
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier, identifier_name, text};

/// Replaces trivial getter calls with the property they return.
pub struct GetterCallToPropertyFetch;

impl Rule for GetterCallToPropertyFetch {
    fn name(&self) -> &'static str {
        "getter-call-to-property-fetch"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        walk_mut(root, &mut |node| {
            if let Node::StmtClass(class) = node {
                changed |= rewrite_members(context.arena, class);
            }
        });
        changed
    }
}

/// Whether no subclass can exist: the class is final, or anonymous.
fn is_unextendable(class: &StmtClass<'_>) -> bool {
    class.name.is_none()
        || class.modifiers.iter().flatten().any(|modifier| {
            matches!(modifier, Node::Identifier(identifier) if text(identifier.value).eq_ignore_ascii_case("final"))
        })
}

/// Maps the class's trivial getters to their property, then replaces the
/// calls inside its methods.
fn rewrite_members<'a>(arena: &'a Arena, class: &mut StmtClass<'a>) -> bool {
    let unextendable = is_unextendable(class);
    let mut property_by_getter: HashMap<String, String> = HashMap::new();
    for member in class.stmts.iter().flatten() {
        let Node::StmtClassMethod(method) = member else {
            continue;
        };
        // an overridable getter may be replaced by a subclass, whose result
        // the property fetch would bypass
        if !unextendable && !has_modifier(method, "private") {
            continue;
        }
        let Some(method_name) = identifier_name(method.name.as_ref()) else {
            continue;
        };
        let Some(property_name) = single_return_property_name(method) else {
            continue;
        };
        property_by_getter.insert(method_name.to_string(), property_name.to_string());
    }
    if property_by_getter.is_empty() {
        return false;
    }
    let mut changed = false;
    for member in class.stmts.iter_mut().flatten() {
        if let Node::StmtClassMethod(method) = member
            && let Some(body) = method.stmt.as_mut()
        {
            changed |= replace_getter_calls(arena, body, &property_by_getter);
        }
    }
    changed
}

/// The property a method returns when its whole body is a single
/// `return $this->property;`.
fn single_return_property_name<'a>(method: &StmtClassMethod<'a>) -> Option<&'a str> {
    let Some(Node::StmtStmtList(body)) = &method.stmt else {
        return None;
    };
    let [Node::StmtReturn(return_statement)] = body.stmts.as_deref().unwrap_or_default() else {
        return None;
    };
    let Some(Node::ExprPropertyFetch(fetch)) = &return_statement.expr else {
        return None;
    };
    if !is_this(fetch.var.as_ref()) {
        return None;
    }
    identifier_name(fetch.prop.as_ref())
}

/// Swaps every eligible getter call under node for its property fetch,
/// stopping at a nested class, whose `$this` is a different object.
fn replace_getter_calls<'a>(
    arena: &'a Arena,
    node: &mut Node<'a>,
    property_by_getter: &HashMap<String, String>,
) -> bool {
    if matches!(node, Node::StmtClass(_)) {
        return false;
    }
    let mut changed = false;
    for_each_child_mut(node, &mut |child| {
        if let Some(property_name) = getter_property(child, property_by_getter)
            && let Node::ExprMethodCall(call) = child
        {
            let fetch = ExprPropertyFetch {
                var: call.var.take(),
                object_operator_tkn: call.object_operator_tkn,
                prop: Some(identifier(arena, TokenId::T_STRING, property_name)),
                ..Default::default()
            }
            .node(arena);
            *child = fetch;
            changed = true;
        }
        changed |= replace_getter_calls(arena, child, property_by_getter);
    });
    changed
}

/// The property a no-argument `$this->getter()` call collapses to.
fn getter_property<'m>(node: &Node<'_>, property_by_getter: &'m HashMap<String, String>) -> Option<&'m str> {
    let Node::ExprMethodCall(call) = node else {
        return None;
    };
    if call.args.as_ref().is_some_and(|arguments| !arguments.is_empty()) || !is_this(call.var.as_ref()) {
        return None;
    }
    property_by_getter
        .get(identifier_name(call.method.as_ref())?)
        .map(String::as_str)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn replaces_a_trivial_getter_call_in_a_return() {
        assert_rule(
            &GetterCallToPropertyFetch,
            "<?php\nfinal class Repository\n{\n    public function getItem()\n    {\n        return $this->item;\n    }\n\n    public function run()\n    {\n        return $this->getItem();\n    }\n}",
            "<?php\nfinal class Repository\n{\n    public function getItem()\n    {\n        return $this->item;\n    }\n\n    public function run()\n    {\n        return $this->item;\n    }\n}",
        );
    }

    #[test]
    fn reads_the_property_name_from_the_return_not_the_method_name() {
        assert_rule(
            &GetterCallToPropertyFetch,
            "<?php\nfinal class Repository\n{\n    public function getItem()\n    {\n        return $this->row;\n    }\n\n    public function run()\n    {\n        return $this->getItem();\n    }\n}",
            "<?php\nfinal class Repository\n{\n    public function getItem()\n    {\n        return $this->row;\n    }\n\n    public function run()\n    {\n        return $this->row;\n    }\n}",
        );
    }

    #[test]
    fn replaces_a_getter_call_nested_inside_an_expression() {
        assert_rule(
            &GetterCallToPropertyFetch,
            "<?php\nfinal class Repository\n{\n    public function getName()\n    {\n        return $this->name;\n    }\n\n    public function run()\n    {\n        $value = strtoupper($this->getName());\n    }\n}",
            "<?php\nfinal class Repository\n{\n    public function getName()\n    {\n        return $this->name;\n    }\n\n    public function run()\n    {\n        $value = strtoupper($this->name);\n    }\n}",
        );
    }

    #[test]
    fn leaves_a_getter_with_more_than_one_statement_untouched() {
        let source = "<?php\nfinal class Repository\n{\n    public function getItem()\n    {\n        $this->load();\n        return $this->item;\n    }\n\n    public function run()\n    {\n        return $this->getItem();\n    }\n}";
        assert_rule(&GetterCallToPropertyFetch, source, source);
    }

    #[test]
    fn leaves_a_getter_that_returns_something_other_than_a_property_untouched() {
        let source = "<?php\nfinal class Repository\n{\n    public function getItem()\n    {\n        return $this->buildItem();\n    }\n\n    public function run()\n    {\n        return $this->getItem();\n    }\n}";
        assert_rule(&GetterCallToPropertyFetch, source, source);
    }

    #[test]
    fn leaves_a_call_carrying_arguments_untouched() {
        let source = "<?php\nfinal class Repository\n{\n    public function getItem()\n    {\n        return $this->item;\n    }\n\n    public function run()\n    {\n        return $this->getItem($extra);\n    }\n}";
        assert_rule(&GetterCallToPropertyFetch, source, source);
    }

    #[test]
    fn leaves_a_call_on_another_object_untouched() {
        let source = "<?php\nfinal class Repository\n{\n    public function getItem()\n    {\n        return $this->item;\n    }\n\n    public function run($other)\n    {\n        return $other->getItem();\n    }\n}";
        assert_rule(&GetterCallToPropertyFetch, source, source);
    }

    #[test]
    fn does_not_cross_the_this_boundary_of_a_nested_anonymous_class() {
        assert_rule(
            &GetterCallToPropertyFetch,
            "<?php\nfinal class Repository\n{\n    public function getItem()\n    {\n        return $this->item;\n    }\n\n    public function run()\n    {\n        return new class {\n            public function getItem()\n            {\n                return $this->other;\n            }\n\n            public function fetch()\n            {\n                return $this->getItem();\n            }\n        };\n    }\n}",
            "<?php\nfinal class Repository\n{\n    public function getItem()\n    {\n        return $this->item;\n    }\n\n    public function run()\n    {\n        return new class {\n            public function getItem()\n            {\n                return $this->other;\n            }\n\n            public function fetch()\n            {\n                return $this->other;\n            }\n        };\n    }\n}",
        );
    }

    #[test]
    fn leaves_a_public_getter_of_a_non_final_class_untouched_a_subclass_may_override_it() {
        let source = "<?php\nclass Repository\n{\n    public function getItem()\n    {\n        return $this->item;\n    }\n\n    public function run()\n    {\n        return $this->getItem();\n    }\n}\n\nclass CachedRepository extends Repository\n{\n    public function getItem()\n    {\n        return 'cached';\n    }\n}";
        assert_rule(&GetterCallToPropertyFetch, source, source);
    }

    #[test]
    fn leaves_a_protected_getter_of_a_non_final_class_untouched() {
        let source = "<?php\nclass Repository\n{\n    protected function getItem()\n    {\n        return $this->item;\n    }\n\n    public function run()\n    {\n        return $this->getItem();\n    }\n}";
        assert_rule(&GetterCallToPropertyFetch, source, source);
    }

    #[test]
    fn replaces_a_private_getter_call_in_a_non_final_class() {
        assert_rule(
            &GetterCallToPropertyFetch,
            "<?php\nclass Repository\n{\n    private function getItem()\n    {\n        return $this->item;\n    }\n\n    public function run()\n    {\n        return $this->getItem();\n    }\n}",
            "<?php\nclass Repository\n{\n    private function getItem()\n    {\n        return $this->item;\n    }\n\n    public function run()\n    {\n        return $this->item;\n    }\n}",
        );
    }
}
