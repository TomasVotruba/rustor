//! Replaces a closure whose body only returns a call forwarding its
//! parameters, `function ($x) { return $this->run($x); }`, with the first-class
//! callable PHP 8.1 added, `$this->run(...)`. The callee must be declared in
//! the same file or a scanned one and take the arguments exactly as the closure
//! passes them; see delegatingcall for the checks.

use std::sync::Arc;

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::delegatingcall;

/// Turns a forwarding closure into a first-class callable.
#[derive(Default)]
pub struct ClosureToFirstClassCallable {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
    collector: Option<Arc<Collector>>,
}

impl ClosureToFirstClassCallable {
    pub fn new() -> Self {
        ClosureToFirstClassCallable::default()
    }

    pub fn with_version(php_version: Option<Version>) -> Self {
        ClosureToFirstClassCallable {
            php_version,
            ..Default::default()
        }
    }

    /// Also forwards to a method no collected subclass redeclares, and to a
    /// static method of a class the collector knows.
    pub fn with_registry(
        php_version: Option<Version>,
        class_registry: Option<Arc<Registry>>,
        collector: Option<Arc<Collector>>,
    ) -> Self {
        ClosureToFirstClassCallable {
            php_version,
            class_registry,
            collector,
        }
    }
}

impl Rule for ClosureToFirstClassCallable {
    fn name(&self) -> &'static str {
        "closure-to-first-class-callable"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 1)))
        {
            return false;
        }
        delegatingcall::convert(
            context.arena,
            root,
            body_call,
            take_body_call,
            self.class_registry.as_deref(),
            self.collector.as_deref(),
        );
        true
    }
}

fn body_call<'t, 'a>(node: &'t Node<'a>) -> Option<&'t Node<'a>> {
    let Node::ExprClosure(closure) = node else {
        return None;
    };
    let [Node::StmtReturn(statement)] = closure.stmts.as_deref()? else {
        return None;
    };
    statement.expr.as_ref()
}

