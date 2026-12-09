//! Drops an array item whose key a later item of the same array overwrites.
//! Only keys known from the source are compared: an integer or string literal
//! (normalized the way PHP casts an array key), a plain variable or a constant
//! fetch. The duplicates must sit next to each other, or with literal keys
//! only keep the key order, and the dropped values must be free of side
//! effects. Keyless, spread, by-reference or commented items and
//! destructuring targets are left alone.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Arena, ExprArray, ExprArrayItem, Node, Vec};
use php_parser::token::{Token, TokenId};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{
    comment_text, inspect, inspect_mut, leading_token, set_leading_trivia, token_text,
};
use rustor_base::rule::internal::sideeffect;

/// Removes array items a later item with the same key overwrites.
#[derive(Default)]
pub struct RemoveDuplicatedArrayKey;

impl RemoveDuplicatedArrayKey {
    pub fn new() -> Self {
        RemoveDuplicatedArrayKey
    }
}

impl Rule for RemoveDuplicatedArrayKey {
    fn name(&self) -> &'static str {
        "remove-duplicated-array-key"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        // every array written to rather than read: the left side of an
        // assignment and the value of a foreach, where each item assigns
        let mut destructuring = HashSet::new();
        inspect(root, &mut |node| {
            match node {
                Node::ExprAssign(assign) => mark(&mut destructuring, assign.var.as_ref()),
                Node::ExprAssignReference(assign) => mark(&mut destructuring, assign.var.as_ref()),
                Node::StmtForeach(foreach) => mark(&mut destructuring, foreach.var.as_ref()),
                _ => {}
            }
            true
        });

        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if !destructuring.contains(&address(node))
                && let Node::ExprArray(array) = node
            {
                changed |= refactor(arena, array);
            }
            true
        });
        changed
    }
}

fn mark(arrays: &mut HashSet<usize>, node: Option<&Node<'_>>) {
    let Some(node @ Node::ExprArray(array)) = node else {
        return;
    };
    arrays.insert(address(node));
    for item in array.items.iter().flatten() {
        if let Node::ExprArrayItem(item) = item {
            mark(arrays, item.val.as_ref());
        }
    }
}

/// Drops the overwritten items, telling whether there were any.
fn refactor<'a>(arena: &'a Arena, array: &mut ExprArray<'a>) -> bool {
    let items = array.items.as_deref().unwrap_or_default();
    let mut keys = vec![String::new(); items.len()];
    for (index, item) in items.iter().enumerate() {
        let Node::ExprArrayItem(item) = item else {
            return false;
        };
        if item.key.is_none() && item.val.is_none() && index == items.len() - 1 {
            // the empty slot a trailing comma leaves
            continue;
        }
        let Some(key) = &item.key else {
            return false;
        };
        if item.ellipsis_tkn.is_some() {
            return false;
        }
        keys[index] = normalize_key(key).unwrap_or_default();
    }

    let removed = overwritten_items(array, &keys).or_else(|| adjacent_overwritten_items(array, &keys));
    let Some(removed) = removed.filter(|removed| !removed.is_empty()) else {
        return false;
    };

    let all = array.items.take().unwrap_or_else(|| Vec::new_in(arena));
    let separators = array.separator_tkns.take().unwrap_or_else(|| Vec::new_in(arena));
    let mut kept_items = Vec::new_in(arena);
    let mut kept_separators = Vec::new_in(arena);
    let mut pending_leading = None;
    let mut pending = false;
    for (index, mut item) in all.into_iter().enumerate() {
        let leading = leading_token(&item);
        if removed.contains(&index) {
            // the run's first dropped item hands its leading whitespace on
            if !pending && let Some(leading) = leading {
                pending_leading = leading.free_floating;
                pending = true;
            }
            continue;
        }
        if pending && leading.is_some() {
            set_leading_trivia(arena, &mut item, pending_leading);
        }
        pending = false;
        kept_items.push(item);
        if let Some(separator) = separators.get(index) {
            kept_separators.push(*separator);
        }
    }
    array.items = Some(kept_items);
    array.separator_tkns = Some(kept_separators);
    true
}

