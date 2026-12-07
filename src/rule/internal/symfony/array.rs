//! Finds, removes, adds and moves the items of array literals, keeping their layout.

use php_parser::ast::{Arena, ExprArray, ExprArrayItem, IntoNode, Node, Vec};
use php_parser::token::{Token, TokenId};

use super::form::{array_item_key, single_quoted_string};
use super::snippet::space;
use crate::rule::internal::nodewalk::{leading_token, set_leading_trivia};
use crate::rule::internal::phpunit::array_items as without_trailing;
use crate::rule::internal::tokens::{self, Trivia};

/// The index of the item an array literal keys with key.
pub fn find_item(array: &ExprArray<'_>, key: &str) -> Option<usize> {
    array
        .items
        .iter()
        .flatten()
        .position(|item| array_item_key(item).is_some_and(|(_, item_key)| item_key == key))
}

/// Drops the item at index with its separator, handing its leading trivia to the item after it. Returns the item and
/// that trivia.
pub fn remove_item<'a>(arena: &'a Arena, array: &mut ExprArray<'a>, index: usize) -> Option<(Node<'a>, Trivia<'a>)> {
    let items = array.items.as_mut()?;
    if index >= items.len() {
        return None;
    }
    let removed = items.remove(index);
    let trivia = leading_token(&removed).and_then(|leading| leading.free_floating);
    if let Some(separators) = array.separator_tkns.as_mut()
        && index < separators.len()
    {
        separators.remove(index);
    }
    if let Some(next) = items.get_mut(index)
        && leading_token(next).is_some()
    {
        set_leading_trivia(arena, next, trivia);
    }
    Some((removed, trivia))
}

/// Adds item after the last item of an array literal, before the empty one a trailing comma leaves. The item is led
/// by trivia when given, and otherwise laid out like the last item of a list with several, after a space in a list
/// of one.
pub fn append_item<'a>(arena: &'a Arena, array: &mut ExprArray<'a>, mut item: Node<'a>, trivia: Trivia<'a>) {
    let count = without_trailing(array).len();
    let mut trivia = trivia;
    if trivia.is_none() && count > 0 {
        trivia = space(arena);
        if count > 1
            && let Some(last) = leading_token(&without_trailing(array)[count - 1])
        {
            trivia = whitespace_only(arena, last.free_floating);
        }
    }
    set_leading_trivia(arena, &mut item, trivia);

    let items = array.items.get_or_insert_with(|| Vec::new_in(arena));
    let has_trailing = items.len() > count;
    items.insert(count, item);
    let comma = tokens::char_token(arena, b',');
    if count > 0 {
        let separators = array.separator_tkns.get_or_insert_with(|| Vec::new_in(arena));
        if count - 1 < separators.len() {
            // the separator after the old last item now follows the new one
            separators.insert(count - 1, comma);
        } else {
            separators.push(comma);
        }
    } else if has_trailing {
        array
            .separator_tkns
            .get_or_insert_with(|| Vec::new_in(arena))
            .insert(0, comma);
    }
}

/// The whitespace of the trivia, comments left out; none when nothing is left.
pub(super) fn whitespace_only<'a>(arena: &'a Arena, trivia: Trivia<'a>) -> Trivia<'a> {
    let kept: std::vec::Vec<Token<'a>> = trivia
        .unwrap_or_default()
        .iter()
        .filter(|each| each.id == TokenId::T_WHITESPACE)
        .map(|each| Token {
            free_floating: None,
            position: None,
            ..*each
        })
        .collect();
    if kept.is_empty() {
        return None;
    }
    Some(arena.alloc_slice_copy(&kept))
}

/// Builds `'key' => value`.
pub fn new_array_item<'a>(arena: &'a Arena, key: &str, mut value: Node<'a>) -> Node<'a> {
    set_leading_trivia(arena, &mut value, space(arena));
    let arrow = tokens::token(arena, TokenId::T_DOUBLE_ARROW, "=>");
    ExprArrayItem {
        key: Some(single_quoted_string(arena, key)),
        double_arrow_tkn: Some(tokens::with_trivia(arena, arrow, space(arena))),
        val: Some(value),
        ..Default::default()
    }
    .node(arena)
}

/// Builds `[items]` on one line.
pub fn new_short_array<'a>(arena: &'a Arena, items: std::vec::Vec<Node<'a>>) -> Node<'a> {
    let mut array = ExprArray {
        open_bracket_tkn: Some(tokens::char_token(arena, b'[')),
        close_bracket_tkn: Some(tokens::char_token(arena, b']')),
        ..Default::default()
    };
    for item in items {
        append_item(arena, &mut array, item, None);
    }
    array.node(arena)
}

/// Moves the item at index into the array literal the options key with key, renamed to new_key, creating
/// `'key' => [...]` when none is there. It declines when key holds something other than an array literal.
pub fn move_item_under<'a>(arena: &'a Arena, options: &mut ExprArray<'a>, index: usize, key: &str, new_key: &str) {
    let target_index = find_item(options, key);
    if let Some(target_index) = target_index
        && !matches!(&options.items.as_deref().unwrap_or_default()[target_index],
            Node::ExprArrayItem(item) if matches!(item.val, Some(Node::ExprArray(_))))
    {
        return;
    }
    if !matches!(
        options.items.as_deref().unwrap_or_default().get(index),
        Some(Node::ExprArrayItem(_))
    ) {
        return;
    }
    let Some((mut moved, mut trivia)) = remove_item(arena, options, index) else {
        return;
    };
    if let Node::ExprArrayItem(item) = &mut moved {
        item.key = Some(single_quoted_string(arena, new_key));
    }
    if let Some(target_index) = target_index {
        let target_index = if target_index > index {
            target_index - 1
        } else {
            target_index
        };
        if let Some(Node::ExprArrayItem(item)) = options.items.as_mut().and_then(|items| items.get_mut(target_index))
            && let Some(Node::ExprArray(target)) = item.val.as_mut()
        {
            append_item(arena, target, moved, None);
        }
        return;
    }
    // the new option takes the removed one's line, in a list laid out one per line
    if !without_trailing(options).is_empty() && !has_newline(trivia) {
        trivia = None;
    }
    let item = new_array_item(arena, key, new_short_array(arena, vec![moved]));
    append_item(arena, options, item, trivia);
}

pub(super) fn has_newline(trivia: Trivia<'_>) -> bool {
    trivia
        .unwrap_or_default()
        .iter()
        .any(|item| item.bytes().contains(&b'\n'))
}

/// The items of an array literal, nil holes left out.
pub fn array_items<'t, 'a>(node: &'t Node<'a>) -> Option<std::vec::Vec<&'t ExprArrayItem<'a>>> {
    let Node::ExprArray(array) = node else {
        return None;
    };
    Some(
        array
            .items
            .iter()
            .flatten()
            .filter_map(|item| match item {
                Node::ExprArrayItem(item) if item.val.is_some() => Some(&**item),
                _ => None,
            })
            .collect(),
    )
}
