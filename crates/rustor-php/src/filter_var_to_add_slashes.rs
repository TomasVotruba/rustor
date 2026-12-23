//! Replaces `filter_var($value, FILTER_SANITIZE_MAGIC_QUOTES)`, deprecated in
//! PHP 7.4, with `addslashes($value)`. The value must provably be a string: a
//! string literal, a concatenation, a string cast, or a variable the statement
//! right before assigns one of those.

use std::collections::HashSet;

use php_parser::ast::{ExprFunctionCall, Node};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{self, comment_text, token_comments};

/// Turns the magic quotes filter into addslashes().
#[derive(Default)]
pub struct FilterVarToAddSlashes {
    pub php_version: Option<Version>,
}

impl FilterVarToAddSlashes {
    pub fn new(php_version: Option<Version>) -> Self {
        FilterVarToAddSlashes { php_version }
    }
}

impl Rule for FilterVarToAddSlashes {
    fn name(&self) -> &'static str {
        "filter-var-to-add-slashes"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["filter_sanitize_magic_quotes"]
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
        nodewalk::rewrite_statements(root, &mut |statements| {
            let mut eligible = HashSet::new();
            for (index, statement) in statements.iter().enumerate() {
                let previous = index.checked_sub(1).and_then(|previous| statements.get(previous));
                collect_eligible(statement, previous, &mut eligible);
            }
            if eligible.is_empty() {
                return;
            }
            changed = true;
            for statement in statements.iter_mut() {
                nodewalk::inspect_mut(statement, &mut |node| {
                    if let Node::ExprFunctionCall(call) = node
                        && eligible.contains(&address(call))
                    {
                        if let Some(args) = call.args.as_mut() {
                            args.truncate(1);
                        }
                        if let Some(separators) = call.separator_tkns.as_mut()
                            && !separators.is_empty()
                        {
                            separators.remove(0);
                        }
                        funccall::rename(arena, call, "addslashes");
                    }
                    true
                });
            }
        });
        changed
    }
}

fn address(call: &ExprFunctionCall<'_>) -> usize {
    call as *const ExprFunctionCall<'_> as usize
}

/// Collects the eligible calls of one statement, looking at the statement
/// before it for the assignment of a variable argument.
fn collect_eligible(statement: &Node<'_>, previous: Option<&Node<'_>>, eligible: &mut HashSet<usize>) {
    nodewalk::inspect(statement, &mut |node| {
        // a nested body has variables of its own and its statements are
        // visited as a list of their own
        if matches!(
            node,
            Node::StmtFunction(_)
                | Node::StmtClass(_)
                | Node::StmtTrait(_)
                | Node::StmtInterface(_)
                | Node::StmtEnum(_)
                | Node::ExprClosure(_)
                | Node::ExprArrowFunction(_)
        ) {
            return false;
        }
        let Some(call) = funccall::named(node, "filter_var", 2) else {
            return true;
        };
        let arguments = call.args.as_deref().unwrap_or_default();
        let (Some(Node::Argument(value)), Some(Node::Argument(filter))) = (arguments.first(), arguments.get(1)) else {
            return true;
        };
        let (Some(value), Some(filter_expr)) = (&value.expr, &filter.expr) else {
            return true;
        };
        if !funccall::is_constant(filter_expr, "FILTER_SANITIZE_MAGIC_QUOTES") {
            return true;
        }
        if !is_string(value) && !is_string_variable(value, statement, previous) {
            return true;
        }
        let separator = call
            .separator_tkns
            .as_deref()
            .and_then(|separators| separators.first().copied());
        if !comment_text(&arguments[1]).is_empty() || !token_comments(separator).is_empty() {
            return true;
        }
        eligible.insert(address(call));
        true
    });
}

