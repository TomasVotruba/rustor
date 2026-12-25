//! Drops the left operand of an if condition's `||` when it never holds, so
//! `if (!is_int($number) || $number > 50)` with an int-typed $number becomes
//! `if ($number > 50)`. The left operand counts only when its syntax and the
//! native types of its operands prove the value; like Rector, a call with a
//! native return type may be dropped with it, while a property, static
//! property or array fetch, whose type is unreliable, keeps it. An operand
//! carrying a comment is kept. Like PHPStan, a positive `is_*($var)` in an
//! if condition's `&&` chain narrows `$var` in a closure of the if body that
//! takes it by value in `use`, so `!is_*($var)` there never holds. Like
//! PHPStan's return type extension, `random_int()` with int literal bounds on
//! one side of zero never returns 0, so `!random_int(1, 10)` never holds.

use std::collections::HashSet;

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::alwaysbool::{self, Value};
use rustor_base::rule::internal::funccall::{adopt_leading_trivia, single_name_part};
use rustor_base::rule::internal::literalvalue;
use rustor_base::rule::internal::methodreturn::is_written;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{comment_text, inspect, inspect_mut, token_comments};

/// Drops always-false left operands of if conditions' `||`.
pub struct ReduceAlwaysFalseIfOr;

impl Rule for ReduceAlwaysFalseIfOr {
    fn name(&self) -> &'static str {
        "reduce-always-false-if-or"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["||"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut reduced = HashSet::new();
        {
            let narrowed = narrowed_in_closures(root);
            let resolver = context.file_object_types(root);
            inspect(root, &mut |node| {
                if let Node::StmtIf(if_node) = node
                    && let Some(Node::ExprBinaryBooleanOr(boolean_or)) = &if_node.cond
                    && let Some(left) = &boolean_or.left
                    && boolean_or.right.is_some()
                    && (alwaysbool::evaluate(&resolver, left) == Value::False
                        || negated_nonzero_random_int(left)
                        || narrowed.contains(&(std::ptr::from_ref(&if_node.attributes) as usize)))
                    && !reads_fetch(left)
                    && comment_text(left).is_empty()
                    && token_comments(boolean_or.op_tkn).is_empty()
                {
                    reduced.insert(std::ptr::from_ref(&if_node.attributes) as usize);
                }
                true
            });
        }
        if reduced.is_empty() {
            return false;
        }

        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            if let Node::StmtIf(if_node) = node
                && reduced.contains(&(std::ptr::from_ref(&if_node.attributes) as usize))
                && let Some(Node::ExprBinaryBooleanOr(boolean_or)) = &mut if_node.cond
                && let (Some(left), Some(mut right)) = (boolean_or.left.take(), boolean_or.right.take())
            {
                adopt_leading_trivia(arena, &mut right, &left);
                if_node.cond = Some(right);
            }
            true
        });
        true
    }
}

/// Addresses of ifs in closures whose `||` left operand is `!is_*($var)`, where
/// `$var` is taken by value in `use` and the closure sits in the body of an if
/// whose `&&` chain holds the same `is_*($var)`; `$var` is never rebound there.
fn narrowed_in_closures(root: &Node<'_>) -> HashSet<usize> {
    let mut narrowed = HashSet::new();
    inspect(root, &mut |node| {
        let Node::StmtIf(outer) = node else {
            return true;
        };
        let (Some(cond), Some(body)) = (&outer.cond, &outer.stmt) else {
            return true;
        };
        let mut checks = Vec::new();
        and_type_checks(cond, &mut checks);
        checks.retain(|(_, variable)| !is_written(cond, variable) && !is_written(body, variable));
        if checks.is_empty() {
            return true;
        }
        for_each_in_scope(body, &mut |node| {
            let Node::ExprClosure(closure) = node else {
                return;
            };
            let by_value: Vec<&str> = closure
                .uses
                .iter()
                .flatten()
                .filter_map(|closure_use| match closure_use {
                    Node::ExprClosureUse(closure_use) if closure_use.ampersand_tkn.is_none() => {
                        variable_name(closure_use.var.as_ref())
                    }
                    _ => None,
                })
                .collect();
            for statement in closure.stmts.iter().flatten() {
                for_each_in_scope(statement, &mut |node| {
                    if let Node::StmtIf(inner) = node
                        && let Some(Node::ExprBinaryBooleanOr(boolean_or)) = &inner.cond
                        && let Some(Node::ExprBooleanNot(not)) = &boolean_or.left
                        && let Some(check) = not.expr.as_ref().and_then(type_check)
                        && by_value.contains(&check.1)
                        && checks.contains(&check)
                    {
                        narrowed.insert(std::ptr::from_ref(&inner.attributes) as usize);
                    }
                });
            }
        });
        true
    });
    narrowed
}