fn item_at<'t, 'a>(array: &'t ExprArray<'a>, index: usize) -> Option<&'t ExprArrayItem<'a>> {
    match array.items.as_deref()?.get(index)? {
        Node::ExprArrayItem(item) => Some(item),
        _ => None,
    }
}

/// Each item the very next item overwrites; dropping those never moves a key.
fn adjacent_overwritten_items(array: &ExprArray<'_>, keys: &[String]) -> Option<HashSet<usize>> {
    let mut removed = HashSet::new();
    for index in 0..keys.len().saturating_sub(1) {
        if keys[index].is_empty() || keys[index] != keys[index + 1] {
            continue;
        }
        if !is_removable(item_at(array, index)?, array, index) {
            return None;
        }
        removed.insert(index);
    }
    Some(removed)
}

/// Every item a later item overwrites, wherever it sits, when all keys are
/// literals and their first occurrences come in the order of their last ones.
fn overwritten_items(array: &ExprArray<'_>, keys: &[String]) -> Option<HashSet<usize>> {
    let mut last_index: HashMap<&str, usize> = HashMap::new();
    let mut first_order = std::vec::Vec::new();
    for (index, key) in keys.iter().enumerate() {
        if key.is_empty() {
            if index == keys.len() - 1 && item_at(array, index).is_some_and(|item| item.val.is_none()) {
                continue;
            }
            return None;
        }
        if !key.starts_with("int:") && !key.starts_with("string:") {
            return None;
        }
        if !last_index.contains_key(key.as_str()) {
            first_order.push(key.as_str());
        }
        last_index.insert(key, index);
    }

    let mut last_order = std::vec::Vec::new();
    let mut removed = HashSet::new();
    for (index, key) in keys.iter().enumerate() {
        if key.is_empty() {
            continue;
        }
        if last_index.get(key.as_str()) == Some(&index) {
            last_order.push(key.as_str());
            continue;
        }
        if !is_removable(item_at(array, index)?, array, index) {
            return None;
        }
        removed.insert(index);
    }
    (first_order == last_order).then_some(removed)
}

/// Whether dropping the item, together with the comma after it, changes
/// nothing but the source.
fn is_removable(item: &ExprArrayItem<'_>, array: &ExprArray<'_>, index: usize) -> bool {
    if item.ampersand_tkn.is_some() || !sideeffect::pure(item.key.as_ref()) || !sideeffect::pure(item.val.as_ref()) {
        return false;
    }
    let item_comments = [item.key.as_ref(), item.val.as_ref()]
        .into_iter()
        .flatten()
        .any(|node| !comment_text(node).is_empty())
        || has_comment(item.ellipsis_tkn)
        || has_comment(item.double_arrow_tkn)
        || has_comment(item.ampersand_tkn);
    if item_comments {
        return false;
    }
    !has_comment(
        array
            .separator_tkns
            .as_deref()
            .and_then(|separators| separators.get(index).copied()),
    )
}

fn has_comment(carrier: Option<&Token<'_>>) -> bool {
    carrier
        .and_then(|carrier| carrier.free_floating)
        .unwrap_or_default()
        .iter()
        .any(|item| item.id == TokenId::T_COMMENT || item.id == TokenId::T_DOC_COMMENT)
}

