//! Replaces a foreach that only checks whether some item matches with the PHP 8.4 `array_any()`.

use std::sync::Arc;

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::foreachcallback::{self, Found, Shape};

/// Turns `$found = false; foreach (...) { if (cond) { $found = true; break; } }` and its early-return form into `array_any($items, fn($item) => cond)`.
#[derive(Default)]
pub struct ForeachToArrayAny {
    php_version: Option<Version>,
    signatures: Option<Arc<Collector>>,
}

impl ForeachToArrayAny {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_version(php_version: Version) -> Self {
        ForeachToArrayAny {
            php_version: Some(php_version),
            signatures: None,
        }
    }

    /// Also types the calls of functions and methods of other scanned files.
    pub fn with_signatures(mut self, signatures: Arc<Collector>) -> Self {
        self.signatures = Some(signatures);
        self
    }
}

impl Rule for ForeachToArrayAny {
    fn name(&self) -> &'static str {
        "foreach-to-array-any"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["foreach"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 4)))
        {
            return false;
        }
        let types = match &self.signatures {
            Some(signatures) => context.types(root, Some(signatures)),
            None => context.file_types_alone(root),
        };
        foreachcallback::rewrite(
            context.arena,
            root,
            &types,
            self.signatures.as_deref(),
            &Shape {
                function: "array_any",
                initial: "false",
                found: Found::True,
                negate: false,
                early_return: "true",
            },
        );
        true
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::ForeachToArrayAny;
    use php_parser::version::Version;
    use rustor_base::classsignature::Collector;
    use rustor_base::testing::{assert_rule, with_root};

    fn check(source: &str, expected: &str) {
        assert_rule(&ForeachToArrayAny::new(), source, expected);
    }

    #[test]
    fn folds_a_loop_over_an_array_property_below_another_statement() {
        check(
            r"<?php
final class MatchesEnum
{
    public function __construct(private array $values)
    {
    }

    public function matches(mixed $value): bool
    {
        if (! is_array($value)) {
            return in_array($value, array_filter($this->values, fn (mixed $allowed) => ! is_array($allowed)), true);
        }

        $value = array_values($value);

        foreach ($this->values as $allowed) {
            if (is_array($allowed) && array_values($allowed) === $value) {
                return true;
            }
        }

        return false;
    }
}",
            r"<?php
final class MatchesEnum
{
    public function __construct(private array $values)
    {
    }

    public function matches(mixed $value): bool
    {
        if (! is_array($value)) {
            return in_array($value, array_filter($this->values, fn (mixed $allowed) => ! is_array($allowed)), true);
        }

        $value = array_values($value);
        return array_any($this->values, fn($allowed) => is_array($allowed) && array_values($allowed) === $value);
    }
}",
        );
    }

    #[test]
    fn keeps_a_loop_over_a_property_that_may_hold_no_array() {
        let source = r"<?php
final class MatchesEnum
{
    private $values;

    public function matches(mixed $value): bool
    {
        foreach ($this->values as $allowed) {
            if ($allowed === $value) {
                return true;
            }
        }

        return false;
    }
}";
        check(source, source);
    }

    #[test]
    fn folds_a_flag_set_and_break() {
        check(
            r"<?php
function run(array $animals)
{
    $found = false;
    foreach ($animals as $animal) {
        if (str_starts_with($animal, 'c')) {
            $found = true;
            break;
        }
    }
    return $found;
}",
            r"<?php
function run(array $animals)
{
    $found = array_any($animals, fn($animal) => str_starts_with($animal, 'c'));
    return $found;
}",
        );
    }

    #[test]
    fn prints_the_fold_below_the_statement_before() {
        check(
            r"<?php
function run(array $items)
{
    $x = 1;

    $found = false;
    foreach ($items as $item) {
        if ($item > $x) {
            $found = true;
            break;
        }
    }

    return $found;
}",
            r"<?php
function run(array $items)
{
    $x = 1;
    $found = array_any($items, fn($item) => $item > $x);

    return $found;
}",
        );
    }

    #[test]
    fn prints_the_statement_after_a_leading_fold_right_below_it() {
        check(
            r"<?php
function run(array $items)
{
    $found = false;
    foreach ($items as $item) {
        if ($item > 1) {
            $found = true;
            break;
        }
    }

    // report
    return $found;
}",
            r"<?php
function run(array $items)
{
    $found = array_any($items, fn($item) => $item > 1);
    // report
    return $found;
}",
        );
    }

    #[test]
    fn folds_an_early_return() {
        check(
            r"<?php
function run(array $numbers)
{
    foreach ($numbers as $number) {
        if ($number > 10) {
            return true;
        }
    }

    return false;
}",
            r"<?php
function run(array $numbers)
{
    return array_any($numbers, fn($number) => $number > 10);
}",
        );
    }

    #[test]
    fn prints_an_early_return_fold_as_rector_adds_it() {
        // below a statement: on the next line, below the loop's comment
        check(
            r"<?php
function run(array $numbers)
{
    $a = 1;

    // search
    foreach ($numbers as $number) {
        if ($number > $a) {
            return true;
        }
    }

    return false;
}",
            r"<?php
function run(array $numbers)
{
    $a = 1;
    // search
    return array_any($numbers, fn($number) => $number > $a);
}",
        );
        // opening the list: the statement after goes right below it
        check(
            r"<?php
function run(array $numbers)
{
    foreach ($numbers as $number) {
        if ($number > 10) {
            return true;
        }
    }

    return false;

    // after
    echo 1;
}",
            r"<?php
function run(array $numbers)
{
    return array_any($numbers, fn($number) => $number > 10);
    // after
    echo 1;
}",
        );
    }

    #[test]
    fn passes_the_key_when_the_condition_reads_it() {
        check(
            r"<?php
function run(array $animals)
{
    foreach ($animals as $key => $animal) {
        if (str_starts_with($animal, 'c') && $key === 1) {
            return true;
        }
    }
    return false;
}",
            r"<?php
function run(array $animals)
{
    return array_any($animals, fn($animal, $key) => str_starts_with($animal, 'c') && $key === 1);
}",
        );
    }

    #[test]
    fn drops_an_unread_key() {
        check(
            r"<?php
function run(array $items)
{
    $hasMatch = false;
    foreach ($items as $key => $value) {
        if ($value === 'target') {
            $hasMatch = true;
            break;
        }
    }
    return $hasMatch;
}",
            r"<?php
function run(array $items)
{
    $hasMatch = array_any($items, fn($value) => $value === 'target');
    return $hasMatch;
}",
        );
    }

    #[test]
    fn folds_a_loop_over_a_local_array_literal_reading_an_outer_variable_and_this() {
        check(
            r"<?php
class Zoo
{
    public function run($needle)
    {
        $animals = ['cat', 'dog'];
        foreach ($animals as $animal) {
            if ($animal === $needle || $this->isWild($animal)) {
                return true;
            }
        }
        return false;
    }
}",
            r"<?php
class Zoo
{
    public function run($needle)
    {
        $animals = ['cat', 'dog'];
        return array_any($animals, fn($animal) => $animal === $needle || $this->isWild($animal));
    }
}",
        );
    }

    #[test]
    fn keeps_the_comments_of_the_assignment_and_the_loop() {
        check(
            r"<?php
function run(array $animals)
{
    // look for a cat
    $found = false;
    // one by one
    foreach ($animals as $animal) {
        // cats only
        if ($animal === 'cat') {
            /* found
               it */
            $found = true;
            break;
        }
    }
    return $found;
}",
            r"<?php
function run(array $animals)
{
    // look for a cat
    // one by one
    // cats only
    /* found
       it */
    $found = array_any($animals, fn($animal) => $animal === 'cat');
    return $found;
}",
        );
    }

    #[test]
    fn reindents_a_multi_line_condition() {
        check(
            r"<?php
function run(array $animals)
{
    foreach ($animals as $animal) {
        if ($animal === 'cat'
            || $animal === 'dog') {
            return true;
        }
    }
    return false;
}",
            r"<?php
function run(array $animals)
{
    return array_any($animals, fn($animal) => $animal === 'cat'
        || $animal === 'dog');
}",
        );
    }

    #[test]
    fn leaves_an_untyped_iterable_untouched() {
        let source = r"<?php
function run($animals)
{
    foreach ($animals as $animal) {
        if ($animal === 'cat') {
            return true;
        }
    }
    return false;
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_traversable_untouched() {
        let source = r"<?php
function run(\ArrayIterator $animals)
{
    foreach ($animals as $animal) {
        if ($animal === 'cat') {
            return true;
        }
    }
    return false;
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_nullable_array_parameter_untouched() {
        let source = r"<?php
function run(array $animals = null)
{
    foreach ($animals as $animal) {
        if ($animal === 'cat') {
            return true;
        }
    }
    return false;
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_reassigned_array_parameter_untouched() {
        let source = r"<?php
function run(array $animals)
{
    $animals = load();
    foreach ($animals as $animal) {
        if ($animal === 'cat') {
            return true;
        }
    }
    return false;
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_loop_whose_value_is_read_after_it_untouched() {
        let source = r"<?php
function run(array $animals)
{
    $found = false;
    foreach ($animals as $animal) {
        if ($animal === 'cat') {
            $found = true;
            break;
        }
    }
    echo $animal;
    return $found;
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_loop_whose_key_is_read_after_it_untouched() {
        let source = r"<?php
function run(array $animals)
{
    $found = false;
    foreach ($animals as $key => $animal) {
        if ($animal === 'cat') {
            $found = true;
            break;
        }
    }
    echo $key;
    return $found;
}";
        check(source, source);
    }

    #[test]
    fn folds_a_loop_whose_value_another_loop_reuses() {
        check(
            r"<?php
function run(array $excluded, array $included, string $name): bool
{
    foreach ($excluded as $pattern) {
        echo $pattern;
    }
    foreach ($included as $pattern) {
        if (str_contains($name, $pattern)) {
            return true;
        }
    }
    return false;
}",
            r"<?php
function run(array $excluded, array $included, string $name): bool
{
    foreach ($excluded as $pattern) {
        echo $pattern;
    }
    return array_any($included, fn($pattern) => str_contains($name, $pattern));
}",
        );
    }

    #[test]
    fn leaves_a_loop_inside_a_loop_reading_its_value_untouched() {
        let source = r"<?php
function run(array $animals, int $times): void
{
    for ($i = 0; $i < $times; $i++) {
        echo $animal;
        $found = false;
        foreach ($animals as $animal) {
            if ($animal === 'cat') {
                $found = true;
                break;
            }
        }
        echo $found;
    }
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_condition_with_an_assignment_untouched() {
        let source = r"<?php
function run(array $animals)
{
    foreach ($animals as $animal) {
        if (($match = $animal) === 'cat') {
            return true;
        }
    }
    return false;
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_condition_passing_an_outer_variable_to_an_unknown_call_untouched() {
        let source = r"<?php
function run(array $animals)
{
    foreach ($animals as $animal) {
        if (preg_match('/c/', $animal, $matches)) {
            return true;
        }
    }
    return false;
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_condition_reading_a_reference_untouched() {
        let source = r"<?php
function run(array $animals, &$needle)
{
    foreach ($animals as $animal) {
        if ($animal === $needle) {
            return true;
        }
    }
    return false;
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_condition_reading_func_get_args_untouched() {
        let source = r"<?php
function run(array $animals)
{
    foreach ($animals as $animal) {
        if (in_array($animal, func_get_args(), true)) {
            return true;
        }
    }
    return false;
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_condition_reading_function_untouched() {
        let source = r"<?php
function run(array $animals)
{
    foreach ($animals as $animal) {
        if ($animal === __FUNCTION__) {
            return true;
        }
    }
    return false;
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_condition_reading_the_flag_untouched() {
        let source = r"<?php
function run(array $animals)
{
    $found = false;
    foreach ($animals as $animal) {
        if (!$found && $animal === 'cat') {
            $found = true;
            break;
        }
    }
    return $found;
}";
        check(source, source);
    }

    #[test]
    fn leaves_an_if_with_else_untouched() {
        let source = r"<?php
function run(array $animals)
{
    $found = false;
    foreach ($animals as $animal) {
        if ($animal === 'cat') {
            $found = true;
            break;
        } else {
            $found = false;
        }
    }
    return $found;
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_loop_without_break_untouched() {
        let source = r"<?php
function run(array $animals)
{
    $found = false;
    foreach ($animals as $animal) {
        if ($animal === 'cat') {
            $found = true;
        }
    }
    return $found;
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_non_boolean_initial_value_untouched() {
        let source = r"<?php
function run(array $animals)
{
    $found = null;
    foreach ($animals as $animal) {
        if ($animal === 'cat') {
            $found = true;
            break;
        }
    }
    return $found;
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_by_reference_loop_returning_early() {
        let source = r"<?php
function run(array $animals)
{
    foreach ($animals as &$animal) {
        if ($animal === 'cat') {
            return true;
        }
    }
    return false;
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_by_reference_loop_setting_a_flag() {
        let source = r"<?php
function run(array $animals)
{
    $found = false;
    foreach ($animals as &$animal) {
        if ($animal === 'cat') {
            $found = true;
            break;
        }
    }
    return $found;
}";
        check(source, source);
    }

    #[test]
    fn folds_an_early_return_whose_variables_are_read_elsewhere() {
        check(
            r"<?php
function run(array $animals, int $times)
{
    for ($i = 0; $i < $times; $i++) {
        echo $animal, $key;
        foreach ($animals as $key => $animal) {
            if ($animal === $key) {
                return true;
            }
        }
        return false;
    }
}",
            r"<?php
function run(array $animals, int $times)
{
    for ($i = 0; $i < $times; $i++) {
        echo $animal, $key;
        return array_any($animals, fn($animal, $key) => $animal === $key);
    }
}",
        );
    }

    #[test]
    fn leaves_a_destructuring_loop_untouched() {
        let source = r"<?php
function run(array $data, $type)
{
    foreach ($data as ['type' => $currentType]) {
        if ($currentType === $type) {
            return true;
        }
    }
    return false;
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_loop_returning_the_same_bool_after_it_untouched() {
        let source = r"<?php
function run(array $animals)
{
    foreach ($animals as $animal) {
        if ($animal === 'cat') {
            return true;
        }
    }
    return true;
}";
        check(source, source);
    }

    #[test]
    fn keeps_the_comments_of_a_loop_returning_early() {
        check(
            r"<?php
function run(array $animals)
{
    // look for a cat
    foreach ($animals as $animal) {
        if (
            // cats only
            $animal === 'cat'
        ) {
            return true;
        }
    }

    // nothing found
    return false;
}",
            r"<?php
function run(array $animals)
{
    // look for a cat
    // cats only
    // nothing found
    return array_any($animals, fn($animal) => $animal === 'cat');
}",
        );
    }

    #[test]
    fn leaves_a_loop_with_a_comment_elsewhere_untouched() {
        let source = r"<?php
function run(array $animals)
{
    foreach ($animals as $animal) {
        if ($animal === 'cat') {
            return true;
        }
        // not a cat
    }
    return false;
}";
        check(source, source);
    }

    #[test]
    fn drops_only_a_lone_var_tag_of_a_loop_variable() {
        check(
            r"<?php
function run(array $animals)
{
    /** @var string $animal */
    foreach ($animals as $animal) {
        if ($animal === 'cat') {
            return true;
        }
    }
    return false;
}

function described(array $animals)
{
    /** @var string $animal the name */
    foreach ($animals as $animal) {
        if ($animal === 'cat') {
            return true;
        }
    }
    return false;
}",
            r"<?php
function run(array $animals)
{
    return array_any($animals, fn($animal) => $animal === 'cat');
}

function described(array $animals)
{
    /** @var string $animal the name */
    return array_any($animals, fn($animal) => $animal === 'cat');
}",
        );
    }

    #[test]
    fn leaves_a_function_reading_variables_by_name_untouched() {
        let source = r"<?php
function run(array $animals)
{
    foreach ($animals as $animal) {
        if ($animal === 'cat') {
            return true;
        }
    }
    return false;
    compact('animal');
}";
        check(source, source);
    }

    #[test]
    fn leaves_top_level_code_untouched() {
        let source = r"<?php
$animals = ['cat'];
foreach ($animals as $animal) {
    if ($animal === 'cat') {
        return true;
    }
}
return false;";
        check(source, source);
    }

    #[test]
    fn folds_a_typed_local_and_a_method_call_taking_an_outer_variable() {
        check(
            r"<?php
final class Matcher
{
    public function matches(string $path, \Closure $specification): bool
    {
        $parts = explode('/', $path);
        foreach ($parts as $part) {
            if ($this->accepts($part, $specification)) {
                return true;
            }
        }

        return false;
    }
}",
            r"<?php
final class Matcher
{
    public function matches(string $path, \Closure $specification): bool
    {
        $parts = explode('/', $path);
        return array_any($parts, fn($part) => $this->accepts($part, $specification));
    }
}",
        );
    }

    #[test]
    fn skips_old_version() {
        let source = r"<?php
function run(array $animals)
{
    foreach ($animals as $animal) {
        if ($animal === 'cat') {
            return true;
        }
    }
    return false;
}";
        assert_rule(&ForeachToArrayAny::with_version(Version::new(8, 3)), source, source);
    }

    /// The arrow function would count in its own copy of the variable.
    #[test]
    fn keeps_a_variable_the_condition_passes_by_reference() {
        let source = r"<?php
final class SkipVariablePassedByReference
{
    public function run(array $items, int $counter)
    {
        $found = false;
        foreach ($items as $item) {
            if ($this->isMatch($item, $counter)) {
                $found = true;
                break;
            }
        }

        return $found;
    }

    public function earlyReturn(array $items, int $counter): bool
    {
        foreach ($items as $item) {
            if (self::isStaticMatch($item, counter: $counter)) {
                return true;
            }
        }

        return false;
    }

    private function isMatch($item, int &$counter): bool
    {
        return ++$counter > 2;
    }

    private static function isStaticMatch($item, int &$counter): bool
    {
        return ++$counter > 2;
    }
}";
        check_with_signatures(source, source);
    }

    #[test]
    fn folds_a_condition_passing_a_variable_by_value() {
        check_with_signatures(
            r"<?php
final class PassedByValue
{
    public function run(array $items, int $limit): bool
    {
        foreach ($items as $item) {
            if ($this->isMatch($item, $limit)) {
                return true;
            }
        }

        return false;
    }

    private function isMatch($item, int $limit): bool
    {
        return $item > $limit;
    }
}",
            r"<?php
final class PassedByValue
{
    public function run(array $items, int $limit): bool
    {
        return array_any($items, fn($item) => $this->isMatch($item, $limit));
    }

    private function isMatch($item, int $limit): bool
    {
        return $item > $limit;
    }
}",
        );
    }

    fn check_with_signatures(source: &str, expected: &str) {
        let mut collector = Collector::new();
        with_root(source, |_, root| collector.collect(root));
        assert_rule(
            &ForeachToArrayAny::new().with_signatures(Arc::new(collector)),
            source,
            expected,
        );
    }
}
