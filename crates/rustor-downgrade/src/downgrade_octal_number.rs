//! Rewrites the explicit octal prefix `0o`, which PHP 8.1 added, as a plain leading `0`.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::tokens;

/// Drops the `o` of each `0o`/`0O` octal literal.
#[derive(Default)]
pub struct DowngradeOctalNumber;

impl Rule for DowngradeOctalNumber {
    fn name(&self) -> &'static str {
        "downgrade-octal-number"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["0o"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::ScalarLnumber(literal) = node else {
                return true;
            };
            let value = match literal.number_tkn {
                Some(token) => text(token.value),
                None => text(literal.value),
            };
            let Some(digits) = value.strip_prefix("0o").or_else(|| value.strip_prefix("0O")) else {
                return true;
            };
            let downgraded: &'a str = arena.alloc_str(&format!("0{digits}"));
            literal.value = Some(downgraded.as_bytes());
            if let Some(token) = literal.number_tkn {
                literal.number_tkn = Some(tokens::with_value(arena, token, downgraded));
            }
            changed = true;
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeOctalNumber;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradeOctalNumber, Version::new(8, 1), source, expected);
    }

    #[test]
    fn drops_the_o_of_a_lowercase_octal_prefix() {
        check("<?php return 0o777;", "<?php return 0777;");
    }

    #[test]
    fn drops_the_o_of_an_uppercase_octal_prefix() {
        check("<?php return 0O777;", "<?php return 0777;");
    }

    #[test]
    fn leaves_strings_binary_and_legacy_octal_numbers_untouched() {
        let source = "<?php $result = '0O777'; $binaryNumber = 0b1111; $legacy = 0777;";
        check(source, source);
    }
}
