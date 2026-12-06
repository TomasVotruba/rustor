//! Rector's ConstantArrayTypeGeneralizer and TypeNormalizer: turns a constant array into the
//! `array<key, item>` tag Rector prints.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::rc::Rc;

use super::php_type::{
    Constant, PhpType, Type, array_type, item_type, key_type, mixed_type, scalar_type, traverse, union, union_members,
};

/// How deep nested arrays are spelled out before `mixed`.
const MAX_NESTING: usize = 3;
/// The printed length above which a union collapses.
const MAX_UNION_LENGTH: usize = 77;

/// Turns unsupported when it meets a type it cannot print the way Rector does.
#[derive(Default)]
pub(super) struct Generalizer {
    pub(super) unsupported: bool,
}

impl Generalizer {
    /// Prints a constant array, spelling out a sole nested constant array up to MAX_NESTING levels.
    pub(super) fn generalize_array(&mut self, array: &PhpType, nesting: usize) -> String {
        let key = self.generalize_constant_types(&key_type(array));
        let item = item_type(array);
        if matches!(&*item, PhpType::Never) {
            return "array{}".to_string();
        }

        let item_text = match &*item {
            PhpType::ConstantArray(_) if nesting >= MAX_NESTING => "mixed".to_string(),
            PhpType::ConstantArray(_) => self.generalize_array(&item, nesting + 1),
            _ => {
                let mut generalized = self.generalize_constant_types(&item);
                if matches!(&*generalized, PhpType::Never) {
                    generalized = mixed_type();
                }
                self.print(&generalized, false)
            }
        };
        format!("array<{}, {item_text}>", self.print(&key, false))
    }

    /// Widens constants to their general type, as Rector's TypeNormalizer::generalizeConstantTypes() does.
    /// Only a constant list passed in directly gets a mixed key, as Rector counts the depth per call.
    fn generalize_constant_types(&mut self, root: &Type) -> Type {
        let mut depth = 0;
        self.generalize_with_depth(root, &mut depth)
    }

    fn generalize_with_depth(&mut self, t: &Type, depth: &mut usize) -> Type {
        *depth += 1;
        match &**t {
            PhpType::Constant(constant) => scalar_type(constant.name()),
            PhpType::ConstantArray(_) => {
                let key = if !is_implicit_list(t) {
                    self.generalize_constant_types(&key_type(t))
                } else if *depth == 1 {
                    mixed_type()
                } else {
                    scalar_type("int")
                };
                let mut item = traverse(&item_type(t), &mut |child| self.generalize_with_depth(child, depth));
                if matches!(&*item, PhpType::Constant(Constant::String(_))) {
                    item = scalar_type("string");
                }
                if matches!(&*item, PhpType::ConstantArray(_)) {
                    item = self.generalize_constant_types(&item);
                }
                array_type(key, item)
            }
            PhpType::Union(members) => self.generalize_union(members),
            _ => {
                let converted = traverse(t, &mut |child| self.generalize_with_depth(child, depth));
                if matches!(&*converted, PhpType::Never) {
                    return mixed_type();
                }
                converted
            }
        }
    }

    /// Widens each member, merges arrays of the same key and item, and collapses a union printed longer than
    /// MAX_UNION_LENGTH.
    fn generalize_union(&mut self, members: &[Type]) -> Type {
        let mut generalized: Vec<Type> = Vec::new();
        for member in members {
            let generalized_member = self.generalize_constant_types(member);
            if matches!(&*generalized_member, PhpType::Array(..))
                && merge_into_existing(&mut generalized, &generalized_member)
            {
                continue;
            }
            generalized.push(generalized_member);
        }

        let mut unique = uniquate_types(generalized);
        if unique.len() == 1 {
            return unique.swap_remove(0);
        }
        let result = Rc::new(PhpType::Union(unique.clone()));
        if self.print(&result, true).len() <= MAX_UNION_LENGTH || avoids_trimming(&unique) {
            return result;
        }
        if unique.iter().any(|member| !matches!(&**member, PhpType::Array(..))) {
            return mixed_type();
        }
        shared_array_structure(&unique)
    }

