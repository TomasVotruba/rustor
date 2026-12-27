//! Drops an assignment right before an `if`/`else` where, in both branches, the
//! first statement mentioning the variable overwrites it. The assigned value
//! must be free of side effects, the condition and the overrides must not read
//! the variable, and the variable must not be global, static or bound by
//! reference anywhere in the file. Only function bodies are touched.

use std::collections::HashSet;

use php_parser::ast::{Arena, Node, StmtIf, Vec};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{identifier_name, node_id};
use rustor_base::rule::internal::nodewalk::{
    comment_text, inspect, inspect_mut, remove_statements, rewrite_statements,
};
use rustor_base::rule::internal::sideeffect;
use rustor_base::rule::internal::variablescope::{count_variable, has_hidden_access};

/// Removes an assignment both branches of the next if/else override.
#[derive(Default)]
pub struct RemoveOverriddenAssignBeforeIfElse;

impl RemoveOverriddenAssignBeforeIfElse {
    pub fn new() -> Self {
        RemoveOverriddenAssignBeforeIfElse
    }
}

impl Rule for RemoveOverriddenAssignBeforeIfElse {
    fn name(&self) -> &'static str {
        "remove-overridden-assign-before-if-else"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["else"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let bound = bound_names(root);
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if !matches!(
                node,
                Node::StmtFunction(_) | Node::StmtClassMethod(_) | Node::ExprClosure(_)
            ) {
                return true;
            }
            rewrite_statements(node, &mut |statements| {
                changed |= remove_overridden(arena, statements, &bound);
            });
            false
        });
        changed
    }
}

fn remove_overridden<'a>(arena: &'a Arena, statements: &mut Vec<'a, Node<'a>>, bound: &HashSet<String>) -> bool {
    let dead: HashSet<usize> = statements
        .windows(2)
        .filter(|pair| matches!(&pair[1], Node::StmtIf(if_node) if is_overridden(&pair[0], if_node, &pair[1], bound)))
        .map(|pair| node_id(&pair[0]))
        .collect();
    if dead.is_empty() {
        return false;
    }
    remove_statements(arena, statements, &mut |statement| dead.contains(&node_id(statement)));
    true
}

/// Whether a statement only assigns a value the next if/else overwrites in
/// both branches before reading it.
fn is_overridden(statement: &Node<'_>, if_node: &StmtIf<'_>, if_statement: &Node<'_>, bound: &HashSet<String>) -> bool {
    let Some(name) = assigned_name(statement) else {
        return false;
    };
    if bound.contains(name) || name.starts_with("$_") || name == "$GLOBALS" || name == "$this" {
        return false;
    }
    if !comment_text(statement).is_empty() {
        return false;
    }
    let Some(Node::StmtElse(else_node)) = &if_node.r#else else {
        return false;
    };
    if if_node.else_if.as_ref().is_some_and(|else_ifs| !else_ifs.is_empty()) {
        return false;
    }
    if if_node
        .cond
        .as_ref()
        .is_some_and(|cond| count_variable(cond, name) != 0)
    {
        return false;
    }
    if has_hidden_access(if_statement) {
        return false;
    }
    overrides_first(if_node.stmt.as_ref(), name) && overrides_first(else_node.stmt.as_ref(), name)
}

/// The variable a `$name = <pure expr>;` statement writes.
fn assigned_name<'a>(statement: &Node<'a>) -> Option<&'a str> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let Some(Node::ExprAssign(assign)) = &expression.expr else {
        return None;
    };
    if !sideeffect::pure(assign.expr.as_ref()) {
        return None;
    }
    let Some(Node::ExprVariable(variable)) = &assign.var else {
        return None;
    };
    identifier_name(variable.name.as_ref())
}

/// Whether the first statement of a branch that mentions the variable is a plain assignment to it that does not
/// read it.
fn overrides_first(branch: Option<&Node<'_>>, name: &str) -> bool {
    let Some(Node::StmtStmtList(body)) = branch else {
        return false;
    };
    let Some(first) = body
        .stmts
        .iter()
        .flatten()
        .find(|statement| count_variable(statement, name) != 0)
    else {
        return false;
    };
    let Node::StmtExpression(expression) = first else {
        return false;
    };
    let Some(Node::ExprAssign(assign)) = &expression.expr else {
        return false;
    };
    let Some(Node::ExprVariable(variable)) = &assign.var else {
        return false;
    };
    identifier_name(variable.name.as_ref()) == Some(name)
        && assign.expr.as_ref().is_none_or(|expr| count_variable(expr, name) == 0)
}

