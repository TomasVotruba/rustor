//! Shortens `$a ? $a : $b` to the `$a ?: $b` form PHP 5.3 added. The condition and the true branch must be
//! written the same way. A condition that writes a variable or calls a function with a side effect is left alone, since
//! the short form evaluates it once instead of twice.

use php_parser::ast::{Arena, ExprTernary, Node};
use php_parser::token::Token;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall::single_name_part;
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{
    comment_text, inspect, leading_token, replace, set_leading_trivia, token_comments, token_text,
};
use rustor_base::rule::internal::{nativefunction, precedence, sideeffect, tokens};

/// Shortens a ternary repeating its condition into `?:`.
#[derive(Default)]
pub struct TernaryToElvis {
    php_version: Option<Version>,
}

impl TernaryToElvis {
    pub fn new(php_version: Option<Version>) -> Self {
        TernaryToElvis { php_version }
    }
}

impl Rule for TernaryToElvis {
    fn name(&self) -> &'static str {
        "ternary-to-elvis"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(5, 3)))
        {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        replace(root, &mut |node| {
            if let Node::ExprTernary(ternary) = node
                && can_shorten(ternary)
            {
                shorten(arena, ternary);
                changed = true;
            }
            None
        });
        changed
    }
}

/// Whether a ternary repeats its condition. A comment inside the dropped branch or before the colon would be
/// lost, so such a ternary is left alone.
fn can_shorten(ternary: &ExprTernary<'_>) -> bool {
    let (Some(cond), Some(if_true), Some(colon)) = (&ternary.cond, &ternary.if_true, ternary.colon_tkn) else {
        return false;
    };
    token_text(cond) == token_text(if_true)
        && !has_side_effect(cond)
        && comment_text(if_true).is_empty()
        && !has_comment(Some(colon))
}

/// Whether the condition changes a variable or calls a function not known to be pure, e.g. `$items[$i++]` or
/// `array_pop($items)`. Method calls are taken as getters, as Rector does.
fn has_side_effect(condition: &Node<'_>) -> bool {
    let mut found = false;
    inspect(condition, &mut |node| {
        found |= match node {
            Node::ExprFunctionCall(call) => !single_name_part(call.function.as_ref())
                .is_some_and(|part| nativefunction::has_no_side_effects(text(part.value))),
            _ => sideeffect::is_write(node),
        };
        !found
    });
    found
}

fn shorten<'a>(arena: &'a Arena, ternary: &mut ExprTernary<'a>) {
    ternary.if_true = None;
    ternary.colon_tkn = ternary.colon_tkn.map(|colon| tokens::with_trivia(arena, colon, None));
    ternary.cond = ternary.cond.take().map(|cond| without_redundant_brackets(arena, cond));
}

/// Unwraps a condition whose parentheses only kept it apart from the true branch: `($a - $b) ?:` reads the
/// same as `$a - $b ?:`.
fn without_redundant_brackets<'a>(arena: &'a Arena, condition: Node<'a>) -> Node<'a> {
    let Node::ExprBrackets(brackets) = &condition else {
        return condition;
    };
    let Some(inner) = &brackets.expr else {
        return condition;
    };
    if !precedence::binds_tighter(inner, precedence::TERNARY) {
        return condition;
    }
    let Some(leading) = leading_token(inner) else {
        return condition;
    };
    if has_comment(Some(leading))
        || has_comment(brackets.open_parenthesis_tkn)
        || has_comment(brackets.close_parenthesis_tkn)
    {
        return condition;
    }
    let Node::ExprBrackets(brackets) = condition else {
        return condition;
    };
    let trivia = brackets.open_parenthesis_tkn.and_then(|open| open.free_floating);
    let Some(mut inner) = brackets.expr.take() else {
        return Node::ExprBrackets(brackets);
    };
    set_leading_trivia(arena, &mut inner, trivia);
    inner
}

fn has_comment(carrier: Option<&Token<'_>>) -> bool {
    !token_comments(carrier).is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&TernaryToElvis::default(), source, expected);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php $value = $a ? $a : false;";
        assert_rule(&TernaryToElvis::new(Some(Version::new(5, 2))), source, source);
    }

    #[test]
    fn shortens_a_variable_ternary() {
        check(r"<?php $value = $a ? $a : false;", r"<?php $value = $a ?: false;");
    }

    #[test]
    fn shortens_a_property_fetch_ternary() {
        check(
            r"<?php $value = $this->name ? $this->name : 'anonymous';",
            r"<?php $value = $this->name ?: 'anonymous';",
        );
    }

    #[test]
    fn shortens_a_pure_parenthesised_condition_dropping_its_redundant_parentheses() {
        check(
            r"<?php $value = ($a - $b) ? ($a - $b) : $c;",
            r"<?php $value = $a - $b ?: $c;",
        );
    }

    #[test]
    fn keeps_the_parentheses_of_a_condition_looser_than_the_ternary() {
        check(
            r"<?php $value = ($a or $b) ? ($a or $b) : $c;",
            r"<?php $value = ($a or $b) ?: $c;",
        );
    }

    #[test]
    fn keeps_the_parentheses_of_a_nested_ternary_condition() {
        check(
            r"<?php $value = ($a ?: $b) ? ($a ?: $b) : $c;",
            r"<?php $value = ($a ?: $b) ?: $c;",
        );
    }

    #[test]
    fn keeps_a_parenthesised_else_branch() {
        check(
            r"<?php $value = $a ? $a : ($a !== false ? $b : null);",
            r"<?php $value = $a ?: ($a !== false ? $b : null);",
        );
    }

    #[test]
    fn shortens_a_method_call_ternary() {
        for call in [
            "$user->getName()",
            "$user?->getName()",
            "$user->getAddress()->getCity()",
            "$user->find($id)",
            "User::create()",
        ] {
            check(
                &format!("<?php $value = {call} ? {call} : 'default';"),
                &format!("<?php $value = {call} ?: 'default';"),
            );
        }
    }

    #[test]
    fn shortens_a_pure_function_ternary() {
        for call in ["trim($value)", "count($items)", "\\strtolower(trim($value))"] {
            check(
                &format!("<?php $value = {call} ? {call} : 'default';"),
                &format!("<?php $value = {call} ?: 'default';"),
            );
        }
    }

    #[test]
    fn leaves_a_condition_with_a_side_effect_untouched() {
        for condition in [
            "$items[$i++]",
            "$items[--$i]",
            "array_pop($items)",
            "($value = $items[0])",
            "$user->find($id++)",
            "$user->find(array_shift($ids))",
            "some_function()",
            "App\\trim($value)",
            "$callback()",
        ] {
            let source = format!("<?php $value = {condition} ? {condition} : 'default';");
            check(&source, &source);
        }
    }

    #[test]
    fn leaves_a_differing_true_branch_untouched() {
        check(r"<?php $value = $a ? $b : false;", r"<?php $value = $a ? $b : false;");
    }

    #[test]
    fn leaves_an_elvis_untouched() {
        check(r"<?php $value = $a ?: false;", r"<?php $value = $a ?: false;");
    }

    #[test]
    fn leaves_a_true_branch_with_a_comment_untouched() {
        check(
            r"<?php $value = $a ? /* keep */ $a : false;",
            r"<?php $value = $a ? /* keep */ $a : false;",
        );
    }
}
