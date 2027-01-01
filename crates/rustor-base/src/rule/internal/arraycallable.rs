//! Turns an `[$object, 'method']` array callable into the `$object->method` call it names, as Rector's
//! ArrayCallableToMethodCallFactory does: exactly two items, the second a string literal and the first a variable or
//! property fetch known to hold an object of one class.

use crate::rule::internal::scope::{self, Scope};
use crate::rule::internal::types::Types;
use std::collections::HashMap;

use php_parser::ast::{Node, StmtClassMethod};

use super::nodeutil::{identifier_name, node_id, text};
use super::phpstring;
use super::privatize::has_modifier;

/// Answers the class of an array callable's object within one file.
pub struct Resolver<'o, 'r> {
    object_types: &'o Types<'r>,
    /// Per class-like address and property name, the single class every assignment to an untyped `$this->name`
    /// stores, or "" when unknown.
    property_classes: HashMap<usize, HashMap<String, String>>,
}

impl<'o, 'r> Resolver<'o, 'r> {
    /// Reads the assignments of root's untyped properties.
    pub fn new(root: &Node<'_>, object_types: &'o Types<'r>) -> Self {
        let mut property_classes: HashMap<usize, HashMap<String, String>> = HashMap::new();
        scope::walk(root, &mut |node, scope| {
            let Node::ExprAssign(assign) = node else {
                return;
            };
            let Some(class_like) = scope.class_like else {
                return;
            };
            let Some(name) = assign.var.as_ref().and_then(this_property_name) else {
                return;
            };
            let classes = property_classes.entry(node_id(class_like)).or_default();
            let mut class_name = String::new();
            if let Some(names) = assign
                .expr
                .as_ref()
                .and_then(|expr| object_types.object_types(expr, scope))
                && names.len() == 1
            {
                class_name = names[0].clone();
            }
            if let Some(previous) = classes.get(name)
                && !previous.eq_ignore_ascii_case(&class_name)
            {
                class_name = String::new();
            }
            classes.insert(name.to_string(), class_name);
        });
        Resolver {
            object_types,
            property_classes,
        }
    }

    /// The object and method name an array callable names, or none when it is not one Rector turns into a method
    /// call.
    pub fn method_call<'n, 'a>(&self, expr: &'n Node<'a>, scope: &Scope<'_, '_>) -> Option<(&'n Node<'a>, String)> {
        let Node::ExprArray(array) = expr else {
            return None;
        };
        let [Node::ExprArrayItem(first), Node::ExprArrayItem(second)] = array.items.as_deref()? else {
            return None;
        };
        if first.ellipsis_tkn.is_some() || second.ellipsis_tkn.is_some() {
            return None;
        }
        let (object, Some(Node::ScalarString(literal))) = (first.val.as_ref()?, second.val.as_ref()) else {
            return None;
        };
        if literal.minus_tkn.is_some() {
            return None;
        }
        let (method_name, _) = phpstring::decode(literal.value.unwrap_or_default())?;
        let method_name = String::from_utf8(method_name).ok()?;
        if !is_label(&method_name) {
            return None;
        }

        if !matches!(object, Node::ExprVariable(_) | Node::ExprPropertyFetch(_)) {
            return None;
        }
        // a static method has no `$this` to call on
        if let Some(Node::StmtClassMethod(method)) = scope.function
            && is_static(method)
            && uses_this(object)
        {
            return None;
        }
        if !self.has_class(object, scope) {
            return None;
        }
        Some((object, method_name))
    }

    /// Whether an object expression is known to be an instance of a single class.
    fn has_class(&self, expr: &Node<'_>, scope: &Scope<'_, '_>) -> bool {
        if let Some(names) = self.object_types.object_types(expr, scope) {
            return names.len() == 1;
        }
        let Some(name) = this_property_name(expr) else {
            return false;
        };
        scope
            .class_like
            .and_then(|class_like| self.property_classes.get(&node_id(class_like)))
            .and_then(|classes| classes.get(name))
            .is_some_and(|class_name| !class_name.is_empty())
    }
}

/// Whether a string is a valid PHP name of a function, method or class.
pub fn is_label(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(|character: char| character.is_ascii_digit())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte >= 0x80)
}

fn is_static(method: &StmtClassMethod<'_>) -> bool {
    has_modifier(method.modifiers.as_deref(), "static")
}

/// Whether an object expression is `$this` or a property of it.
fn uses_this(expr: &Node<'_>) -> bool {
    let expr = match expr {
        Node::ExprPropertyFetch(fetch) => fetch.var.as_ref(),
        _ => Some(expr),
    };
    matches!(expr, Some(Node::ExprVariable(variable)) if identifier_name(variable.name.as_ref()) == Some("$this"))
}

/// The name of a `$this->name` fetch.
fn this_property_name<'a>(expr: &Node<'a>) -> Option<&'a str> {
    let Node::ExprPropertyFetch(fetch) = expr else {
        return None;
    };
    let Some(Node::ExprVariable(receiver)) = fetch.var.as_ref() else {
        return None;
    };
    if identifier_name(receiver.name.as_ref()) != Some("$this") {
        return None;
    }
    match fetch.prop.as_ref() {
        Some(Node::Identifier(identifier)) => Some(text(identifier.value)),
        _ => None,
    }
}
