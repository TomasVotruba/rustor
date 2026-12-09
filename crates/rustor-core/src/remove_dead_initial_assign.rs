//! Removes an assignment of a side-effect-free literal to a plain `$var` when
//! a later statement in the same block unconditionally overwrites it before
//! any read. A superglobal or a variable taken by reference is left alone.

use std::collections::HashSet;

use php_parser::ast::{Node, Vec};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{identifier_name, is_boolean_constant, is_superglobal, text};
use rustor_base::rule::internal::nodewalk::{comment_text, inspect, inspect_mut};

/// Removes a literal assignment overwritten before it is ever read.
#[derive(Default)]
pub struct RemoveDeadInitialAssign;

impl RemoveDeadInitialAssign {
    pub fn new() -> Self {
        RemoveDeadInitialAssign
    }
}

impl Rule for RemoveDeadInitialAssign {
    fn name(&self) -> &'static str {
        "remove-dead-initial-assign"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let referenced = referenced_variables(root);
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let statements = match node {
                Node::Root(node) => &mut node.stmts,
                Node::StmtStmtList(node) => &mut node.stmts,
                Node::StmtFunction(node) => &mut node.stmts,
                Node::ExprClosure(node) => &mut node.stmts,
                Node::StmtNamespace(node) => &mut node.stmts,
                Node::StmtCase(node) => &mut node.stmts,
                Node::StmtDefault(node) => &mut node.stmts,
                _ => return true,
            };
            let Some(statements) = statements else {
                return true;
            };
            let dropped: std::vec::Vec<bool> = (0..statements.len())
                .map(|index| {
                    literal_store_target(&statements[index]).is_some_and(|name| {
                        !referenced.contains(name)
                            && comment_text(&statements[index]).is_empty()
                            && overwritten_before_read(statements, index, name)
                    })
                })
                .collect();
            if dropped.contains(&true) {
                let all = std::mem::replace(statements, Vec::new_in(arena));
                statements.extend(
                    all.into_iter()
                        .zip(dropped)
                        .filter(|(_, drop)| !drop)
                        .map(|(kept, _)| kept),
                );
                changed = true;
            }
            true
        });
        changed
    }
}

/// The variable names captured by reference in a closure `use` or bound by a
/// reference assignment; a closure can read such a variable any time later.
fn referenced_variables<'a>(root: &Node<'a>) -> HashSet<&'a str> {
    let mut names = HashSet::new();
    inspect(root, &mut |node| {
        match node {
            Node::ExprClosureUse(closure_use) if closure_use.ampersand_tkn.is_some() => {
                names.extend(closure_use.var.as_ref().and_then(variable_name));
            }
            Node::ExprAssignReference(assign) => {
                names.extend(assign.var.as_ref().and_then(variable_name));
                names.extend(assign.expr.as_ref().and_then(variable_name));
            }
            _ => {}
        }
        true
    });
    names
}

/// Whether the variable stored at index is reassigned by a later plain `=`
/// statement of the same block before any statement - the overwriting
/// right-hand side included - reads it.
fn overwritten_before_read(statements: &[Node<'_>], index: usize, variable_name: &str) -> bool {
    for statement in &statements[index + 1..] {
        if let Some((target, expr)) = plain_store(statement)
            && target == variable_name
        {
            return !expr.is_some_and(|expr| contains_variable(expr, variable_name));
        }
        if contains_variable(statement, variable_name) {
            return false;
        }
    }
    false
}

/// The variable name of a `$var = <literal>` statement. A superglobal is
/// global state a call in between can read, so its store is never dead.
fn literal_store_target<'a>(statement: &Node<'a>) -> Option<&'a str> {
    let (target, expr) = plain_store(statement)?;
    (expr.is_some_and(is_literal) && !is_superglobal(target)).then_some(target)
}

/// The variable name and assigned expression of a plain `$var = <expr>`
/// statement; any other target or a compound assignment gives none.
fn plain_store<'t, 'a>(statement: &'t Node<'a>) -> Option<(&'a str, Option<&'t Node<'a>>)> {
    let Node::StmtExpression(expression_statement) = statement else {
        return None;
    };
    let Some(Node::ExprAssign(assign)) = &expression_statement.expr else {
        return None;
    };
    Some((variable_name(assign.var.as_ref()?)?, assign.expr.as_ref()))
}

/// Whether an expression is null, a boolean, a number, a string or an empty
/// array.
fn is_literal(expr: &Node<'_>) -> bool {
    match expr {
        Node::ScalarLnumber(_) | Node::ScalarDnumber(_) | Node::ScalarString(_) => true,
        Node::ExprConstFetch(fetch) => is_null_constant(expr) || is_boolean_constant(fetch),
        Node::ExprArray(array) => array.items.as_ref().is_none_or(|items| items.is_empty()),
        _ => false,
    }
}

fn is_null_constant(node: &Node<'_>) -> bool {
    let Node::ExprConstFetch(fetch) = node else {
        return false;
    };
    let Some(Node::Name(name)) = &fetch.r#const else {
        return false;
    };
    matches!(name.parts.as_deref(), Some([Node::NamePart(part)]) if matches!(text(part.value), "null" | "NULL"))
}

