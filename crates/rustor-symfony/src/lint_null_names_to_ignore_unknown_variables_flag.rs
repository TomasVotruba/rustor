//! Replaces the `null` names argument of ExpressionLanguage::lint(), deprecated in Symfony 7.1, with an empty array
//! and the IGNORE_UNKNOWN_VARIABLES flag - port of Rector's LintNullNamesToIgnoreUnknownVariablesFlagRector.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{ExprMethodCall, Node};

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall::is_constant;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::objecttype::{Resolver, walk};
use rustor_base::rule::internal::symfony::{
    append_argument, class_constant, is_instance_of_through_calls, new_short_array, plain_arguments,
    positional_argument_mut, replace_expr,
};

const EXPRESSION_LANGUAGE_CLASS: &str = "Symfony\\Component\\ExpressionLanguage\\ExpressionLanguage";
const PARSER_CLASS: &str = "Symfony\\Component\\ExpressionLanguage\\Parser";

/// Turns `$expressionLanguage->lint($expression, null)` into
/// `$expressionLanguage->lint($expression, [], \...\Parser::IGNORE_UNKNOWN_VARIABLES)`. Only the two argument form
/// is rewritten, as passed flags would need the null names merged into them.
#[derive(Default)]
pub struct LintNullNamesToIgnoreUnknownVariablesFlag {
    class_registry: Option<Arc<Registry>>,
    collector: Option<Arc<Collector>>,
}

impl LintNullNamesToIgnoreUnknownVariablesFlag {
    /// Proves the receiver through the scanned classes and the return types of the methods it is called on.
    pub fn with_collector(class_registry: Arc<Registry>, collector: Arc<Collector>) -> Self {
        LintNullNamesToIgnoreUnknownVariablesFlag {
            class_registry: Some(class_registry),
            collector: Some(collector),
        }
    }
}

fn address(call: &ExprMethodCall<'_>) -> usize {
    call as *const ExprMethodCall<'_> as usize
}

impl Rule for LintNullNamesToIgnoreUnknownVariablesFlag {
    fn name(&self) -> &'static str {
        "lint-null-names-to-ignore-unknown-variables-flag"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut calls: HashSet<usize> = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            walk(tree, &mut |node, scope| {
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                let arguments = call.args.as_deref().unwrap_or_default();
                if arguments.len() != 2
                    || call.separator_tkns.as_ref().map_or(0, |separators| separators.len()) != 1
                    || !plain_arguments(arguments)
                {
                    return;
                }
                if !identifier_name(call.method.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("lint")) {
                    return;
                }
                let Some(Node::Argument(names)) = arguments.get(1) else {
                    return;
                };
                if !names.expr.as_ref().is_some_and(|expr| is_constant(expr, "null")) {
                    return;
                }
                let Some(receiver) = call.var.as_ref() else {
                    return;
                };
                if !is_instance_of_through_calls(
                    &resolver,
                    self.collector.as_deref(),
                    receiver,
                    scope,
                    &[EXPRESSION_LANGUAGE_CLASS],
                ) {
                    return;
                }
                calls.insert(address(call));
            });
        }
        if calls.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::ExprMethodCall(call) = node
                && calls.contains(&address(call))
            {
                if let Some(names) = positional_argument_mut(call.args.as_deref_mut().unwrap_or_default(), 1) {
                    replace_expr(arena, names, new_short_array(arena, vec![]));
                }
                append_argument(
                    arena,
                    &mut call.args,
                    &mut call.separator_tkns,
                    class_constant(arena, PARSER_CLASS, "IGNORE_UNKNOWN_VARIABLES"),
                );
                changed = true;
            }
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::LintNullNamesToIgnoreUnknownVariablesFlag;
    use rustor_base::testing::assert_rule;

    #[test]
    fn turns_null_names_into_the_flag() {
        assert_rule(
            &LintNullNamesToIgnoreUnknownVariablesFlag::default(),
            r#"<?php
use Symfony\Component\ExpressionLanguage\ExpressionLanguage;
function run(ExpressionLanguage $expressionLanguage, string $expression): void {
    $expressionLanguage->lint($expression, null);
}"#,
            r#"<?php
use Symfony\Component\ExpressionLanguage\ExpressionLanguage;
function run(ExpressionLanguage $expressionLanguage, string $expression): void {
    $expressionLanguage->lint($expression, [], \Symfony\Component\ExpressionLanguage\Parser::IGNORE_UNKNOWN_VARIABLES);
}"#,
        );
    }

    #[test]
    fn leaves_array_names_and_explicit_flags_untouched() {
        assert_rule(
            &LintNullNamesToIgnoreUnknownVariablesFlag::default(),
            r#"<?php
use Symfony\Component\ExpressionLanguage\ExpressionLanguage;
function run(ExpressionLanguage $expressionLanguage, string $expression): void {
    $expressionLanguage->lint($expression, ['foo']);
    $expressionLanguage->lint($expression, null, 2);
}"#,
            r#"<?php
use Symfony\Component\ExpressionLanguage\ExpressionLanguage;
function run(ExpressionLanguage $expressionLanguage, string $expression): void {
    $expressionLanguage->lint($expression, ['foo']);
    $expressionLanguage->lint($expression, null, 2);
}"#,
        );
    }

    #[test]
    fn leaves_an_unknown_receiver_untouched() {
        assert_rule(
            &LintNullNamesToIgnoreUnknownVariablesFlag::default(),
            r#"<?php
function run($linter, string $expression): void {
    $linter->lint($expression, null);
}"#,
            r#"<?php
function run($linter, string $expression): void {
    $linter->lint($expression, null);
}"#,
        );
    }
}