/// The key an expression stands for, prefixed by its kind, or none when the
/// key cannot be told from the source.
fn normalize_key(node: &Node<'_>) -> Option<String> {
    match node {
        Node::ScalarLnumber(number) => integer_key(text(number.value), false),
        Node::ExprUnaryMinus(minus) => match &minus.expr {
            Some(Node::ScalarLnumber(number)) => integer_key(text(number.value), true),
            _ => None,
        },
        Node::ScalarString(string) => {
            let value = string_value(text(string.value))?;
            if let Some(integer) = canonical_integer(&value) {
                return Some(format!("int:{integer}"));
            }
            Some(format!("string:{value}"))
        }
        Node::ExprVariable(variable) => match &variable.name {
            Some(Node::Identifier(name)) => Some(format!("variable:{}", text(name.value))),
            _ => None,
        },
        Node::ExprConstFetch(_) | Node::ExprClassConstFetch(_) => constant_key(node),
        _ => None,
    }
}

fn constant_key(node: &Node<'_>) -> Option<String> {
    let text = token_text(node);
    let lowered = text.strip_prefix('\\').unwrap_or(&text).to_lowercase();
    // true, false and null cast to keys of their own; leave them be
    if lowered == "true" || lowered == "false" || lowered == "null" {
        return None;
    }
    Some(format!("constant:{text}"))
}

/// Parses an integer literal the way PHP does, refusing one that overflows
/// into a float.
fn integer_key(literal: &str, negative: bool) -> Option<String> {
    let cleaned = literal.replace('_', "");
    let magnitude = parse_unsigned(&cleaned)?;
    let value = if negative {
        if magnitude > i64::MAX as u64 + 1 {
            return None;
        }
        (magnitude as i64).wrapping_neg()
    } else {
        i64::try_from(magnitude).ok()?
    };
    Some(format!("int:{value}"))
}

/// An unsigned integer literal with a `0x`, `0b`, `0o` or `0` octal prefix.
fn parse_unsigned(literal: &str) -> Option<u64> {
    let lower = literal.to_ascii_lowercase();
    let (digits, radix) = if let Some(rest) = lower.strip_prefix("0x") {
        (rest, 16)
    } else if let Some(rest) = lower.strip_prefix("0b") {
        (rest, 2)
    } else if let Some(rest) = lower.strip_prefix("0o") {
        (rest, 8)
    } else if lower.len() > 1 && lower.starts_with('0') {
        (&lower[1..], 8)
    } else {
        (lower.as_str(), 10)
    };
    if digits.is_empty() || digits.starts_with(['+', '-']) {
        return None;
    }
    u64::from_str_radix(digits, radix).ok()
}

/// Unquotes a string literal, refusing a double-quoted one with escapes or
/// interpolation.
fn string_value(literal: &str) -> Option<String> {
    let bytes = literal.as_bytes();
    if bytes.len() < 2 {
        return None;
    }
    let quote = bytes[0];
    if bytes[bytes.len() - 1] != quote {
        return None;
    }
    let inner = &bytes[1..bytes.len() - 1];
    match quote {
        b'\'' => {
            let mut result = std::vec::Vec::with_capacity(inner.len());
            let mut index = 0;
            while index < inner.len() {
                if inner[index] == b'\\' && index + 1 < inner.len() && matches!(inner[index + 1], b'\\' | b'\'') {
                    index += 1;
                }
                result.push(inner[index]);
                index += 1;
            }
            Some(String::from_utf8_lossy(&result).into_owned())
        }
        b'"' => {
            if inner.iter().any(|&byte| byte == b'\\' || byte == b'$') {
                return None;
            }
            Some(String::from_utf8_lossy(inner).into_owned())
        }
        _ => None,
    }
}

