//! Reads an array literal into the types PHPStan sees: a constant scalar keeps its value, a nested array
//! literal keeps its entries.

use std::rc::Rc;

use php_parser::ast::{ExprArray, Node};

use super::generalizer::Generalizer;
use super::php_type::{ArrayKey, Constant, ConstantArray, PhpType, Type, mixed_type, scalar_type, union};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::phpstring;

/// The type of one array value as PHPStan sees a literal array.
#[derive(Clone, Default)]
pub(super) struct ValueType {
    /// int, float, string, bool, true, false, null, mixed, a class or a union of those.
    pub(super) scalar: String,
    /// The constant value of a constant scalar.
    pub(super) literal: String,
    pub(super) constant: bool,
    pub(super) is_array: bool,
    pub(super) entries: Vec<ArrayEntry>,
}

#[derive(Clone)]
pub(super) struct ArrayEntry {
    pub(super) key: String,
    pub(super) int_key: bool,
    /// A key array_filter() may have dropped.
    pub(super) optional: bool,
    pub(super) value: ValueType,
}

impl ValueType {
    pub(super) fn scalar(scalar: &str) -> ValueType {
        ValueType {
            scalar: scalar.to_string(),
            ..ValueType::default()
        }
    }

    pub(super) fn constant(scalar: &str, literal: &str) -> ValueType {
        ValueType {
            scalar: scalar.to_string(),
            literal: literal.to_string(),
            constant: true,
            ..ValueType::default()
        }
    }

    pub(super) fn array(entries: Vec<ArrayEntry>) -> ValueType {
        ValueType {
            is_array: true,
            entries,
            ..ValueType::default()
        }
    }

    /// The value as the PHPStan type of the literal.
    fn php_type(&self) -> Option<Type> {
        if self.is_array {
            let mut array = ConstantArray::default();
            for entry in &self.entries {
                let key = if entry.int_key {
                    ArrayKey::Int(entry.key.parse().ok()?)
                } else {
                    ArrayKey::String(entry.key.clone())
                };
                array.keys.push(key);
                array.values.push(entry.value.php_type()?);
                array.optional.push(entry.optional);
            }
            return Some(Rc::new(PhpType::ConstantArray(array)));
        }
        if self.constant {
            return constant_type(&self.scalar, &self.literal);
        }

        let mut parts = Vec::new();
        for part in self.scalar.split('|') {
            parts.push(match part {
                "int" => scalar_type("int"),
                "float" => scalar_type("float"),
                "string" => scalar_type("string"),
                "bool" => scalar_type("bool"),
                "true" | "false" => Rc::new(PhpType::Constant(Constant::Bool(part == "true"))),
                "null" => Rc::new(PhpType::Null),
                "mixed" => mixed_type(),
                _ if part.starts_with('\\') => Rc::new(PhpType::Class(part.to_string())),
                _ => return None,
            });
        }
        Some(union(parts))
    }
}

/// The constant of a scalar literal.
pub(super) fn constant_type(scalar: &str, literal: &str) -> Option<Type> {
    let constant = match scalar {
        "int" => Constant::Int(parse_integer(literal)?),
        "float" => {
            let value: f64 = literal.replace('_', "").parse().ok()?;
            if value.is_infinite() {
                return None;
            }
            Constant::Float(value)
        }
        "string" => Constant::String(literal.to_string()),
        "true" | "false" => Constant::Bool(scalar == "true"),
        "null" => return Some(Rc::new(PhpType::Null)),
        _ => return None,
    };
    Some(Rc::new(PhpType::Constant(constant)))
}

