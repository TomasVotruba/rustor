//! Folds a self-coalescing assignment like `$x = $x ?? 'y'` into the `??=`
//! operator, also when written as a null-check or isset() ternary like
//! `$x = $x === null ? 'y' : $x`. Applies only to a side-effect free left side matched token by
//! token. It requires PHP 7.4+.

use php_parser::ast::{Arena, ExprAssignCoalesce, IntoNode, Node};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::{replace, token_text};
use rustor_base::rule::internal::{sideeffect, tokens};

use crate::isset_variable_ternary_to_null_coalesce::{kept_operand, tests_with_is_null, to_coalesce};

/// Replaces a self-coalescing assignment with the `??=` operator.
#[derive(Default)]
pub struct NullCoalesceToCoalesceAssign {
    pub php_version: Option<Version>,
}

impl NullCoalesceToCoalesceAssign {
    pub fn new(php_version: Option<Version>) -> Self {
        NullCoalesceToCoalesceAssign { php_version }
    }
}

impl Rule for NullCoalesceToCoalesceAssign {
    fn name(&self) -> &'static str {
        "null-coalesce-to-coalesce-assign"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["??", "isset", "null"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 4)))
        {
            return false;
        }
        let mut changed = false;
        replace(root, &mut |node| {
            let replacement = as_coalesce_assign(context.arena, node);
            changed |= replacement.is_some();
            replacement
        });
        changed
    }
}

/// The `??=` expression a self-coalescing assignment folds to.
fn as_coalesce_assign<'a>(arena: &'a Arena, node: &mut Node<'a>) -> Option<Node<'a>> {
    let Node::ExprAssign(assign) = node else {
        return None;
    };
    // a ternary keeping the assigned variable collapses to `??` first
    if let (Some(variable), Some(expr)) = (&assign.var, &mut assign.expr)
        && sideeffect::free(variable)
        && !tests_with_is_null(expr)
        && kept_operand(expr).is_some_and(|kept| token_text(kept) == token_text(variable))
    {
        *expr = to_coalesce(arena, expr)?;
    }
    let Some(Node::ExprBinaryCoalesce(coalesce)) = &mut assign.expr else {
        return None;
    };
    let (Some(left), Some(_)) = (&coalesce.left, &coalesce.right) else {
        return None;
    };
    let variable = assign.var.as_ref()?;
    if !sideeffect::free(variable) || token_text(variable) != token_text(left) {
        return None;
    }

    // `??=` stands where the `=` stood, so it inherits its trivia
    let trivia = assign.equal_tkn.and_then(|equal| equal.free_floating);
    let equal = tokens::with_trivia(arena, tokens::token(arena, TokenId::T_COALESCE_EQUAL, "??="), trivia);
    let right = coalesce.right.take();
    Some(
        ExprAssignCoalesce {
            var: assign.var.take(),
            equal_tkn: Some(equal),
            expr: right,
            ..Default::default()
        }
        .node(arena),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&NullCoalesceToCoalesceAssign::default(), source, expected);
    }

    #[test]
    fn folds_a_variable() {
        check("<?php $name = $name ?? 'anonymous';", "<?php $name ??= 'anonymous';");
    }

    #[test]
    fn folds_an_array_subscript() {
        check(
            "<?php $config['host'] = $config['host'] ?? 'localhost';",
            "<?php $config['host'] ??= 'localhost';",
        );
    }

    #[test]
    fn folds_a_property_fetch() {
        check("<?php $this->cache = $this->cache ?? [];", "<?php $this->cache ??= [];");
    }

    #[test]
    fn folds_a_nested_subscript() {
        check(
            "<?php $this->cache[$key] = $this->cache[$key] ?? 0;",
            "<?php $this->cache[$key] ??= 0;",
        );
    }

    #[test]
    fn keeps_a_multi_line_right_side() {
        check(
            "<?php $name = $name ?? call_user_func(\n    $factory\n);",
            "<?php $name ??= call_user_func(\n    $factory\n);",
        );
    }

    #[test]
    fn folds_an_identical_null_ternary() {
        check(
            "<?php $value = $value === null ? 'null' : $value;",
            "<?php $value ??= 'null';",
        );
    }

    #[test]
    fn folds_a_null_first_ternary() {
        check(
            "<?php $encoding = null === $encoding ? mb_internal_encoding() : $encoding;",
            "<?php $encoding ??= mb_internal_encoding();",
        );
    }

    #[test]
    fn folds_a_not_null_ternary() {
        check(
            "<?php $this->cache = $this->cache !== null ? $this->cache : [];",
            "<?php $this->cache ??= [];",
        );
    }

    #[test]
    fn folds_an_isset_ternary() {
        check(
            "<?php $name = isset($name) ? $name : 'anonymous';",
            "<?php $name ??= 'anonymous';",
        );
    }

    #[test]
    fn leaves_an_is_null_ternary_as_rector_does() {
        let source = "<?php $value = is_null($value) ? 'null' : $value;\n$other = ! is_null($other) ? $other : 'null';";
        check(source, source);
    }

    #[test]
    fn leaves_a_ternary_keeping_another_variable() {
        let source = "<?php $value = $other === null ? $value : $other;";
        check(source, source);
    }

    #[test]
    fn leaves_a_ternary_with_swapped_branches() {
        let source = "<?php $value = $value === null ? $value : 'null';";
        check(source, source);
    }

    #[test]
    fn leaves_a_different_left_side() {
        let source = "<?php $name = $label ?? 'anonymous';";
        check(source, source);
    }

    #[test]
    fn leaves_a_differently_written_subscript() {
        let source = "<?php $row['id'] = $row[\"id\"] ?? 0;";
        check(source, source);
    }

    #[test]
    fn leaves_a_call_on_the_left() {
        let source = "<?php $registry->get() = $registry->get() ?? 1;";
        check(source, source);
    }

    #[test]
    fn leaves_a_call_in_the_subscript_key() {
        let source = "<?php $rows[key($rows)] = $rows[key($rows)] ?? 1;";
        check(source, source);
    }

    #[test]
    fn leaves_a_plain_assignment() {
        let source = "<?php $name = 'anonymous';";
        check(source, source);
    }

    #[test]
    fn leaves_a_coalesce_that_is_not_an_assignment() {
        let source = "<?php echo $name ?? 'anonymous';";
        check(source, source);
    }

    #[test]
    fn skips_before_php74() {
        let source = "<?php $name = $name ?? 'anonymous';";
        assert_rule(
            &NullCoalesceToCoalesceAssign::new(Some(Version::new(7, 3))),
            source,
            source,
        );
    }
}