/// Whether PHP casts a string key to an integer: a decimal integer without
/// leading zeros or plus sign that fits an int.
fn canonical_integer(value: &str) -> Option<i64> {
    let digits = value.strip_prefix('-').unwrap_or(value);
    if digits.is_empty() || (digits.starts_with('0') && (digits.len() > 1 || value != digits)) {
        return None;
    }
    if !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    value.parse::<i64>().ok()
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

#[cfg(test)]
mod tests {
    use super::RemoveDuplicatedArrayKey;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveDuplicatedArrayKey::new(), source, expected);
    }

    #[test]
    fn keeps_the_last_of_repeated_integer_keys() {
        check(
            "<?php
$items = [
    1 => 'A',
    1 => 'B',
    1 => 'C'
];",
            "<?php
$items = [
    1 => 'C'
];",
        );
    }

    #[test]
    fn keeps_a_trailing_comma() {
        check(
            "<?php
$items = [
    'a' => 1,
    'a' => 2,
];",
            "<?php
$items = [
    'a' => 2,
];",
        );
    }

    #[test]
    fn inline_array_takes_over_the_leading_whitespace() {
        check(
            "<?php\n$items = [ 1 => 'A', 1 => 'B', 2 => 'C'];",
            "<?php\n$items = [ 1 => 'B', 2 => 'C'];",
        );
    }

    #[test]
    fn a_numeric_string_key_collides_with_the_integer() {
        check("<?php\n$items = ['1' => 'A', 1 => 'B'];", "<?php\n$items = [1 => 'B'];");
    }

    #[test]
    fn the_same_variable_key() {
        check(
            "<?php\n$items = [$key => 'A', $key => 'B'];",
            "<?php\n$items = [$key => 'B'];",
        );
    }

    #[test]
    fn the_same_class_constant_key() {
        check(
            "<?php\n$items = [self::A => 'A', self::A => 'B'];",
            "<?php\n$items = [self::A => 'B'];",
        );
    }

    #[test]
    fn skips_a_non_canonical_numeric_string() {
        let source = "<?php\n$items = ['01' => 'A', 1 => 'B'];";
        check(source, source);
    }

    #[test]
    fn skips_duplicates_with_another_key_between_the_key_order_would_change() {
        let source = "<?php\n$items = [1 => 'A', 2 => 'B', 1 => 'C'];";
        check(source, source);
    }

    #[test]
    fn drops_earlier_literal_keys_that_come_back_in_the_same_order() {
        check(
            "<?php
$items = [
    1 => 'A',
    2 => 'B',
    1 => 'E',
    2 => 'F',
    3 => 'G',
];",
            "<?php
$items = [
    1 => 'E',
    2 => 'F',
    3 => 'G',
];",
        );
    }

    #[test]
    fn skips_reordered_literal_keys_with_a_side_effect_in_a_dropped_value() {
        let source = "<?php\n$items = [1 => run(), 2 => 'B', 1 => 'E', 2 => 'F'];";
        check(source, source);
    }

    #[test]
    fn skips_variable_keys_with_another_key_between() {
        let source = "<?php\n$items = [$a => 'A', $b => 'B', $a => 'C', $b => 'D'];";
        check(source, source);
    }

    #[test]
    fn skips_a_dropped_value_with_side_effects() {
        let source = "<?php\n$items = [1 => run(), 1 => 'B'];";
        check(source, source);
    }

    #[test]
    fn skips_call_keys() {
        let source = "<?php\n$items = [rand() => 'A', rand() => 'A'];";
        check(source, source);
    }

    #[test]
    fn skips_property_fetch_keys() {
        let source = "<?php\n$items = [$this->foo => 'A', $this->foo => 'A'];";
        check(source, source);
    }

    #[test]
    fn skips_pre_increment_keys() {
        let source = "<?php\n$items = [$index => 'A', ++$index => 'B', ++$index => 'C'];";
        check(source, source);
    }

    #[test]
    fn skips_an_array_with_a_keyless_item() {
        let source = "<?php\n$items = [1 => 'A', 1 => 'B', 'C'];";
        check(source, source);
    }

    #[test]
    fn skips_a_destructuring_target() {
        let source = "<?php\n[1 => $first, 1 => $second] = $items;";
        check(source, source);
    }

    #[test]
    fn skips_a_commented_item() {
        let source = "<?php
$items = [
    // first
    1 => 'A',
    1 => 'B',
];";
        check(source, source);
    }
}
