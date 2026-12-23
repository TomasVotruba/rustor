//! Expands the `??=` operator, which PHP 7.4 added, into an assignment of a `??` expression.

use php_parser::ast::{Arena, ExprAssign, ExprBinaryCoalesce, IntoNode, Node};
use php_parser::token::TokenId;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::name_text;
use rustor_base::rule::internal::nodewalk::{clone, leading_token, replace, set_leading_trivia};
use rustor_base::rule::internal::precedence;
use rustor_base::rule::internal::sideeffect;
use rustor_base::rule::internal::tokens;

/// Replaces `??=` with `= ... ??`.
#[derive(Default)]
pub struct DowngradeNullCoalescingOperator;

impl Rule for DowngradeNullCoalescingOperator {
    fn name(&self) -> &'static str {
        "downgrade-null-coalescing-operator"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["??="]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        replace(root, &mut |node| {
            let replaced = as_assign(context.arena, node);
            changed |= replaced.is_some();
            replaced
        });
        changed
    }
}

fn as_assign<'a>(arena: &'a Arena, node: &mut Node<'a>) -> Option<Node<'a>> {
    let Node::ExprAssignCoalesce(assign_coalesce) = node else {
        return None;
    };
    if !assign_coalesce.var.as_ref().is_some_and(is_duplicable) {
        return None;
    }
    let var = assign_coalesce.var.take()?;
    let mut left = clone(arena, &var);
    if leading_token(&left).is_some() {
        set_leading_trivia(arena, &mut left, tokens::whitespace(arena, " "));
    }
    let mut right = assign_coalesce.expr.take();
    if let Some(expr) = right.take() {
        right = Some(if precedence::level(&expr) < precedence::COALESCE {
            precedence::wrap(arena, expr)
        } else {
            expr
        });
    }
    let mut equal = tokens::char_token(arena, b'=');
    if let Some(equal_token) = assign_coalesce.equal_tkn {
        equal = tokens::with_trivia(arena, equal, equal_token.free_floating);
    }
    let coalesce = tokens::token(arena, TokenId::T_COALESCE, "??");
    Some(
        ExprAssign {
            var: Some(var),
            equal_tkn: Some(equal),
            expr: Some(
                ExprBinaryCoalesce {
                    left: Some(left),
                    op_tkn: Some(tokens::with_trivia(arena, coalesce, tokens::whitespace(arena, " "))),
                    right,
                    ..Default::default()
                }
                .node(arena),
            ),
            ..Default::default()
        }
        .node(arena),
    )
}

/// Whether the target reads the same when evaluated twice: a plain fetch, or a static property fetch on a named
/// class.
fn is_duplicable(node: &Node<'_>) -> bool {
    match node {
        Node::ExprArrayDimFetch(fetch) => {
            if fetch.dim.as_ref().is_some_and(|dim| !sideeffect::free(dim)) {
                return false;
            }
            fetch.var.as_ref().is_some_and(is_duplicable)
        }
        Node::ExprPropertyFetch(fetch) => {
            matches!(fetch.prop, Some(Node::Identifier(_))) && fetch.var.as_ref().is_some_and(is_duplicable)
        }
        Node::ExprStaticPropertyFetch(fetch) => {
            let Some(Node::ExprVariable(variable)) = &fetch.prop else {
                return false;
            };
            if !matches!(variable.name, Some(Node::Identifier(_))) {
                return false;
            }
            fetch.class.as_ref().is_some_and(|class| !name_text(class).is_empty())
        }
        _ => sideeffect::free(node),
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeNullCoalescingOperator;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradeNullCoalescingOperator, Version::new(8, 4), source, expected);
    }

    #[test]
    fn expands_an_array_item_assignment() {
        check(
            "<?php\n$array = [];\n$array['user_id'] ??= 'value';",
            "<?php\n$array = [];\n$array['user_id'] = $array['user_id'] ?? 'value';",
        );
    }

    #[test]
    fn expands_a_property_assignment() {
        check("<?php $this->cache ??= [];", "<?php $this->cache = $this->cache ?? [];");
    }

    #[test]
    fn expands_a_static_property_assignment() {
        check(
            "<?php self::$instances[$key] ??= new Foo();",
            "<?php self::$instances[$key] = self::$instances[$key] ?? new Foo();",
        );
    }

    #[test]
    fn wraps_a_looser_right_operand() {
        check(
            "<?php $value ??= $flag ? 1 : 2;",
            "<?php $value = $value ?? ($flag ? 1 : 2);",
        );
    }

    #[test]
    fn keeps_a_call_in_the_target_untouched() {
        let source = "<?php $items[key()] ??= 1;";
        check(source, source);
    }
}
