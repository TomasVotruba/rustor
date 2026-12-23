//! Rewrites the PHP 8.5 `(void)` cast statement into an assignment to a throwaway variable, which discards the
//! result the same way without the warning a bare call to a `#[\NoDiscard]` function raises.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{ExprAssign, IntoNode, Node};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::{counted_name, node_id, scopes, variable, variable_names};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, set_leading_trivia};
use rustor_base::rule::internal::tokens;

/// Replaces `(void) $this->foo();` with `$_void = $this->foo();`.
pub struct DowngradeVoidCast;

impl Rule for DowngradeVoidCast {
    fn name(&self) -> &'static str {
        "downgrade-void-cast"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["void"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut picked: HashMap<usize, String> = HashMap::new();
        {
            let scopes = scopes(root);
            let mut names: HashMap<usize, HashSet<String>> = HashMap::new();
            inspect(root, &mut |node| {
                let Node::StmtExpression(statement) = node else {
                    return true;
                };
                if !matches!(statement.expr, Some(Node::ExprCastVoid(_))) {
                    return true;
                }
                let Some(scope) = scopes.get(&node_id(node)) else {
                    return true;
                };
                let taken = names.entry(node_id(scope)).or_insert_with(|| variable_names(scope));
                picked.insert(node_id(node), counted_name("_void", taken));
                true
            });
        }
        if picked.is_empty() {
            return false;
        }

        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Some(name) = picked.get(&node_id(node)) else {
                return true;
            };
            let Node::StmtExpression(statement) = node else {
                return true;
            };
            changed = true;
            let Some(Node::ExprCastVoid(cast)) = statement.expr.take() else {
                return true;
            };
            let mut target = variable(arena, name);
            set_leading_trivia(arena, &mut target, cast.cast_tkn.and_then(|token| token.free_floating));
            let mut expression = cast.expr.take();
            if let Some(expression) = expression.as_mut() {
                set_leading_trivia(arena, expression, tokens::whitespace(arena, " "));
            }
            let equal = tokens::char_token(arena, b'=');
            statement.expr = Some(
                ExprAssign {
                    var: Some(target),
                    equal_tkn: Some(tokens::with_trivia(arena, equal, tokens::whitespace(arena, " "))),
                    expr: expression,
                    ..Default::default()
                }
                .node(arena),
            );
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeVoidCast;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradeVoidCast, Version::new(8, 5), source, expected);
    }

    #[test]
    fn assigns_the_discarded_result() {
        check(
            "<?php\nfunction run() {\n    (void) $this->foo();\n}",
            "<?php\nfunction run() {\n    $_void = $this->foo();\n}",
        );
    }

    #[test]
    fn numbers_the_variable_when_the_name_is_taken() {
        check(
            "<?php\n$_void = 1;\n(void) foo();",
            "<?php\n$_void = 1;\n$_void2 = foo();",
        );
    }

    #[test]
    fn skips_another_cast() {
        check("<?php\n(int) call();", "<?php\n(int) call();");
    }
}