/// The name a variable is written with, `$` included; none for a
/// variable-variable.
fn variable_name<'a>(node: &Node<'a>) -> Option<&'a str> {
    let Node::ExprVariable(variable) = node else {
        return None;
    };
    identifier_name(variable.name.as_ref())
}

/// Whether a subtree mentions the variable, nested scopes included.
fn contains_variable(node: &Node<'_>, name: &str) -> bool {
    let mut found = false;
    inspect(node, &mut |child| {
        if variable_name(child) == Some(name) {
            found = true;
        }
        !found
    });
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveDeadInitialAssign::new(), source, expected);
    }

    #[test]
    fn drops_a_null_store_overwritten_before_use() {
        check(
            "<?php\nfunction run($query)\n{\n    $result = null;\n    $result = $query->getResult();\n    return $result;\n}",
            "<?php\nfunction run($query)\n{\n    $result = $query->getResult();\n    return $result;\n}",
        );
    }

    #[test]
    fn drops_a_null_store_with_statements_in_between_that_never_read_it() {
        check(
            "<?php\nfunction run($query)\n{\n    $result = null;\n    $query->prepare();\n    $result = $query->getResult();\n    return $result;\n}",
            "<?php\nfunction run($query)\n{\n    $query->prepare();\n    $result = $query->getResult();\n    return $result;\n}",
        );
    }

    #[test]
    fn drops_an_empty_array_store_overwritten_before_use() {
        check(
            "<?php\nfunction run($query)\n{\n    $rows = [];\n    $rows = $query->all();\n    return $rows;\n}",
            "<?php\nfunction run($query)\n{\n    $rows = $query->all();\n    return $rows;\n}",
        );
    }

    #[test]
    fn drops_a_scalar_store_overwritten_before_use() {
        check(
            "<?php\nfunction run($query)\n{\n    $count = 0;\n    $count = $query->count();\n    return $count;\n}",
            "<?php\nfunction run($query)\n{\n    $count = $query->count();\n    return $count;\n}",
        );
    }

    #[test]
    fn drops_a_dead_store_inside_a_class_method() {
        check(
            "<?php\nclass SomeClass\n{\n    public function run($query)\n    {\n        $result = null;\n        $result = $query->getResult();\n        return $result;\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function run($query)\n    {\n        $result = $query->getResult();\n        return $result;\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_store_that_is_read_before_the_overwrite() {
        let source = "<?php\nfunction run($query)\n{\n    $result = null;\n    log($result);\n    $result = $query->getResult();\n    return $result;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_store_when_the_overwrite_reads_the_old_value() {
        let source = "<?php\nfunction run()\n{\n    $sum = 0;\n    $sum = $sum + 1;\n    return $sum;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_store_when_the_overwrite_is_a_compound_assignment() {
        let source = "<?php\nfunction run()\n{\n    $text = '';\n    $text .= 'a';\n    return $text;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_store_overwritten_only_inside_a_conditional() {
        let source = "<?php\nfunction run($ok)\n{\n    $result = null;\n    if ($ok) {\n        $result = 1;\n    }\n    return $result;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_store_that_is_never_overwritten() {
        let source = "<?php\nfunction run()\n{\n    $result = null;\n    return $result;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_store_whose_value_is_a_call() {
        let source = "<?php\nfunction run($query)\n{\n    $result = $query->first();\n    $result = $query->getResult();\n    return $result;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_superglobal_store_a_call_in_between_can_read() {
        let source = "<?php\nclass UserTest\n{\n    public function testCookieLogin(): void\n    {\n        $_SERVER['REMOTE_ADDR'] = '127.0.0.1';\n        $_SESSION = [];\n        Craft::$app->set('session', new WebSession());\n        $this->user->generateToken();\n        $_SESSION = [];\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_globals_store_a_call_in_between_can_read() {
        let source = "<?php\nfunction run($app)\n{\n    $GLOBALS = [];\n    $app->boot();\n    $GLOBALS = [];\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_store_that_carries_a_comment() {
        let source = "<?php\nfunction run($query)\n{\n    // will be filled below\n    $result = null;\n    $result = $query->getResult();\n    return $result;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_array_dim_store() {
        let source = "<?php\nfunction run()\n{\n    $data['a'] = null;\n    $data['a'] = 1;\n    return $data;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_store_captured_by_reference_in_a_later_closure() {
        let source = "<?php\nfunction run()\n{\n    $result = null;\n    $fn = function () use (&$result) {};\n    $result = 1;\n    return $result;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_store_captured_by_reference_in_an_earlier_closure() {
        let source = "<?php\nfunction run($field)\n{\n    $shouldTrim = false;\n    $field->trim(static function () use (&$shouldTrim): bool {\n        return $shouldTrim;\n    });\n    $shouldTrim = true;\n    expect($field->getState())->toBe('value');\n    $shouldTrim = false;\n    expect($field->getState())->toBe('value');\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_store_bound_by_reference_assignment() {
        let source = "<?php\nfunction run($app)\n{\n    $result = null;\n    $app->bind = &$result;\n    $result = 1;\n    $app->boot();\n    $result = 2;\n}";
        check(source, source);
    }
}