/// The variables declared global or static, or bound by reference, anywhere
/// in the file: a write to one is visible elsewhere.
fn bound_names(root: &Node<'_>) -> HashSet<String> {
    let mut bound = HashSet::new();
    inspect(root, &mut |node| {
        match node {
            Node::StmtGlobal(_) | Node::StmtStatic(_) | Node::ExprAssignReference(_) => {
                mark_all(Some(node), &mut bound)
            }
            Node::ExprClosureUse(closure_use) if closure_use.ampersand_tkn.is_some() => {
                mark_all(Some(node), &mut bound)
            }
            Node::Parameter(parameter) if parameter.ampersand_tkn.is_some() => {
                mark_all(parameter.var.as_ref(), &mut bound)
            }
            Node::StmtForeach(foreach) if foreach.ampersand_tkn.is_some() => mark_all(foreach.var.as_ref(), &mut bound),
            Node::ExprArrayItem(item) if item.ampersand_tkn.is_some() => mark_all(item.val.as_ref(), &mut bound),
            _ => {}
        }
        true
    });
    bound
}

fn mark_all(node: Option<&Node<'_>>, bound: &mut HashSet<String>) {
    if let Some(node) = node {
        inspect(node, &mut |child| {
            if let Node::ExprVariable(variable) = child
                && let Some(name) = identifier_name(variable.name.as_ref())
            {
                bound.insert(name.to_string());
            }
            true
        });
    }
}

#[cfg(test)]
mod tests {
    use super::RemoveOverriddenAssignBeforeIfElse;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveOverriddenAssignBeforeIfElse::new(), source, expected);
    }

    #[test]
    fn drops_an_assign_both_branches_override() {
        check(
            "<?php
class SomeClass
{
    public function run(bool $value, int $id): array
    {
        $result = [];
        if ($value) {
            $result = $this->getDefaults();
            $result['enabled'] = 'yes';
        } else {
            $result = ['id' => $id];
        }

        return $result;
    }
}",
            "<?php
class SomeClass
{
    public function run(bool $value, int $id): array
    {
        if ($value) {
            $result = $this->getDefaults();
            $result['enabled'] = 'yes';
        } else {
            $result = ['id' => $id];
        }

        return $result;
    }
}",
        );
    }

    #[test]
    fn drops_an_assign_overridden_after_other_statements_behind_any_condition() {
        check(
            "<?php
function run(bool $value)
{
    $third = [];
    if ($value) {
        echo 'first';
        $third = [1];
    } else {
        $third = [4];
    }
    return $third;
}
function caught(bool $value)
{
    try {
        $result = [];
        if ($value) {
            $result = load();
        } else {
            $result = [2];
        }
    } catch (Exception $exception) {
        return $result;
    }
    return $result;
}
function impure(bool $value)
{
    $result = [];
    if (check($value)) {
        $result = [1];
    } else {
        $result = [2];
    }
    return $result;
}",
            "<?php
function run(bool $value)
{
    if ($value) {
        echo 'first';
        $third = [1];
    } else {
        $third = [4];
    }
    return $third;
}
function caught(bool $value)
{
    try {
        if ($value) {
            $result = load();
        } else {
            $result = [2];
        }
    } catch (Exception $exception) {
        return $result;
    }
    return $result;
}
function impure(bool $value)
{
    if (check($value)) {
        $result = [1];
    } else {
        $result = [2];
    }
    return $result;
}",
        );
    }

    #[test]
    fn keeps_the_assign_when_a_branch_reads_or_keeps_the_value() {
        let source = "<?php
function run(bool $value)
{
    $result = [1];
    if ($value) {
        $result = array_merge($result, [2]);
    } else {
        $result = [4];
    }
    $other = [];
    if ($value) {
        $other[] = 1;
    } else {
        $other = [4];
    }
    $fourth = [];
    if ($fourth !== []) {
        $fourth = [1];
    } else {
        $fourth = [4];
    }
    return [$result, $other, $fourth];
}";
        check(source, source);
    }

    #[test]
    fn keeps_the_assign_of_a_bound_or_global_scope_variable() {
        let source = "<?php
$result = [];
if ($value) {
    $result = [1];
} else {
    $result = [2];
}
function run(bool $value)
{
    $alias = &$result;
    $result = [];
    if ($value) {
        $result = [1];
    } else {
        $result = [2];
    }
    return $alias;
}
function initial(bool $value)
{
    $result = init();
    if ($value) {
        $result = [1];
    } else {
        $result = [2];
    }
    return $result;
}";
        check(source, source);
    }

    #[test]
    fn keeps_the_assign_when_compact_can_read_it() {
        let source = "<?php
function run(bool $value)
{
    $result = 'x';
    if ($value) {
        $result = compact('result');
    } else {
        $result = [4];
    }
    return $result;
}";
        check(source, source);
    }
}