    /// Prints a generalized type as Rector's StaticTypeMapper does: integers widen to int, the union members
    /// sort as PHPStan sorts them, and an array of items prints as `T[]`. short prints class names without
    /// their namespace.
    fn print(&mut self, t: &Type, short: bool) -> String {
        let node = self.doc_node(&widen_integers(t), short);
        style_node(&node).to_string()
    }

    fn doc_node(&mut self, t: &Type, short: bool) -> DocNode {
        match &**t {
            PhpType::Never => DocNode::identifier("never"),
            PhpType::Mixed => DocNode::identifier("mixed"),
            PhpType::Null => DocNode::identifier("null"),
            PhpType::Scalar(name) => DocNode::identifier(name),
            PhpType::Class(name) if short => DocNode::identifier(
                name.rsplit_once('\\')
                    .map_or(name.as_str(), |(_, short_name)| short_name),
            ),
            PhpType::Class(name) => DocNode::identifier(name),
            PhpType::Constant(Constant::Bool(value)) => DocNode::identifier(&value.to_string()),
            PhpType::Constant(Constant::Float(value)) => {
                let text = float_text(*value);
                if text.is_none() {
                    self.unsupported = true;
                }
                DocNode::identifier(&text.unwrap_or_default())
            }
            PhpType::Array(key, item) => match (&**key, &**item) {
                (PhpType::Mixed, PhpType::Mixed) => DocNode::identifier("array"),
                (PhpType::Mixed, _) => DocNode::Generic("array".to_string(), vec![self.doc_node(item, short)]),
                _ => DocNode::Generic(
                    "array".to_string(),
                    vec![self.doc_node(key, short), self.doc_node(item, short)],
                ),
            },
            PhpType::Union(members) => DocNode::Union(
                sort_types(members)
                    .iter()
                    .map(|member| self.doc_node(member, short))
                    .collect(),
            ),
            _ => {
                self.unsupported = true;
                DocNode::identifier("mixed")
            }
        }
    }
}

/// Whether the key type is two or more integers 0, 1, 2...
fn is_implicit_list(array: &PhpType) -> bool {
    let key = key_type(array);
    let PhpType::Union(members) = &*key else {
        return false;
    };
    members.iter().enumerate().all(|(index, member)| {
        matches!(&**member, PhpType::Constant(Constant::Int(value)) if usize::try_from(*value) == Ok(index))
    })
}

fn merge_into_existing(generalized: &mut [Type], array: &Type) -> bool {
    let PhpType::Array(array_key, array_item) = &**array else {
        return false;
    };
    let key_hash = type_hash(array_key);
    for existing in generalized.iter_mut() {
        let PhpType::Array(existing_key, existing_item) = &**existing else {
            continue;
        };
        if type_hash(existing_key) != key_hash {
            continue;
        }
        let mut item_types = uniquate_types(vec![existing_item.clone(), array_item.clone()]);
        if item_types.len() != 1 {
            continue;
        }
        *existing = array_type(existing_key.clone(), item_types.swap_remove(0));
        return true;
    }
    false
}

/// Drops the constant values and the duplicates, as Rector's TypeFactory::uniquateTypes() does.
fn uniquate_types(types: Vec<Type>) -> Vec<Type> {
    let mut unique: Vec<Type> = Vec::new();
    let mut positions: HashMap<String, usize> = HashMap::new();
    for t in types {
        let t = match &*t {
            PhpType::Constant(constant) => scalar_type(constant.name()),
            _ => t,
        };
        let hash = type_hash(&t);
        if let Some(&position) = positions.get(&hash) {
            unique[position] = t;
            continue;
        }
        positions.insert(hash, unique.len());
        unique.push(t);
    }
    unique
}

/// Rector's TypeHasher: a constant hashes by its kind alone.
fn type_hash(t: &PhpType) -> String {
    match t {
        PhpType::Array(key, item) => format!("{}{}{}[]", type_hash(item), type_hash(key), item.identity()),
        PhpType::Class(name) => name.clone(),
        PhpType::Constant(constant) => format!("constant {}", constant.name()),
        PhpType::Null => "constant null".to_string(),
        PhpType::ConstantArray(_) => "constant array".to_string(),
        _ => t.identity(),
    }
}

