//! Rewrites a PHP 8.3 dynamic class constant fetch, `Foo::{$name}`, to
//! `constant(Foo::class . '::' . $name)`.

use std::collections::HashMap;

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade;
use rustor_base::rule::internal::nodewalk::{clone, leading_token, replace, set_leading_trivia};

/// Replaces a dynamic class constant fetch with `constant()`.
pub struct DowngradeDynamicClassConstFetch;

impl Rule for DowngradeDynamicClassConstFetch {
    fn name(&self) -> &'static str {
        "downgrade-dynamic-class-const-fetch"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["::"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        replace(root, &mut |node| {
            let node: &Node<'a> = node;
            let Node::ExprClassConstFetch(fetch) = node else {
                return None;
            };
            if fetch.open_curly_bracket_tkn.is_none() || !fetch.r#const.as_ref().is_some_and(binds_tighter_than_concat)
            {
                return None;
            }
            let trivia = leading_token(node)?.free_floating;
            let class = fetch.class.as_ref().map(|class| clone(arena, class))?;
            let name = fetch.r#const.as_ref().map(|name| clone(arena, name))?;
            let nodes = HashMap::from([("class", class), ("name", name)]);
            let mut replacement = downgrade::expression(arena, "constant($__class::class . '::' . $__name)", nodes)?;
            set_leading_trivia(arena, &mut replacement, trivia);
            changed = true;
            Some(replacement)
        });
        changed
    }
}

/// Whether the name expression reads the same as the right operand of a `.`,
/// so it needs no parentheses there.
fn binds_tighter_than_concat(expr: &Node<'_>) -> bool {
    matches!(
        expr,
        Node::ExprVariable(_)
            | Node::ScalarString(_)
            | Node::ScalarEncapsed(_)
            | Node::ExprBinaryConcat(_)
            | Node::ExprFunctionCall(_)
            | Node::ExprMethodCall(_)
            | Node::ExprStaticCall(_)
            | Node::ExprPropertyFetch(_)
            | Node::ExprStaticPropertyFetch(_)
            | Node::ExprArrayDimFetch(_)
            | Node::ExprClassConstFetch(_)
            | Node::ExprConstFetch(_)
    )
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeDynamicClassConstFetch;
    use rustor_base::testing::assert_rule_as;

    #[test]
    fn applies() {
        let cases = [
            // rewrites a dynamic fetch on a class name
            (
                r#"<?php $value = Fixture::{$someValue};"#,
                r#"<?php $value = constant(Fixture::class . '::' . $someValue);"#,
            ),
            // rewrites a dynamic fetch with an expression name
            (
                r#"<?php return static::{'PREFIX_' . $name};"#,
                r#"<?php return constant(static::class . '::' . 'PREFIX_' . $name);"#,
            ),
            // skips a name expression that would need parentheses
            (
                r#"<?php return self::{$name ?: 'FOO'};"#,
                r#"<?php return self::{$name ?: 'FOO'};"#,
            ),
            // leaves a named constant fetch untouched
            (r#"<?php return self::FOO;"#, r#"<?php return self::FOO;"#),
        ];
        for (source, expected) in cases {
            assert_rule_as(&DowngradeDynamicClassConstFetch, Version::new(8, 3), source, expected);
        }
    }
}
