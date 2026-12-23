//! Unwraps an `if` whose condition always holds, and drops an always-true
//! left operand of an if condition's `&&`. A condition counts only when its
//! syntax and the native types of its operands prove the value: true/false
//! literals, `===` between literals, a type check such as is_int() on a typed
//! parameter that nothing retypes, or `$var === literal` right after the
//! statement `$var = literal;`. An `if` with an elseif or else, one inside a
//! trait and any rewrite that would drop a comment are left alone.

use std::collections::HashSet;

use php_parser::ast::{Node, StmtIf};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::alwaysbool::{self, Value};
use rustor_base::rule::internal::funccall::adopt_leading_trivia;
use rustor_base::rule::internal::ifunwrap::{self, Branch};
use rustor_base::rule::internal::nativetype::{LazyResolver, Resolver};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{comment_text, inspect, inspect_mut, token_comments};
use rustor_base::rule::internal::sideeffect::pure;

/// Removes if conditions that always hold.
pub struct RemoveAlwaysTrueIfCondition;

impl Rule for RemoveAlwaysTrueIfCondition {
    fn name(&self) -> &'static str {
        "remove-always-true-if-condition"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let in_trait = trait_ifs(root);

        let mut changed = false;
        let mut reduced = HashSet::new();
        {
            let resolver = LazyResolver::cached(root, context);
            inspect(root, &mut |node| {
                if let Node::StmtIf(if_node) = node
                    && !in_trait.contains(&address(if_node))
                    && has_true_left_operand(&resolver, if_node)
                {
                    reduced.insert(address(if_node));
                }
                true
            });
        }
        if !reduced.is_empty() {
            changed = true;
            inspect_mut(root, &mut |node| {
                if let Node::StmtIf(if_node) = node
                    && reduced.contains(&address(if_node))
                    && let Some(Node::ExprBinaryBooleanAnd(boolean_and)) = &mut if_node.cond
                    && let (Some(left), Some(mut right)) = (boolean_and.left.take(), boolean_and.right.take())
                {
                    adopt_leading_trivia(arena, &mut right, &left);
                    if_node.cond = Some(right);
                }
                true
            });
        }

        let mut unwrapped = HashSet::new();
        {
            let resolver = LazyResolver::new(root);
            let just_assigned = just_assigned_ifs(root);
            inspect(root, &mut |node| {
                let Node::StmtIf(if_node) = node else {
                    return true;
                };
                if in_trait.contains(&address(if_node))
                    || if_node.else_if.as_ref().is_some_and(|else_if| !else_if.is_empty())
                    || if_node.r#else.is_some()
                {
                    return true;
                }
                let Some(cond) = &if_node.cond else {
                    return true;
                };
                if (alwaysbool::evaluate(&resolver, cond) == Value::True || just_assigned.contains(&address(if_node)))
                    && pure(Some(cond))
                {
                    unwrapped.insert(address(if_node));
                }
                true
            });
        }
        if unwrapped.is_empty() {
            return changed;
        }
        ifunwrap::rewrite(arena, root, &mut |if_node| {
            if unwrapped.contains(&address(if_node)) {
                Branch::Body
            } else {
                Branch::Keep
            }
        });
        true
    }
}

fn address(if_node: &StmtIf<'_>) -> usize {
    std::ptr::from_ref(&if_node.attributes) as usize
}

/// Whether an `if (alwaysTrue && $rest)` may become `if ($rest)`.
fn has_true_left_operand(resolver: &Resolver<'_, '_>, if_node: &StmtIf<'_>) -> bool {
    let Some(Node::ExprBinaryBooleanAnd(boolean_and)) = &if_node.cond else {
        return false;
    };
    let (Some(left), Some(_)) = (&boolean_and.left, &boolean_and.right) else {
        return false;
    };
    alwaysbool::evaluate(resolver, left) == Value::True
        && pure(Some(left))
        && comment_text(left).is_empty()
        && token_comments(boolean_and.op_tkn).is_empty()
}