/// Collects the `is_*($var)` checks of a `&&` chain.
fn and_type_checks<'a>(expr: &Node<'a>, checks: &mut Vec<(&'static str, &'a str)>) {
    match expr {
        Node::ExprBrackets(brackets) => {
            if let Some(inner) = &brackets.expr {
                and_type_checks(inner, checks);
            }
        }
        Node::ExprBinaryBooleanAnd(boolean_and) => {
            for operand in [&boolean_and.left, &boolean_and.right].into_iter().flatten() {
                and_type_checks(operand, checks);
            }
        }
        _ => checks.extend(type_check(expr)),
    }
}

/// The type check function, aliases folded, and the variable of an `is_*($var)` call.
fn type_check<'a>(expr: &Node<'a>) -> Option<(&'static str, &'a str)> {
    let Node::ExprFunctionCall(call) = expr else {
        return None;
    };
    let function = match text(single_name_part(call.function.as_ref())?.value)
        .to_lowercase()
        .as_str()
    {
        "is_int" | "is_integer" | "is_long" => "is_int",
        "is_float" | "is_double" => "is_float",
        "is_bool" => "is_bool",
        "is_array" => "is_array",
        "is_string" => "is_string",
        "is_resource" => "is_resource",
        "is_null" => "is_null",
        _ => return None,
    };
    let [Node::Argument(argument)] = call.args.as_deref().unwrap_or_default() else {
        return None;
    };
    if argument.variadic_tkn.is_some() || argument.ampersand_tkn.is_some() || argument.name.is_some() {
        return None;
    }
    Some((function, variable_name(argument.expr.as_ref())?))
}

fn variable_name<'a>(expr: Option<&Node<'a>>) -> Option<&'a str> {
    match expr {
        Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()),
        _ => None,
    }
}

/// Visits the nodes of the same function scope, stopping at nested functions
/// and classes, which are visited themselves but not entered.
fn for_each_in_scope<'t, 'a>(node: &'t Node<'a>, visit: &mut dyn FnMut(&'t Node<'a>)) {
    inspect(node, &mut |node| {
        visit(node);
        !matches!(
            node,
            Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtClass(_) | Node::StmtFunction(_)
        )
    });
}

/// Whether an expression is `!random_int($min, $max)` with int literal bounds
/// that leave out 0.
fn negated_nonzero_random_int(expr: &Node<'_>) -> bool {
    let Node::ExprBooleanNot(not) = expr else {
        return false;
    };
    let Some(Node::ExprFunctionCall(call)) = &not.expr else {
        return false;
    };
    if !single_name_part(call.function.as_ref()).is_some_and(|part| text(part.value).eq_ignore_ascii_case("random_int"))
    {
        return false;
    }
    let bounds: Vec<i64> = call
        .args
        .iter()
        .flatten()
        .filter_map(|argument| match argument {
            Node::Argument(argument)
                if argument.variadic_tkn.is_none() && argument.ampersand_tkn.is_none() && argument.name.is_none() =>
            {
                let value = literalvalue::from_expr(argument.expr.as_ref()?)?;
                value.key.strip_prefix("i:")?.parse().ok()
            }
            _ => None,
        })
        .collect();
    let [min, max] = bounds[..] else {
        return false;
    };
    call.args.as_deref().unwrap_or_default().len() == 2 && min <= max && (min > 0 || max < 0)
}

