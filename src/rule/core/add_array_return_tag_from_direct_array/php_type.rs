//! The subset of PHPStan's type system the array tag needs: constant scalars and arrays as PHPStan infers a
//! literal, the general types Rector generalizes them to, and their unions.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

pub(super) type Type = Rc<PhpType>;

/// A constant int, float, string or bool.
#[derive(Clone, PartialEq)]
pub(super) enum Constant {
    Int(i64),
    Float(f64),
    String(String),
    Bool(bool),
}

impl Constant {
    pub(super) fn name(&self) -> &'static str {
        match self {
            Constant::Int(_) => "int",
            Constant::Float(_) => "float",
            Constant::String(_) => "string",
            Constant::Bool(_) => "bool",
        }
    }

    fn text(&self) -> String {
        match self {
            Constant::Int(value) => value.to_string(),
            Constant::Float(value) => format!("{value:?}"),
            Constant::String(value) => format!("{value:?}"),
            Constant::Bool(value) => value.to_string(),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) enum ArrayKey {
    Int(i64),
    String(String),
}

impl ArrayKey {
    fn php_type(&self) -> Type {
        Rc::new(PhpType::Constant(match self {
            ArrayKey::Int(value) => Constant::Int(*value),
            ArrayKey::String(value) => Constant::String(value.clone()),
        }))
    }

    fn identity(&self) -> String {
        match self {
            ArrayKey::Int(value) => value.to_string(),
            ArrayKey::String(value) => format!("{value:?}"),
        }
    }
}

/// A constant array: its keys in order, each with its value and whether it is optional.
#[derive(Clone, Default)]
pub(super) struct ConstantArray {
    pub(super) keys: Vec<ArrayKey>,
    pub(super) values: Vec<Type>,
    pub(super) optional: Vec<bool>,
}

pub(super) enum PhpType {
    Never,
    Mixed,
    Null,
    /// A general int, float, string or bool.
    Scalar(&'static str),
    /// An object of the class, fully qualified.
    Class(String),
    Constant(Constant),
    ConstantArray(ConstantArray),
    /// A general array of the key and the item.
    Array(Type, Type),
    /// Members of a union, never unions themselves.
    Union(Vec<Type>),
}

pub(super) fn never_type() -> Type {
    Rc::new(PhpType::Never)
}

pub(super) fn mixed_type() -> Type {
    Rc::new(PhpType::Mixed)
}

pub(super) fn scalar_type(name: &'static str) -> Type {
    Rc::new(PhpType::Scalar(name))
}

pub(super) fn array_type(key: Type, item: Type) -> Type {
    Rc::new(PhpType::Array(key, item))
}

const NO_KEYS: &[ArrayKey] = &[];
const NO_FLAGS: &[bool] = &[];

impl PhpType {
    pub(super) fn is_array(&self) -> bool {
        matches!(self, PhpType::Array(..) | PhpType::ConstantArray(_))
    }

    pub(super) fn is_constant_scalar(&self) -> bool {
        matches!(self, PhpType::Constant(_) | PhpType::Null)
    }

    /// The scalar or constant name, the class name for a class, "" for anything else.
    pub(super) fn name(&self) -> &str {
        match self {
            PhpType::Scalar(name) => name,
            PhpType::Constant(constant) => constant.name(),
            PhpType::Class(name) => name,
            _ => "",
        }
    }

    pub(super) fn keys(&self) -> &[ArrayKey] {
        match self {
            PhpType::ConstantArray(array) => &array.keys,
            _ => NO_KEYS,
        }
    }

    pub(super) fn values(&self) -> &[Type] {
        match self {
            PhpType::ConstantArray(array) => &array.values,
            _ => &[],
        }
    }

    pub(super) fn optional(&self) -> &[bool] {
        match self {
            PhpType::ConstantArray(array) => &array.optional,
            _ => NO_FLAGS,
        }
    }

    /// A structural key: equal types share it.
    pub(super) fn identity(&self) -> String {
        match self {
            PhpType::Never => "never".to_string(),
            PhpType::Mixed => "mixed".to_string(),
            PhpType::Null => "null".to_string(),
            PhpType::Scalar(name) => name.to_string(),
            PhpType::Class(name) => name.to_lowercase(),
            PhpType::Constant(constant) => format!("{}:{}", constant.name(), constant.text()),
            PhpType::ConstantArray(array) => {
                let mut text = "array{".to_string();
                for (index, key) in array.keys.iter().enumerate() {
                    text.push_str(&key.identity());
                    if array.optional[index] {
                        text.push('?');
                    }
                    text.push_str(&format!(": {}, ", array.values[index].identity()));
                }
                text.push('}');
                text
            }
            PhpType::Array(key, item) => format!("array<{}, {}>", key.identity(), item.identity()),
            PhpType::Union(members) => {
                let mut identities: Vec<String> = members.iter().map(|member| member.identity()).collect();
                identities.sort();
                identities.join("|")
            }
        }
    }

    pub(super) fn key_index(&self, key: &ArrayKey) -> Option<usize> {
        self.keys().iter().position(|candidate| candidate == key)
    }
}

pub(super) fn union_members(t: &Type) -> Vec<Type> {
    match &**t {
        PhpType::Union(members) => members.clone(),
        _ => vec![t.clone()],
    }
}

/// A constant array's key type, the union of its keys.
pub(super) fn key_type(t: &PhpType) -> Type {
    union(t.keys().iter().map(ArrayKey::php_type).collect())
}

/// A constant array's item type, the union of its values.
pub(super) fn item_type(t: &PhpType) -> Type {
    union(t.values().to_vec())
}

/// Combines types as PHPStan's TypeCombinator::union() does for the types modelled here: mixed absorbs
/// everything, a general scalar its constants, true and false make bool, and arrays merge as
/// processArrayTypes() merges them.
pub(super) fn union(types: Vec<Type>) -> Type {
    let flattened: Vec<Type> = types.iter().flat_map(union_members).collect();
    let mut remaining = Vec::new();
    for t in flattened {
        match &*t {
            PhpType::Mixed => return t,
            PhpType::Never => {}
            _ => remaining.push(t),
        }
    }
    if remaining.is_empty() {
        return never_type();
    }
    if remaining.len() == 1 && !remaining[0].is_array() {
        return remaining.swap_remove(0);
    }

    let mut others: Vec<Type> = Vec::new();
    let mut arrays = Vec::new();
    let mut constant_groups: Vec<Vec<Type>> = Vec::new();
    let mut group_index: HashMap<String, usize> = HashMap::new();
    let mut general_scalars: HashSet<String> = HashSet::new();
    let mut seen: HashSet<String> = HashSet::new();
    for t in remaining {
        if t.is_constant_scalar() {
            let group = match &*t {
                PhpType::Null => "null".to_string(),
                _ => t.name().to_string(),
            };
            let index = *group_index.entry(group).or_insert_with(|| {
                constant_groups.push(Vec::new());
                constant_groups.len() - 1
            });
            constant_groups[index].push(t);
        } else if t.is_array() {
            arrays.push(t);
        } else {
            if let PhpType::Scalar(name) = &*t {
                general_scalars.insert(name.to_string());
            }
            if seen.insert(t.identity()) {
                others.push(t);
            }
        }
    }

    let mut constants = Vec::new();
    for group in constant_groups {
        let first = &group[0];
        let is_constant = matches!(&**first, PhpType::Constant(_));
        if is_constant && general_scalars.contains(first.name()) {
            continue;
        }
        let is_bool = is_constant && first.name() == "bool";
        let mut unique = Vec::new();
        let mut unique_seen = HashSet::new();
        for t in group {
            if unique_seen.insert(t.identity()) {
                unique.push(t);
            }
        }
        if is_bool && unique.len() == 2 {
            others.push(scalar_type("bool"));
            continue;
        }
        constants.extend(unique);
    }

    let mut result = others;
    result.extend(process_arrays(arrays));
    result.extend(constants);
    if result.len() == 1 {
        return result.swap_remove(0);
    }
    Rc::new(PhpType::Union(result))
}

/// Merges the arrays of a union: any general array folds them all into one, constant arrays merge as
/// reduceArrays() merges them.
fn process_arrays(arrays: Vec<Type>) -> Vec<Type> {
    if arrays.len() < 2 {
        return arrays;
    }
    if !arrays.iter().any(|array| matches!(&**array, PhpType::Array(..))) {
        return reduce_constant_arrays(arrays);
    }

    let mut key_types = Vec::new();
    let mut item_types = Vec::new();
    let mut seen_keys = HashSet::new();
    for array in &arrays {
        if let PhpType::Array(key, item) = &**array {
            key_types.push(key.clone());
            item_types.push(item.clone());
            continue;
        }
        for (index, key) in array.keys().iter().enumerate() {
            item_types.push(array.values()[index].clone());
            if seen_keys.insert(key.clone()) {
                key_types.push(key.php_type());
            }
        }
    }
    vec![array_type(union(key_types), union(item_types))]
}

/// Merges constant arrays one of which holds the keys of the other, as PHPStan keeps the union of differently
/// shaped arrays but folds an array into another that can describe it.
fn reduce_constant_arrays(arrays: Vec<Type>) -> Vec<Type> {
    let mut process = Vec::new();
    let mut empty = None;
    for array in arrays {
        if array.keys().is_empty() {
            empty = Some(array);
            continue;
        }
        process.push(array);
    }
    if let Some(empty) = empty {
        process.push(empty);
    }

    let mut alive = vec![true; process.len()];
    for first in 0..process.len() {
        if !alive[first] || process[first].keys().is_empty() {
            continue;
        }
        let mut second = first + 1;
        while second < process.len() && alive[first] {
            if !alive[second] {
                second += 1;
                continue;
            }
            let overlapping = shared_key_count(&process[first], &process[second]);
            if overlapping == 0 {
                second += 1;
                continue;
            }
            let (left, right) = (process[first].clone(), process[second].clone());
            if overlapping == 1 && left.keys().len() == 1 && right.keys().len() == 1 {
                let merged = merge_constant_arrays(&right, &left);
                if !matches!(&*merged.values()[0], PhpType::Union(_)) {
                    process[second] = merged;
                    alive[first] = false;
                    break;
                }
            }
            if overlapping == left.keys().len() && is_keys_superset_of(&right, &left) {
                process[second] = merge_constant_arrays(&right, &left);
                alive[first] = false;
                break;
            }
            if overlapping == right.keys().len() && is_keys_superset_of(&left, &right) {
                process[first] = merge_constant_arrays(&left, &right);
                alive[second] = false;
            }
            second += 1;
        }
    }

    // an empty array folds into one whose keys are all optional
    for first in 0..process.len() {
        if !alive[first] {
            continue;
        }
        for second in first + 1..process.len() {
            if !alive[second] || (!process[first].keys().is_empty() && !process[second].keys().is_empty()) {
                continue;
            }
            if is_keys_superset_of(&process[second], &process[first]) {
                process[second] = merge_constant_arrays(&process[second], &process[first]);
                alive[first] = false;
                break;
            }
            if is_keys_superset_of(&process[first], &process[second]) {
                process[first] = merge_constant_arrays(&process[first], &process[second]);
                alive[second] = false;
            }
        }
    }

    process
        .into_iter()
        .zip(alive)
        .filter_map(|(array, alive)| alive.then_some(array))
        .collect()
}

fn shared_key_count(first: &PhpType, second: &PhpType) -> usize {
    first
        .keys()
        .iter()
        .filter(|key| second.key_index(key).is_some())
        .count()
}

/// Whether one constant array can absorb another: it has every key of the other with an overlapping value -
/// one value may differ when both have the same two or more keys - and at most one more required key.
fn is_keys_superset_of(array: &PhpType, other: &PhpType) -> bool {
    if other.keys().is_empty() {
        return !array.optional().contains(&false);
    }
    if array.keys().len() < other.keys().len() {
        return false;
    }
    let mut fail_on_different_value = array.keys().len() != other.keys().len() || array.keys().len() < 2;
    for (other_index, key) in other.keys().iter().enumerate() {
        let Some(index) = array.key_index(key) else {
            return false;
        };
        if may_overlap(&other.values()[other_index], &array.values()[index]) {
            continue;
        }
        if fail_on_different_value {
            return false;
        }
        fail_on_different_value = true;
    }
    let mut required_extra_keys = 0;
    for (index, key) in array.keys().iter().enumerate() {
        if other.key_index(key).is_some() || array.optional()[index] {
            continue;
        }
        required_extra_keys += 1;
        if required_extra_keys > 1 {
            return false;
        }
    }
    true
}

/// Unions the values of shared keys; a key only one side has turns optional.
fn merge_constant_arrays(array: &PhpType, other: &PhpType) -> Type {
    let mut merged = ConstantArray::default();
    for (index, key) in array.keys().iter().enumerate() {
        merged.keys.push(key.clone());
        match other.key_index(key) {
            None => {
                merged.values.push(array.values()[index].clone());
                merged.optional.push(true);
            }
            Some(other_index) => {
                merged.values.push(union(vec![
                    array.values()[index].clone(),
                    other.values()[other_index].clone(),
                ]));
                merged
                    .optional
                    .push(array.optional()[index] || other.optional()[other_index]);
            }
        }
    }
    for (other_index, key) in other.keys().iter().enumerate() {
        if array.key_index(key).is_some() {
            continue;
        }
        merged.keys.push(key.clone());
        merged.values.push(other.values()[other_index].clone());
        merged.optional.push(true);
    }
    Rc::new(PhpType::ConstantArray(merged))
}

/// Whether two types may share a value, the negation of PHPStan's isSuperTypeOf() answering no.
fn may_overlap(first: &Type, second: &Type) -> bool {
    if matches!(&**first, PhpType::Mixed) || matches!(&**second, PhpType::Mixed) {
        return true;
    }
    if matches!(&**first, PhpType::Union(_)) || matches!(&**second, PhpType::Union(_)) {
        let second_members = union_members(second);
        return union_members(first)
            .iter()
            .any(|first_member| second_members.iter().any(|member| may_overlap(first_member, member)));
    }
    if first.is_array() || second.is_array() {
        if !first.is_array() || !second.is_array() {
            return false;
        }
        if let (PhpType::ConstantArray(_), PhpType::ConstantArray(_)) = (&**first, &**second) {
            return constant_arrays_overlap(first, second);
        }
        return true;
    }
    match (&**first, &**second) {
        (PhpType::Null, other) | (other, PhpType::Null) => matches!(other, PhpType::Null),
        (PhpType::Class(_), other) | (other, PhpType::Class(_)) => matches!(other, PhpType::Class(_)),
        (PhpType::Never, _) | (_, PhpType::Never) => false,
        (PhpType::Constant(_), PhpType::Constant(_)) => first.identity() == second.identity(),
        _ => first.name() == second.name(),
    }
}

fn constant_arrays_overlap(first: &PhpType, second: &PhpType) -> bool {
    for (index, key) in first.keys().iter().enumerate() {
        match second.key_index(key) {
            None => {
                if !first.optional()[index] {
                    return false;
                }
            }
            Some(other_index) => {
                if !may_overlap(&first.values()[index], &second.values()[other_index]) {
                    return false;
                }
            }
        }
    }
    second
        .keys()
        .iter()
        .enumerate()
        .all(|(index, key)| first.key_index(key).is_some() || second.optional()[index])
}

/// Maps the children of a type, as PHPStan's Type::traverse() does: a union re-unions its mapped members, a
/// constant array maps its values, a general array its key and item. An unchanged type comes back as itself.
pub(super) fn traverse(t: &Type, callback: &mut dyn FnMut(&Type) -> Type) -> Type {
    match &**t {
        PhpType::Union(members) => {
            let mapped: Vec<Type> = members.iter().map(&mut *callback).collect();
            if mapped.iter().zip(members).any(|(new, old)| !Rc::ptr_eq(new, old)) {
                return union(mapped);
            }
        }
        PhpType::ConstantArray(array) => {
            let mapped: Vec<Type> = array.values.iter().map(&mut *callback).collect();
            if mapped.iter().zip(&array.values).any(|(new, old)| !Rc::ptr_eq(new, old)) {
                return Rc::new(PhpType::ConstantArray(ConstantArray {
                    keys: array.keys.clone(),
                    values: mapped,
                    optional: array.optional.clone(),
                }));
            }
        }
        PhpType::Array(key, item) => {
            let (new_key, new_item) = (callback(key), callback(item));
            if !Rc::ptr_eq(&new_key, key) || !Rc::ptr_eq(&new_item, item) {
                if matches!(&*new_key, PhpType::Never) && matches!(&*new_item, PhpType::Never) {
                    return Rc::new(PhpType::ConstantArray(ConstantArray::default()));
                }
                return array_type(new_key, new_item);
            }
        }
        _ => {}
    }
    t.clone()
}
