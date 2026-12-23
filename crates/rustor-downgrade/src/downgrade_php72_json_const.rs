//! Removes `JSON_INVALID_UTF8_IGNORE` and `JSON_INVALID_UTF8_SUBSTITUTE`, the json flags PHP 7.2 added.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::{is_constant, remove_constants};
use rustor_base::rule::internal::nodewalk::inspect;

const CONSTANTS: &[&str] = &["JSON_INVALID_UTF8_IGNORE", "JSON_INVALID_UTF8_SUBSTITUTE"];

/// Drops the PHP 7.2 json flags.
#[derive(Default)]
pub struct DowngradePhp72JsonConst;

impl Rule for DowngradePhp72JsonConst {
    fn name(&self) -> &'static str {
        "downgrade-php72-json-const"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["json_invalid_utf8_"]
    }

    /// Replaces each flag with 0 or drops it from a `|` chain, except under an `if (defined(...))` check of one
    /// of them.
    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut found = false;
        inspect(root, &mut |node| {
            found = found || is_constant(node, CONSTANTS);
            !found
        });
        if !found {
            return false;
        }
        remove_constants(context.arena, root, CONSTANTS);
        true
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradePhp72JsonConst;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradePhp72JsonConst, Version::new(8, 4), source, expected);
    }

    #[test]
    fn replaces_a_lone_flag_with_0() {
        check(
            r"<?php $decoder = new Decoder($connection, true, 512, \JSON_INVALID_UTF8_IGNORE);",
            "<?php $decoder = new Decoder($connection, true, 512, 0);",
        );
    }

    #[test]
    fn drops_the_flag_from_a_chain() {
        check(
            "<?php $json = json_encode($value, JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE | JSON_INVALID_UTF8_SUBSTITUTE);",
            "<?php $json = json_encode($value, JSON_UNESCAPED_SLASHES | JSON_UNESCAPED_UNICODE);",
        );
    }

    #[test]
    fn drops_both_flags_around_a_kept_one() {
        check(
            "<?php $json = json_encode($value, JSON_INVALID_UTF8_IGNORE | $flags | JSON_INVALID_UTF8_SUBSTITUTE);",
            "<?php $json = json_encode($value, $flags);",
        );
    }

    #[test]
    fn turns_a_chain_of_only_the_flags_into_0() {
        check(
            "<?php $json = json_encode($value, JSON_INVALID_UTF8_IGNORE | JSON_INVALID_UTF8_SUBSTITUTE);",
            "<?php $json = json_encode($value, 0);",
        );
    }

    #[test]
    fn leaves_the_flag_under_a_defined_check() {
        let source =
            "<?php if (defined('JSON_INVALID_UTF8_IGNORE')) { return json_encode($value, JSON_INVALID_UTF8_IGNORE); }";
        check(source, source);
    }

    #[test]
    fn leaves_other_flags_alone() {
        let source = "<?php $json = json_encode($value, JSON_HEX_TAG | JSON_PRETTY_PRINT);";
        check(source, source);
    }
}
