//! Turns `$items[] .= $value` into `$items[] = $value`: the new item starts as
//! null, so the concat only casts the value to string. A value not known to be
//! a string keeps that cast as `(string)`.

use std::sync::Arc;

use php_parser::ast::{Arena, ExprAssign, ExprCastString, IntoNode, Node};
use php_parser::token::TokenId;

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::{self, leading_token, set_leading_trivia};
use rustor_base::rule::internal::{precedence, tokens};

/// Replaces a concat assign on a new array item with a plain assign.
#[derive(Default)]
pub struct NewArrayItemConcatAssignToAssign {
    signatures: Option<Arc<Collector>>,
}

impl NewArrayItemConcatAssignToAssign {
    pub fn new() -> Self {
        Self::default()
    }

    /// Also types the calls of functions and methods of other scanned files.
    pub fn with_collector(signatures: Arc<Collector>) -> Self {
        NewArrayItemConcatAssignToAssign {
            signatures: Some(signatures),
        }
    }
}

impl Rule for NewArrayItemConcatAssignToAssign {
    fn name(&self) -> &'static str {
        "new-array-item-concat-assign-to-assign"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let types = context.types(root, self.signatures.as_deref());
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
            let is_string = concat_assign
                .expr
                .as_ref()
                .and_then(|expr| types.documented(expr))
                .is_some_and(|value| value.is_string());
            changed = true;
            let mut expr = concat_assign.expr.take();
            if !is_string {
                expr = expr.map(|value| string_cast(arena, value));
            }
            let trivia = concat_assign.equal_tkn.and_then(|token| token.free_floating);
            let equal = tokens::with_trivia(arena, tokens::char_token(arena, b'='), trivia);
            Some(
                ExprAssign {
                    var: concat_assign.var.take(),
                    equal_tkn: Some(equal),
                    expr,
                    ..Default::default()
                }
                .node(arena),
            )
        });
        changed
    }
}

/// Wraps the value in `(string)`, parenthesized when it is an operator the cast would bind to only the first operand
/// of.
fn string_cast<'a>(arena: &'a Arena, mut value: Node<'a>) -> Node<'a> {
    let mut cast_token = tokens::token(arena, TokenId::T_STRING_CAST, "(string)");
    if let Some(leading) = leading_token(&value) {
        cast_token = tokens::with_trivia(arena, cast_token, leading.free_floating);
        set_leading_trivia(arena, &mut value, None);
    }
    if precedence::level(&value) < precedence::UNARY && !matches!(value, Node::ExprBooleanNot(_)) {
        value = precedence::wrap(arena, value);
    }
    set_leading_trivia(arena, &mut value, tokens::whitespace(arena, " "));
    ExprCastString {
        cast_tkn: Some(cast_token),
        expr: Some(value),
        ..Default::default()
    }
    .node(arena)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn rewrites_a_string_literal_appended_with_concat() {
        assert_rule(
            &NewArrayItemConcatAssignToAssign::new(),
            "<?php\n$items[] .= 'name';",
            "<?php\n$items[] = 'name';",
        );
    }

    #[test]
    fn rewrites_a_string_typed_parameter_on_a_nested_new_item() {
        assert_rule(
            &NewArrayItemConcatAssignToAssign::new(),
            "<?php\nfunction run(array $data, $type, string $name) {\n    $data[$type][] .= $name;\n}",
            "<?php\nfunction run(array $data, $type, string $name) {\n    $data[$type][] = $name;\n}",
        );
    }

    #[test]
    fn keeps_an_existing_key() {
        assert_rule(
            &NewArrayItemConcatAssignToAssign::new(),
            "<?php\nfunction run(array $data, $type, string $name) {\n    $data[$type] .= $name;\n}",
            "<?php\nfunction run(array $data, $type, string $name) {\n    $data[$type] .= $name;\n}",
        );
    }

    #[test]
    fn rewrites_an_untyped_value() {
        assert_rule(
            &NewArrayItemConcatAssignToAssign::new(),
            "<?php\nfunction run(array $data, $name) {\n    $data[] .= $name;\n}",
            "<?php\nfunction run(array $data, $name) {\n    $data[] = (string) $name;\n}",
        );
    }

    #[test]
    fn rewrites_an_int_value() {
        assert_rule(
            &NewArrayItemConcatAssignToAssign::new(),
            "<?php\n$items[] .= 5;",
            "<?php\n$items[] = (string) 5;",
        );
    }

    #[test]
    fn casts_a_non_string_value_and_keeps_a_string_one() {
        assert_rule(
            &NewArrayItemConcatAssignToAssign::new(),
            "<?php\nclass CastNonString\n{\n    public function run(array $items, int $count, string $name)\n    {\n        $items[] .= $count;\n        $items[] .= $name;\n\n        return $items;\n    }\n}",
            "<?php\nclass CastNonString\n{\n    public function run(array $items, int $count, string $name)\n    {\n        $items[] = (string) $count;\n        $items[] = $name;\n\n        return $items;\n    }\n}",
        );
    }

    #[test]
    fn wraps_an_operation_in_brackets_before_the_cast() {
        assert_rule(
            &NewArrayItemConcatAssignToAssign::new(),
            "<?php\nfunction run(array $data, int $a, int $b) {\n    $data[] .= $a + $b;\n}",
            "<?php\nfunction run(array $data, int $a, int $b) {\n    $data[] = (string) ($a + $b);\n}",
        );
    }
}
