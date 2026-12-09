//! Flips the quotes of a string literal that escapes its own quote character,
//! so `'It\'s'` becomes `"It's"` and `"say \"hi\""` becomes `'say "hi"'`.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk;
use rustor_base::rule::internal::tokens;

/// Swaps single and double quotes where that drops the quote escapes.
pub struct SimplifyQuoteEscape;

impl Rule for SimplifyQuoteEscape {
    fn name(&self) -> &'static str {
        "simplify-quote-escape"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            let Node::ScalarString(string) = node else {
                return true;
            };
            if string.minus_tkn.is_some() {
                return true;
            }
            let Some(token) = string.string_tkn else {
                return true;
            };
            let raw = token.bytes();
            if raw.len() < 2 || raw[0] != raw[raw.len() - 1] {
                return true;
            }
            let Ok(body) = std::str::from_utf8(&raw[1..raw.len() - 1]) else {
                return true;
            };
            let flipped = match raw[0] {
                b'\'' => single_to_double(body),
                b'"' => double_to_single(body),
                _ => None,
            };
            let Some(flipped) = flipped else {
                return true;
            };
            let replaced = tokens::with_value(arena, token, &flipped);
            string.string_tkn = Some(replaced);
            string.value = replaced.value;
            changed = true;
            true
        });
        changed
    }
}

/// A single-quoted body holding `'` but no `"` as a double-quoted literal.
/// Any backslash left after unescaping `\'` declines.
fn single_to_double(body: &str) -> Option<String> {
    let value = body.replace("\\'", "'");
    if value.contains('\\') || value.contains('"') || !value.contains('\'') || !is_plain_text(&value) {
        return None;
    }
    Some(format!("\"{value}\""))
}

/// A double-quoted body whose only escape is `\"` as a single-quoted literal.
fn double_to_single(body: &str) -> Option<String> {
    let value = body.replace("\\\"", "\"");
    if value.contains('\\') || value.contains('\'') || !value.contains('"') || !is_plain_text(&value) {
        return None;
    }
    Some(format!("'{value}'"))
}

/// Rejects a `$` and control bytes, whose flipped literal could read differently.
fn is_plain_text(value: &str) -> bool {
    !value.contains('$') && value.bytes().all(|byte| byte >= 0x20 && byte != 0x7f)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn flips_an_escaped_single_quote_to_double_quotes() {
        assert_rule(
            &SimplifyQuoteEscape,
            r#"<?php $name = '\' Sara';"#,
            r#"<?php $name = "' Sara";"#,
        );
    }

    #[test]
    fn flips_an_escaped_double_quote_to_single_quotes() {
        assert_rule(
            &SimplifyQuoteEscape,
            r#"<?php $name = "\" Tom";"#,
            r#"<?php $name = '" Tom';"#,
        );
    }

    #[test]
    fn flips_a_string_holding_accented_characters() {
        assert_rule(
            &SimplifyQuoteEscape,
            r#"<?php $message = 'Merci d\'insérer un message.';"#,
            r#"<?php $message = "Merci d'insérer un message.";"#,
        );
    }

    #[test]
    fn keeps_a_string_holding_both_quote_kinds() {
        assert_rule(
            &SimplifyQuoteEscape,
            r#"<?php $name = "\" Tom'"; $other = '\' Sara"';"#,
            r#"<?php $name = "\" Tom'"; $other = '\' Sara"';"#,
        );
    }

    #[test]
    fn keeps_a_single_quoted_string_holding_a_backslash() {
        assert_rule(
            &SimplifyQuoteEscape,
            r#"<?php $name = 'Foo\Bar::add(string $message = \'\')';"#,
            r#"<?php $name = 'Foo\Bar::add(string $message = \'\')';"#,
        );
    }

    #[test]
    fn keeps_a_single_quoted_string_holding_a_dollar() {
        assert_rule(
            &SimplifyQuoteEscape,
            r#"<?php $name = 'it\'s $5';"#,
            r#"<?php $name = 'it\'s $5';"#,
        );
    }

    #[test]
    fn keeps_a_double_quoted_string_with_another_escape() {
        assert_rule(
            &SimplifyQuoteEscape,
            r#"<?php $name = "\"\n\t"; $space = "\u{00A0}\"";"#,
            r#"<?php $name = "\"\n\t"; $space = "\u{00A0}\"";"#,
        );
    }

    #[test]
    fn keeps_a_string_holding_invalid_utf_8() {
        let source: &[u8] = b"<?php $name = 'd\\'ins\xe9rer';";
        let arena = php_parser::ast::Arena::new();
        let config = php_parser::Config {
            version: Some(php_parser::version::Version::new(8, 0)),
        };
        let result = php_parser::parse(&arena, source, config).expect("supported version");
        let mut root = result.root.expect("root node");
        let context = FileContext::new(&arena, &mut root);
        let changed = SimplifyQuoteEscape.apply(&mut root, &context);
        let mut printer = php_parser::visitor::printer::Printer::new(Vec::new());
        printer.print(&root).expect("print");
        let after = printer.into_inner();
        assert!(
            changed || after == source,
            "the rule changed the tree but reported no change"
        );
        assert_eq!(after, source);
    }

    #[test]
    fn keeps_a_string_without_quotes_inside() {
        assert_rule(
            &SimplifyQuoteEscape,
            r#"<?php $name = "Tom"; $other = 'Sara';"#,
            r#"<?php $name = "Tom"; $other = 'Sara';"#,
        );
    }
}