/// Keeps a long union of objects, which name imports shorten.
fn avoids_trimming(members: &[Type]) -> bool {
    let mut has_class = false;
    for member in members {
        if member.is_constant_scalar() || matches!(&**member, PhpType::ConstantArray(_)) {
            return false;
        }
        has_class |= matches!(&**member, PhpType::Class(_));
    }
    has_class
}

/// Keeps the array structure all the arrays share, down to the first depth they differ at, as Rector's
/// ArrayTypeLeastCommonDenominatorResolver.
fn shared_array_structure(types: &[Type]) -> Type {
    let mut keys = Vec::new();
    let mut items = Vec::new();
    for t in types {
        let PhpType::Array(key, item) = &**t else {
            return mixed_type();
        };
        keys.push(key.clone());
        items.push(item.clone());
    }
    let Some((first, rest)) = keys.split_first() else {
        return mixed_type();
    };
    let mut key = first.clone();
    for other in rest {
        key = intersect_keys(&key, other);
    }
    if matches!(&*key, PhpType::Never) {
        key = mixed_type();
    }
    array_type(key, shared_array_structure(&items))
}

fn intersect_keys(first: &Type, second: &Type) -> Type {
    if matches!(&**first, PhpType::Mixed) {
        return second.clone();
    }
    if matches!(&**second, PhpType::Mixed) {
        return first.clone();
    }
    let second_members = union_members(second);
    let mut common = Vec::new();
    for member in union_members(first) {
        for other in &second_members {
            if member.identity() == other.identity() {
                common.push(member.clone());
            }
        }
    }
    union(common)
}

fn widen_integers(t: &Type) -> Type {
    match &**t {
        PhpType::Scalar("int") | PhpType::Constant(Constant::Int(_)) => scalar_type("int"),
        PhpType::Union(_) | PhpType::Array(..) => traverse(t, &mut widen_integers),
        _ => t.clone(),
    }
}

/// Prints a float as PHP casts it to a string, with a `.0` added to a whole number. An exponent form is not
/// modelled.
fn float_text(value: f64) -> Option<String> {
    if value.is_nan() || value.is_infinite() {
        return None;
    }
    let absolute = value.abs();
    if absolute != 0.0 && !(1e-4..1e15).contains(&absolute) {
        return None;
    }
    let mut text = value.to_string();
    if !text.contains('.') {
        text.push_str(".0");
    }
    Some(text)
}

/// A printed PHPDoc type: an identifier, `array<...>`, `T[]` or a union.
#[derive(Clone)]
enum DocNode {
    Identifier(String),
    Generic(String, Vec<DocNode>),
    ArrayOf(Box<DocNode>),
    Union(Vec<DocNode>),
}

impl DocNode {
    fn identifier(name: &str) -> DocNode {
        DocNode::Identifier(name.to_string())
    }

    fn union_members(&self) -> Vec<DocNode> {
        match self {
            DocNode::Union(members) => members.clone(),
            _ => vec![self.clone()],
        }
    }
}

impl std::fmt::Display for DocNode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let join = |nodes: &[DocNode], separator: &str| {
            nodes
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(separator)
        };
        match self {
            DocNode::Union(members) => write!(formatter, "{}", join(members, "|")),
            DocNode::ArrayOf(inner) if matches!(**inner, DocNode::Union(_)) => write!(formatter, "({inner})[]"),
            DocNode::ArrayOf(inner) => write!(formatter, "{inner}[]"),
            DocNode::Generic(name, params) => write!(formatter, "{name}<{}>", join(params, ", ")),
            DocNode::Identifier(name) => write!(formatter, "{name}"),
        }
    }
}

/// Rector's StaticTypeMapper::styleTypeNode(): `array` reads as `mixed[]`, an array of items as `T[]` - a
/// union of items as `A[]|B[]` - and a union flattens and drops repeated members.
fn style_node(node: &DocNode) -> DocNode {
    match node {
        DocNode::Union(members) => {
            let mut styled: Vec<DocNode> = Vec::new();
            let mut positions: HashMap<String, usize> = HashMap::new();
            for member in members {
                for single in style_node(member).union_members() {
                    let text = single.to_string();
                    if let Some(&position) = positions.get(&text) {
                        styled[position] = single;
                        continue;
                    }
                    positions.insert(text, styled.len());
                    styled.push(single);
                }
            }
            DocNode::Union(styled)
        }
        DocNode::Identifier(name) if name == "array" => DocNode::ArrayOf(Box::new(DocNode::identifier("mixed"))),
        DocNode::Generic(name, params) => {
            let params: Vec<DocNode> = params.iter().map(style_node).collect();
            if name == "array"
                && is_array_of_items_only(&params)
                && let Some(item) = params.last()
            {
                return match item {
                    DocNode::Union(members) => DocNode::Union(
                        members
                            .iter()
                            .map(|member| DocNode::ArrayOf(Box::new(member.clone())))
                            .collect(),
                    ),
                    _ => DocNode::ArrayOf(Box::new(item.clone())),
                };
            }
            DocNode::Generic(name.clone(), params)
        }
        _ => node.clone(),
    }
}

