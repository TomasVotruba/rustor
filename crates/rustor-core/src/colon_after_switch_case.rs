//! Replaces the `;` that may end a switch `case` label with the `:` PHP 8.5
//! expects there, the semicolon form being deprecated.

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk;
use rustor_base::rule::internal::tokens;

/// Turns `case 1;` into `case 1:`.
#[derive(Default)]
pub struct ColonAfterSwitchCase {
    pub php_version: Option<Version>,
}

impl ColonAfterSwitchCase {
    pub fn new(php_version: Option<Version>) -> Self {
        ColonAfterSwitchCase { php_version }
    }
}

impl Rule for ColonAfterSwitchCase {
    fn name(&self) -> &'static str {
        "colon-after-switch-case"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["case", "default"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .as_ref()
            .is_some_and(|version| version.less(&Version::new(8, 5)))
        {
            return false;
        }
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            if let Node::StmtCase(switch_case) = node
                && let Some(separator) = switch_case.case_separator_tkn
                && separator.bytes() == b";"
            {
                switch_case.case_separator_tkn = Some(tokens::with_value(context.arena, separator, ":"));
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

    #[test]
    fn replaces_the_semicolon_after_a_case() {
        assert_rule(
            &ColonAfterSwitchCase::default(),
            "<?php\nswitch ($value) {\n    case 'baz';\n        echo 'baz';\n}",
            "<?php\nswitch ($value) {\n    case 'baz':\n        echo 'baz';\n}",
        );
    }

    #[test]
    fn keeps_the_space_before_the_separator() {
        assert_rule(
            &ColonAfterSwitchCase::default(),
            "<?php\nswitch ($value) {\n    case 'baz' ;\n        echo 'baz';\n}",
            "<?php\nswitch ($value) {\n    case 'baz' :\n        echo 'baz';\n}",
        );
    }

    #[test]
    fn replaces_the_separator_of_an_empty_case() {
        assert_rule(
            &ColonAfterSwitchCase::default(),
            "<?php\nswitch ($value) {\n    case 'baz';\n}",
            "<?php\nswitch ($value) {\n    case 'baz':\n}",
        );
    }

    #[test]
    fn replaces_the_separator_of_fall_through_cases() {
        assert_rule(
            &ColonAfterSwitchCase::default(),
            "<?php\nswitch ($value) {\n    case 'baz';\n    case 'bar';\n        echo 'test';\n}",
            "<?php\nswitch ($value) {\n    case 'baz':\n    case 'bar':\n        echo 'test';\n}",
        );
    }

    #[test]
    fn replaces_the_separator_in_a_nested_switch() {
        assert_rule(
            &ColonAfterSwitchCase::default(),
            "<?php\nswitch ($a) {\n    case 1:\n        switch ($b) {\n            case 2;\n        }\n}",
            "<?php\nswitch ($a) {\n    case 1:\n        switch ($b) {\n            case 2:\n        }\n}",
        );
    }

    #[test]
    fn leaves_a_colon_untouched() {
        let source = "<?php\nswitch ($value) {\n    case 'baz':\n        echo 'baz';\n}";
        assert_rule(&ColonAfterSwitchCase::default(), source, source);
    }

    #[test]
    fn leaves_a_default_label_untouched() {
        let source = "<?php\nswitch ($value) {\n    default;\n        echo 'baz';\n}";
        assert_rule(&ColonAfterSwitchCase::default(), source, source);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php\nswitch ($value) {\n    case 'baz';\n}";
        assert_rule(&ColonAfterSwitchCase::new(Some(Version::new(8, 4))), source, source);
    }
}