fn take_body_call<'a>(node: &mut Node<'a>) -> Option<Node<'a>> {
    let Node::ExprClosure(closure) = node else {
        return None;
    };
    let [Node::StmtReturn(statement)] = closure.stmts.as_deref_mut()? else {
        return None;
    };
    statement.expr.take()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{assert_rule, with_root};

    const SCANNED: &str = "<?php\nnamespace Lib;\nfinal class Helper {\n    public static function run($value) {}\n    public static function typed(int $value) {}\n    protected static function hidden($value) {}\n    public function instance($value) {}\n    public static function optional($value = null) {}\n}";

    fn check(source: &str, expected: &str) {
        assert_rule(&ClosureToFirstClassCallable::new(), source, expected);
    }

    fn check_with_registry(source: &str, expected: &str) {
        let mut registry = Registry::new();
        with_root(source, |_, root| registry.collect(root));
        let rule = ClosureToFirstClassCallable::with_registry(Some(Version::new(8, 1)), Some(Arc::new(registry)), None);
        assert_rule(&rule, source, expected);
    }

    fn check_with_scanned_class(source: &str, expected: &str) {
        let mut signatures = Collector::new();
        with_root(SCANNED, |_, root| signatures.collect(root));
        let rule =
            ClosureToFirstClassCallable::with_registry(Some(Version::new(8, 1)), None, Some(Arc::new(signatures)));
        assert_rule(&rule, source, expected);
    }

    #[test]
    fn skips_before_php_81() {
        let source = "<?php\nfunction format($item) {}\n$result = array_map(function ($item) { return format($item); }, $items);";
        assert_rule(
            &ClosureToFirstClassCallable::with_version(Some(Version::new(7, 4))),
            source,
            source,
        );
    }

    #[test]
    fn keeps_a_builtin_function_in_a_closure_kept_as_a_value() {
        let source = r#"<?php
class Runner {
    public function run() {
        return ['choice_label' => static function ($choice) {
            return ucfirst($choice);
        }];
    }
}"#;
        check(source, source);
    }

    #[test]
    fn converts_a_forwarding_closure() {
        check(
            r#"<?php
class Runner {
    public function run($items) {
        return array_map(function ($item) {
            return $this->format($item);
        }, $items);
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
    fn converts_a_static_closure_calling_a_static_method() {
        check(
            r#"<?php
class Runner {
    public static function run($items) {
        return array_map(static function ($item) { return static::format($item); }, $items);
    }
    final public static function format($item) {}
}"#,
            r#"<?php
class Runner {
    public static function run($items) {
        return array_map(static::format(...), $items);
    }
    final public static function format($item) {}
}"#,
        );
    }

    #[test]
    fn keeps_a_closure_with_more_statements_or_a_comment() {
        check(
            r#"<?php
class Runner {
    public function run($items) {
        array_map(function ($item) { $item++; return $this->format($item); }, $items);
        array_map(function ($item) {
            // format it
            return $this->format($item);
        }, $items);
    }
    private function format($item) {}
}"#,
            r#"<?php
class Runner {
    public function run($items) {
        array_map(function ($item) { $item++; return $this->format($item); }, $items);
        array_map(function ($item) {
            // format it
            return $this->format($item);
        }, $items);
    }
    private function format($item) {}
}"#,
        );
    }

    #[test]
    fn keeps_a_closure_with_a_return_type() {
        check(
            r#"<?php
class Runner {
    public function run($items) {
        array_map(function ($item): string { return $this->format($item); }, $items);
    }
    private function format($item) {}
}"#,
            r#"<?php
class Runner {
    public function run($items) {
        array_map(function ($item): string { return $this->format($item); }, $items);
    }
    private function format($item) {}
}"#,
        );
    }

    #[test]
    fn keeps_a_call_on_another_object() {
        check(
            r#"<?php
class Runner {
    public function run($items, $formatter) {
        array_map(function ($item) use ($formatter) { return $formatter->format($item); }, $items);
    }
}"#,
            r#"<?php
class Runner {
    public function run($items, $formatter) {
        array_map(function ($item) use ($formatter) { return $formatter->format($item); }, $items);
    }
}"#,
        );
    }

    #[test]
    fn scanned_replaces_a_closure_forwarding_to_a_public_static_method_of_a_scanned_class() {
        check_with_scanned_class(
            r#"<?php
use Lib\Helper;
function ($value) { return Helper::run($value); };"#,
            r#"<?php
use Lib\Helper;
Helper::run(...);"#,
        );
    }

    #[test]
    fn scanned_replaces_a_variadic_closure() {
        check_with_scanned_class(
            r#"<?php
use Lib\Helper;
function (...$values) { return Helper::optional(...$values); };"#,
            r#"<?php
use Lib\Helper;
Helper::optional(...);"#,
        );
    }

    #[test]
    fn scanned_keeps_a_typed_parameter() {
        check_with_scanned_class(
            r#"<?php
use Lib\Helper;
function ($value) { return Helper::typed($value); };"#,
            r#"<?php
use Lib\Helper;
function ($value) { return Helper::typed($value); };"#,
        );
    }

    #[test]
    fn scanned_keeps_a_protected_method() {
        check_with_scanned_class(
            r#"<?php
use Lib\Helper;
function ($value) { return Helper::hidden($value); };"#,
            r#"<?php
use Lib\Helper;
function ($value) { return Helper::hidden($value); };"#,
        );
    }

    #[test]
    fn scanned_keeps_an_instance_method() {
        check_with_scanned_class(
            r#"<?php
use Lib\Helper;
function ($value) { return Helper::instance($value); };"#,
            r#"<?php
use Lib\Helper;
function ($value) { return Helper::instance($value); };"#,
        );
    }

    #[test]
    fn scanned_keeps_an_optional_parameter() {
        check_with_scanned_class(
            r#"<?php
use Lib\Helper;
function ($value) { return Helper::optional($value); };"#,
            r#"<?php
use Lib\Helper;
function ($value) { return Helper::optional($value); };"#,
        );
    }

    #[test]
    fn scanned_keeps_an_unknown_class() {
        check_with_scanned_class(
            r#"<?php
use Lib\Other;
function ($value) { return Other::run($value); };"#,
            r#"<?php
use Lib\Other;
function ($value) { return Other::run($value); };"#,
        );
    }

    #[test]
    fn registry_converts_a_public_method_no_collected_subclass_redeclares() {
        check_with_registry(
            r#"<?php
class Values
{
    public function test(): callable
    {
        return function () { return $this->values(); };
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
    fn registry_keeps_a_public_method_a_collected_subclass_redeclares() {
        check_with_registry(
            r#"<?php
class Values
{
    public function test(): callable
    {
        return function () { return $this->values(); };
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
        return function () { return $this->values(); };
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
}
