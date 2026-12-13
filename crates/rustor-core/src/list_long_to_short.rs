//! Rewrites the long `list()` destructuring into the short `[]` form of PHP 7.1,
//! leaving already-short lists untouched.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk;
use rustor_base::rule::internal::tokens;

/// Converts every long `list()` destructuring to the short `[]` syntax.
pub struct ListLongToShort;

impl Rule for ListLongToShort {
    fn name(&self) -> &'static str {
        "list-long-to-short"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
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

#[cfg(test)]
mod tests {
    use super::ListLongToShort;
    use rustor_base::testing::assert_rule;

    #[test]
    fn shortens_a_simple_list_assignment() {
        assert_rule(
            &ListLongToShort,
            "<?php list($a, $b) = $values;",
            "<?php [$a, $b] = $values;",
        );
    }

    #[test]
    fn shortens_a_list_with_skipped_items() {
        assert_rule(
            &ListLongToShort,
            "<?php list(, $b) = $values;",
            "<?php [, $b] = $values;",
        );
    }

    #[test]
    fn shortens_an_associative_list() {
        assert_rule(
            &ListLongToShort,
            "<?php list('a' => $a, 'b' => $b) = $map;",
            "<?php ['a' => $a, 'b' => $b] = $map;",
        );
    }

    #[test]
    fn leaves_an_already_short_list_untouched() {
        assert_rule(
            &ListLongToShort,
            "<?php [$a, $b] = $values;",
            "<?php [$a, $b] = $values;",
        );
    }

    #[test]
    fn shortens_nested_lists() {
        assert_rule(
            &ListLongToShort,
            "<?php list($a, list($b, $c)) = $values;",
            "<?php [$a, [$b, $c]] = $values;",
        );
    }

    #[test]
    fn shortens_nested_keyed_lists_and_lists_in_a_foreach() {
        assert_rule(
            &ListLongToShort,
            "<?php\nlist(list($id, $name), $total) = $row;\nlist('user' => list('id' => $userId, 'tags' => list(, $secondTag)), 'total' => $userTotal) = $row;\nforeach ($rows as $key => list($value, list($from, $to))) {}",
            "<?php\n[[$id, $name], $total] = $row;\n['user' => ['id' => $userId, 'tags' => [, $secondTag]], 'total' => $userTotal] = $row;\nforeach ($rows as $key => [$value, [$from, $to]]) {}",
        );
    }

    #[test]
    fn drops_the_space_between_the_keyword_and_the_parenthesis() {
        assert_rule(
            &ListLongToShort,
            "<?php list ($a, $b) = $values;",
            "<?php [$a, $b] = $values;",
        );
    }

    #[test]
    fn shortens_a_list_in_a_foreach() {
        assert_rule(
            &ListLongToShort,
            "<?php foreach ($rows as list($a, $b)) {}",
            "<?php foreach ($rows as [$a, $b]) {}",
        );
    }

    #[test]
    fn keeps_indentation_of_a_multiline_list() {
        assert_rule(
            &ListLongToShort,
            "<?php\nlist(\n    $a,\n    $b,\n) = $values;",
            "<?php\n[\n    $a,\n    $b,\n] = $values;",
        );
    }
}
