//! Replaces an arrow function that only forwards its parameters, `fn ($x) =>
//! $this->run($x)`, with the first-class callable PHP 8.1 added,
//! `$this->run(...)`. The callee must be declared in the same file or a
//! scanned one, or be a native function, and take the arguments exactly as the
//! arrow function passes them; see delegatingcall for the checks.

use std::sync::Arc;

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::delegatingcall;

/// Turns a forwarding arrow function into a first-class callable.
#[derive(Default)]
pub struct ArrowFunctionToFirstClassCallable {
    php_version: Option<Version>,
    collector: Option<Arc<Collector>>,
}

impl ArrowFunctionToFirstClassCallable {
    pub fn new() -> Self {
        ArrowFunctionToFirstClassCallable::default()
    }

    pub fn with_version(php_version: Option<Version>) -> Self {
        ArrowFunctionToFirstClassCallable {
            php_version,
            ..Default::default()
        }
    }

    /// Also forwards to a method of an object of a class the collector knows, and to a static method of such
    /// a class.
    pub fn with_collector(php_version: Option<Version>, collector: Option<Arc<Collector>>) -> Self {
        ArrowFunctionToFirstClassCallable { php_version, collector }
    }
}

impl Rule for ArrowFunctionToFirstClassCallable {
    fn name(&self) -> &'static str {
        "arrow-function-to-first-class-callable"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 1)))
        {
            return false;
        }
        let types = self
            .collector
            .as_deref()
            .map(|collector| context.types(root, Some(collector)));
        delegatingcall::convert(
            context.arena,
            root,
            body_call,
            take_body_call,
            types.as_deref(),
            self.collector.as_deref(),
        );
        true
    }
}

fn body_call<'t, 'a>(node: &'t Node<'a>) -> Option<&'t Node<'a>> {
    match node {
        Node::ExprArrowFunction(arrow) => arrow.expr.as_ref(),
        _ => None,
    }
}