/// Whether an expression reads a property, a static property or an array item.
fn reads_fetch(expr: &Node<'_>) -> bool {
    let mut found = false;
    inspect(expr, &mut |node| {
        if matches!(
            node,
            Node::ExprPropertyFetch(_)
                | Node::ExprNullsafePropertyFetch(_)
                | Node::ExprStaticPropertyFetch(_)
                | Node::ExprArrayDimFetch(_)
        ) {
            found = true;
        }
        !found
    });
    found
}

#[cfg(test)]
mod tests {
    use super::ReduceAlwaysFalseIfOr;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&ReduceAlwaysFalseIfOr, source, expected);
    }

    #[test]
    fn drops_a_never_holding_type_check() {
        check(
            "<?php\nfunction run(int $number)\n{\n    if (! is_int($number) || $number > 50) {\n        return 'yes';\n    }\n\n    return 'no';\n}",
            "<?php\nfunction run(int $number)\n{\n    if ($number > 50) {\n        return 'yes';\n    }\n\n    return 'no';\n}",
        );
    }

    #[test]
    fn drops_a_false_literal_and_a_different_literal_comparison() {
        check(
            "<?php\nif (false || $a) {\n}\nif (1 === 2 || $b) {\n}",
            "<?php\nif ($a) {\n}\nif ($b) {\n}",
        );
    }

    #[test]
    fn drops_a_null_comparison_of_a_typed_parameter() {
        check(
            "<?php\n/**\n * @param int<2, 36> $base\n */\nfunction run(int $base, int $number)\n{\n    if ($base === null || $number > 50) {\n        return 'yes';\n    }\n}",
            "<?php\n/**\n * @param int<2, 36> $base\n */\nfunction run(int $base, int $number)\n{\n    if ($number > 50) {\n        return 'yes';\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_null_comparison_of_a_nullable_parameter() {
        check(
            "<?php\nfunction run(?int $base, int $number)\n{\n    if ($base === null || $number > 50) {\n        return 'yes';\n    }\n}",
            "<?php\nfunction run(?int $base, int $number)\n{\n    if ($base === null || $number > 50) {\n        return 'yes';\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_check_on_an_untyped_parameter() {
        check(
            "<?php\nfunction run($number)\n{\n    if (! is_int($number) || $number > 50) {\n        return 'yes';\n    }\n}",
            "<?php\nfunction run($number)\n{\n    if (! is_int($number) || $number > 50) {\n        return 'yes';\n    }\n}",
        );
    }

    #[test]
    fn drops_a_negated_call_returning_an_object() {
        check(
            "<?php\nclass SomeClass\n{\n    public function run($number)\n    {\n        if (! $this->get() || $number > 50) {\n        }\n    }\n\n    private function get(): \\DateTime\n    {\n        return new \\DateTime();\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function run($number)\n    {\n        if ($number > 50) {\n        }\n    }\n\n    private function get(): \\DateTime\n    {\n        return new \\DateTime();\n    }\n}",
        );
    }

    #[test]
    fn drops_a_negated_random_int_that_never_returns_zero() {
        check(
            "<?php\nfunction run(int $number)\n{\n    if (! random_int(1, 10) || $number > 50) {\n        return 'yes';\n    }\n\n    if (!\\random_int(-10, -1) || $number > 50) {\n    }\n}",
            "<?php\nfunction run(int $number)\n{\n    if ($number > 50) {\n        return 'yes';\n    }\n\n    if ($number > 50) {\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_negated_random_int_that_may_return_zero() {
        let sources = [
            "<?php\nfunction run(int $number, int $max)\n{\n    if (! random_int(0, 10) || $number > 50) {\n    }\n}",
            "<?php\nfunction run(int $number, int $max)\n{\n    if (! random_int(1, $max) || $number > 50) {\n    }\n}",
            "<?php\nfunction run(int $number, int $max)\n{\n    if (! random_int(-1, 1) || $number > 50) {\n    }\n}",
            "<?php\nfunction run(int $number, int $max)\n{\n    if (! random_int(10, 1) || $number > 50) {\n    }\n}",
        ];
        for source in sources {
            check(source, source);
        }
    }

    #[test]
    fn reduces_an_object_check_a_closure_inherits() {
        check(
            "<?php\nfunction run($options)\n{\n    $body = $options['body'];\n    if (is_object($body)) {\n        $read = function () use ($body) {\n            if (!is_object($body) || $body === 1) {\n            }\n        };\n    }\n}",
            "<?php\nfunction run($options)\n{\n    $body = $options['body'];\n    if (is_object($body)) {\n        $read = function () use ($body) {\n            if ($body === 1) {\n            }\n        };\n    }\n}",
        );
    }

    #[test]
    fn keeps_an_operand_reading_a_property() {
        check(
            "<?php\nfunction run(int $number, $object)\n{\n    if (! is_int($object->value) || $number > 50) {\n    }\n}",
            "<?php\nfunction run(int $number, $object)\n{\n    if (! is_int($object->value) || $number > 50) {\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_left_operand_that_may_hold() {
        check(
            "<?php\nfunction run(int $number)\n{\n    if (is_int($number) || $number > 50) {\n    }\n}",
            "<?php\nfunction run(int $number)\n{\n    if (is_int($number) || $number > 50) {\n    }\n}",
        );
    }

    #[test]
    fn drops_a_check_narrowed_into_a_closure_use() {
        check(
            "<?php\nfunction run(array $options)\n{\n    $body = $options['body'] ?? '';\n    if (\\is_resource($body) && false !== $offset = ftell($body)) {\n        $read = static function (int $size) use ($body): string {\n            if (!\\is_resource($body) || false === $chunk = @fread($body, $size)) {\n                throw new \\RuntimeException('Cannot read.');\n            }\n\n            return $chunk;\n        };\n    }\n}",
            "<?php\nfunction run(array $options)\n{\n    $body = $options['body'] ?? '';\n    if (\\is_resource($body) && false !== $offset = ftell($body)) {\n        $read = static function (int $size) use ($body): string {\n            if (false === $chunk = @fread($body, $size)) {\n                throw new \\RuntimeException('Cannot read.');\n            }\n\n            return $chunk;\n        };\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_closure_check_without_the_narrowing() {
        let sources = [
            // taken by reference
            "<?php\nfunction run($options)\n{\n    $body = $options['body'];\n    if (is_resource($body)) {\n        $read = function () use (&$body) {\n            if (!is_resource($body) || $body === 1) {\n            }\n        };\n    }\n}",
            // rebound in the closure
            "<?php\nfunction run($options)\n{\n    $body = $options['body'];\n    if (is_resource($body)) {\n        $read = function () use ($body) {\n            $body = null;\n            if (!is_resource($body) || $body === 1) {\n            }\n        };\n    }\n}",
            // rebound in the if body
            "<?php\nfunction run($options)\n{\n    $body = $options['body'];\n    if (is_resource($body)) {\n        $body = null;\n        $read = function () use ($body) {\n            if (!is_resource($body) || $body === 1) {\n            }\n        };\n    }\n}",
            // checked in an `||`, or in the else branch
            "<?php\nfunction run($options, $a)\n{\n    $body = $options['body'];\n    if (is_resource($body) || $a) {\n        $read = function () use ($body) {\n            if (!is_resource($body) || $body === 1) {\n            }\n        };\n    } else {\n        $read = function () use ($body) {\n            if (!is_resource($body) || $body === 1) {\n            }\n        };\n    }\n}",
            // another check, or not used
            "<?php\nfunction run($options)\n{\n    $body = $options['body'];\n    if (is_resource($body)) {\n        $read = function () use ($body) {\n            if (!is_string($body) || $body === 1) {\n            }\n        };\n        $write = function () {\n            if (!is_resource($body) || $body === 1) {\n            }\n        };\n    }\n}",
        ];
        for source in sources {
            check(source, source);
        }
    }
}
