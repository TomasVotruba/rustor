//! Adds a `void` return type to a named function that never returns a value
//! and is not a generator. Requires PHP 7.1+.

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::function_leading_token;
use rustor_base::rule::internal::methodreturn::type_identifier;
use rustor_base::rule::internal::methodvoid::is_void_body;
use rustor_base::rule::internal::nodeutil::has_return_annotation;
use rustor_base::rule::internal::nodewalk::inspect_mut;

/// Types functions returning no value `void`.
#[derive(Default)]
pub struct AddFunctionVoidReturnType {
    php_version: Option<Version>,
}

impl AddFunctionVoidReturnType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddFunctionVoidReturnType { php_version }
    }
}

impl Rule for AddFunctionVoidReturnType {
    fn name(&self) -> &'static str {
        "add-function-void-return-type"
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
            let Node::StmtFunction(function) = node else {
                return true;
            };
            // a by-reference function returning void is deprecated since PHP 8.1
            if function.return_type.is_some() || function.ampersand_tkn.is_some() {
                return true;
            }
            if has_return_annotation(function_leading_token(function)) {
                return true;
            }
            if is_void_body(function.stmts.as_deref().unwrap_or_default()) {
                function.return_type = Some(type_identifier(context.arena, "void"));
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

    use super::AddFunctionVoidReturnType;
    use rustor_base::testing::assert_rule;

    #[test]
    fn applies() {
        let cases = [
            // types a function with no return
            (
                r#"<?php
function restore($state)
{
    $GLOBALS['state'] = $state;
}"#,
                r#"<?php
function restore($state): void
{
    $GLOBALS['state'] = $state;
}"#,
            ),
            // types a function nested in a condition with a bare return
            (
                r#"<?php
if (!function_exists('restore')) {
    function restore($state)
    {
        if ($state === null) {
            return;
        }
        echo $state;
    }
}"#,
                r#"<?php
if (!function_exists('restore')) {
    function restore($state): void
    {
        if ($state === null) {
            return;
        }
        echo $state;
    }
}"#,
            ),
            // types a function when only a nested closure returns a value
            (
                r#"<?php
function sortItems(array $items)
{
    usort($items, function ($first, $second) {
        return $first <=> $second;
    });
}"#,
                r#"<?php
function sortItems(array $items): void
{
    usort($items, function ($first, $second) {
        return $first <=> $second;
    });
}"#,
            ),
            // leaves a function returning a value untouched
            (
                r#"<?php
function count_items()
{
    return 1;
}"#,
                r#"<?php
function count_items()
{
    return 1;
}"#,
            ),
            // leaves a generator function untouched
            (
                r#"<?php
function rows()
{
    yield 1;
}"#,
                r#"<?php
function rows()
{
    yield 1;
}"#,
            ),
            // leaves a function that throws on every path untouched
            (
                r#"<?php
function fail()
{
    throw new RuntimeException();
}"#,
                r#"<?php
function fail()
{
    throw new RuntimeException();
}"#,
            ),
            // leaves a function with a return docblock untouched
            (
                r#"<?php
/**
 * @return mixed
 */
function restore()
{
    echo 1;
}"#,
                r#"<?php
/**
 * @return mixed
 */
function restore()
{
    echo 1;
}"#,
            ),
            // leaves a by-reference function untouched
            (
                r#"<?php
function &restore()
{
    echo 1;
}"#,
                r#"<?php
function &restore()
{
    echo 1;
}"#,
            ),
            // leaves class methods untouched
            (
                r#"<?php
class Logger
{
    public function record()
    {
        echo 1;
    }
}"#,
                r#"<?php
class Logger
{
    public function record()
    {
        echo 1;
    }
}"#,
            ),
        ];
        for (source, expected) in cases {
            assert_rule(&AddFunctionVoidReturnType::new(None), source, expected);
        }
    }

    #[test]
    fn skips_below_php71() {
        let source = r#"<?php
function restore()
{
    echo 1;
}"#;
        assert_rule(
            &AddFunctionVoidReturnType::new(Some(Version::new(7, 0))),
            source,
            source,
        );
    }
}