fn is_array_of_items_only(params: &[DocNode]) -> bool {
    if params.len() == 2 && params[0].to_string() != "int" {
        return false;
    }
    let Some(last) = params.last() else {
        return false;
    };
    let items = last.union_members();
    items.iter().all(|item| {
        let is_generic = matches!(item, DocNode::Generic(..));
        !(is_generic && items.len() > 1) && !(params.len() == 2 && (matches!(item, DocNode::ArrayOf(_)) || is_generic))
    })
}

/// Orders union members as PHPStan's UnionTypeHelper::sortTypes() does: constants first, then by description,
/// boolean constants and null last. A stable insertion sort, as the comparison need not be a total order.
fn sort_types(types: &[Type]) -> Vec<Type> {
    let mut sorted = types.to_vec();
    for index in 1..sorted.len() {
        let mut position = index;
        while position > 0 && compare_types(&sorted[position], &sorted[position - 1]) == Ordering::Less {
            sorted.swap(position, position - 1);
            position -= 1;
        }
    }
    sorted
}

fn compare_types(first: &PhpType, second: &PhpType) -> Ordering {
    if matches!(first, PhpType::Null) {
        return Ordering::Greater;
    }
    if matches!(second, PhpType::Null) {
        return Ordering::Less;
    }
    let first_is_bool = matches!(first, PhpType::Constant(Constant::Bool(_)));
    let second_is_bool = matches!(second, PhpType::Constant(Constant::Bool(_)));
    if first_is_bool != second_is_bool {
        return if first_is_bool {
            Ordering::Greater
        } else {
            Ordering::Less
        };
    }
    if first.is_constant_scalar() != second.is_constant_scalar() {
        return if first.is_constant_scalar() {
            Ordering::Less
        } else {
            Ordering::Greater
        };
    }
    if let (Some(first_value), Some(second_value)) = (numeric_value(first), numeric_value(second)) {
        if first_value < second_value {
            return Ordering::Less;
        }
        if first_value > second_value {
            return Ordering::Greater;
        }
        return match (first.name(), second.name()) {
            ("int", "float") => Ordering::Less,
            ("float", "int") => Ordering::Greater,
            _ => Ordering::Equal,
        };
    }
    if let (PhpType::Constant(Constant::String(first_text)), PhpType::Constant(Constant::String(second_text))) =
        (first, second)
    {
        return compare_strings(first_text, second_text);
    }
    compare_strings(&describe(first), &describe(second))
}

fn numeric_value(t: &PhpType) -> Option<f64> {
    match t {
        // the precision loss matches PHPStan comparing the values as floats
        #[allow(clippy::cast_precision_loss)]
        PhpType::Constant(Constant::Int(value)) => Some(*value as f64),
        PhpType::Constant(Constant::Float(value)) => Some(*value),
        _ => None,
    }
}

/// The type-only description PHPStan sorts by.
fn describe(t: &PhpType) -> String {
    match t {
        PhpType::Never => "never".to_string(),
        PhpType::Mixed => "mixed".to_string(),
        PhpType::Class(name) => name.strip_prefix('\\').unwrap_or(name).to_string(),
        PhpType::Constant(Constant::Bool(value)) => value.to_string(),
        PhpType::Array(..) | PhpType::ConstantArray(_) => "array".to_string(),
        _ => t.name().to_string(),
    }
}

fn compare_strings(first: &str, second: &str) -> Ordering {
    first
        .to_lowercase()
        .cmp(&second.to_lowercase())
        .then_with(|| first.cmp(second))
}
