//! Removes a catch that only rethrows what it caught, when dropping it lets
//! the exception travel on unchanged: every later catch of the same try either
//! rethrows as well, or provably cannot take it. A later type cannot take it
//! when it is a class outside the caught class's fully known ancestry. A try is
//! never left without a catch, and a catch holding a comment stays.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Node, StmtCatch, Vec};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{comment_text, inspect_mut};

/// Removes catches that only rethrow.
pub struct RemoveDeadCatch {
    collector: Arc<Collector>,
}

impl RemoveDeadCatch {
    pub fn with_collector(collector: Arc<Collector>) -> Self {
        RemoveDeadCatch { collector }
    }
}

impl Rule for RemoveDeadCatch {
    fn name(&self) -> &'static str {
        "remove-dead-catch"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["catch"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtTry(try_node) = node else {
                return true;
            };
            let Some(catches) = &mut try_node.catches else {
                return true;
            };
            if catches.len() < 2 {
                return true;
            }
            let dead: std::vec::Vec<bool> = (0..catches.len()).map(|index| self.is_dead(catches, index)).collect();
            let dead_count = dead.iter().filter(|&&is_dead| is_dead).count();
            if dead_count == 0 || dead_count == catches.len() {
                return true;
            }
            let all = std::mem::replace(catches, Vec::new_in(arena));
            catches.extend(
                all.into_iter()
                    .zip(dead)
                    .filter(|(_, is_dead)| !is_dead)
                    .map(|(catch, _)| catch),
            );
            changed = true;
            true
        });
        changed
    }
}

impl RemoveDeadCatch {
    fn is_dead(&self, catches: &[Node<'_>], index: usize) -> bool {
        let catch_node = &catches[index];
        let Node::StmtCatch(catch) = catch_node else {
            return false;
        };
        if !is_rethrow(catch) || !comment_text(catch_node).is_empty() {
            return false;
        }
        let caught_name = match catch.types.as_deref() {
            Some([caught]) => resolved_name(caught),
            _ => return false,
        };
        let Some(caught_name) = caught_name else {
            return false;
        };
        let ancestry = if self.collector.is_class(caught_name) {
            self.collector.ancestry(caught_name)
        } else {
            None
        };
        for later in &catches[index + 1..] {
            let Node::StmtCatch(later) = later else {
                return false;
            };
            if let Some(ancestry) = &ancestry
                && self.cannot_take(later, ancestry)
            {
                continue;
            }
            if !is_rethrow(later) {
                return false;
            }
        }
        true
    }

    /// Whether no type of a later catch can match an exception of the caught
    /// class or any subclass of it.
    fn cannot_take(&self, later: &StmtCatch<'_>, ancestry: &HashSet<String>) -> bool {
        later.types.iter().flatten().all(|type_node| {
            resolved_name(type_node)
                .is_some_and(|name| self.collector.is_class(name) && !ancestry.contains(&normalize(name)))
        })
    }
}

/// Whether a catch opens by throwing its own variable.
fn is_rethrow(catch: &StmtCatch<'_>) -> bool {
    let Some(caught) = catch.var.as_ref().and_then(variable_name) else {
        return false;
    };
    let thrown = match catch.stmts.as_deref().and_then(|stmts| stmts.first()) {
        Some(Node::StmtThrow(statement)) => statement.expr.as_ref(),
        Some(Node::StmtExpression(statement)) => match &statement.expr {
            Some(Node::ExprThrow(throw)) => throw.expr.as_ref(),
            _ => return false,
        },
        _ => return false,
    };
    thrown.and_then(variable_name) == Some(caught)
}

fn variable_name<'a>(node: &Node<'a>) -> Option<&'a str> {
    let Node::ExprVariable(variable) = node else {
        return None;
    };
    identifier_name(variable.name.as_ref())
}