/// Reads an integer literal with its base prefix - `0x`, `0b`, `0o` or a leading `0` for octal - and
/// underscores.
fn parse_integer(literal: &str) -> Option<i64> {
    let (negative, unsigned) = match literal.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, literal.strip_prefix('+').unwrap_or(literal)),
    };
    let digits = unsigned.replace('_', "");
    let lowered = digits.to_ascii_lowercase();
    let (radix, body) = if let Some(rest) = lowered.strip_prefix("0x") {
        (16, rest)
    } else if let Some(rest) = lowered.strip_prefix("0b") {
        (2, rest)
    } else if let Some(rest) = lowered.strip_prefix("0o") {
        (8, rest)
    } else if lowered.len() > 1 && lowered.starts_with('0') {
        (8, &lowered[1..])
    } else {
        (10, lowered.as_str())
    };
    if body.is_empty() || body.starts_with(['+', '-']) {
        return None;
    }
    let value = i128::from_str_radix(body, radix).ok()?;
    i64::try_from(if negative { -value } else { value }).ok()
}

/// Whether a key text is a canonical decimal integer: `0` or a digit run without leading zero.
fn is_canonical_integer(text: &str) -> bool {
    let digits = text.strip_prefix('-').unwrap_or(text);
    if text == "0" {
        return true;
    }
    !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()) && !digits.starts_with('0')
}

fn decoded(raw: Option<&[u8]>) -> Option<String> {
    let (value, _) = phpstring::decode(raw?)?;
    Some(String::from_utf8_lossy(&value).into_owned())
}

/// Reads an array literal, given a resolver for the leaf values it does not read itself.
pub(super) fn array_value(array: &ExprArray<'_>, leaf: &dyn Fn(&Node<'_>) -> Option<ValueType>) -> Option<ValueType> {
    let mut entries: Vec<ArrayEntry> = Vec::new();
    let mut next_index: i64 = 0;
    for item in array.items.as_deref().unwrap_or_default() {
        let Node::ExprArrayItem(item) = item else {
            return None;
        };
        if item.val.is_none() && item.key.is_none() {
            // a trailing comma
            continue;
        }
        if item.ellipsis_tkn.is_some() || item.ampersand_tkn.is_some() {
            return None;
        }
        let value = literal_value(item.val.as_ref()?, leaf)?;

        let (key, int_key) = match &item.key {
            None => (next_index.to_string(), true),
            Some(Node::ScalarLnumber(number)) => (text(number.value).parse::<i64>().ok()?.to_string(), true),
            Some(Node::ScalarString(string)) => {
                let key = decoded(string.value)?;
                let int_key = is_canonical_integer(&key) && key.len() < 19;
                (key, int_key)
            }
            Some(_) => return None,
        };

        if int_key {
            let number: i64 = key.parse().unwrap_or_default();
            if number < 0 {
                return None;
            }
            next_index = next_index.max(number + 1);
        }

        let mut replaced = false;
        for entry in &mut entries {
            if entry.key == key && entry.int_key == int_key {
                entry.value = value.clone();
                replaced = true;
            }
        }
        if !replaced {
            entries.push(ArrayEntry {
                key,
                int_key,
                optional: false,
                value,
            });
        }
    }
    Some(ValueType::array(entries))
}

pub(super) fn literal_value(expr: &Node<'_>, leaf: &dyn Fn(&Node<'_>) -> Option<ValueType>) -> Option<ValueType> {
    match expr {
        Node::ExprArray(array) => array_value(array, leaf),
        Node::ScalarString(string) => Some(ValueType::constant("string", &decoded(string.value)?)),
        Node::ScalarLnumber(number) => Some(ValueType::constant("int", text(number.value))),
        Node::ScalarDnumber(number) => Some(ValueType::constant("float", text(number.value))),
        Node::ExprUnaryMinus(minus) => match &minus.expr {
            Some(Node::ScalarLnumber(number)) => Some(ValueType::constant("int", &format!("-{}", text(number.value)))),
            Some(Node::ScalarDnumber(number)) => {
                Some(ValueType::constant("float", &format!("-{}", text(number.value))))
            }
            _ => None,
        },
        _ => leaf(expr),
    }
}

/// The `@return` type Rector infers for a returned array.
pub(super) fn generalize(array: &ValueType) -> Option<String> {
    let array_type = array.php_type()?;
    let mut generalizer = Generalizer::default();
    let printed = generalizer.generalize_array(&array_type, 0);
    (!generalizer.unsupported).then_some(printed)
}
