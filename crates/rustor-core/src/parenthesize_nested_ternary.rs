//! Adds the parentheses a nested ternary needs since PHP 8.0, so
//! `$a ? $b : $c ? $d : $e` becomes `($a ? $b : $c) ? $d : $e`, spelling out the
//! left grouping PHP 7 already gave it. Requires PHP 7.4+.

use php_parser::ast::{ExprBrackets, IntoNode, Node};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk;
use rustor_base::rule::internal::tokens;

/// Wraps the condition of a nested ternary in parentheses.
pub struct ParenthesizeNestedTernary {
    pub php_version: Option<Version>,
}

impl Rule for ParenthesizeNestedTernary {
    fn name(&self) -> &'static str {
        "parenthesize-nested-ternary"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 4)))
        {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            let Node::ExprTernary(ternary) = node else {
                return true;
            };
            // a parenthesized condition arrives as brackets, so a bare ternary
            // here is exactly the nesting PHP 8 rejects
            let Some(Node::ExprTernary(nested)) = ternary.cond.as_ref() else {
                return true;
            };
            // a chain of short ternaries means the same under either grouping
            if ternary.if_true.is_none() && nested.if_true.is_none() {
                return true;
            }
            let Some(mut nested) = ternary.cond.take() else {
                return true;
            };
            changed = true;
            // the leading trivia moves onto the parenthesis now preceding it
            let open = tokens::char_token(arena, b'(');
            let open = match nodewalk::leading_token(&nested) {
                Some(leading) => tokens::with_trivia(arena, open, leading.free_floating),
                None => open,
            };
            nodewalk::set_leading_trivia(arena, &mut nested, None);
            ternary.cond = Some(
                ExprBrackets {
                    open_parenthesis_tkn: Some(open),
                    expr: Some(nested),
                    close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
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
    use php_parser::ast::Node;
    use php_parser::version::Version;

    use super::ParenthesizeNestedTernary;
    use rustor_base::rule::internal::nodewalk;
    use rustor_base::testing::{apply_and_print, assert_rule, with_root};

    fn rule() -> ParenthesizeNestedTernary {
        ParenthesizeNestedTernary { php_version: None }
    }

    #[test]
    fn parenthesizes_a_nested_ternary() {
        assert_rule(
            &rule(),
            "<?php $value = $a ? $b : $c ? $d : $e;",
            "<?php $value = ($a ? $b : $c) ? $d : $e;",
        );
    }

    #[test]
    fn parenthesizes_a_ternary_nested_in_a_short_ternary() {
        assert_rule(
            &rule(),
            "<?php $value = $a ? $b : $a ?: null;",
            "<?php $value = ($a ? $b : $a) ?: null;",
        );
    }

    #[test]
    fn parenthesizes_a_short_ternary_nested_in_a_ternary() {
        assert_rule(
            &rule(),
            "<?php $value = $a ?: $b ? $c : $d;",
            "<?php $value = ($a ?: $b) ? $c : $d;",
        );
    }

    #[test]
    fn parenthesizes_every_step_of_a_chain() {
        assert_rule(
            &rule(),
            "<?php $value = $a ? $b : $c ? $d : $e ? $f : $g;",
            "<?php $value = (($a ? $b : $c) ? $d : $e) ? $f : $g;",
        );
    }

    #[test]
    fn parenthesizes_a_nested_ternary_inside_a_call() {
        assert_rule(
            &rule(),
            "<?php echo format($a ? $b : $c ? $d : $e);",
            "<?php echo format(($a ? $b : $c) ? $d : $e);",
        );
    }

    #[test]
    fn parenthesizes_a_nested_ternary_of_a_return() {
        assert_rule(
            &rule(),
            "<?php\nfunction pick($a, $b, $c) {\n    return $a ? $b : $c ? 1 : 2;\n}",
            "<?php\nfunction pick($a, $b, $c) {\n    return ($a ? $b : $c) ? 1 : 2;\n}",
        );
    }

    #[test]
    fn keeps_a_comment_written_before_the_expression() {
        assert_rule(
            &rule(),
            "<?php $value = /* pick one */ $a ? $b : $c ? $d : $e;",
            "<?php $value = /* pick one */ ($a ? $b : $c) ? $d : $e;",
        );
    }

    #[test]
    fn keeps_the_line_breaks_of_a_multiline_ternary() {
        assert_rule(
            &rule(),
            "<?php\n$value = is_dir('app')\n    ? 'app'\n    : is_dir('vendor')\n        ? 'vendor'\n        : 'none';",
            "<?php\n$value = (is_dir('app')\n    ? 'app'\n    : is_dir('vendor'))\n        ? 'vendor'\n        : 'none';",
        );
    }

    #[test]
    fn leaves_a_single_ternary_untouched() {
        let source = "<?php $value = $a ? $b : $c;";
        assert_rule(&rule(), source, source);
    }

    #[test]
    fn leaves_a_single_short_ternary_untouched() {
        let source = "<?php $value = $a ?: $b;";
        assert_rule(&rule(), source, source);
    }

    #[test]
    fn leaves_an_already_parenthesized_condition_untouched() {
        let source = "<?php $value = ($a ? $b : $c) ? $d : $e;";
        assert_rule(&rule(), source, source);
    }

    #[test]
    fn leaves_a_ternary_parenthesized_in_the_else_arm_untouched() {
        let source = "<?php $value = $a ? $b : ($c ? $d : $e);";
        assert_rule(&rule(), source, source);
    }

    #[test]
    fn leaves_a_ternary_parenthesized_in_the_then_arm_untouched() {
        let source = "<?php $value = $a ? ($b ? $c : $d) : $e;";
        assert_rule(&rule(), source, source);
    }

    #[test]
    fn leaves_a_ternary_nested_in_the_middle_arm_untouched() {
        let source = "<?php $value = $a ? $b ? $c : $d : $e;";
        assert_rule(&rule(), source, source);
    }

    #[test]
    fn leaves_a_chain_of_short_ternaries_untouched() {
        let source = "<?php $value = $a ?: $b ?: $c;";
        assert_rule(&rule(), source, source);
    }

    #[test]
    fn leaves_a_null_coalescing_chain_untouched() {
        let source = "<?php $value = $a ?? $b ?? $c;";
        assert_rule(&rule(), source, source);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php $value = $a ? $b : $c ? $d : $e;";
        let rule = ParenthesizeNestedTernary {
            php_version: Some(Version::new(7, 3)),
        };
        assert_rule(&rule, source, source);
    }

    /// The printed parentheses have to spell out the grouping the source
    /// already had: the rewritten file is parsed again and its ternaries
    /// compared with the original ones, parentheses read as grouping only.
    #[test]
    fn rewrite_keeps_grouping() {
        let sources = [
            "<?php $value = $a ? $b : $c ? $d : $e;",
            "<?php $value = $a ? $b : $a ?: null;",
            "<?php $value = $a ?: $b ? $c : $d;",
            "<?php $value = $a ? $b : $c ? $d : $e ? $f : $g;",
            "<?php $value = $a ? $b ? $c : $d : $e;",
            "<?php $value = $a ? $b : ($c ? $d : $e);",
            "<?php $value = $a ?: $b ?: $c;",
        ];
        for source in sources {
            let expected = with_root(source, |_, root| grouping_shape(assigned_expr(root)));
            let rewritten = apply_and_print(&rule(), source);
            let actual = with_root(&rewritten, |_, root| grouping_shape(assigned_expr(root)));
            assert_eq!(actual, expected, "{rewritten}");
        }
    }

    fn grouping_shape(node: &Node<'_>) -> String {
        match node {
            Node::ExprBrackets(brackets) => grouping_shape(brackets.expr.as_ref().expect("expression")),
            Node::ExprTernary(ternary) => {
                let if_true = ternary.if_true.as_ref().map_or("<short>".to_string(), grouping_shape);
                format!(
                    "ternary({}, {}, {})",
                    grouping_shape(ternary.cond.as_ref().expect("condition")),
                    if_true,
                    grouping_shape(ternary.if_false.as_ref().expect("else"))
                )
            }
            _ => nodewalk::token_text(node),
        }
    }

    fn assigned_expr<'t, 'a>(root: &'t Node<'a>) -> &'t Node<'a> {
        let Node::Root(file) = root else {
            panic!("root node");
        };
        let Some([Node::StmtExpression(statement)]) = file.stmts.as_deref() else {
            panic!("a single expression statement");
        };
        let Some(Node::ExprAssign(assign)) = statement.expr.as_ref() else {
            panic!("an assignment");
        };
        assign.expr.as_ref().expect("assigned expression")
    }
}
