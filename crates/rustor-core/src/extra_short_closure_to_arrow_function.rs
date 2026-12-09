//! An extra rule, outside Rector: turns a closure into an arrow function only when the arrow function is
//! short, so a longer closure keeps its readable multi-line form.

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};

use crate::closure_to_arrow_function;

/// The longest arrow function, `fn (...) => expr`, worth converting to.
const MAX_LENGTH: usize = 60;

/// Replaces a single-return closure with an arrow function of at most 60 characters on one line.
#[derive(Default)]
pub struct ExtraShortClosureToArrowFunction {
    pub php_version: Option<Version>,
}

impl ExtraShortClosureToArrowFunction {
    pub fn new(php_version: Option<Version>) -> Self {
        ExtraShortClosureToArrowFunction { php_version }
    }
}

impl Rule for ExtraShortClosureToArrowFunction {
    fn name(&self) -> &'static str {
        "extra-short-closure-to-arrow-function"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        closure_to_arrow_function::convert(self.php_version, root, context, Some(MAX_LENGTH))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&ExtraShortClosureToArrowFunction::default(), source, expected);
    }

    #[test]
    fn converts_a_short_closure() {
        check(
            "<?php $prices = array_map(function ($item) { return $item->price; }, $items);",
            "<?php $prices = array_map(fn($item) => $item->price, $items);",
        );
    }

    #[test]
    fn converts_a_short_closure_written_over_several_lines() {
        check(
            "<?php\nclass Page {\n    public function boot() {\n        Blade::extend(function ($view) {\n            return preg_replace('/\\s*@trim\\s*/m', '', $view);\n        });\n    }\n}",
            "<?php\nclass Page {\n    public function boot() {\n        Blade::extend(fn($view) => preg_replace('/\\s*@trim\\s*/m', '', $view));\n    }\n}",
        );
    }

    #[test]
    fn converts_an_arrow_function_of_exactly_60_characters() {
        // fn (string $name): string => strtoupper($name . '-abcdefgh') is 60 characters
        check(
            "<?php $upper = function (string $name): string { return strtoupper($name . '-abcdefgh'); };",
            "<?php $upper = (fn(string $name): string => strtoupper($name . '-abcdefgh'));",
        );
    }

    #[test]
    fn leaves_an_arrow_function_of_61_characters() {
        let source = "<?php $upper = function (string $name): string { return strtoupper($name . '-abcdefghi'); };";
        check(source, source);
    }

    #[test]
    fn leaves_a_long_closure() {
        let source = "<?php $this->extraModalFooterActions(function (): array {\n    return $this->canCreateAnother() ? [$this->getCreateAnotherAction()] : [];\n});";
        check(source, source);
    }

    #[test]
    fn leaves_a_short_closure_returning_an_expression_over_several_lines() {
        let source = "<?php $make = function (): array {\n    return [\n        'a' => 1,\n    ];\n};";
        check(source, source);
    }

    #[test]
    fn counts_the_static_marker() {
        let source =
            "<?php $upper = static function (string $name): string { return strtoupper($name . '-abcdefgh'); };";
        check(source, source);
    }

    #[test]
    fn leaves_a_closure_the_long_rule_would_leave() {
        let source = "<?php $scale = function ($item) { return $item * $rate; };";
        check(source, source);
    }

    #[test]
    fn skips_before_php_74() {
        let source = "<?php $double = function ($item) { return $item * 2; };";
        assert_rule(
            &ExtraShortClosureToArrowFunction::new(Some(Version::new(7, 3))),
            source,
            source,
        );
    }
}
