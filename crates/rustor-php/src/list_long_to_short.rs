//! Rewrites the long `list()` destructuring into the short `[]` form of PHP 7.1,
//! leaving already-short lists untouched. A comment ending the line of an item
//! moves to a line of its own, as Rector prints it.

use php_parser::ast::{Arena, Node};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk;
use rustor_base::rule::internal::tokens;

/// Converts every long `list()` destructuring to the short `[]` syntax.
#[derive(Default)]
pub struct ListLongToShort {
    php_version: Option<Version>,
}

impl ListLongToShort {
    pub fn new(php_version: Option<Version>) -> Self {
        ListLongToShort { php_version }
    }
}

impl Rule for ListLongToShort {
    fn name(&self) -> &'static str {
        "list-long-to-short"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["list"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 1)))
        {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            let Node::ExprList(list) = node else {
                return true;
            };
            // a missing keyword token means the list is already short
            let Some(list_tkn) = list.list_tkn.take() else {
                return true;
            };
            changed = true;
            for item in list.items.iter_mut().flatten() {
                move_comment_to_own_line(arena, item);
            }
            if let Some(open) = list.open_bracket_tkn {
                let open = tokens::with_trivia(arena, open, list_tkn.free_floating);
                list.open_bracket_tkn = Some(tokens::with_value(arena, open, "["));
            }
            if let Some(close) = list.close_bracket_tkn {
                list.close_bracket_tkn = Some(tokens::with_value(arena, close, "]"));
            }
            true
        });
        changed
    }
}

/// Breaks the line before a `//` comment that follows the item above on its line.
fn move_comment_to_own_line<'a>(arena: &'a Arena, item: &mut Node<'a>) {
    let Some(trivia) = nodewalk::leading_token(item).and_then(|leading| leading.free_floating) else {
        return;
    };
    let [before, comment, ..] = trivia else {
        return;
    };
    if before.id != TokenId::T_WHITESPACE
        || before.bytes().contains(&b'\n')
        || comment.id != TokenId::T_COMMENT
        || comment.bytes().starts_with(b"/*")
    {
        return;
    }
    let line = format!("\n{}", nodewalk::indentation(item));
    let mut moved = tokens::whitespace(arena, &line).unwrap_or_default().to_vec();
    moved.extend_from_slice(&trivia[1..]);
    nodewalk::set_leading_trivia(arena, item, Some(arena.alloc_slice_copy(&moved)));
}

#[cfg(test)]
mod tests {
    use super::ListLongToShort;
    use php_parser::version::Version;
    use rustor_base::testing::assert_rule;

    #[test]
    fn skips_below_php_7_1() {
        let input = "<?php list($a, $b) = $values;";
        assert_rule(&ListLongToShort::new(Some(Version::new(7, 0))), input, input);
    }

    #[test]
    fn moves_a_trailing_comment_to_its_own_line() {
        assert_rule(
            &ListLongToShort::default(),
            "<?php\nlist(\n    'a' => $a, // first\n    // second\n    'b' => $b,\n) = $data;",
            "<?php\n[\n    'a' => $a,\n    // first\n    // second\n    'b' => $b,\n] = $data;",
        );
    }

    #[test]
    fn shortens_a_simple_list_assignment() {
        assert_rule(
            &ListLongToShort::default(),
            "<?php list($a, $b) = $values;",
            "<?php [$a, $b] = $values;",
        );
    }

    #[test]
    fn shortens_a_list_with_skipped_items() {
        assert_rule(
            &ListLongToShort::default(),
            "<?php list(, $b) = $values;",
            "<?php [, $b] = $values;",
        );
    }

    #[test]
    fn shortens_an_associative_list() {
        assert_rule(
            &ListLongToShort::default(),
            "<?php list('a' => $a, 'b' => $b) = $map;",
            "<?php ['a' => $a, 'b' => $b] = $map;",
        );
    }

    #[test]
    fn leaves_an_already_short_list_untouched() {
        assert_rule(
            &ListLongToShort::default(),
            "<?php [$a, $b] = $values;",
            "<?php [$a, $b] = $values;",
        );
    }

    #[test]
    fn shortens_nested_lists() {
        assert_rule(
            &ListLongToShort::default(),
            "<?php list($a, list($b, $c)) = $values;",
            "<?php [$a, [$b, $c]] = $values;",
        );
    }

    #[test]
    fn shortens_nested_keyed_lists_and_lists_in_a_foreach() {
        assert_rule(
            &ListLongToShort::default(),
            "<?php\nlist(list($id, $name), $total) = $row;\nlist('user' => list('id' => $userId, 'tags' => list(, $secondTag)), 'total' => $userTotal) = $row;\nforeach ($rows as $key => list($value, list($from, $to))) {}",
            "<?php\n[[$id, $name], $total] = $row;\n['user' => ['id' => $userId, 'tags' => [, $secondTag]], 'total' => $userTotal] = $row;\nforeach ($rows as $key => [$value, [$from, $to]]) {}",
        );
    }

    #[test]
    fn drops_the_space_between_the_keyword_and_the_parenthesis() {
        assert_rule(
            &ListLongToShort::default(),
            "<?php list ($a, $b) = $values;",
            "<?php [$a, $b] = $values;",
        );
    }

    #[test]
    fn shortens_a_list_in_a_foreach() {
        assert_rule(
            &ListLongToShort::default(),
            "<?php foreach ($rows as list($a, $b)) {}",
            "<?php foreach ($rows as [$a, $b]) {}",
        );
    }

    #[test]
    fn keeps_indentation_of_a_multiline_list() {
        assert_rule(
            &ListLongToShort::default(),
            "<?php\nlist(\n    $a,\n    $b,\n) = $values;",
            "<?php\n[\n    $a,\n    $b,\n] = $values;",
        );
    }
}
