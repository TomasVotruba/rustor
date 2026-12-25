//! Adds an `array` return type to a private method when every return yields
//! a direct array literal, or the body itself returns one and every other return is an array. Requires PHP 7.0+.

use std::sync::Arc;

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::methodreturn::{direct_array_return, type_methods};

/// Types private methods returning array literals.
#[derive(Default)]
pub struct AddPrivateMethodArrayLiteralReturnType {
    php_version: Option<Version>,
    signatures: Option<Arc<Collector>>,
}

impl AddPrivateMethodArrayLiteralReturnType {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_version(php_version: Version) -> Self {
        AddPrivateMethodArrayLiteralReturnType {
            php_version: Some(php_version),
            signatures: None,
        }
    }

    /// Reads the project's signatures to type the returns that are no literal.
    pub fn with_signatures(mut self, signatures: Arc<Collector>) -> Self {
        self.signatures = Some(signatures);
        self
    }
}

impl Rule for AddPrivateMethodArrayLiteralReturnType {
    fn name(&self) -> &'static str {
        "add-private-method-array-literal-return-type"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["private"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        let flow = context.types(root, self.signatures.as_deref());
        let mut classify = direct_array_return(flow);
        let mut resolved = false;
        type_methods(context.arena, root, &mut |returns, body| {
            let type_name = classify(returns, body);
            resolved |= type_name.is_some();
            type_name
        });
        resolved
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::AddPrivateMethodArrayLiteralReturnType;
    use rustor_base::testing::assert_rule;

    #[test]
    fn applies() {
        let cases = [
            // types a private method returning an array literal
            (
                r#"<?php
class Repository
{
    private function items()
    {
        return [1, 2, 3];
    }
}"#,
                r#"<?php
class Repository
{
    private function items(): array
    {
        return [1, 2, 3];
    }
}"#,
            ),
            // types a private method returning an array via array()
            (
                r#"<?php
class Repository
{
    private function items()
    {
        return array(1, 2);
    }
}"#,
                r#"<?php
class Repository
{
    private function items(): array
    {
        return array(1, 2);
    }
}"#,
            ),
            // types when every return is an array literal
            (
                r#"<?php
class Repository
{
    private function items($flag)
    {
        if ($flag) {
            return [1];
        }
        return [];
    }
}"#,
                r#"<?php
class Repository
{
    private function items($flag): array
    {
        if ($flag) {
            return [1];
        }
        return [];
    }
}"#,
            ),
            // types when every case of a switch with a default returns an array literal
            (
                r#"<?php
class Repository
{
    private function items($code)
    {
        switch ($code) {
            case 'a': // fall-through
            case 'b':
                return [1];
            default:
                return [];
        }
    }
}"#,
                r#"<?php
class Repository
{
    private function items($code): array
    {
        switch ($code) {
            case 'a': // fall-through
            case 'b':
                return [1];
            default:
                return [];
        }
    }
}"#,
            ),
            // leaves a variable-array return to the array-variable rule
            (
                r#"<?php
class Repository
{
    private function items()
    {
        $values = [];
        $values[] = 1;
        return $values;
    }
}"#,
                r#"<?php
class Repository
{
    private function items()
    {
        $values = [];
        $values[] = 1;
        return $values;
    }
}"#,
            ),
            // leaves a public method untouched
            (
                r#"<?php
class Repository
{
    public function items()
    {
        return [1, 2, 3];
    }
}"#,
                r#"<?php
class Repository
{
    public function items()
    {
        return [1, 2, 3];
    }
}"#,
            ),
            // leaves a protected method untouched
            (
                r#"<?php
class Repository
{
    protected function items()
    {
        return [1, 2, 3];
    }
}"#,
                r#"<?php
class Repository
{
    protected function items()
    {
        return [1, 2, 3];
    }
}"#,
            ),
            // leaves a method that already declares a return type untouched
            (
                r#"<?php
class Repository
{
    private function items(): iterable
    {
        return [1, 2, 3];
    }
}"#,
                r#"<?php
class Repository
{
    private function items(): iterable
    {
        return [1, 2, 3];
    }
}"#,
            ),
            // leaves a method with a non-array return untouched
            (
                r#"<?php
class Repository
{
    private function items($flag)
    {
        if ($flag) {
            return [1];
        }
        return null;
    }
}"#,
                r#"<?php
class Repository
{
    private function items($flag)
    {
        if ($flag) {
            return [1];
        }
        return null;
    }
}"#,
            ),
            // leaves a method with a bare return untouched
            (
                r#"<?php
class Repository
{
    private function items($flag)
    {
        if ($flag) {
            return;
        }
        return [1];
    }
}"#,
                r#"<?php
class Repository
{
    private function items($flag)
    {
        if ($flag) {
            return;
        }
        return [1];
    }
}"#,
            ),
            // leaves a method that falls through a try block untouched
            (
                r#"<?php
class Repository
{
    private function items()
    {
        try {
            doWork();
        } catch (\Throwable $th) {
            return ['success' => false];
        }
        $this->finish();
    }
}"#,
                r#"<?php
class Repository
{
    private function items()
    {
        try {
            doWork();
        } catch (\Throwable $th) {
            return ['success' => false];
        }
        $this->finish();
    }
}"#,
            ),
            // ignores returns inside a nested closure
            (
                r#"<?php
class Repository
{
    private function items()
    {
        $callback = function () {
            return [1];
        };
        return $callback;
    }
}"#,
                r#"<?php
class Repository
{
    private function items()
    {
        $callback = function () {
            return [1];
        };
        return $callback;
    }
}"#,
            ),
        ];
        for (source, expected) in cases {
            assert_rule(&AddPrivateMethodArrayLiteralReturnType::new(), source, expected);
        }
    }

    #[test]
    fn skips_below_php70() {
        let source = r#"<?php
class Repository
{
    private function items()
    {
        return [1, 2, 3];
    }
}"#;
        assert_rule(
            &AddPrivateMethodArrayLiteralReturnType::with_version(Version::new(5, 6)),
            source,
            source,
        );
    }
}
