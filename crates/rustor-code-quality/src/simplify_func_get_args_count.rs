//! Replaces `count(func_get_args())` with `func_num_args()`, which counts the
//! passed arguments without building the array first.

use php_parser::ast::{Arena, Node};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::{funccall, nodewalk, tokens};

/// Replaces `count(func_get_args())` with `func_num_args()`.
pub struct SimplifyFuncGetArgsCount;

impl Rule for SimplifyFuncGetArgsCount {
    fn name(&self) -> &'static str {
        "simplify-func-get-args-count"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        nodewalk::replace(root, &mut |node| {
            changed |= simplify(context.arena, node);
            None
        });
        changed
    }
}

fn simplify<'a>(arena: &'a Arena, node: &mut Node<'a>) -> bool {
    // a second count() argument may count recursively, so only the plain form folds
    let Some(call) = funccall::named(node, "count", 1) else {
        return false;
    };
    let Some(Node::Argument(argument)) = call.args.as_ref().and_then(|args| args.first()) else {
        return false;
    };
    if argument
        .expr
        .as_ref()
        .and_then(|expr| funccall::named(expr, "func_get_args", 0))
        .is_none()
    {
        return false;
    }
    // a comment inside the call goes with the dropped inner call
    if nodewalk::comment_text(node) != nodewalk::token_comments(nodewalk::leading_token(node)) {
        return false;
    }

    let Node::ExprFunctionCall(call) = node else {
        return false;
    };
    call.args = None;
    call.separator_tkns = None;
    if let Some(close) = call.close_parenthesis_tkn {
        call.close_parenthesis_tkn = Some(tokens::with_trivia(arena, close, None));
    }
    funccall::rename(arena, call, "func_num_args");
    true
}

#[cfg(test)]
mod tests {
    use super::SimplifyFuncGetArgsCount;
    use rustor_base::testing::assert_rule;

    fn assert(source: &str, expected: &str) {
        assert_rule(&SimplifyFuncGetArgsCount, source, expected);
    }

    #[test]
    fn replaces_a_count_of_func_get_args() {
        assert(
            "<?php\nfunction run() {\n    if (count(func_get_args()) === 5) {\n    }\n}",
            "<?php\nfunction run() {\n    if (func_num_args() === 5) {\n    }\n}",
        );
    }

    #[test]
    fn replaces_a_root_qualified_call_in_any_casing() {
        assert(
            "<?php\nfunction run() {\n    return \\COUNT(\\func_get_args());\n}",
            "<?php\nfunction run() {\n    return \\func_num_args();\n}",
        );
    }

    #[test]
    fn keeps_a_recursive_count() {
        assert(
            "<?php\nfunction run() {\n    return count(func_get_args(), COUNT_RECURSIVE);\n}",
            "<?php\nfunction run() {\n    return count(func_get_args(), COUNT_RECURSIVE);\n}",
        );
    }

    #[test]
    fn keeps_a_count_of_another_array() {
        assert(
            "<?php\nfunction run() {\n    return count(array_filter(func_get_args()));\n}",
            "<?php\nfunction run() {\n    return count(array_filter(func_get_args()));\n}",
        );
    }

    #[test]
    fn keeps_a_call_with_a_comment_inside() {
        assert(
            "<?php\nfunction run() {\n    return count(/* all */ func_get_args());\n}",
            "<?php\nfunction run() {\n    return count(/* all */ func_get_args());\n}",
        );
    }
}
