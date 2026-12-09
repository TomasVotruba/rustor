//! Collapses `is_object($x) ? get_class($x) : gettype($x)`, or its `$x::class`
//! spelling, into the `get_debug_type($x)` call PHP 8.0 added for it. The
//! operands must be written the same way and be free of side effects.

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{self, comment_text, leading_token, token_comments, token_text};
use rustor_base::rule::internal::{funccall, sideeffect};

/// Replaces the type-describing ternary with `get_debug_type()`.
#[derive(Default)]
pub struct GetDebugType {
    pub php_version: Option<Version>,
}

impl GetDebugType {
    pub fn new(php_version: Option<Version>) -> Self {
        GetDebugType { php_version }
    }
}

impl Rule for GetDebugType {
    fn name(&self) -> &'static str {
        "get-debug-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 0)))
        {
            return false;
        }
        let mut changed = false;
        let arena = context.arena;
        nodewalk::replace(root, &mut |node| {
            if !matches_ternary(node) {
                return None;
            }
            let Node::ExprTernary(ternary) = node else {
                return None;
            };
            let mut condition = ternary.cond.take()?;
            if let Node::ExprFunctionCall(call) = &mut condition {
                funccall::rename(arena, call, "get_debug_type");
            }
            changed = true;
            Some(condition)
        });
        changed
    }
}

/// Whether a node is the ternary collapsing to `get_debug_type()`.
fn matches_ternary(node: &Node<'_>) -> bool {
    let Node::ExprTernary(ternary) = node else {
        return false;
    };
    let (Some(cond), Some(if_true), Some(if_false)) = (&ternary.cond, &ternary.if_true, &ternary.if_false) else {
        return false;
    };
    let Some(value) = funccall::named(cond, "is_object", 1).and_then(first_argument) else {
        return false;
    };
    if !sideeffect::free(value) {
        return false;
    }
    if !class_operand(if_true).is_some_and(|object_value| same_expr(value, object_value)) {
        return false;
    }
    if !funccall::named(if_false, "gettype", 1)
        .and_then(first_argument)
        .is_some_and(|operand| same_expr(value, operand))
    {
        return false;
    }
    // Only the comments ahead of the ternary survive, on the reused call.
    comment_text(node) == token_comments(leading_token(node))
}

fn first_argument<'t, 'a>(call: &'t php_parser::ast::ExprFunctionCall<'a>) -> Option<&'t Node<'a>> {
    match call.args.as_deref()?.first()? {
        Node::Argument(argument) => argument.expr.as_ref(),
        _ => None,
    }
}

/// The value whose class the object branch names, read from `get_class($x)`
/// or `$x::class`.
fn class_operand<'t, 'a>(expr: &'t Node<'a>) -> Option<&'t Node<'a>> {
    if let Some(call) = funccall::named(expr, "get_class", 1) {
        return first_argument(call);
    }
    let Node::ExprClassConstFetch(fetch) = expr else {
        return None;
    };
    let Some(Node::Identifier(constant)) = &fetch.r#const else {
        return None;
    };
    if !text(constant.value).eq_ignore_ascii_case("class") {
        return None;
    }
    fetch.class.as_ref()
}

fn same_expr(left: &Node<'_>, right: &Node<'_>) -> bool {
    token_text(left) == token_text(right)
}

#[cfg(test)]
mod tests {
    use super::GetDebugType;
    use php_parser::version::Version;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&GetDebugType::default(), source, expected);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php return is_object($value) ? get_class($value) : gettype($value);";
        assert_rule(&GetDebugType::new(Some(Version::new(7, 4))), source, source);
    }

    #[test]
    fn rewrites_the_get_class_ternary() {
        check(
            r"<?php return is_object($value) ? get_class($value) : gettype($value);",
            r"<?php return get_debug_type($value);",
        );
    }

    #[test]
    fn rewrites_the_class_ternary() {
        check(
            r"<?php return is_object($value) ? $value::class : gettype($value);",
            r"<?php return get_debug_type($value);",
        );
    }

    #[test]
    fn rewrites_a_property_fetch_operand() {
        check(
            r"<?php $type = is_object($this->value) ? get_class($this->value) : gettype($this->value);",
            r"<?php $type = get_debug_type($this->value);",
        );
    }

    #[test]
    fn rewrites_a_root_qualified_call() {
        check(
            r"<?php $type = \is_object($value) ? \get_class($value) : \gettype($value);",
            r"<?php $type = \get_debug_type($value);",
        );
    }

    #[test]
    fn keeps_the_surrounding_expression_and_indentation() {
        check(
            "<?php\nif ($ok) {\n    $message = 'got ' . (is_object($value) ? get_class($value) : gettype($value));\n}",
            "<?php\nif ($ok) {\n    $message = 'got ' . (get_debug_type($value));\n}",
        );
    }

    #[test]
    fn keeps_a_leading_comment() {
        check(
            r"<?php return /* type */ is_object($value) ? get_class($value) : gettype($value);",
            r"<?php return /* type */ get_debug_type($value);",
        );
    }

    #[test]
    fn leaves_a_different_object_in_the_class_branch_untouched() {
        let source = r"<?php return is_object($value) ? $other::class : gettype($value);";
        check(source, source);
    }

    #[test]
    fn leaves_a_different_constant_untouched() {
        let source = r"<?php return is_object($value) ? $value::SOME_CONSTANT : gettype($value);";
        check(source, source);
    }

    #[test]
    fn leaves_a_different_gettype_operand_untouched() {
        let source = r"<?php return is_object($value) ? get_class($value) : gettype($other);";
        check(source, source);
    }

    #[test]
    fn leaves_a_swapped_ternary_untouched() {
        let source = r"<?php return is_object($value) ? gettype($value) : get_class($value);";
        check(source, source);
    }

    #[test]
    fn leaves_an_operand_with_a_side_effect_untouched() {
        let source = r"<?php return is_object($this->next()) ? get_class($this->next()) : gettype($this->next());";
        check(source, source);
    }

    #[test]
    fn leaves_a_short_ternary_untouched() {
        let source = r"<?php return is_object($value) ?: gettype($value);";
        check(source, source);
    }

    #[test]
    fn leaves_a_ternary_carrying_an_inner_comment_untouched() {
        let source = r"<?php return is_object($value) ? get_class($value) /* class */ : gettype($value);";
        check(source, source);
    }

    #[test]
    fn leaves_a_named_argument_untouched() {
        let source = r"<?php return is_object(value: $value) ? get_class($value) : gettype($value);";
        check(source, source);
    }
}
