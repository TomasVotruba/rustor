//! Reads and adds the options of an options array literal.

use php_parser::ast::{Arena, ExprArray, Node};

use super::array::{append_item, has_newline, new_array_item, whitespace_only};
use crate::rule::internal::literalvalue::{self, Value};
use crate::rule::internal::nodewalk::leading_token;
use crate::rule::internal::phpunit::array_items;

/// Whether every item of the options array literal has a literal key, so none can be key, and no item has key.
pub fn lacks_option(options: &ExprArray<'_>, key: &str) -> bool {
    let wanted = Value::string(key.as_bytes()).key;
    array_items(options).iter().all(|item| {
        let Node::ExprArrayItem(array_item) = item else {
            return false;
        };
        if array_item.ellipsis_tkn.is_some() {
            return false;
        }
        array_item
            .key
            .as_ref()
            .and_then(literalvalue::from_expr)
            .is_some_and(|value| value.key != wanted)
    })
}

/// Adds `'key' => value` last to the options array literal, on a line of its own when the items sit one per line.
pub fn append_option<'a>(arena: &'a Arena, options: &mut ExprArray<'a>, key: &str, value: Node<'a>) {
    let mut trivia = None;
    if let Some(last) = array_items(options).last().and_then(leading_token)
        && has_newline(last.free_floating)
    {
        trivia = whitespace_only(arena, last.free_floating);
    }
    let item = new_array_item(arena, key, value);
    append_item(arena, options, item, trivia);
}
