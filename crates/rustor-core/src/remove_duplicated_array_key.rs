//! Drops an array item whose key a later item of the same array overwrites.
//! Only keys known from the source are compared: an integer or string literal
//! (normalized the way PHP casts an array key), a plain variable or a constant
//! fetch. Like Rector, items of one key written differently, as `1` and `'1'`,
//! are no duplicates. The duplicates must sit next to each other, or with literal keys
//! only the last value takes the slot of the first key, like Rector. The
//! dropped and moved values must be free of side effects, and a moved value
//! reading a variable must not pass one. Keyless, spread, by-reference or
//! commented items and destructuring targets are left alone.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Arena, ExprArray, ExprArrayItem, Node, Vec};
use php_parser::token::{Token, TokenId};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{
    comment_text, inspect, inspect_mut, leading_token, set_leading_trivia, token_text,
};
use rustor_base::rule::internal::tokens::Trivia;
use rustor_base::rule::internal::{nativefunction, sideeffect};

/// Parts a normalized key from its spelling.
const SPELLING_SEPARATOR: char = '\0';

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

    fn needles(&self) -> &'static [&'static str] {
        &["=>"]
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
        // the spelling tells apart the items of one key written differently
        keys[index] = normalize_key(key).map_or_else(String::new, |normalized| {
            format!("{normalized}{SPELLING_SEPARATOR}{}", token_text(key))
        });
    }

    let plan = moved_overwritten_items(array, &keys)
        .or_else(|| adjacent_overwritten_items(array, &keys).map(|removed| (std::vec::Vec::new(), removed)));
    let Some((moves, removed)) = plan.filter(|(_, removed)| !removed.is_empty()) else {
        return false;
    };

    let all = array.items.take().unwrap_or_else(|| Vec::new_in(arena));
    let separators = array.separator_tkns.take().unwrap_or_else(|| Vec::new_in(arena));
    let missing_separators = all.len().saturating_sub(separators.len());
    let trivia: std::vec::Vec<Option<Trivia<'a>>> = all
        .iter()
        .map(|item| leading_token(item).map(|leading| leading.free_floating))
        .collect();
    let mut slots: std::vec::Vec<Option<Node<'a>>> = all.into_iter().map(Some).collect();
    for &(from, to) in &moves {
        let Some(mut item) = slots.get_mut(from).and_then(Option::take) else {
            continue;
        };
        let slot_trivia = trivia.get(to).copied().flatten().flatten();
        let own_trivia = trivia.get(from).copied().flatten().flatten();
        set_leading_trivia(arena, &mut item, moved_trivia(arena, slot_trivia, own_trivia));
        if let Some(slot) = slots.get_mut(to) {
            *slot = Some(item);
        }
    }

    let mut kept_items = Vec::new_in(arena);
    let mut kept_separators = Vec::new_in(arena);
    let mut pending_leading = None;
    let mut pending = false;
    for (index, item) in slots.into_iter().enumerate() {
        if removed.contains(&index) {
            // the run's first dropped item hands its leading whitespace on
            if !pending && let Some(Some(leading)) = trivia.get(index) {
                pending_leading = leading_whitespace(arena, *leading);
                pending = true;
            }
            continue;
        }
        let Some(mut item) = item else {
            continue;
        };
        if pending && leading_token(&item).is_some() {
            set_leading_trivia(arena, &mut item, pending_leading);
        }
        pending = false;
        kept_items.push(item);
        if let Some(separator) = separators.get(index) {
            kept_separators.push(*separator);
        }
    }
    // a dropped last item takes the comma before it along
    kept_separators.truncate(kept_items.len().saturating_sub(missing_separators));
    array.items = Some(kept_items);
    array.separator_tkns = Some(kept_separators);
    true
}

/// The whitespace leading the trivia, up to its first comment.
fn leading_whitespace<'a>(arena: &'a Arena, trivia: Trivia<'a>) -> Trivia<'a> {
    let tokens = trivia?;
    let end = tokens
        .iter()
        .position(|token| token.id == TokenId::T_COMMENT || token.id == TokenId::T_DOC_COMMENT)
        .unwrap_or(tokens.len());
    if end == tokens.len() {
        return trivia;
    }
    Some(arena.alloc_slice_copy(&tokens[..end]))
}

/// The slot's whitespace, followed by the comments the moved item brings.
fn moved_trivia<'a>(arena: &'a Arena, slot: Trivia<'a>, own: Trivia<'a>) -> Trivia<'a> {
    let own_tokens = own.unwrap_or_default();
    let whitespace = leading_whitespace(arena, own).unwrap_or_default().len();
    if whitespace == own_tokens.len() {
        return slot;
    }
    let mut tokens: std::vec::Vec<Token<'a>> = slot.unwrap_or_default().to_vec();
    tokens.extend_from_slice(&own_tokens[whitespace..]);
    Some(arena.alloc_slice_copy(&tokens))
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

