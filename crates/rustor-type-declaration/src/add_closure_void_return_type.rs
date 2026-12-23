//! Adds a `void` return type to a closure that never returns a value and is
//! not a generator, one that always throws included, as Rector does. Requires
//! PHP 7.1+.

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::methodreturn::type_identifier;
use rustor_base::rule::internal::methodvoid::returns_value_or_yields;
use rustor_base::rule::internal::nodewalk::inspect_mut;

/// Types closures returning no value `void`.
#[derive(Default)]
pub struct AddClosureVoidReturnType {
    php_version: Option<Version>,
}

impl AddClosureVoidReturnType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddClosureVoidReturnType { php_version }
    }
}

impl Rule for AddClosureVoidReturnType {
    fn name(&self) -> &'static str {
        "add-closure-void-return-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 1)))
        {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::ExprClosure(closure) = node else {
                return true;
            };
            // a by-reference closure returning void is deprecated since PHP 8.1
            if closure.return_type.is_some() || closure.ampersand_tkn.is_some() {
                return true;
            }
            if !returns_value_or_yields(closure.stmts.as_deref().unwrap_or_default()) {
                closure.return_type = Some(type_identifier(context.arena, "void"));
                changed = true;
            }
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::AddClosureVoidReturnType;
    use rustor_base::testing::assert_rule;

    #[test]
    fn applies() {
        let cases = [
            // types a closure with no return
            (
                r#"<?php
$record = function ($message) {
    echo $message;
};"#,
                r#"<?php
$record = function ($message): void {
    echo $message;
};"#,
            ),
            // types a static closure with a use clause and a bare return
            (
                r#"<?php
$record = static function ($message) use ($logger) {
    if ($message === null) {
        return;
    }
    $logger->log($message);
};"#,
                r#"<?php
$record = static function ($message) use ($logger): void {
    if ($message === null) {
        return;
    }
    $logger->log($message);
};"#,
            ),
            // types both closures when the inner one is nested
            (
                r#"<?php
$outer = function () {
    $inner = function () {
        echo 1;
    };
};"#,
                r#"<?php
$outer = function (): void {
    $inner = function (): void {
        echo 1;
    };
};"#,
            ),
            // types the outer closure when only a nested closure returns a value
            (
                r#"<?php
$sort = function (array $items) {
    usort($items, function ($first, $second) {
        return $first <=> $second;
    });
};"#,
                r#"<?php
$sort = function (array $items): void {
    usort($items, function ($first, $second) {
        return $first <=> $second;
    });
};"#,
            ),
            // leaves a closure returning a value untouched
            (
                r#"<?php
$count = function () {
    return 1;
};"#,
                r#"<?php
$count = function () {
    return 1;
};"#,
            ),
            // leaves a generator closure untouched
            (
                r#"<?php
$rows = function () {
    yield 1;
};"#,
                r#"<?php
$rows = function () {
    yield 1;
};"#,
            ),
            // types a closure that throws on every path
            (
                r#"<?php
$fail = function () {
    throw new RuntimeException();
};"#,
                r#"<?php
$fail = function (): void {
    throw new RuntimeException();
};"#,
            ),
            // leaves an already typed closure untouched
            (
                r#"<?php
$count = function (): ?int {
    echo 1;
};"#,
                r#"<?php
$count = function (): ?int {
    echo 1;
};"#,
            ),
            // leaves a by-reference closure untouched
            (
                r#"<?php
$record = function &() {
    echo 1;
};"#,
                r#"<?php
$record = function &() {
    echo 1;
};"#,
            ),
            // leaves arrow functions and methods untouched
            (
                r#"<?php
class Logger
{
    private function record()
    {
        $print = fn () => print(1);
    }
}"#,
                r#"<?php
class Logger
{
    private function record()
    {
        $print = fn () => print(1);
    }
}"#,
            ),
        ];
        for (source, expected) in cases {
            assert_rule(&AddClosureVoidReturnType::new(None), source, expected);
        }
    }

    #[test]
    fn skips_below_php71() {
        let source = r#"<?php
$record = function () {
    echo 1;
};"#;
        assert_rule(&AddClosureVoidReturnType::new(Some(Version::new(7, 0))), source, source);
    }

    #[test]
    fn ignores_a_return_tag() {
        assert_rule(
            &AddClosureVoidReturnType::new(None),
            "<?php\n/** @return int */\nfunction ($value) { echo $value; };",
            "<?php\n/** @return int */\nfunction ($value): void { echo $value; };",
        );
    }
}