fn normalize(name: &str) -> String {
    name.strip_prefix('\\').unwrap_or(name).to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{assert_rule, with_root};

    fn check(source: &str, expected: &str) {
        let mut collector = Collector::new();
        with_root(source, |_, root| collector.collect(root));
        assert_rule(&RemoveDeadCatch::with_collector(Arc::new(collector)), source, expected);
    }

    #[test]
    fn removes_a_trailing_rethrowing_catch() {
        check(
            "<?php\ntry {\n    run();\n} catch (RuntimeException $exception) {\n    log($exception);\n} catch (\\Throwable $throwable) {\n    throw $throwable;\n} finally {\n}",
            "<?php\ntry {\n    run();\n} catch (RuntimeException $exception) {\n    log($exception);\n} finally {\n}",
        );
    }

    #[test]
    fn removes_a_rethrowing_catch_when_later_catches_cannot_take_its_exception() {
        check(
            "<?php\ntry {\n    run();\n} catch (\\DomainException $exception) {\n    throw $exception;\n} catch (\\RuntimeException $exception) {\n    log($exception);\n}",
            "<?php\ntry {\n    run();\n} catch (\\RuntimeException $exception) {\n    log($exception);\n}",
        );
    }

    #[test]
    fn removes_rethrowing_catches_before_a_rethrowing_catch_all() {
        check(
            "<?php\ntry {\n    run();\n} catch (\\RangeException $exception) {\n    log($exception);\n} catch (\\DomainException $exception) {\n    throw $exception;\n} catch (\\Throwable $throwable) {\n    throw $throwable;\n}",
            "<?php\ntry {\n    run();\n} catch (\\RangeException $exception) {\n    log($exception);\n}",
        );
    }

    #[test]
    fn keeps_a_rethrow_ahead_of_a_later_catch_of_its_parent() {
        let source = "<?php\ntry {\n    run();\n} catch (\\RangeException $exception) {\n    throw $exception;\n} catch (\\RuntimeException $exception) {\n    log($exception);\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_rethrow_ahead_of_a_later_catch_of_an_unknown_type() {
        let source = "<?php\ntry {\n    run();\n} catch (\\DomainException $exception) {\n    throw $exception;\n} catch (\\App\\Failure $exception) {\n    log($exception);\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_rethrow_of_an_unknown_type_ahead_of_a_handling_catch() {
        let source = "<?php\ntry {\n    run();\n} catch (\\App\\Failure $exception) {\n    throw $exception;\n} catch (\\RuntimeException $exception) {\n    log($exception);\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_rethrow_ahead_of_a_later_catch_of_an_interface() {
        let source = "<?php\ninterface Marker {}\ntry {\n    run();\n} catch (\\DomainException $exception) {\n    throw $exception;\n} catch (Marker $exception) {\n    log($exception);\n}";
        check(source, source);
    }

    #[test]
    fn uses_scanned_classes_to_prove_a_later_catch_unrelated() {
        check(
            "<?php\nclass Failure extends \\LogicException {}\ntry {\n    run();\n} catch (Failure $exception) {\n    throw $exception;\n} catch (\\RuntimeException $exception) {\n    log($exception);\n}",
            "<?php\nclass Failure extends \\LogicException {}\ntry {\n    run();\n} catch (\\RuntimeException $exception) {\n    log($exception);\n}",
        );
    }

    #[test]
    fn keeps_a_catch_running_code_before_the_rethrow() {
        let source = "<?php\ntry {\n    run();\n} catch (RuntimeException $exception) {\n    log($exception);\n} catch (Throwable $throwable) {\n    reset();\n    throw $throwable;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_catch_throwing_a_different_variable() {
        let source = "<?php\ntry {\n    run();\n} catch (RuntimeException $exception) {\n    log($exception);\n} catch (Throwable $throwable) {\n    throw $exception;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_sole_catch() {
        let source = "<?php\ntry {\n    run();\n} catch (Throwable $throwable) {\n    throw $throwable;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_try_whose_catches_would_all_go() {
        let source = "<?php\ntry {\n    run();\n} catch (\\DomainException $exception) {\n    throw $exception;\n} catch (\\Throwable $throwable) {\n    throw $throwable;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_rethrowing_catch_holding_a_comment() {
        let source = "<?php\ntry {\n    run();\n} catch (RuntimeException $exception) {\n    log($exception);\n} catch (Throwable $throwable) {\n    // pass it on\n    throw $throwable;\n}";
        check(source, source);
    }
}