/// When all keys are literals, the last item of each repeated key, which
/// takes the slot of the first, and the items dropped.
type Moves = (std::vec::Vec<(usize, usize)>, HashSet<usize>);

fn moved_overwritten_items(array: &ExprArray<'_>, keys: &[String]) -> Option<Moves> {
    let mut positions: HashMap<&str, std::vec::Vec<usize>> = HashMap::new();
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
        positions.entry(key.as_str()).or_default().push(index);
    }

    let mut moves = std::vec::Vec::new();
    let mut removed = HashSet::new();
    for indexes in positions.values() {
        let Some((&last, earlier)) = indexes.split_last() else {
            continue;
        };
        let Some(&first) = earlier.first() else {
            continue;
        };
        // an item between sets the same key, written differently
        if (first + 1..last).any(|index| keys[index] != keys[last] && same_key(&keys[index], &keys[last])) {
            continue;
        }
        if reads_variable(item_at(array, last)?.val.as_ref())
            && (first + 1..last).any(|index| item_at(array, index).is_some_and(|item| !is_passable(item)))
        {
            continue;
        }
        for &index in earlier {
            if !is_removable(item_at(array, index)?, array, index) {
                return None;
            }
        }
        // the moved item leaves its comma behind
        let separator = array
            .separator_tkns
            .as_deref()
            .and_then(|separators| separators.get(last).copied());
        if !sideeffect::pure(item_at(array, last)?.val.as_ref()) || has_comment(separator) {
            return None;
        }
        moves.push((last, first));
        removed.extend(&earlier[1..]);
        removed.insert(last);
    }
    Some((moves, removed))
}

/// Whether two keys are the same one to PHP, however written.
fn same_key(left: &str, right: &str) -> bool {
    let normalized = |key: &str| key.rsplit_once(SPELLING_SEPARATOR).map(|(value, _)| value.to_string());
    normalized(left) == normalized(right)
}

/// Whether the value reads a variable, which an item evaluated before it may change.
fn reads_variable(value: Option<&Node<'_>>) -> bool {
    let mut found = false;
    if let Some(value) = value {
        inspect(value, &mut |node| {
            found |= matches!(node, Node::ExprVariable(_));
            !found
        });
    }
    found
}

/// Whether a value reading a variable gives the same when evaluated before the item.
fn is_passable(item: &ExprArrayItem<'_>) -> bool {
    item.ampersand_tkn.is_none() && sideeffect::pure_with(item.val.as_ref(), &nativefunction::has_no_side_effects)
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
    fn keeps_a_value_reading_a_variable_behind_a_side_effect() {
        for value in ["$value = 5", "$value++", "array_shift($value)", "&$value"] {
            let source = format!("<?php\n$items = ['a' => 1, 'b' => {value}, 'a' => $value];");
            check(&source, &source);
        }
    }

    #[test]
    fn moves_a_value_a_side_effect_cannot_change() {
        check(
            "<?php\n$items = ['a' => 1, 'b' => array_shift($lines), 'a' => 2];",
            "<?php\n$items = ['a' => 2, 'b' => array_shift($lines)];",
        );
        check(
            "<?php\n$items = ['a' => 1, 'b' => strtoupper($name), 'a' => $name];",
            "<?php\n$items = ['a' => $name, 'b' => strtoupper($name)];",
        );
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
    fn keeps_items_of_the_same_key_written_differently() {
        for items in [
            "'1' => 'A', 1 => 'B'",
            "1 => 'A', '1' => 'B', 1 => 'C'",
            "'type' => 'A', \"type\" => 'B', 'type' => 'C'",
        ] {
            let source = format!("<?php\n$items = [{items}];");
            check(&source, &source);
        }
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
    fn moves_the_last_value_to_the_first_key_with_another_key_between() {
        check(
            "<?php\n$items = [1 => 'A', 2 => 'B', 1 => 'C'];",
            "<?php\n$items = [1 => 'C', 2 => 'B'];",
        );
    }

    #[test]
    fn keeps_position_of_first_key() {
        check(
            "<?php
class KeepPositionOfFirstKey
{
    public function getColumns(): array
    {
        return [
            'id' => 'ID',
            'name' => 'Name',
            'email' => 'E-mail',
            // renamed
            'name' => 'Full name',
            'id' => 'Number',
        ];
    }
}",
            "<?php
class KeepPositionOfFirstKey
{
    public function getColumns(): array
    {
        return [
            'id' => 'Number',
            // renamed
            'name' => 'Full name',
            'email' => 'E-mail',
        ];
    }
}",
        );
    }

    #[test]
    fn skips_value_with_side_effect() {
        let source = "<?php
class SkipValueWithSideEffect
{
    public function run(array $lines): array
    {
        return [
            'title' => array_shift($lines),
            'title' => array_shift($lines),
            'body' => $lines,
        ];
    }
}";
        check(source, source);
    }

    #[test]
    fn skips_a_moved_value_with_side_effect() {
        let source = "<?php\n$items = [1 => 'A', 2 => 'B', 1 => run()];";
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
