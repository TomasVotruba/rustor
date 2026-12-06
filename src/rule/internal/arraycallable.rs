//! Turns an `[$object, 'method']` array callable into the `$object->method` call it names, as Rector's
//! ArrayCallableToMethodCallFactory does: exactly two items, the second a string literal and the first a variable or
//! property fetch known to hold an object of one class.

use std::collections::HashMap;

use php_parser::ast::{Node, StmtClassMethod};

use super::nodeutil::{identifier_name, text};
use super::objecttype::{self, Scope};
use super::phpstring;
use super::privatize::has_modifier;

/// Answers the class of an array callable's object within one file.
pub struct Resolver<'o, 't, 'a, 'r> {
    object_types: &'o objecttype::Resolver<'t, 'a, 'r>,
    /// Per class-like address and property name, the single class every assignment to an untyped `$this->name`
    /// stores, or "" when unknown.
    property_classes: HashMap<usize, HashMap<String, String>>,
}

impl<'o, 't, 'a, 'r> Resolver<'o, 't, 'a, 'r> {
    /// Reads the assignments of root's untyped properties.
    pub fn new(root: &'t Node<'a>, object_types: &'o objecttype::Resolver<'t, 'a, 'r>) -> Self {
        let mut property_classes: HashMap<usize, HashMap<String, String>> = HashMap::new();
        objecttype::walk(root, &mut |node, scope| {
            let Node::ExprAssign(assign) = node else {
                return;
            };
            let Some(class_like) = scope.class_like else {
                return;
            };
            let Some(name) = assign.var.as_ref().and_then(this_property_name) else {
                return;
            };
            let classes = property_classes.entry(address(class_like)).or_default();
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
    pub fn method_call<'n>(&self, expr: &'n Node<'a>, scope: &Scope<'t, 'a>) -> Option<(&'n Node<'a>, String)> {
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
        if method_name.is_empty() {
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
    fn has_class(&self, expr: &Node<'a>, scope: &Scope<'t, 'a>) -> bool {
        if let Some(names) = self.object_types.object_types(expr, scope) {
            return names.len() == 1;
        }
        let Some(name) = this_property_name(expr) else {
            return false;
        };
        scope
            .class_like
            .and_then(|class_like| self.property_classes.get(&address(class_like)))
            .and_then(|classes| classes.get(name))
            .is_some_and(|class_name| !class_name.is_empty())
    }
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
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
