//! Removes the trailing comma after the last argument of a call, which PHP 7.3 allowed.

use php_parser::ast::{Arena, Node, Vec};
use php_parser::token::Token;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::is_first_class_callable;
use rustor_base::rule::internal::downgrade::remove_trailing_comma;
use rustor_base::rule::internal::nodewalk::inspect_mut;

/// Drops trailing commas from function, method and static calls and `new`.
pub struct DowngradeTrailingCommasInFunctionCalls;

impl Rule for DowngradeTrailingCommasInFunctionCalls {
    fn name(&self) -> &'static str {
        "downgrade-trailing-commas-in-function-calls"
    }

    fn needles(&self) -> &'static [&'static str] {
        &[","]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            changed |= match node {
                Node::ExprFunctionCall(call) => remove_comma(
                    arena,
                    &call.args,
                    &mut call.separator_tkns,
                    &mut call.close_parenthesis_tkn,
                ),
                Node::ExprMethodCall(call) => remove_comma(
                    arena,
                    &call.args,
                    &mut call.separator_tkns,
                    &mut call.close_parenthesis_tkn,
                ),
                Node::ExprStaticCall(call) => remove_comma(
                    arena,
                    &call.args,
                    &mut call.separator_tkns,
                    &mut call.close_parenthesis_tkn,
                ),
                Node::ExprNew(call) => remove_comma(
                    arena,
                    &call.args,
                    &mut call.separator_tkns,
                    &mut call.close_parenthesis_tkn,
                ),
                _ => false,
            };
            true
        });
        changed
    }
}

fn remove_comma<'a>(
    arena: &'a Arena,
    arguments: &Option<Vec<'a, Node<'a>>>,
    separators: &mut Option<Vec<'a, &'a Token<'a>>>,
    closing: &mut Option<&'a Token<'a>>,
) -> bool {
    let arguments = arguments.as_deref().unwrap_or_default();
    if is_first_class_callable(arguments) {
        return false;
    }
    separators
        .as_mut()
        .is_some_and(|separators| remove_trailing_comma(arena, separators, arguments.len(), closing))
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeTrailingCommasInFunctionCalls;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(
            &DowngradeTrailingCommasInFunctionCalls,
            Version::new(8, 4),
            source,
            expected,
        );
    }

    #[test]
    fn removes_the_comma_from_a_function_call() {
        check("<?php compact('posts','units',);", "<?php compact('posts','units');");
    }

    #[test]
    fn removes_the_comma_from_method_and_static_calls() {
        check(
            "<?php $this->setData('posts', 'units',); self::run('posts', 'units',);",
            "<?php $this->setData('posts', 'units'); self::run('posts', 'units');",
        );
    }

    #[test]
    fn keeps_the_whitespace_around_the_comma() {
        check(
            "<?php self::run('posts','units'  , );",
            "<?php self::run('posts','units'   );",
        );
    }

    #[test]
    fn removes_the_comma_from_a_multiline_new() {
        check(
            "<?php new Foo(\n    'foo',\n    'bar',\n);",
            "<?php new Foo(\n    'foo',\n    'bar'\n);",
        );
    }

    #[test]
    fn removes_the_comma_inside_an_interpolated_string() {
        check(
            "<?php $this->setOnClick(\"{$e->getMessage($modelId,)}\",);",
            "<?php $this->setOnClick(\"{$e->getMessage($modelId)}\");",
        );
    }

    #[test]
    fn leaves_a_call_without_a_trailing_comma_alone() {
        check(
            "<?php $this->print(\n    $key,\n    $value\n);",
            "<?php $this->print(\n    $key,\n    $value\n);",
        );
    }
}
