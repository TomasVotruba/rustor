//! What a local holds beyond its type: the native function names it may be called by, and the items of an type
//! PHPStan reads it as with the callbacks and the values followed, where the native type is unknown.

use std::rc::Rc;

use php_parser::ast::Node;
use php_parser::visitor::nsresolver::resolved_name;

use super::expressions::keep_math;
use super::{Atom, Flow, Items, Type};
use crate::callarg::{is_first_class_callable, positional_arguments};
use crate::funccall::single_name_part;
use crate::nativefunction;
use crate::nodeutil::{identifier_name, node_id, text};
use crate::phpstring;

impl<'a> Flow<'a, '_> {
    /// Notes what a variable was just assigned.
    pub(super) fn hold(&mut self, target: Option<&Node<'a>>, value: Option<&Node<'a>>) {
        let (Some(Node::ExprVariable(variable)), Some(value)) = (target, value) else {
            return;
        };
        let Some(name) = identifier_name(variable.name.as_ref()).filter(|name| self.facts.tracks(name)) else {
            return;
        };
        let names = literal_names(value);
        let closure = self.closure_returns.get(&node_id(value)).cloned();
        // an empty literal holds no items yet, which the item writes add to
        let is_empty = matches!(value, Node::ExprArray(array) if array.items.as_deref().unwrap_or_default().is_empty());
        let empty = Items {
            key: Some(Type::never()),
            value: Some(Type::never()),
        };
        let documented = self
            .documented_value(value)
            .filter(|documented| self.types.get(&node_id(value)) != Some(documented))
            .or_else(|| is_empty.then(|| Atom::Array(Some(Rc::new(empty))).into()));
        if let Some(env) = &mut self.env {
            env.values.insert(name, node_id(value));
            if let Some(closure) = closure {
                env.closures.insert(name, closure);
            }
            if let Some(names) = names {
                env.names.insert(name, names);
            }
            if let Some(documented) = documented {
                env.documented.insert(name, documented);
            }
        }
    }

    /// What a call of a variable returns: what the closure it holds returns, or when every function name it may hold
    /// is a native one returning the same, that.
    pub(super) fn held_name_call(&self, function: Option<&Node<'a>>) -> Option<Type> {
        let Some(Node::ExprVariable(variable)) = function else {
            return None;
        };
        let name = identifier_name(variable.name.as_ref())?;
        if let Some(returned) = self.env.as_ref()?.closures.get(name) {
            return Some(returned.clone());
        }
        let names = self.env.as_ref()?.names.get(name)?;
        let mut returned = names.iter().map(|name| {
            if self.before_php80 && nativefunction::return_changed_in_php80(name) {
                return None;
            }
            nativefunction::named_return_type(name)
        });
        let first = returned.next()??;
        returned.all(|other| other == Some(first)).then(|| Type::parse(first))?
    }

    /// The classes `new` makes of a class name the expression gives: a literal, or a variable each path assigned one.
    pub(super) fn named_classes(&self, class: &Node<'a>) -> Option<Type> {
        let names = match class {
            Node::ExprVariable(variable) => self
                .env
                .as_ref()?
                .names
                .get(identifier_name(variable.name.as_ref())?)?
                .clone(),
            _ => literal_names(class)?,
        };
        let classes: Type = names
            .iter()
            .filter(|name| !name.is_empty())
            .map(|name| Atom::class(name))
            .collect();
        (!classes.is_never()).then_some(classes)
    }

    /// The type of a walked expression, or what PHPStan reads it as beyond the native type.
    pub(super) fn documented_value(&self, expr: &Node<'a>) -> Option<Type> {
        let held = match expr {
            Node::ExprBrackets(brackets) => return self.documented_value(brackets.expr.as_ref()?),
            Node::ExprVariable(variable) => {
                identifier_name(variable.name.as_ref()).and_then(|name| self.env.as_ref()?.documented.get(name))
            }
            _ => None,
        };
        let id = node_id(expr);
        if let Some(known) = held
            .or_else(|| self.documented.get(&id))
            .or_else(|| self.types.get(&id))
        {
            return Some(known.clone());
        }
        match expr {
            Node::ExprBinaryPlus(binary) => self.documented_math(binary.left.as_ref(), binary.right.as_ref()),
            Node::ExprBinaryMinus(binary) => self.documented_math(binary.left.as_ref(), binary.right.as_ref()),
            Node::ExprBinaryMul(binary) => self.documented_math(binary.left.as_ref(), binary.right.as_ref()),
            _ => None,
        }
    }

    fn documented_math(&self, left: Option<&Node<'a>>, right: Option<&Node<'a>>) -> Option<Type> {
        keep_math(&self.documented_value(left?)?, &self.documented_value(right?)?)
    }

    /// What PHPStan reads `array_keys()` of an array as: a list of its keys, `int|string` for any key.
    pub(super) fn array_keys(&self, name: &str, arguments: Option<&[Node<'a>]>) -> Option<Type> {
        if !name.eq_ignore_ascii_case("array_keys") {
            return None;
        }
        let arguments = positional_arguments(arguments?)?;
        let [array] = arguments.as_slice() else {
            return None;
        };
        let array = self.documented_value(array.expr.as_ref()?)?;
        let key = match array.atoms() {
            [Atom::Array(None)] => None,
            [Atom::Array(Some(items))] => items.key.clone(),
            _ => return None,
        };
        let keys = key.unwrap_or_else(|| Type::from(Atom::Int).union(&Atom::String.into()));
        Some(
            Atom::Array(Some(Rc::new(Items {
                key: Some(Atom::Int.into()),
                value: Some(keys),
            })))
            .into(),
        )
    }

    /// What PHPStan reads `array_flip()` of an array as: its keys as the items, its int or string items as the keys.
    pub(super) fn flipped(&self, name: &str, arguments: Option<&[Node<'a>]>) -> Option<Type> {
        if !name.trim_start_matches('\\').eq_ignore_ascii_case("array_flip") {
            return None;
        }
        let arguments = positional_arguments(arguments?)?;
        let [array] = arguments.as_slice() else {
            return None;
        };
        let array = self.documented_value(array.expr.as_ref()?)?;
        let (key, value) = match array.atoms() {
            [Atom::Array(None)] => (None, None),
            [Atom::Array(Some(items))] => (items.key.clone(), items.value.clone()),
            _ => return None,
        };
        let is_key = |known: &Type| {
            known
                .atoms()
                .iter()
                .all(|atom| matches!(atom.base(), Atom::Int | Atom::String))
        };
        let items = Items {
            key: value
                .filter(|value| !value.is_never() && is_key(value))
                .map(|value| value.base()),
            value: Some(key.unwrap_or_else(|| Type::from(Atom::Int).union(&Atom::String.into()))),
        };
        Some(Atom::Array(Some(Rc::new(items))).into())
    }

    /// What PHPStan reads `array_diff()` and alike as with the items of the first array known: those items, under
    /// the same keys.
    pub(super) fn subset(&self, name: &str, arguments: Option<&[Node<'a>]>) -> Option<Type> {
        let name = name.trim_start_matches('\\').to_ascii_lowercase();
        if !SUBSET_FUNCTIONS.contains(&name.as_str()) {
            return None;
        }
        let arguments = positional_arguments(arguments?)?;
        let [array, _, ..] = arguments.as_slice() else {
            return None;
        };
        let array = self.documented_value(array.expr.as_ref()?)?;
        matches!(array.atoms(), [Atom::Array(Some(_))]).then_some(array)
    }

    /// The items a native function sorting a variable in place leaves it: those it held, under int keys where it
    /// makes a list.
    pub(super) fn sorted_items(&self, name: &str, variable: &str) -> Option<Type> {
        let name = name.trim_start_matches('\\').to_ascii_lowercase();
        let is_list = match name.as_str() {
            "sort" | "rsort" | "usort" | "shuffle" => true,
            "asort" | "arsort" | "uasort" | "ksort" | "krsort" | "uksort" | "natsort" | "natcasesort" => false,
            _ => return None,
        };
        let held = self.env.as_ref()?.documented.get(variable)?;
        let [Atom::Array(Some(items))] = held.atoms() else {
            return None;
        };
        if !is_list {
            return Some(held.clone());
        }
        let items = Items {
            key: Some(Atom::Int.into()),
            value: items.value.clone(),
        };
        Some(Atom::Array(Some(Rc::new(items))).into())
    }

    /// What PHPStan reads `max()` and `min()` as with the values known: ints, floats or strings alone, given one
    /// by one or as the array a native function mapped.
    pub(super) fn min_max(&self, name: &str, arguments: Option<&[Node<'a>]>) -> Option<Type> {
        if !name.eq_ignore_ascii_case("max") && !name.eq_ignore_ascii_case("min") {
            return None;
        }
        let arguments = positional_arguments(arguments?)?;
        if let [array] = arguments.as_slice() {
            let array = self.documented_value(array.expr.as_ref()?)?;
            let [Atom::Array(Some(items))] = array.atoms() else {
                return None;
            };
            return items.value.clone();
        }
        let mut values = arguments.iter().map(|argument| {
            let value = self.documented_value(argument.expr.as_ref()?)?.base();
            matches!(value.atoms(), [Atom::Int | Atom::Float | Atom::String]).then_some(value)
        });
        let first = values.next()??;
        values.all(|other| other.as_ref() == Some(&first)).then_some(first)
    }
}

/// The native functions giving some items of the first array passed, under their keys.
const SUBSET_FUNCTIONS: &[&str] = &[
    "array_diff",
    "array_diff_assoc",
    "array_diff_key",
    "array_intersect",
    "array_intersect_key",
];

/// The names a string literal, a `Foo::class` of a named class, or a ternary of them, gives.
fn literal_names(value: &Node<'_>) -> Option<Vec<String>> {
    match value {
        Node::ExprBrackets(brackets) => literal_names(brackets.expr.as_ref()?),
        Node::ScalarString(literal) => {
            let (name, _) = phpstring::decode(literal.value.unwrap_or_default())?;
            Some(vec![String::from_utf8(name).ok()?])
        }
        Node::ExprClassConstFetch(fetch)
            if identifier_name(fetch.r#const.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("class"))
                && matches!(fetch.class, Some(Node::Name(_) | Node::NameFullyQualified(_))) =>
        {
            let class = resolved_name(fetch.class.as_ref()?)?.trim_start_matches('\\');
            let relative = ["self", "static", "parent"]
                .iter()
                .any(|keyword| class.eq_ignore_ascii_case(keyword));
            (!relative).then(|| vec![class.to_string()])
        }
        Node::ExprTernary(ternary) => {
            let mut names = literal_names(ternary.if_true.as_ref()?)?;
            names.extend(literal_names(ternary.if_false.as_ref()?)?);
            Some(names)
        }
        _ => None,
    }
}

/// The array an `array_map()` call builds with a native function, named by a string or a first-class callable.
pub(super) fn mapped(value: &Node<'_>) -> Option<Type> {
    let Node::ExprFunctionCall(call) = value else {
        return None;
    };
    if !single_name_part(call.function.as_ref()).is_some_and(|part| text(part.value).eq_ignore_ascii_case("array_map"))
    {
        return None;
    }
    let arguments = positional_arguments(call.args.as_deref()?)?;
    let [callback, _, ..] = arguments.as_slice() else {
        return None;
    };
    let function = match callback.expr.as_ref()? {
        Node::ExprFunctionCall(callback) if is_first_class_callable(callback.args.as_deref().unwrap_or_default()) => {
            text(single_name_part(callback.function.as_ref())?.value).to_string()
        }
        literal @ Node::ScalarString(_) => literal_names(literal)?.pop()?,
        _ => return None,
    };
    let item = Type::parse(nativefunction::named_return_type(&function)?)?;
    matches!(item.atoms(), [Atom::Int | Atom::Float | Atom::String]).then(|| {
        let items = Items {
            key: None,
            value: Some(item),
        };
        Atom::Array(Some(Rc::new(items))).into()
    })
}