/// Every `if ($var === literal)` whose previous statement is `$var = literal;`
/// with the same literal, so nothing can change the variable in between.
fn just_assigned_ifs(root: &Node<'_>) -> HashSet<usize> {
    let mut just_assigned = HashSet::new();
    inspect(root, &mut |node| {
        let statements = statement_list(node);
        for pair in statements.windows(2) {
            let (Node::StmtExpression(expression), Node::StmtIf(if_node)) = (&pair[0], &pair[1]) else {
                continue;
            };
            let Some(Node::ExprBinaryIdentical(identical)) = &if_node.cond else {
                continue;
            };
            let Some(Node::ExprAssign(assign)) = &expression.expr else {
                continue;
            };
            let Some(Node::ExprVariable(variable)) = &assign.var else {
                continue;
            };
            let name = identifier_name(variable.name.as_ref());
            let compared = if same_variable(name, identical.left.as_ref()) {
                identical.right.as_ref()
            } else if same_variable(name, identical.right.as_ref()) {
                identical.left.as_ref()
            } else {
                continue;
            };
            if alwaysbool::identical(assign.expr.as_ref(), compared) == Value::True {
                just_assigned.insert(address(if_node));
            }
        }
        true
    });
    just_assigned
}

/// Whether an expression is the plain variable of the given name.
fn same_variable(name: Option<&str>, expr: Option<&Node<'_>>) -> bool {
    let Some(Node::ExprVariable(other)) = expr else {
        return false;
    };
    name.is_some() && identifier_name(other.name.as_ref()) == name
}

/// The statement list a node holds: a file, a namespace, a block, a case, a
/// class, a function or closure body.
fn statement_list<'t, 'a>(node: &'t Node<'a>) -> &'t [Node<'a>] {
    let statements = match node {
        Node::Root(n) => &n.stmts,
        Node::StmtCase(n) => &n.stmts,
        Node::StmtCatch(n) => &n.stmts,
        Node::StmtClass(n) => &n.stmts,
        Node::StmtDefault(n) => &n.stmts,
        Node::StmtFinally(n) => &n.stmts,
        Node::StmtFunction(n) => &n.stmts,
        Node::StmtEnum(n) => &n.stmts,
        Node::StmtInterface(n) => &n.stmts,
        Node::StmtNamespace(n) => &n.stmts,
        Node::StmtStmtList(n) => &n.stmts,
        Node::StmtTrait(n) => &n.stmts,
        Node::StmtTry(n) => &n.stmts,
        Node::ExprClosure(n) => &n.stmts,
        _ => return &[],
    };
    statements.as_deref().unwrap_or_default()
}

/// Every `if` inside a trait, where Rector leaves conditions alone.
fn trait_ifs(root: &Node<'_>) -> HashSet<usize> {
    let mut in_trait = HashSet::new();
    inspect(root, &mut |node| {
        if !matches!(node, Node::StmtTrait(_)) {
            return true;
        }
        inspect(node, &mut |inner| {
            if let Node::StmtIf(if_node) = inner {
                in_trait.insert(address(if_node));
            }
            true
        });
        false
    });
    in_trait
}

