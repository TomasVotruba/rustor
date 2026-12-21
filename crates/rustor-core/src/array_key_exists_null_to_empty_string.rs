//! Replaces a null key passed to `array_key_exists()` with an empty string, the key PHP has always looked
//! null up as, since PHP 8.5 deprecates the null key. Only a `null` literal, or a variable provably holding
//! one, counts as null.

use std::collections::HashSet;

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::literalvariable;
use rustor_base::rule::internal::nodewalk;
use rustor_base::rule::internal::nullargument;

/// Rewrites `array_key_exists(null, $array)` to `array_key_exists('', $array)`.
#[derive(Default)]
pub struct ArrayKeyExistsNullToEmptyString {
    pub php_version: Option<Version>,
}

impl ArrayKeyExistsNullToEmptyString {
    pub fn new(php_version: Option<Version>) -> Self {
        ArrayKeyExistsNullToEmptyString { php_version }
    }
}

impl Rule for ArrayKeyExistsNullToEmptyString {
    fn name(&self) -> &'static str {
        "array-key-exists-null-to-empty-string"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["array_key_exists"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 5)))
        {
            return false;
        }
        let mut changed = false;
        let null_variables: HashSet<usize> = nullargument::variables(root, "array_key_exists", 2, 0)
            .into_keys()
            .collect();
        nodewalk::inspect_mut(root, &mut |node| {
            let matches = nullargument::called(node, "array_key_exists").is_some_and(|call| {
                call.args.as_ref().is_some_and(|args| args.len() == 2)
                    && nullargument::find(call, "key", Some(0)).is_some_and(|argument| {
                        argument.expr.as_ref().is_some_and(|expr| {
                            nullargument::is_null(expr)
                                || matches!(expr, Node::ExprVariable(variable)
                                    if null_variables.contains(&literalvariable::address(variable)))
                        })
                    })
            });
            if matches
                && let Node::ExprFunctionCall(call) = node
                && let Some(argument) = nullargument::find_mut(call, "key", Some(0))
            {
                nullargument::replace(context.arena, argument, nullargument::empty_string(context.arena));
                changed = true;
            }
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&ArrayKeyExistsNullToEmptyString::default(), source, expected);
    }

    #[test]
    fn replaces_a_null_key() {
        check(
            "<?php array_key_exists(null, $array);",
            "<?php array_key_exists('', $array);",
        );
    }

    #[test]
    fn replaces_an_uppercase_null_key() {
        check(
            "<?php array_key_exists( NULL, $array);",
            "<?php array_key_exists( '', $array);",
        );
    }

    #[test]
    fn replaces_a_named_null_key() {
        check(
            "<?php array_key_exists(array: $array, key: null);",
            "<?php array_key_exists(array: $array, key: '');",
        );
    }

    #[test]
    fn replaces_a_variable_holding_null() {
        check(
            "<?php function run($array) { $key = null; return array_key_exists($key, $array); }",
            "<?php function run($array) { $key = null; return array_key_exists('', $array); }",
        );
    }

    #[test]
    fn keeps_a_reassigned_variable() {
        let source = "<?php function run($array) { $key = null; $key = 'a'; return array_key_exists($key, $array); }";
        check(source, source);
    }

    #[test]
    fn keeps_an_integer_key() {
        check(
            "<?php array_key_exists(0, $array);",
            "<?php array_key_exists(0, $array);",
        );
    }

    #[test]
    fn keeps_an_unknown_key() {
        let source = "<?php function run($array, $key) { return array_key_exists($key, $array); }";
        check(source, source);
    }

    #[test]
    fn keeps_a_null_array() {
        check(
            "<?php array_key_exists('a', null);",
            "<?php array_key_exists('a', null);",
        );
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php array_key_exists(null, $array);";
        assert_rule(
            &ArrayKeyExistsNullToEmptyString::new(Some(Version::new(8, 4))),
            source,
            source,
        );
    }
}
