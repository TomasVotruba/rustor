//! Removes a trailing comma after the last parameter of a function, method or closure, and after the last variable
//! of a closure's use list - PHP 8.0 syntax earlier versions reject.
//!
//! Unlike Rector it also cleans arrow function parameters, which the same PHP 8.0 change covers.

use php_parser::ast::{Arena, Node, Vec};
use php_parser::token::Token;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::tokens;

/// Drops trailing commas from parameter and closure use lists.
pub struct TrailingCommasInParamUse;

impl Rule for TrailingCommasInParamUse {
    fn name(&self) -> &'static str {
        "downgrade-trailing-commas-in-param-use"
    }

    fn needles(&self) -> &'static [&'static str] {
        &[","]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            changed |= match node {
                Node::StmtClassMethod(typed) => trim_trailing_comma(
                    arena,
                    &typed.params,
                    &mut typed.separator_tkns,
                    &mut typed.close_parenthesis_tkn,
                ),
                Node::StmtFunction(typed) => trim_trailing_comma(
                    arena,
                    &typed.params,
                    &mut typed.separator_tkns,
                    &mut typed.close_parenthesis_tkn,
                ),
                Node::ExprArrowFunction(typed) => trim_trailing_comma(
                    arena,
                    &typed.params,
                    &mut typed.separator_tkns,
                    &mut typed.close_parenthesis_tkn,
                ),
                Node::ExprClosure(typed) => {
                    let params = trim_trailing_comma(
                        arena,
                        &typed.params,
                        &mut typed.separator_tkns,
                        &mut typed.close_parenthesis_tkn,
                    );
                    let uses = trim_trailing_comma(
                        arena,
                        &typed.uses,
                        &mut typed.use_separator_tkns,
                        &mut typed.use_close_parenthesis_tkn,
                    );
                    params || uses
                }
                _ => false,
            };
            true
        });
        changed
    }
}

/// Drops the separator after the last item, handing the trivia before it to the closing parenthesis, reporting
/// whether there was one.
fn trim_trailing_comma<'a>(
    arena: &'a Arena,
    items: &Option<Vec<'a, Node<'a>>>,
    separators: &mut Option<Vec<'a, &'a Token<'a>>>,
    closing: &mut Option<&'a Token<'a>>,
) -> bool {
    let item_count = items.as_ref().map_or(0, |items| items.len());
    let Some(separators) = separators.as_mut() else {
        return false;
    };
    if item_count == 0 || separators.len() < item_count {
        return false;
    }
    let trailing = separators[item_count - 1];
    if let Some(closing_token) = *closing
        && let Some(trailing_trivia) = trailing.free_floating.filter(|trivia| !trivia.is_empty())
    {
        let mut trivia: std::vec::Vec<Token<'a>> = trailing_trivia.to_vec();
        trivia.extend_from_slice(closing_token.free_floating.unwrap_or_default());
        *closing = Some(tokens::with_trivia(
            arena,
            closing_token,
            Some(arena.alloc_slice_copy(&trivia)),
        ));
    }
    separators.truncate(item_count - 1);
    true
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::TrailingCommasInParamUse;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&TrailingCommasInParamUse, Version::new(8, 0), source, expected);
    }

    #[test]
    fn removes_the_trailing_comma_of_method_and_function_parameters() {
        check(
            "<?php\nclass SomeClass\n{\n    public function __construct(string $value1, string $value2,)\n    {\n    }\n}\nfunction inFunction(string $value1, string $value2,)\n{\n}",
            "<?php\nclass SomeClass\n{\n    public function __construct(string $value1, string $value2)\n    {\n    }\n}\nfunction inFunction(string $value1, string $value2)\n{\n}",
        );
    }

    #[test]
    fn removes_the_trailing_comma_of_closure_parameters_and_uses() {
        check(
            "<?php\nfunction ($param1, $param2,) use ($value1, $value2,) {\n};",
            "<?php\nfunction ($param1, $param2) use ($value1, $value2) {\n};",
        );
    }

    #[test]
    fn removes_the_trailing_comma_of_a_multi_line_list() {
        check(
            "<?php\nfunction run(\n    $value1,\n    $value2,\n) {\n}",
            "<?php\nfunction run(\n    $value1,\n    $value2\n) {\n}",
        );
    }

    #[test]
    fn removes_the_trailing_comma_of_arrow_function_parameters() {
        check(
            "<?php\n$callback = fn ($value,) => $value;",
            "<?php\n$callback = fn ($value) => $value;",
        );
    }

    #[test]
    fn keeps_lists_without_a_trailing_comma_and_call_arguments() {
        check(
            "<?php\nfunction run(\n    $value1,\n    $value2\n) {\n    var_dump('foo',);\n}",
            "<?php\nfunction run(\n    $value1,\n    $value2\n) {\n    var_dump('foo',);\n}",
        );
    }
}