#[cfg(test)]
mod tests {
    use super::RemoveAlwaysTrueIfCondition;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveAlwaysTrueIfCondition, source, expected);
    }

    #[test]
    fn unwraps_an_if_comparing_two_literals() {
        check(
            "<?php\nclass SomeClass\n{\n    public function go()\n    {\n        if (true === true) {\n            echo 'test';\n            echo 'test 2';\n        }\n\n        return 'hello';\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function go()\n    {\n        echo 'test';\n        echo 'test 2';\n        return 'hello';\n    }\n}",
        );
    }

    #[test]
    fn removes_an_empty_always_true_if() {
        check(
            "<?php\nfunction run()\n{\n    if (1 === 1) {\n    }\n    return 'hello';\n}",
            "<?php\nfunction run()\n{\n    return 'hello';\n}",
        );
    }

    #[test]
    fn drops_a_not_null_comparison_of_a_typed_parameter_in_a_boolean_and() {
        check(
            "<?php\n/**\n * @param string[] $items\n */\nfunction run(array $items, int $number)\n{\n    if ($items !== null && $number > 50) {\n        return 'yes';\n    }\n}",
            "<?php\n/**\n * @param string[] $items\n */\nfunction run(array $items, int $number)\n{\n    if ($number > 50) {\n        return 'yes';\n    }\n}",
        );
    }

    #[test]
    fn unwraps_a_type_check_on_a_typed_parameter() {
        check(
            "<?php\nfunction run(array $items)\n{\n    if (is_array($items)) {\n        return $items;\n    }\n}",
            "<?php\nfunction run(array $items)\n{\n    return $items;\n}",
        );
    }

    #[test]
    fn drops_an_always_true_left_operand_of() {
        check(
            "<?php\nfunction run(int $number)\n{\n    if (is_int($number) && $number > 5) {\n        return 1;\n    }\n}",
            "<?php\nfunction run(int $number)\n{\n    if ($number > 5) {\n        return 1;\n    }\n}",
        );
    }

    #[test]
    fn drops_an_is_object_check_on_a_class_typed_parameter() {
        check(
            "<?php\nfunction run(\\stdClass $object)\n{\n    if (is_object($object) && method_exists($object, 'run')) {\n        return 1;\n    }\n}",
            "<?php\nfunction run(\\stdClass $object)\n{\n    if (method_exists($object, 'run')) {\n        return 1;\n    }\n}",
        );
    }

    #[test]
    fn keeps_an_is_object_check_on_a_nullable_class_typed_parameter() {
        check(
            "<?php\nfunction run(?\\stdClass $object)\n{\n    if (is_object($object) && method_exists($object, 'run')) {\n        return 1;\n    }\n}",
            "<?php\nfunction run(?\\stdClass $object)\n{\n    if (is_object($object) && method_exists($object, 'run')) {\n        return 1;\n    }\n}",
        );
    }

    #[test]
    fn unwraps_a_comparison_with_the_literal_the_previous_statement_assigned() {
        check(
            "<?php\nfunction run()\n{\n    $count = 1;\n    if (1 === $count) {\n        return 'one';\n    }\n}",
            "<?php\nfunction run()\n{\n    $count = 1;\n    return 'one';\n}",
        );
    }

    #[test]
    fn keeps_a_comparison_with_an_assigned_literal_when_a_statement_runs_in_between() {
        check(
            "<?php\nfunction run()\n{\n    $count = 1;\n    change($count);\n    if ($count === 1) {\n        return 'one';\n    }\n}",
            "<?php\nfunction run()\n{\n    $count = 1;\n    change($count);\n    if ($count === 1) {\n        return 'one';\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_comparison_with_another_literal_than_the_one_assigned() {
        check(
            "<?php\nfunction run()\n{\n    $count = 1;\n    if ($count === 2) {\n        return 'two';\n    }\n}",
            "<?php\nfunction run()\n{\n    $count = 1;\n    if ($count === 2) {\n        return 'two';\n    }\n}",
        );
    }

    #[test]
    fn keeps_an_if_with_an_else() {
        check(
            "<?php\nif (true) {\n    echo 1;\n} else {\n    echo 2;\n}",
            "<?php\nif (true) {\n    echo 1;\n} else {\n    echo 2;\n}",
        );
    }

    #[test]
    fn keeps_a_condition_on_an_untyped_parameter() {
        check(
            "<?php\nfunction run($items)\n{\n    if (is_array($items)) {\n        return $items;\n    }\n}",
            "<?php\nfunction run($items)\n{\n    if (is_array($items)) {\n        return $items;\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_runtime_state_check() {
        check(
            "<?php\nif (class_exists('Foo')) {\n    echo 1;\n}",
            "<?php\nif (class_exists('Foo')) {\n    echo 1;\n}",
        );
    }

    #[test]
    fn keeps_a_version_constant_check() {
        let source = "<?php\nif (Symfony\\Component\\HttpKernel\\Kernel::VERSION_ID >= 70300) {\n    $configuration['property_info'] = ['with_constructor_extractor' => true];\n}\nif (Kernel::MAJOR_VERSION >= 6 && $isCli) {\n    echo 1;\n}\nif (PHP_VERSION_ID >= 80100) {\n    echo 2;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_if_inside_a_trait() {
        check(
            "<?php\ntrait SomeTrait\n{\n    public function run()\n    {\n        if (true) {\n            echo 1;\n        }\n    }\n}",
            "<?php\ntrait SomeTrait\n{\n    public function run()\n    {\n        if (true) {\n            echo 1;\n        }\n    }\n}",
        );
    }
}