/// Whether an expression always evaluates to a string.
fn is_string(expr: &Node<'_>) -> bool {
    matches!(
        expr,
        Node::ScalarString(_)
            | Node::ScalarEncapsed(_)
            | Node::ScalarHeredoc(_)
            | Node::ExprBinaryConcat(_)
            | Node::ExprCastString(_)
    )
}

/// Whether expr is a variable the previous statement assigns a string to, and
/// that the current statement mentions only once.
fn is_string_variable(expr: &Node<'_>, statement: &Node<'_>, previous: Option<&Node<'_>>) -> bool {
    let (Some(name), Some(Node::StmtExpression(expression))) = (variable_name(expr), previous) else {
        return false;
    };
    let Some(Node::ExprAssign(assign)) = &expression.expr else {
        return false;
    };
    if !assign.expr.as_ref().is_some_and(is_string) {
        return false;
    }
    if assign.var.as_ref().and_then(variable_name) != Some(name) {
        return false;
    }

    let mut mentions = 0;
    nodewalk::inspect(statement, &mut |node| {
        if variable_name(node) == Some(name) {
            mentions += 1;
        }
        true
    });
    mentions == 1
}

fn variable_name<'a>(node: &Node<'a>) -> Option<&'a str> {
    let Node::ExprVariable(variable) = node else {
        return None;
    };
    let Some(Node::Identifier(identifier)) = &variable.name else {
        return None;
    };
    Some(text(identifier.value))
}

#[cfg(test)]
mod tests {
    use super::FilterVarToAddSlashes;
    use php_parser::version::Version;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&FilterVarToAddSlashes::default(), source, expected);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php filter_var('a', FILTER_SANITIZE_MAGIC_QUOTES);";
        assert_rule(&FilterVarToAddSlashes::new(Some(Version::new(7, 3))), source, source);
    }

    #[test]
    fn replaces_the_filter_on_a_string_literal() {
        check(
            r#"<?php $quoted = filter_var("it's", FILTER_SANITIZE_MAGIC_QUOTES);"#,
            r#"<?php $quoted = addslashes("it's");"#,
        );
    }

    #[test]
    fn replaces_the_filter_on_a_variable_assigned_a_string_right_before() {
        check(
            r#"<?php $value = "it's"; filter_var($value, \FILTER_SANITIZE_MAGIC_QUOTES);"#,
            r#"<?php $value = "it's"; addslashes($value);"#,
        );
    }

    #[test]
    fn replaces_the_filter_on_a_concatenation() {
        check(
            r"<?php $quoted = filter_var($a . $b, FILTER_SANITIZE_MAGIC_QUOTES);",
            r"<?php $quoted = addslashes($a . $b);",
        );
    }

    #[test]
    fn keeps_a_variable_of_unknown_type() {
        let source = r"<?php function run($value) { return filter_var($value, FILTER_SANITIZE_MAGIC_QUOTES); }";
        check(source, source);
    }

    #[test]
    fn keeps_a_variable_assigned_a_non_string() {
        let source = r"<?php $value = []; filter_var($value, FILTER_SANITIZE_MAGIC_QUOTES);";
        check(source, source);
    }

    #[test]
    fn keeps_a_variable_the_statement_reassigns() {
        let source = r"<?php $value = 'a'; foo($value = [], filter_var($value, FILTER_SANITIZE_MAGIC_QUOTES));";
        check(source, source);
    }

    #[test]
    fn keeps_a_variable_used_inside_a_closure() {
        let source = r"<?php $value = 'a'; $quote = function ($value) { return filter_var($value, FILTER_SANITIZE_MAGIC_QUOTES); };";
        check(source, source);
    }

    #[test]
    fn keeps_other_filters() {
        let source = r"<?php filter_var('a', FILTER_SANITIZE_STRING);";
        check(source, source);
    }

    #[test]
    fn keeps_a_call_with_options() {
        let source = r"<?php filter_var('a', FILTER_SANITIZE_MAGIC_QUOTES, 0);";
        check(source, source);
    }
}
