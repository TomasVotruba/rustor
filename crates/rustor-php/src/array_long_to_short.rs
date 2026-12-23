//! Rewrites the long `array()` syntax into the short `[]` form, leaving
//! already-short arrays untouched.

use php_parser::ast::Node;
use php_parser::token::Token;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::tokens;

/// Converts every long `array()` literal to the short `[]` syntax.
pub struct ArrayLongToShort;

impl Rule for ArrayLongToShort {
    fn name(&self) -> &'static str {
        "array-long-to-short"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::ExprArray(array) = node else {
                return true;
            };
            let Some(keyword) = array.array_tkn.take() else {
                return true;
            };
            changed = true;
            // the keyword's trivia moves onto the opening bracket; like Rector,
            // which blanks only the keyword, whitespace before `(` stays
            if let Some(open) = array.open_bracket_tkn {
                let mut trivia: Vec<Token<'a>> = keyword.free_floating.unwrap_or_default().to_vec();
                trivia.extend_from_slice(open.free_floating.unwrap_or_default());
                let trivia: &'a [Token<'a>] = arena.alloc_slice_copy(&trivia);
                let open = tokens::with_trivia(arena, open, Some(trivia));
                array.open_bracket_tkn = Some(tokens::with_value(arena, open, "["));
            }
            if let Some(close) = array.close_bracket_tkn {
                array.close_bracket_tkn = Some(tokens::with_value(arena, close, "]"));
            }
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::ArrayLongToShort;
    use rustor_base::testing::assert_rule;

    #[test]
    fn shortens_a_simple_list_array() {
        assert_rule(
            &ArrayLongToShort,
            "<?php $values = array(1, 2, 3);",
            "<?php $values = [1, 2, 3];",
        );
    }

    #[test]
    fn shortens_an_empty_array() {
        assert_rule(&ArrayLongToShort, "<?php $values = array();", "<?php $values = [];");
    }

    #[test]
    fn shortens_an_associative_array() {
        assert_rule(
            &ArrayLongToShort,
            "<?php $map = array('a' => 1, 'b' => 2);",
            "<?php $map = ['a' => 1, 'b' => 2];",
        );
    }

    #[test]
    fn leaves_an_already_short_array_untouched() {
        assert_rule(
            &ArrayLongToShort,
            "<?php $values = [1, 2, 3];",
            "<?php $values = [1, 2, 3];",
        );
    }

    #[test]
    fn shortens_nested_arrays() {
        assert_rule(
            &ArrayLongToShort,
            "<?php $matrix = array(array(1, 2), array(3, 4));",
            "<?php $matrix = [[1, 2], [3, 4]];",
        );
    }

    #[test]
    fn shortens_a_mix_of_long_and_short_arrays() {
        assert_rule(
            &ArrayLongToShort,
            "<?php $values = array(1, [2, 3], array(4));",
            "<?php $values = [1, [2, 3], [4]];",
        );
    }

    #[test]
    fn keeps_the_space_between_the_keyword_and_the_parenthesis() {
        assert_rule(
            &ArrayLongToShort,
            "<?php $values = array (1, 2);",
            "<?php $values =  [1, 2];",
        );
    }

    #[test]
    fn keeps_indentation_of_a_multiline_array() {
        assert_rule(
            &ArrayLongToShort,
            "<?php\n$values = array(\n    1,\n    2,\n);",
            "<?php\n$values = [\n    1,\n    2,\n];",
        );
    }
}
