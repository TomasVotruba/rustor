//! Rewrites the curly brace offset access `$value{0}` into the square bracket
//! form `$value[0]` (PHP 8.0 removed the curly form).

use php_parser::ast::Node;
use php_parser::token::{Token, TokenId};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk;

/// Converts every curly brace subscript to a square bracket one.
pub struct CurlyOffsetToSquareBracket;

impl Rule for CurlyOffsetToSquareBracket {
    fn name(&self) -> &'static str {
        "curly-offset-to-square-bracket"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            let Node::ExprArrayDimFetch(fetch) = node else {
                return true;
            };
            let (Some(open), Some(close)) = (fetch.open_bracket_tkn, fetch.close_bracket_tkn) else {
                return true;
            };
            if open.id != TokenId::char(b'{') || close.id != TokenId::char(b'}') {
                return true;
            }
            let swap = |token: &Token<'a>, character: u8| -> &'a Token<'a> {
                arena.alloc(Token {
                    id: TokenId::char(character),
                    value: Some(arena.alloc_slice_copy(&[character])),
                    ..*token
                })
            };
            fetch.open_bracket_tkn = Some(swap(open, b'['));
            fetch.close_bracket_tkn = Some(swap(close, b']'));
            changed = true;
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use php_parser::ast::Arena;
    use php_parser::version::Version;
    use php_parser::{Config, parse};

    use super::*;
    use rustor_base::testing::print;

    fn assert_rule(source: &str, expected: &str) {
        let arena = Arena::new();
        let config = Config {
            version: Some(Version::new(7, 4)),
        };
        let result = parse(&arena, source.as_bytes(), config).expect("supported version");
        assert!(result.errors.is_empty(), "parse errors: {:?}", result.errors);
        let mut root = result.root.expect("root node");
        let context = FileContext::new(&arena, &mut root);
        let before = print(&root);
        let changed = CurlyOffsetToSquareBracket.apply(&mut root, &context);
        let actual = print(&root);
        assert!(
            changed || before == actual,
            "the rule changed the tree but reported no change"
        );
        assert_eq!(actual, expected);
    }

    #[test]
    fn converts_a_string_offset() {
        assert_rule("<?php $initial = $name{0};", "<?php $initial = $name[0];");
    }

    #[test]
    fn converts_a_literal_key() {
        assert_rule("<?php $id = $row{'id'};", "<?php $id = $row['id'];");
    }

    #[test]
    fn converts_both_offsets_of_a_chain() {
        assert_rule("<?php $cell = $rows{0}{1};", "<?php $cell = $rows[0][1];");
    }

    #[test]
    fn converts_an_offset_on_a_property_fetch() {
        assert_rule("<?php $initial = $this->name{0};", "<?php $initial = $this->name[0];");
    }

    #[test]
    fn converts_an_offset_written_to() {
        assert_rule("<?php $name{0} = 'A';", "<?php $name[0] = 'A';");
    }

    #[test]
    fn keeps_the_subscript_expression() {
        assert_rule("<?php $next = $rows{$index + 1};", "<?php $next = $rows[$index + 1];");
    }

    #[test]
    fn leaves_a_square_offset_untouched() {
        assert_rule("<?php $initial = $name[0];", "<?php $initial = $name[0];");
    }

    #[test]
    fn leaves_an_append_untouched() {
        assert_rule("<?php $rows[] = 1;", "<?php $rows[] = 1;");
    }

    #[test]
    fn leaves_a_block_untouched() {
        assert_rule("<?php if ($ok) { $count++; }", "<?php if ($ok) { $count++; }");
    }

    #[test]
    fn leaves_a_dollar_curly_offset_in_a_string_untouched() {
        let source = "<?php echo \"Hello ${row['name']}, your id is ${row[0]}\";";
        assert_rule(source, source);
    }

    #[test]
    fn leaves_a_dollar_curly_offset_already_changed_to_curly_dollar_untouched() {
        let arena = Arena::new();
        let config = Config {
            version: Some(Version::new(8, 2)),
        };
        let source = "<?php\necho \"Hello ${row['name']}, your id is ${row[0]}\";\n\necho <<<TEXT\n    Dear ${row['name']},\n    your code starts with ${code[0]}\n    TEXT;\n";
        let result = parse(&arena, source.as_bytes(), config).expect("supported version");
        assert!(result.errors.is_empty(), "parse errors: {:?}", result.errors);
        let mut root = result.root.expect("root node");
        let context = FileContext::new(&arena, &mut root);
        assert!(crate::dollar_curly_to_curly_dollar::DollarCurlyToCurlyDollar.apply(&mut root, &context));
        assert!(!CurlyOffsetToSquareBracket.apply(&mut root, &context));
        assert_eq!(
            print(&root),
            "<?php\necho \"Hello {$row['name']}, your id is {$row[0]}\";\n\necho <<<TEXT\n    Dear {$row['name']},\n    your code starts with {$code[0]}\n    TEXT;\n"
        );
    }
}
