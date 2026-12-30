//! What a local holds beyond its type: the native function names it may be called by, and the items of an type
//! PHPStan reads it as with the callbacks and the values followed, where the native type is unknown.

use std::rc::Rc;

use php_parser::ast::{ExprArray, Node};
use php_parser::visitor::nsresolver::resolved_name;

use super::expressions::keep_math;
use super::{Atom, Flow, Items, Place, Type};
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
            non_empty: false,
        };
        let documented = self
            .documented_value(value)
            .filter(|documented| self.types.get(&node_id(value)) != Some(documented))
            .or_else(|| is_empty.then(|| Atom::Array(Some(Rc::new(empty))).into()));
        let built = self.built_array(value);
        if let Node::ExprArray(array) = value
            && let Some(items) = self.literal_item_types(array)
        {
            self.literal_items.insert(node_id(value), items);
        }
        match self.iterated_items(value) {
            Some(items) => self.iterated.insert(node_id(value), items),
            None => self.iterated.remove(&node_id(value)),
        };
        if let Some(env) = &mut self.env {
            env.values.insert(name, node_id(value));
            if let Some(closure) = closure {
                env.closures.insert(name, closure);
            }
            if let Some(built) = built {
                env.built.insert(name, built);
            }
            if let Some(names) = names {
                env.names.insert(name, names);
            }
            if let Some(documented) = documented {
                env.documented.insert(name, documented);
            }
        }
    }

    /// The array with its items a walked expression builds: an array literal of items of known type, a constant of
    /// the class holding one, or a local built so.
    pub(super) fn built_array(&self, expr: &Node<'a>) -> Option<Type> {
        match expr {
            Node::ExprBrackets(brackets) => self.built_array(brackets.expr.as_ref()?),
            Node::ExprVariable(variable) => self
                .env
                .as_ref()?
                .built
                .get(identifier_name(variable.name.as_ref())?)
                .cloned(),
            Node::ExprClassConstFetch(fetch) => {
                let class = resolved_name(fetch.class.as_ref()?)?;
                let own = class.eq_ignore_ascii_case("self")
                    || (!self.class.name.is_empty()
                        && class.trim_start_matches('\\').eq_ignore_ascii_case(&self.class.name));
                own.then(|| {
                    self.class
                        .constant_arrays
                        .get(identifier_name(fetch.r#const.as_ref())?)
                        .cloned()
                })?
            }
            Node::ExprArray(array) => {
                let mut key = Type::never();
                let mut value = Type::never();
                for item in array.items.iter().flatten() {
                    let Node::ExprArrayItem(item) = item else {
                        return None;
                    };
                    // the slot after a trailing comma
                    let Some(item_value) = &item.val else {
                        continue;
                    };
                    if item.ellipsis_tkn.is_some() || item.ampersand_tkn.is_some() {
                        return None;
                    }
                    let item_key = match &item.key {
                        None => Some(Atom::Int.into()),
                        Some(item_key) => self.types.get(&node_id(item_key)).cloned(),
                    };
                    key = key.union(&array_key(item_key)?);
                    value = value.union(self.types.get(&node_id(item_value))?);
                }
                Some(built(Some(key), value))
            }
            _ => None,
        }
    }

    /// The key and item types a `foreach` over a walked expression reads: of an array literal, a native function
    /// returning a list, or a variable last assigned one.
    pub(super) fn iterated_items(&self, expr: &Node<'a>) -> Option<Items> {
        match expr {
            Node::ExprBrackets(brackets) => self.iterated_items(brackets.expr.as_ref()?),
            Node::ExprVariable(variable) => {
                let name = identifier_name(variable.name.as_ref())?;
                self.iterated.get(self.env.as_ref()?.values.get(name)?).cloned()
            }
            Node::ExprArray(array) => self.iterated_literal_items(array),
            Node::ExprFunctionCall(call) => {
                let name = text(single_name_part(call.function.as_ref())?.value).to_ascii_lowercase();
                let value: Option<Type> = match name.as_str() {
                    _ if is_first_class_callable(call.args.as_deref().unwrap_or_default()) => return None,
                    "scandir" => Some(Atom::String.into()),
                    "debug_backtrace" => Some(Atom::ARRAY.into()),
                    "preg_split" => Some([Atom::String, Atom::ARRAY].into_iter().collect()),
                    _ => nativefunction::returns_string_list(expr).then(|| Atom::String.into()),
                };
                value.map(|value| Items {
                    key: Some(Atom::Int.into()),
                    value: Some(value),
                    non_empty: false,
                })
            }
            _ => None,
        }
    }

    /// The type of each item of a walked array literal by its key as written, `0` for the first of a list; None with
    /// a key that is no literal, a spread or an item of unknown type.
    fn literal_item_types(&self, array: &ExprArray<'a>) -> Option<Vec<(String, Type)>> {
        let mut items = Vec::new();
        let mut next_index = 0;
        for item in array.items.iter().flatten() {
            let Node::ExprArrayItem(item) = item else {
                return None;
            };
            // the slot after a trailing comma
            let Some(value) = &item.val else {
                continue;
            };
            if item.ellipsis_tkn.is_some() || item.ampersand_tkn.is_some() {
                return None;
            }
            let key = match &item.key {
                None => {
                    next_index += 1;
                    (next_index - 1).to_string()
                }
                Some(Node::ScalarLnumber(literal)) => {
                    let index: usize = text(literal.value).parse().ok()?;
                    next_index = next_index.max(index + 1);
                    index.to_string()
                }
                Some(Node::ScalarString(literal)) => text(literal.value).to_string(),
                Some(_) => return None,
            };
            items.push((key, self.types.get(&node_id(value))?.base()));
        }
        Some(items)
    }

    /// The type of an item a literal key reads of an array literal the closure walked took by value, `$expected[0]`,
    /// as long as nothing changed it there.
    pub(super) fn captured_item(&self, expr: &Node<'a>) -> Option<Type> {
        let Some(Place::Item(variable, key)) = Place::item(expr) else {
            return None;
        };
        let items = self.literal_items.get(self.captured.get(variable)?)?;
        let built = self.env.as_ref()?.built.get(variable)?;
        let [Atom::Array(Some(known))] = built.atoms() else {
            return None;
        };
        let written = items
            .iter()
            .fold(Type::never(), |written, (_, item)| written.union(item));
        if known.value.as_ref().map(Type::base) != Some(written) {
            return None;
        }
        // the last of two items under one key wins
        let (_, item) = items.iter().rev().find(|(item_key, _)| item_key == key)?;
        Some(item.clone())
    }

    /// What PHPStan reads the items of a walked array as by its docblock, for a `foreach` over it.
    pub(super) fn documented_item(&self, expr: &Node<'a>) -> Option<Type> {
        match self.documented_value(expr)?.atoms() {
            [Atom::Array(Some(items))] => items.value.clone().filter(|value| !value.is_never()),
            _ => None,
        }
    }

    /// The type of an item a non-literal key reads of a local built from literals, none of an empty one.
    pub(super) fn built_item(&self, array: Option<&Node<'a>>, key: Option<&Node<'a>>) -> Option<Type> {
        let (Some(Node::ExprVariable(variable)), Some(key)) = (array, key) else {
            return None;
        };
        // PHPStan reads the item of a literal key by its own type, or none for a key the array lacks
        if matches!(key, Node::ScalarString(_) | Node::ScalarLnumber(_)) {
            return None;
        }
        let built = self.env.as_ref()?.built.get(identifier_name(variable.name.as_ref())?)?;
        let [Atom::Array(Some(items))] = built.atoms() else {
            return None;
        };
        items.value.clone().filter(|value| !value.is_never())
    }

    /// Adds an item written to a local built from literals; an item of unknown type or key stops knowing it.
    pub(super) fn build(&mut self, name: &'a str, before: Option<Type>, key: Option<Type>, value: Option<Type>) {
        let (Some(before), Some(value)) = (before, value) else {
            return;
        };
        let Some(env) = &mut self.env else {
            return;
        };
        if env.variables.get(name).is_some_and(|known| known.is(&Atom::ARRAY)) {
            env.built.insert(name, before.union(&built(array_key(key), value)));
        }
    }

    /// The types of the keys and the items of a walked array literal, None for the ones not known.
    fn iterated_literal_items(&self, array: &ExprArray<'a>) -> Option<Items> {
        let mut key: Option<Type> = Some(Type::never());
        let mut value: Option<Type> = Some(Type::never());
        let mut is_empty = true;
        for item in array.items.iter().flatten() {
            let Node::ExprArrayItem(item) = item else {
                return None;
            };
            // the slot after a trailing comma
            let Some(item_value) = &item.val else {
                continue;
            };
            if item.ellipsis_tkn.is_some() || item.ampersand_tkn.is_some() {
                return None;
            }
            is_empty = false;
            let item_key: Option<Type> = match &item.key {
                None | Some(Node::ScalarLnumber(_)) => Some(Atom::Int.into()),
                // PHP turns '1' into the int 1
                Some(Node::ScalarString(literal))
                    if phpstring::is_non_numeric_literal(literal.value.unwrap_or_default()) =>
                {
                    Some(Atom::String.into())
                }
                Some(_) => None,
            };
            let item_value = self.types.get(&node_id(item_value)).map(Type::base);
            key = key.zip(item_key).map(|(known, item)| known.union(&item));
            value = value.zip(item_value).map(|(known, item)| known.union(&item));
        }
        (!is_empty && (key.is_some() || value.is_some())).then_some(Items {
            key,
            value,
            non_empty: false,
        })
    }

    /// What a call of a variable returns: what the closure it holds returns, or when every function name it may hold
    /// is a native one returning the same, that.
    pub(super) fn held_name_call(&self, function: Option<&Node<'a>>) -> Option<Type> {
        let Some(Node::ExprVariable(variable)) = function else {
            return None;
        };
        let name = identifier_name(variable.name.as_ref())?;
        if let Some(returned) = self.env.as_ref()?.closures.get(name) {
            return Some(returned.known.clone());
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

    /// Whether a call of a variable is typed by the native return type of the closure it holds.
    pub(super) fn calls_declared_closure(&self, function: Option<&Node<'a>>) -> bool {
        let name = match function {
            Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()),
            _ => None,
        };
        name.zip(self.env.as_ref())
            .and_then(|(name, env)| env.closures.get(name))
            .is_some_and(|returned| returned.is_declared)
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

    /// What PHPStan reads `array_keys()` of an array as: a list of its keys, `int|string` for any key, also of a value
    /// of unknown type.
    pub(super) fn array_keys(&self, name: &str, arguments: Option<&[Node<'a>]>) -> Option<Type> {
        if !name.eq_ignore_ascii_case("array_keys") {
            return None;
        }
        let arguments = positional_arguments(arguments?)?;
        let [array] = arguments.as_slice() else {
            return None;
        };
        let key = match self.documented_value(array.expr.as_ref()?) {
            None => None,
            Some(array) => match array.atoms() {
                [Atom::Array(None)] => None,
                [Atom::Array(Some(items))] => items.key.clone(),
                _ => return None,
            },
        };
        let keys = key.unwrap_or_else(|| Type::from(Atom::Int).union(&Atom::String.into()));
        Some(
            Atom::Array(Some(Rc::new(Items {
                key: Some(Atom::Int.into()),
                value: Some(keys),
                non_empty: false,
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
            non_empty: false,
        };
        Some(Atom::Array(Some(Rc::new(items))).into())
    }

    /// What PHPStan reads `array_merge()` as with the items of every array known: the items of all.
    pub(super) fn merged(&self, name: &str, arguments: Option<&[Node<'a>]>) -> Option<Type> {
        if !name.trim_start_matches('\\').eq_ignore_ascii_case("array_merge") {
            return None;
        }
        // `array_merge(...$lists)` gives the items of the arrays the list holds
        if let Some([Node::Argument(spread)]) = arguments
            && spread.variadic_tkn.is_some()
            && spread.name.is_none()
        {
            let lists = self.documented_value(spread.expr.as_ref()?)?;
            let [Atom::Array(Some(items))] = lists.atoms() else {
                return None;
            };
            let arrays = items.value.clone()?;
            return matches!(arrays.atoms(), [Atom::Array(Some(_))]).then_some(arrays);
        }
        let arrays = positional_arguments(arguments?)?
            .iter()
            .map(|argument| {
                let array = self.documented_value(argument.expr.as_ref()?)?;
                matches!(array.atoms(), [Atom::Array(Some(_))]).then_some(array)
            })
            .collect::<Option<Vec<_>>>()?;
        arrays.into_iter().reduce(|merged, array| merged.union(&array))
    }

    /// What PHPStan reads `array_unique()`, `array_diff()` and alike as with the items of the first array known: those
    /// items, under the same keys.
    pub(super) fn subset(&self, name: &str, arguments: Option<&[Node<'a>]>) -> Option<Type> {
        let name = name.trim_start_matches('\\').to_ascii_lowercase();
        if !SUBSET_FUNCTIONS.contains(&name.as_str()) {
            return None;
        }
        let arguments = positional_arguments(arguments?)?;
        let array = match arguments.as_slice() {
            [array] if name == "array_unique" => array,
            [array, _, ..] => array,
            _ => return None,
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
            non_empty: false,
        };
        Some(Atom::Array(Some(Rc::new(items))).into())
    }

    /// What PHPStan reads `abs()` as with the value known: an int from 0 of an int, a float of a float.
    pub(super) fn absolute(&self, name: &str, arguments: Option<&[Node<'a>]>) -> Option<Type> {
        if !name.eq_ignore_ascii_case("abs") {
            return None;
        }
        let arguments = positional_arguments(arguments?)?;
        let [value] = arguments.as_slice() else {
            return None;
        };
        match self.documented_value(value.expr.as_ref()?)?.base().atoms() {
            [Atom::Int] => Some(Atom::IntRange(Some(0), None).into()),
            [Atom::Float] => Some(Atom::Float.into()),
            _ => None,
        }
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

/// An array of the items, with keys of any type for None.
fn built(key: Option<Type>, value: Type) -> Type {
    Atom::Array(Some(Rc::new(Items {
        key,
        value: Some(value),
        non_empty: false,
    })))
    .into()
}

/// The key type of an item written with a key of the type, None for a key of another type than int and string.
fn array_key(key: Option<Type>) -> Option<Type> {
    key.map(|key| key.base())
        .filter(|key| !key.is_never() && key.atoms().iter().all(|atom| matches!(atom, Atom::Int | Atom::String)))
}

/// The native functions giving some items of the first array passed, under their keys.
const SUBSET_FUNCTIONS: &[&str] = &[
    "array_diff",
    "array_diff_assoc",
    "array_diff_key",
    "array_intersect",
    "array_intersect_key",
    "array_unique",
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
            non_empty: false,
        };
        Atom::Array(Some(Rc::new(items))).into()
    })
}
