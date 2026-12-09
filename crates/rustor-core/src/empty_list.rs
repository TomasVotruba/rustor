//! Gives an empty `list()` a throwaway variable. PHP 7.0 made destructuring
//! into an empty list a compile error, where PHP 5 accepted it as a no-op.

use php_parser::ast::{Arena, ExprArrayItem, ExprList, ExprVariable, IntoNode, Node, Vec};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::identifier;
use rustor_base::rule::internal::nodewalk::{inspect_mut, token_comments};
use rustor_base::rule::internal::tokens;

const PLACEHOLDER: &str = "$unusedGenerated";

/// Fills an empty list() with a placeholder variable.
#[derive(Default)]
pub struct EmptyList {
    pub php_version: Option<Version>,
}

impl EmptyList {
    pub fn new(php_version: Option<Version>) -> Self {
        EmptyList { php_version }
    }
}

impl Rule for EmptyList {
    fn name(&self) -> &'static str {
        "empty-list"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::ExprList(list) = node
                && is_empty(list)
            {
                fill(context.arena, list);
                changed = true;
            }
            true
        });
        changed
    }
}

/// Whether a list has no item that receives a value.
fn is_empty(list: &ExprList<'_>) -> bool {
    list.items
        .iter()
        .flatten()
        .all(|item| matches!(item, Node::ExprArrayItem(item) if item.val.is_none()))
}

/// Puts the placeholder variable into the first slot of an empty list.
fn fill<'a>(arena: &'a Arena, list: &mut ExprList<'a>) {
    let variable = ExprVariable {
        name: Some(identifier(arena, TokenId::T_VARIABLE, PLACEHOLDER)),
        ..Default::default()
    }
    .node(arena);
    let items = list.items.get_or_insert_with(|| Vec::new_in(arena));
    match items.first_mut() {
        Some(Node::ExprArrayItem(item)) => item.val = Some(variable),
        _ => {
            items.push(
                ExprArrayItem {
                    val: Some(variable),
                    ..Default::default()
                }
                .node(arena),
            );
            return;
        }
    }
    respace_slots(arena, list);
}

/// Lays out a list of empty slots the way Rector prints it: every slot after
/// a comma opens with one space.
fn respace_slots<'a>(arena: &'a Arena, list: &mut ExprList<'a>) {
    let Some(separators) = list.separator_tkns.as_mut() else {
        return;
    };
    if separators.is_empty()
        || separators
            .iter()
            .any(|separator| !token_comments(Some(separator)).is_empty())
    {
        return;
    }
    let Some(close) = list.close_bracket_tkn else {
        return;
    };
    if !token_comments(Some(close)).is_empty() {
        return;
    }
    separators[0] = tokens::with_trivia(arena, separators[0], None);
    for separator in separators.iter_mut().skip(1) {
        *separator = tokens::with_trivia(arena, separator, tokens::whitespace(arena, " "));
    }
    list.close_bracket_tkn = Some(tokens::with_trivia(arena, close, tokens::whitespace(arena, " ")));
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn fills_an_empty_list() {
        assert_rule(
            &EmptyList::default(),
            "<?php list() = $values;",
            "<?php list($unusedGenerated) = $values;",
        );
    }

    #[test]
    fn fills_a_list_of_empty_slots() {
        assert_rule(
            &EmptyList::default(),
            "<?php list(, ,) = $a;",
            "<?php list($unusedGenerated, , ) = $a;",
        );
    }

    #[test]
    fn fills_a_nested_empty_list() {
        assert_rule(
            &EmptyList::default(),
            "<?php list($x, list(), $y) = $a;",
            "<?php list($x, list($unusedGenerated), $y) = $a;",
        );
    }

    #[test]
    fn leaves_a_list_with_a_variable_untouched() {
        assert_rule(
            &EmptyList::default(),
            "<?php list(, $second) = $a;",
            "<?php list(, $second) = $a;",
        );
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php list() = $values;";
        assert_rule(&EmptyList::new(Some(Version::new(5, 6))), source, source);
    }
}
