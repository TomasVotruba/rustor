//! An extra rule, outside Rector: turns a closure into an arrow function only when the line it ends up on
//! is short, so a longer closure keeps its readable multi-line form.

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};

use crate::closure_to_arrow_function;

/// The longest line, indentation not counted, an arrow function is worth converting to.
const MAX_LENGTH: usize = 80;

/// Replaces a single-return closure with an arrow function when its line, indentation not counted, stays
/// within 80 characters.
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
    fn converts_a_closure_whose_line_stays_short() {
        check(
            "<?php\n$prices = array_map(function ($item) { return $item->price; }, $items);",
            "<?php\n$prices = array_map(fn($item) => $item->price, $items);",
        );
    }

    #[test]
    fn does_not_count_the_indentation() {
        check(
            "<?php\nclass Provider {\n    public function register() {\n        $this->app->scoped('panel', function (): Manager {\n            return new Manager;\n        });\n    }\n}",
            "<?php\nclass Provider {\n    public function register() {\n        $this->app->scoped('panel', fn(): Manager => new Manager);\n    }\n}",
        );
    }

    #[test]
    fn converts_a_line_of_exactly_80_characters() {
        // $upperCasedNameOfTheUserAb = (fn (string $named): string => strtoupper($named)); is 80 characters
        check(
            "<?php\n$upperCasedNameOfTheUserAb = function (string $named): string { return strtoupper($named); };",
            "<?php\n$upperCasedNameOfTheUserAb = (fn(string $named): string => strtoupper($named));",
        );
    }

    #[test]
    fn leaves_a_line_of_81_characters() {
        let source =
            "<?php\n$upperCasedNameOfTheUserAbc = function (string $named): string { return strtoupper($named); };";
        check(source, source);
    }

    #[test]
    fn counts_the_code_around_the_closure() {
        let source = "<?php\nBlade::extendTheCompilerWithAnotherDirective(function ($view) {\n    return preg_replace('/\\s*@trim\\s*/m', '', $view);\n});";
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
        let source = "<?php\n$upperCasedNameOfTheUserAb = static function (string $named): string { return strtoupper($named); };";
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
