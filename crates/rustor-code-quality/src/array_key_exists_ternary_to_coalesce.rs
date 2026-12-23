//! Turns `array_key_exists($key, $values) ? $values[$key] : null` into
//! `$values[$key] ?? null` (requires PHP 7.0+). The key and the array are
//! evaluated twice before and once after, so both must be plain fetches.

use php_parser::ast::{Arena, ExprBinaryCoalesce, IntoNode, Node};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nodewalk::{
    comment_text, leading_token, replace, set_leading_trivia, token_comments, token_text,
};
use rustor_base::rule::internal::sideeffect;
use rustor_base::rule::internal::tokens;

/// Replaces an `array_key_exists()` ternary falling back to null with `??`.
#[derive(Default)]
pub struct ArrayKeyExistsTernaryToCoalesce {
    pub php_version: Option<Version>,
}

impl ArrayKeyExistsTernaryToCoalesce {
    pub fn new(php_version: Option<Version>) -> Self {
        ArrayKeyExistsTernaryToCoalesce { php_version }
    }
}

impl Rule for ArrayKeyExistsTernaryToCoalesce {
    fn name(&self) -> &'static str {
        "array-key-exists-ternary-to-coalesce"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        let mut changed = false;
        replace(root, &mut |node| {
            let replacement = to_coalesce(context.arena, node);
            changed |= replacement.is_some();
            replacement
        });
        changed
    }
}

fn to_coalesce<'a>(arena: &'a Arena, node: &mut Node<'a>) -> Option<Node<'a>> {
    let Node::ExprTernary(ternary) = node else {
        return None;
    };
    let if_false = ternary.if_false.as_ref()?;
    if ternary.if_true.is_none() || !funccall::is_constant(if_false, "null") {
        return None;
    }
    let call = funccall::named(ternary.cond.as_ref()?, "array_key_exists", 2)?;
    let Some(Node::ExprArrayDimFetch(dim_fetch)) = &ternary.if_true else {
        return None;
    };
    let dim = dim_fetch.dim.as_ref()?;
    let dim_var = dim_fetch.var.as_ref()?;

    let arguments = call.args.as_deref().unwrap_or_default();
    let (Node::Argument(key), Node::Argument(values)) = (&arguments[0], &arguments[1]) else {
        return None;
    };
    let (key, values) = (key.expr.as_ref()?, values.expr.as_ref()?);
    if !same_expr(key, dim) || !same_expr(values, dim_var) {
        return None;
    }
    if !sideeffect::free(key) || !sideeffect::free(values) {
        return None;
    }

    // a comment in the dropped condition would be lost
    let leading = leading_token(node)?;
    if comment_text(node) != token_comments(Some(leading)) {
        return None;
    }
    let leading_trivia = leading.free_floating;

    let Node::ExprTernary(ternary) = node else {
        return None;
    };
    let mut left = ternary.if_true.take()?;
    set_leading_trivia(arena, &mut left, leading_trivia);
    let op = tokens::with_trivia(
        arena,
        tokens::token(arena, TokenId::T_COALESCE, "??"),
        tokens::whitespace(arena, " "),
    );
    Some(
        ExprBinaryCoalesce {
            left: Some(left),
            op_tkn: Some(op),
            right: ternary.if_false.take(),
            ..Default::default()
        }
        .node(arena),
    )
}

/// Compares two expressions by their source, ignoring the whitespace before them.
fn same_expr(first: &Node<'_>, second: &Node<'_>) -> bool {
    token_text(first).trim() == token_text(second).trim()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn rule() -> ArrayKeyExistsTernaryToCoalesce {
        ArrayKeyExistsTernaryToCoalesce::new(Some(Version::new(8, 0)))
    }

    #[test]
    fn rewrites_over_a_typed_array_parameter() {
        assert_rule(
            &rule(),
            "<?php\nfunction run(array $values, $key) {\n    return array_key_exists($key, $values) ? $values[$key] : null;\n}",
            "<?php\nfunction run(array $values, $key) {\n    return $values[$key] ?? null;\n}",
        );
    }

    #[test]
    fn rewrites_over_a_local_array_literal() {
        assert_rule(
            &rule(),
            "<?php\nfunction run() {\n    $values = ['value' => null];\n    return array_key_exists('value', $values) ? $values['value'] : null;\n}",
            "<?php\nfunction run() {\n    $values = ['value' => null];\n    return $values['value'] ?? null;\n}",
        );
    }

    #[test]
    fn rewrites_over_an_untyped_parameter() {
        assert_rule(
            &rule(),
            "<?php\nfunction run($values, $key) {\n    return array_key_exists($key, $values) ? $values[$key] : null;\n}",
            "<?php\nfunction run($values, $key) {\n    return $values[$key] ?? null;\n}",
        );
    }

    #[test]
    fn keeps_a_non_null_fallback() {
        let source = "<?php\nfunction run(array $values) {\n    return array_key_exists('a', $values) ? $values['a'] : false;\n}";
        assert_rule(&rule(), source, source);
    }

    #[test]
    fn keeps_a_mismatched_key() {
        let source = "<?php\nfunction run(array $values, $key, $other) {\n    return array_key_exists($key, $values) ? $values[$other] : null;\n}";
        assert_rule(&rule(), source, source);
    }

    #[test]
    fn keeps_a_key_with_side_effects() {
        let source = "<?php\nfunction run(array $values) {\n    return array_key_exists(key(), $values) ? $values[key()] : null;\n}";
        assert_rule(&rule(), source, source);
    }

    #[test]
    fn keeps_a_comment_in_the_condition() {
        let source = "<?php\nfunction run(array $values) {\n    return array_key_exists('a', /* list */ $values) ? $values['a'] : null;\n}";
        assert_rule(&rule(), source, source);
    }
}
