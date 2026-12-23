//! Turns `$items[] .= $value` into `$items[] = $value`: the new item starts as
//! null, so the concat only casts the value to string, which Rector drops.

use php_parser::ast::{ExprAssign, IntoNode, Node};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk;
use rustor_base::rule::internal::tokens;

/// Replaces a concat assign on a new array item with a plain assign.
pub struct NewArrayItemConcatAssignToAssign;

impl Rule for NewArrayItemConcatAssignToAssign {
    fn name(&self) -> &'static str {
        "new-array-item-concat-assign-to-assign"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        nodewalk::replace(root, &mut |node| {
            let Node::ExprAssignConcat(concat_assign) = node else {
                return None;
            };
            let Some(Node::ExprArrayDimFetch(dim_fetch)) = &concat_assign.var else {
                return None;
            };
            if dim_fetch.dim.is_some() {
                return None;
            }
            changed = true;
            let trivia = concat_assign.equal_tkn.and_then(|token| token.free_floating);
            let equal = tokens::with_trivia(arena, tokens::char_token(arena, b'='), trivia);
            Some(
                ExprAssign {
                    var: concat_assign.var.take(),
                    equal_tkn: Some(equal),
                    expr: concat_assign.expr.take(),
                    ..Default::default()
                }
                .node(arena),
            )
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn rewrites_a_string_literal_appended_with_concat() {
        assert_rule(
            &NewArrayItemConcatAssignToAssign,
            "<?php\n$items[] .= 'name';",
            "<?php\n$items[] = 'name';",
        );
    }

    #[test]
    fn rewrites_a_string_typed_parameter_on_a_nested_new_item() {
        assert_rule(
            &NewArrayItemConcatAssignToAssign,
            "<?php\nfunction run(array $data, $type, string $name) {\n    $data[$type][] .= $name;\n}",
            "<?php\nfunction run(array $data, $type, string $name) {\n    $data[$type][] = $name;\n}",
        );
    }

    #[test]
    fn keeps_an_existing_key() {
        assert_rule(
            &NewArrayItemConcatAssignToAssign,
            "<?php\nfunction run(array $data, $type, string $name) {\n    $data[$type] .= $name;\n}",
            "<?php\nfunction run(array $data, $type, string $name) {\n    $data[$type] .= $name;\n}",
        );
    }

    #[test]
    fn rewrites_an_untyped_value() {
        assert_rule(
            &NewArrayItemConcatAssignToAssign,
            "<?php\nfunction run(array $data, $name) {\n    $data[] .= $name;\n}",
            "<?php\nfunction run(array $data, $name) {\n    $data[] = $name;\n}",
        );
    }

    #[test]
    fn rewrites_an_int_value() {
        assert_rule(
            &NewArrayItemConcatAssignToAssign,
            "<?php\n$items[] .= 5;",
            "<?php\n$items[] = 5;",
        );
    }
}