fn take_body_call<'a>(node: &mut Node<'a>) -> Option<Node<'a>> {
    match node {
        Node::ExprArrowFunction(arrow) => arrow.expr.take(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{assert_rule, with_root};

    const DECLARATIONS: &str = "<?php\nnamespace Lib;\nclass FooBar\n{\n    public static function foo($args) {}\n    public static function optional($args = null) {}\n    public static function typed(int $count) {}\n    protected static function hidden($args) {}\n}\ninterface Dispatcher\n{\n    public function listeners($event = null);\n}";

    fn check(source: &str, expected: &str) {
        assert_rule(&ArrowFunctionToFirstClassCallable::new(), source, expected);
    }

    fn check_with_collector(source: &str, expected: &str) {
        let mut collector = Collector::new();
        with_root(DECLARATIONS, |_, root| collector.collect(root));
        let rule =
            ArrowFunctionToFirstClassCallable::with_collector(Some(Version::new(8, 1)), Some(Arc::new(collector)));
        assert_rule(&rule, source, expected);
    }

    #[test]
    fn converts_a_method_of_a_typed_object() {
        check_with_collector(
            r#"<?php
use Lib\Dispatcher;
function run(Dispatcher $dispatcher, $events, $other) {
    array_map(fn ($event) => $dispatcher->listeners($event), $events);
    array_map(fn ($event) => $other->listeners($event), $events);
    array_map(fn ($event) => $dispatcher->unknown($event), $events);
}"#,
            r#"<?php
use Lib\Dispatcher;
function run(Dispatcher $dispatcher, $events, $other) {
    array_map($dispatcher->listeners(...), $events);
    array_map(fn ($event) => $other->listeners($event), $events);
    array_map(fn ($event) => $dispatcher->unknown($event), $events);
}"#,
        );
    }

    #[test]
    fn converts_a_method_of_a_documented_array_item() {
        let source = r#"<?php
class Package { public function url(string $path): string { return $path; } }
class Assets {
    /** @var array<string, Package> */
    private array $packages;
    /** @var array<string, mixed> */
    private array $any;
    public function run(array $paths) {
        $package = $this->packages['asset'] ?? null;
        $any = $this->any['asset'] ?? null;
        $maybe = $this->packages['other'] ?? null;
        array_map(fn (string $path): string => $maybe->url($path), $paths);
        if ($package === null || $any === null) {
            return;
        }
        array_map(fn (string $path): string => $package->url($path), $paths);
        array_map(fn (string $path): string => $any->url($path), $paths);
    }
}"#;
        let expected = source.replace(
            "fn (string $path): string => $package->url($path)",
            "$package->url(...)",
        );
        let collector = rustor_base::testing::collector(&[source]);
        assert_rule(
            &ArrowFunctionToFirstClassCallable::with_collector(Some(Version::new(8, 1)), Some(Arc::new(collector))),
            source,
            &expected,
        );
    }

    #[test]
    fn converts_a_method_of_a_typed_static_property() {
        let source = r#"<?php
class Ids { public function key(string $id): string { return $id; } }
class Ranking {
    private static Ids $ids;
    private static $untyped;
    public function run($items) {
        $ids = self::$ids;
        array_map(static fn (string $id): string => self::$ids->key($id), $items);
        array_map(static fn (string $id): string => $ids->key($id), $items);
        array_map(static fn (string $id): string => self::$untyped->key($id), $items);
    }
}"#;
        let expected = source
            .replace(
                "static fn (string $id): string => self::$ids->key($id)",
                "self::$ids->key(...)",
            )
            .replace("static fn (string $id): string => $ids->key($id)", "$ids->key(...)");
        let collector = rustor_base::testing::collector(&[source]);
        assert_rule(
            &ArrowFunctionToFirstClassCallable::with_collector(Some(Version::new(8, 1)), Some(Arc::new(collector))),
            source,
            &expected,
        );
    }

    #[test]
    fn skips_before_php_81() {
        let source = "<?php\nfunction format($item) {}\n$result = array_map(fn ($item) => format($item), $items);";
        assert_rule(
            &ArrowFunctionToFirstClassCallable::with_version(Some(Version::new(8, 0))),
            source,
            source,
        );
    }

    #[test]
    fn converts_a_private_method_call() {
        check(
            r#"<?php
class Runner {
    public function run($items) {
        return array_map(fn ($item) => $this->format($item), $items);
    }
    private function format($item) {}
}"#,
            r#"<?php
class Runner {
    public function run($items) {
        return array_map($this->format(...), $items);
    }
    private function format($item) {}
}"#,
        );
    }

    #[test]
    fn converts_a_self_static_call_and_a_final_class_method() {
        check(
            r#"<?php
final class Runner {
    public function run() {
        array_map(fn ($a, $b) => self::pair($a, $b), []);
        array_map(fn () => $this->tick(), []);
    }
    public static function pair($a, $b) {}
    public function tick() {}
}"#,
            r#"<?php
final class Runner {
    public function run() {
        array_map(self::pair(...), []);
        array_map($this->tick(...), []);
    }
    public static function pair($a, $b) {}
    public function tick() {}
}"#,
        );
    }

    #[test]
    fn converts_a_function_declared_in_the_file() {
        check(
            r#"<?php
function format($item) {}
$result = array_map(fn ($item) => format($item), $items);"#,
            r#"<?php
function format($item) {}
$result = array_map(format(...), $items);"#,
        );
    }

    #[test]
    fn converts_a_forwarded_variadic() {
        check(
            r#"<?php
class Runner {
    public function run() {
        array_map(fn (...$items) => $this->format(...$items), []);
    }
    private function format(object $first, $second = null) {}
}"#,
            r#"<?php
class Runner {
    public function run() {
        array_map($this->format(...), []);
    }
    private function format(object $first, $second = null) {}
}"#,
        );
    }

    #[test]
    fn converts_a_static_call_through_the_class_s_own_name() {
        check(
            r#"<?php
class Runner {
    public function run($items) {
        return array_map(fn ($item) => Runner::format($item), $items);
    }
    public static function format($item) {}
}"#,
            r#"<?php
class Runner {
    public function run($items) {
        return array_map(Runner::format(...), $items);
    }
    public static function format($item) {}
}"#,
        );
    }

    #[test]
    fn keeps_an_instance_method_called_through_the_class_s_own_name() {
        check(
            r#"<?php
class Runner {
    public function run($items) {
        return array_map(fn ($item) => Runner::format($item), $items);
    }
    public function format($item) {}
}"#,
            r#"<?php
class Runner {
    public function run($items) {
        return array_map(fn ($item) => Runner::format($item), $items);
    }
    public function format($item) {}
}"#,
        );
    }

    #[test]
    fn keeps_a_static_call_through_another_class_s_name() {
        check(
            r#"<?php
class Runner {
    public function run($items) {
        return array_map(fn ($item) => Other::format($item), $items);
    }
    public static function format($item) {}
}"#,
            r#"<?php
class Runner {
    public function run($items) {
        return array_map(fn ($item) => Other::format($item), $items);
    }
    public static function format($item) {}
}"#,
        );
    }

    #[test]
    fn converts_a_builtin_function_keeping_a_multi_line_call_s_line_break() {
        check(
            r#"<?php
$result = array_map(fn ($item) => trim($item), $items);
array_map(fn ($item) => \var_dump(
    $item,
), $items);"#,
            r#"<?php
$result = array_map(trim(...), $items);
array_map(\var_dump(
    ...
), $items);"#,
        );
    }

    #[test]
    fn keeps_a_builtin_function_in_an_arrow_function_kept_as_a_value() {
        let source = r#"<?php
class Runner {
    public function run(?\Closure $normalize, string $type) {
        $options = ['choice_label' => static fn ($choice) => ucfirst($choice)];
        $translate = $normalize ? $normalize(...) : static fn ($message, $parameters) => strtr($message, $parameters);
        $trimmed = ($normalize ?? static fn ($value) => trim($value))(' value ', 'e');
        $normalize ??= static fn ($value) => trim($value);
        $format = match ($type) {
            default => static fn ($value) => trim($value),
        };
        yield static fn ($value) => trim($value);
        return static fn () => static fn ($value) => trim($value);
    }
}"#;
        check(source, source);
    }

    #[test]
    fn keeps_a_by_reference_builtin_and_an_arrow_function_handed_to_a_method() {
        check(
            r#"<?php
array_map(fn ($item) => reset($item), $items);
$this->each(fn ($item) => trim($item));
array_walk($items, fn ($item) => trim($item));"#,
            r#"<?php
array_map(fn ($item) => reset($item), $items);
$this->each(fn ($item) => trim($item));
array_walk($items, fn ($item) => trim($item));"#,
        );
    }

    #[test]
    fn converts_a_method_a_subclass_may_override() {
        check(
            r#"<?php
class Runner {
    public function run($items) {
        return array_map(fn ($item) => $this->format($item), $items);
    }
    protected function format($item) {}
}"#,
            r#"<?php
class Runner {
    public function run($items) {
        return array_map($this->format(...), $items);
    }
    protected function format($item) {}
}"#,
        );
    }

    #[test]
    fn keeps_a_callee_with_an_optional_parameter_but_not_one_reading_its_arguments() {
        check(
            r#"<?php
class Runner {
    public function run($items) {
        array_map(fn ($item) => $this->format($item), $items);
        array_map(fn ($item) => $this->pair($item), $items);
    }
    private function format($item, $mask = '') {}
    private function pair($item) { return func_get_args(); }
}"#,
            r#"<?php
class Runner {
    public function run($items) {
        array_map(fn ($item) => $this->format($item), $items);
        array_map($this->pair(...), $items);
    }
    private function format($item, $mask = '') {}
    private function pair($item) { return func_get_args(); }
}"#,
        );
    }

    #[test]
    fn converts_a_scalar_typed_but_keeps_a_by_reference_callee() {
        check(
            r#"<?php
class Runner {
    public function run($items) {
        array_map(fn ($item) => $this->push($item), $items);
        return fn ($item) => $this->count($item);
    }
    private function count(int $item) {}
    private function push(&$item) {}
}"#,
            r#"<?php
class Runner {
    public function run($items) {
        array_map(fn ($item) => $this->push($item), $items);
        return $this->count(...);
    }
    private function count(int $item) {}
    private function push(&$item) {}
}"#,
        );
    }

    #[test]
    fn converts_a_scalar_typed_callee_a_native_function_calls() {
        check(
            r#"<?php
final class Runner {
    public function run(array $dates) {
        return array_map(fn ($date) => self::on($date), $dates);
    }
    public static function on(string $date): string {}
}"#,
            r#"<?php
final class Runner {
    public function run(array $dates) {
        return array_map(self::on(...), $dates);
    }
    public static function on(string $date): string {}
}"#,
        );
    }

    #[test]
    fn converts_a_typed_parameter_but_keeps_a_reordered_or_a_missing_argument() {
        check(
            r#"<?php
class Runner {
    public function run() {
        array_map(fn (string $a, $b) => $this->pair($a, $b), []);
        array_map(fn ($a, $b) => $this->pair($b, $a), []);
        array_map(fn ($a, $b) => $this->pair($a), []);
    }
    private function pair($a, $b) {}
}"#,
            r#"<?php
class Runner {
    public function run() {
        array_map($this->pair(...), []);
        array_map(fn ($a, $b) => $this->pair($b, $a), []);
        array_map(fn ($a, $b) => $this->pair($a), []);
    }
    private function pair($a, $b) {}
}"#,
        );
    }

    #[test]
    fn keeps_an_assigned_or_rebound_arrow_function() {
        check(
            r#"<?php
final class Runner {
    public function run() {
        $callback = fn ($item) => $this->format($item);
        \Closure::bind(fn ($item) => $this->format($item), null);
    }
    private function format($item) {}
}"#,
            r#"<?php
final class Runner {
    public function run() {
        $callback = fn ($item) => $this->format($item);
        \Closure::bind(fn ($item) => $this->format($item), null);
    }
    private function format($item) {}
}"#,
        );
    }

    #[test]
    fn keeps_a_call_on_this_from_a_static_context() {
        check(
            r#"<?php
class Runner {
    public static function run() {
        array_map(fn ($item) => self::format($item), []);
    }
    private function format($item) {}
}"#,
            r#"<?php
class Runner {
    public static function run() {
        array_map(fn ($item) => self::format($item), []);
    }
    private function format($item) {}
}"#,
        );
    }

    #[test]
    fn converts_a_public_method() {
        check(
            r#"<?php
class Values
{
    public function test(): callable
    {
        return fn () => $this->values();
    }

    public function values(): array
    {
        return [];
    }
}"#,
            r#"<?php
class Values
{
    public function test(): callable
    {
        return $this->values(...);
    }

    public function values(): array
    {
        return [];
    }
}"#,
        );
    }

    #[test]
    fn converts_a_public_method_a_subclass_redeclares() {
        check(
            r#"<?php
class Values
{
    public function test(): callable
    {
        return fn () => $this->values();
    }

    public function values(): array
    {
        return [];
    }
}
final class Child extends Values
{
    public function values(): array
    {
        return [1];
    }
}"#,
            r#"<?php
class Values
{
    public function test(): callable
    {
        return $this->values(...);
    }

    public function values(): array
    {
        return [];
    }
}
final class Child extends Values
{
    public function values(): array
    {
        return [1];
    }
}"#,
        );
    }

    #[test]
    fn collector_converts_a_call_to_a_scanned_public_static_method() {
        check_with_collector(
            r#"<?php
use Lib\FooBar;
fn ($foo) => FooBar::foo($foo);"#,
            r#"<?php
use Lib\FooBar;
FooBar::foo(...);"#,
        );
    }

    #[test]
    fn collector_converts_a_spread_variadic() {
        check_with_collector(
            r#"<?php
use Lib\FooBar;
fn (...$foo) => FooBar::foo(...$foo);"#,
            r#"<?php
use Lib\FooBar;
FooBar::foo(...);"#,
        );
    }

    #[test]
    fn collector_keeps_an_optional_a_scalar_typed_and_a_protected_method() {
        check_with_collector(
            r#"<?php
use Lib\FooBar;
fn ($foo) => FooBar::optional($foo);
fn ($foo) => FooBar::typed($foo);
fn ($foo) => FooBar::hidden($foo);"#,
            r#"<?php
use Lib\FooBar;
fn ($foo) => FooBar::optional($foo);
fn ($foo) => FooBar::typed($foo);
fn ($foo) => FooBar::hidden($foo);"#,
        );
    }

    #[test]
    fn collector_keeps_a_call_in_a_file_that_rebinds_a_closure() {
        check_with_collector(
            r#"<?php
use Lib\FooBar;
function run(\Closure $callback) {
    $callback->bindTo(null);
}
run(fn ($foo) => FooBar::foo($foo));"#,
            r#"<?php
use Lib\FooBar;
function run(\Closure $callback) {
    $callback->bindTo(null);
}
run(fn ($foo) => FooBar::foo($foo));"#,
        );
    }

    #[test]
    fn collector_keeps_an_unknown_class() {
        check_with_collector(
            r#"<?php
fn ($foo) => \Vendor\Unknown::foo($foo);"#,
            r#"<?php
fn ($foo) => \Vendor\Unknown::foo($foo);"#,
        );
    }
}
