//! Drops a `for`, `while` or `do-while` loop with an empty body whose header
//! does nothing observable: a side-effect-free condition, a counter nothing
//! else names climbing to an int literal, or `for` header writes to local
//! variables nothing else reads. A `foreach` goes only when it iterates an
//! array by value into local variables nothing reads after the loop. Never a
//! deliberate endless loop - `while (true)`, `for (;;)`.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Arena, Node, StmtFor, StmtForeach, Vec};
use php_parser::position::Position;
use php_parser::token::TokenId;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::arrayvariable;
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nativetype::{Kind, LazyResolver};
use rustor_base::rule::internal::nodeutil::node_id;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{
    comment_text, inspect, inspect_mut, leading_token, set_leading_trivia, token_text,
};
use rustor_base::rule::internal::sideeffect;

/// Functions reaching the variables of the calling scope by name.
const DYNAMIC_ACCESS_FUNCTIONS: [&str; 4] = ["compact", "extract", "get_defined_vars", "parse_str"];

/// Superglobals outlive the function, so a write to one is never dead.
const SUPERGLOBALS: [&str; 10] = [
    "$GLOBALS",
    "$_SERVER",
    "$_GET",
    "$_POST",
    "$_FILES",
    "$_COOKIE",
    "$_SESSION",
    "$_REQUEST",
    "$_ENV",
    "$this",
];

/// Removes empty loops whose header has no effect.
#[derive(Default)]
pub struct RemoveDeadLoop;

impl RemoveDeadLoop {
    pub fn new() -> Self {
        RemoveDeadLoop
    }
}

/// The loops judged removable apart from their body, by address.
#[derive(Default)]
struct Marks {
    dead_writes: HashSet<usize>,
    dead_foreach_writes: HashSet<usize>,
    dead_counters: HashSet<usize>,
    array_subjects: HashSet<usize>,
}

impl Rule for RemoveDeadLoop {
    fn name(&self) -> &'static str {
        "remove-dead-loop"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["for", "while"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let marks = mark(root, context);
        let arena = context.arena;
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
            if let Some(statements) = statements {
                changed |= trim(arena, statements, &marks);
            }
            true
        });
        changed
    }
}

/// Marks the loops whose written variables are dead in their function, and
/// the foreach subjects proven arrays.
fn mark<'a>(root: &Node<'a>, context: &FileContext<'a>) -> Marks {
    let mut marks = Marks::default();
    inspect(root, &mut |node| {
        if matches!(
            node,
            Node::StmtFunction(_) | Node::StmtClassMethod(_) | Node::ExprClosure(_)
        ) {
            mark_scope(node, &mut marks);
        }
        true
    });
    let array_reads = arrayvariable::defined_reads(root);
    let resolver = LazyResolver::cached(root, context);
    inspect(root, &mut |node| {
        if let Node::StmtForeach(foreach) = node
            && let Some(subject) = &foreach.expr
        {
            let is_array = match subject {
                Node::ExprArray(_) => sideeffect::pure(Some(subject)),
                Node::ExprVariable(_) => {
                    array_reads.contains(&node_id(subject)) || resolver.kind(subject) == Kind::Array
                }
                _ => false,
            };
            if is_array {
                marks.array_subjects.insert(node_id(node));
            }
        }
        true
    });
    marks
}

/// Marks each loop of a function scope whose header writes only variables that
/// appear nowhere else in the scope.
fn mark_scope(scope: &Node<'_>, marks: &mut Marks) {
    let scope_counter = VariableCounter::of(scope);
    if scope_counter.dynamic_access {
        return;
    }
    for loop_node in &scope_counter.loops {
        let Node::StmtFor(for_loop) = loop_node else {
            continue;
        };
        let Some(writes) = header_writes(for_loop) else {
            continue;
        };
        if writes.is_empty() {
            continue;
        }
        let loop_counter = VariableCounter::of(loop_node);
        if writes
            .iter()
            .all(|name| scope_counter.count(name) == loop_counter.count(name))
        {
            marks.dead_writes.insert(node_id(loop_node));
        }
    }
    for loop_node in &scope_counter.condition_loops {
        let Some(name) = counted_variable(loop_node) else {
            continue;
        };
        if scope_counter.referenced.contains(name) {
            continue;
        }
        let loop_counter = VariableCounter::of(loop_node);
        if scope_counter.count(name) == loop_counter.count(name) {
            marks.dead_counters.insert(node_id(loop_node));
        }
    }
    if scope_counter.has_goto {
        return;
    }
    for loop_node in &scope_counter.foreach_loops {
        if let Node::StmtForeach(foreach) = loop_node
            && foreach_writes_dead(loop_node, foreach, &scope_counter)
        {
            marks.dead_foreach_writes.insert(node_id(loop_node));
        }
    }
}

/// Whether a by-value `foreach` writes only plain local variables that nothing
/// binds by reference and nothing names after the loop, apart from the later
/// branches of an `if` the loop is in. A loop nested in another loop is
/// skipped, since an earlier read may run again after it.
fn foreach_writes_dead(
    loop_node: &Node<'_>,
    foreach: &StmtForeach<'_>,
    scope_counter: &VariableCounter<'_, '_>,
) -> bool {
    let Some(position) = &foreach.position else {
        return false;
    };
    if foreach.ampersand_tkn.is_some() {
        return false;
    }
    let loop_address = node_id(loop_node);
    for (enclosing_address, enclosing) in &scope_counter.loop_positions {
        if *enclosing_address != loop_address
            && enclosing.start_pos <= position.start_pos
            && position.end_pos <= enclosing.end_pos
        {
            return false;
        }
    }
    let other_branches: std::vec::Vec<(i32, i32)> = scope_counter
        .branch_tails
        .iter()
        .filter(|(branch, _)| branch.start_pos <= position.start_pos && position.end_pos <= branch.end_pos)
        .map(|(branch, if_end)| (branch.end_pos, *if_end))
        .collect();
    let runs_after = |start: i32| {
        start >= position.end_pos
            && !other_branches
                .iter()
                .any(|&(branch_end, if_end)| branch_end <= start && start < if_end)
    };
    for target in [foreach.key.as_ref(), foreach.var.as_ref()].into_iter().flatten() {
        let Some(name) = plain_local_name(target) else {
            return false;
        };
        if scope_counter.referenced.contains(name) {
            return false;
        }
        if scope_counter
            .positions
            .get(name)
            .is_some_and(|starts| starts.iter().any(|&start| runs_after(start)))
        {
            return false;
        }
    }
    true
}

/// The variable a `while`/`do` condition counts up to an int literal:
/// `++$i < 10`, `$i++ <= 10`, `10 > ++$i`.
fn counted_variable<'a>(loop_node: &Node<'a>) -> Option<&'a str> {
    let condition = match loop_node {
        Node::StmtWhile(node) => node.cond.as_ref(),
        Node::StmtDo(node) => node.cond.as_ref(),
        _ => None,
    }?;
    let (counter, limit) = match condition {
        Node::ExprBinarySmaller(node) => (node.left.as_ref(), node.right.as_ref()),
        Node::ExprBinarySmallerOrEqual(node) => (node.left.as_ref(), node.right.as_ref()),
        Node::ExprBinaryGreater(node) => (node.right.as_ref(), node.left.as_ref()),
        Node::ExprBinaryGreaterOrEqual(node) => (node.right.as_ref(), node.left.as_ref()),
        _ => return None,
    };
    if !matches!(limit, Some(Node::ScalarLnumber(_))) {
        return None;
    }
    let variable = match counter? {
        Node::ExprPreInc(node) => node.var.as_ref(),
        Node::ExprPostInc(node) => node.var.as_ref(),
        _ => return None,
    };
    plain_local_name(variable?)
}

/// The name of a plain, non-superglobal variable.
fn plain_local_name<'a>(node: &Node<'a>) -> Option<&'a str> {
    let Node::ExprVariable(variable) = node else {
        return None;
    };
    let name = identifier_name(variable.name.as_ref())?;
    (!SUPERGLOBALS.contains(&name)).then_some(name)
}

/// Counts every occurrence of each plain variable name in a subtree, records
/// where each occurs and which are bound by reference, and collects its loops.
#[derive(Default)]
struct VariableCounter<'t, 'a> {
    counts: HashMap<String, usize>,
    positions: HashMap<String, std::vec::Vec<i32>>,
    referenced: HashSet<String>,
    loops: std::vec::Vec<&'t Node<'a>>,
    foreach_loops: std::vec::Vec<&'t Node<'a>>,
    condition_loops: std::vec::Vec<&'t Node<'a>>,
    loop_positions: std::vec::Vec<(usize, Position)>,
    /// Each `if` branch followed by another one, with the end of its `if`.
    branch_tails: std::vec::Vec<(Position, i32)>,
    dynamic_access: bool,
    has_goto: bool,
}

impl<'t, 'a> VariableCounter<'t, 'a> {
    fn of(root: &'t Node<'a>) -> Self {
        let mut counter = VariableCounter::default();
        inspect(root, &mut |node| {
            counter.visit(node);
            true
        });
        counter
    }

    fn count(&self, name: &str) -> usize {
        self.counts.get(name).copied().unwrap_or_default()
    }

    fn visit(&mut self, node: &'t Node<'a>) {
        match node {
            Node::ExprVariable(variable) => {
                let Some(name) = identifier_name(variable.name.as_ref()) else {
                    self.dynamic_access = true;
                    return;
                };
                *self.counts.entry(name.to_string()).or_default() += 1;
                if let Some(position) = &variable.position {
                    self.positions
                        .entry(name.to_string())
                        .or_default()
                        .push(position.start_pos);
                }
            }
            // a `"${name}"` interpolation carries no position, so it counts as a reference
            Node::ScalarEncapsedStringVar(variable) => match identifier_name(variable.name.as_ref()) {
                Some(name) => {
                    self.referenced.insert(format!("${name}"));
                }
                None => self.dynamic_access = true,
            },
            Node::StmtFor(for_loop) => {
                self.loops.push(node);
                self.push_position(node, for_loop.position.as_ref());
            }
            Node::StmtForeach(foreach) => {
                self.foreach_loops.push(node);
                self.push_position(node, foreach.position.as_ref());
                if foreach.ampersand_tkn.is_some() {
                    self.mark_referenced(foreach.var.as_ref());
                }
            }
            Node::StmtWhile(while_loop) => {
                self.condition_loops.push(node);
                self.push_position(node, while_loop.position.as_ref());
            }
            Node::StmtDo(do_loop) => {
                self.condition_loops.push(node);
                self.push_position(node, do_loop.position.as_ref());
            }
            Node::StmtIf(if_node) => {
                let branches: std::vec::Vec<Position> = std::iter::once(if_node.stmt.as_ref())
                    .chain(if_node.else_if.iter().flatten().map(Some))
                    .chain(std::iter::once(if_node.r#else.as_ref()))
                    .flatten()
                    .filter_map(Node::position)
                    .collect();
                if let Some(if_position) = &if_node.position
                    && let Some((_, earlier)) = branches.split_last()
                {
                    for branch in earlier {
                        self.branch_tails.push((*branch, if_position.end_pos));
                    }
                }
            }
            Node::StmtGoto(_) => self.has_goto = true,
            Node::Parameter(parameter) if parameter.ampersand_tkn.is_some() => {
                self.mark_referenced(parameter.var.as_ref())
            }
            Node::Argument(argument) => self.mark_referenced(argument.expr.as_ref()),
            Node::ExprClosureUse(closure_use) if closure_use.ampersand_tkn.is_some() => {
                self.mark_referenced(closure_use.var.as_ref())
            }
            Node::ExprAssignReference(assign) => {
                self.mark_referenced(assign.var.as_ref());
                self.mark_referenced(assign.expr.as_ref());
            }
            Node::ExprArrayItem(item) if item.ampersand_tkn.is_some() => self.mark_referenced(item.val.as_ref()),
            Node::StmtGlobal(global) => {
                for variable in global.vars.iter().flatten() {
                    self.mark_referenced(Some(variable));
                }
            }
            Node::StmtStaticVar(static_var) => self.mark_referenced(static_var.var.as_ref()),
            Node::ExprFunctionCall(call) => {
                if funccall::single_name_part(call.function.as_ref())
                    .is_some_and(|part| DYNAMIC_ACCESS_FUNCTIONS.contains(&text(part.value).to_lowercase().as_str()))
                {
                    self.dynamic_access = true;
                }
            }
            Node::ExprEval(_)
            | Node::ExprInclude(_)
            | Node::ExprIncludeOnce(_)
            | Node::ExprRequire(_)
            | Node::ExprRequireOnce(_) => self.dynamic_access = true,
            _ => {}
        }
    }

    fn push_position(&mut self, node: &Node<'_>, position: Option<&Position>) {
        if let Some(position) = position {
            self.loop_positions.push((node_id(node), *position));
        }
    }

    fn mark_referenced(&mut self, node: Option<&Node<'_>>) {
        if let Some(Node::ExprVariable(variable)) = node
            && let Some(name) = identifier_name(variable.name.as_ref())
        {
            self.referenced.insert(name.to_string());
        }
    }
}

/// The variable names a `for` header writes, none when any header expression
/// is neither pure nor a plain local write.
fn header_writes(loop_node: &StmtFor<'_>) -> Option<HashSet<String>> {
    let mut writes = HashSet::new();
    for expressions in [&loop_node.init, &loop_node.cond, &loop_node.r#loop] {
        for expression in expressions.iter().flatten() {
            if sideeffect::pure(Some(expression)) {
                continue;
            }
            writes.insert(local_write(expression)?.to_string());
        }
    }
    Some(writes)
}

/// The variable written by an assignment of a pure value, an increment or a
/// decrement of a plain variable.
fn local_write<'a>(expression: &Node<'a>) -> Option<&'a str> {
    let (target, value) = match expression {
        Node::ExprAssign(expr) => (expr.var.as_ref(), expr.expr.as_ref()),
        Node::ExprAssignPlus(expr) => (expr.var.as_ref(), expr.expr.as_ref()),
        Node::ExprAssignMinus(expr) => (expr.var.as_ref(), expr.expr.as_ref()),
        Node::ExprAssignMul(expr) => (expr.var.as_ref(), expr.expr.as_ref()),
        Node::ExprPreInc(expr) => (expr.var.as_ref(), None),
        Node::ExprPostInc(expr) => (expr.var.as_ref(), None),
        Node::ExprPreDec(expr) => (expr.var.as_ref(), None),
        Node::ExprPostDec(expr) => (expr.var.as_ref(), None),
        _ => return None,
    };
    if !sideeffect::pure(value) {
        return None;
    }
    plain_local_name(target?)
}

fn trim<'a>(arena: &'a Arena, statements: &mut Vec<'a, Node<'a>>, marks: &Marks) -> bool {
    let removed: std::vec::Vec<bool> = statements
        .iter()
        .map(|statement| is_dead_loop(statement, marks))
        .collect();
    if !removed.contains(&true) {
        return false;
    }
    let mut kept_count = 0;
    for (index, &is_removed) in removed.iter().enumerate() {
        if !is_removed {
            kept_count += 1;
            continue;
        }
        // a statement kept ahead of the removed one keeps the next one's blank line
        if kept_count == 0 {
            inherit_leading_whitespace(arena, statements, index);
        }
    }
    let all = std::mem::replace(statements, Vec::new_in(arena));
    statements.extend(
        all.into_iter()
            .zip(removed)
            .filter(|(_, removed)| !removed)
            .map(|(kept, _)| kept),
    );
    true
}

/// Hands the whitespace ahead of a removed statement to the statement after
/// it, unless that one carries a comment.
fn inherit_leading_whitespace<'a>(arena: &'a Arena, statements: &mut [Node<'a>], removed_index: usize) {
    if removed_index + 1 >= statements.len() {
        return;
    }
    let Some(removed) = leading_token(&statements[removed_index]) else {
        return;
    };
    let next = &mut statements[removed_index + 1];
    let Some(next_token) = leading_token(next) else {
        return;
    };
    if next_token
        .free_floating
        .unwrap_or_default()
        .iter()
        .any(|trivia| trivia.id == TokenId::T_COMMENT || trivia.id == TokenId::T_DOC_COMMENT)
    {
        return;
    }
    set_leading_trivia(arena, next, removed.free_floating);
}

fn is_dead_loop(statement: &Node<'_>, marks: &Marks) -> bool {
    let statement_address = node_id(statement);
    let body = match statement {
        Node::StmtWhile(loop_node) => {
            if (!sideeffect::pure(loop_node.cond.as_ref()) && !marks.dead_counters.contains(&statement_address))
                || is_literal_true(loop_node.cond.as_ref())
            {
                return false;
            }
            loop_node.stmt.as_ref()
        }
        Node::StmtDo(loop_node) => {
            if (!sideeffect::pure(loop_node.cond.as_ref()) && !marks.dead_counters.contains(&statement_address))
                || is_literal_true(loop_node.cond.as_ref())
            {
                return false;
            }
            loop_node.stmt.as_ref()
        }
        Node::StmtFor(loop_node) => {
            // `for (;;)` never ends
            if loop_node.cond.as_ref().is_none_or(|cond| cond.is_empty()) {
                return false;
            }
            let Some(writes) = header_writes(loop_node) else {
                return false;
            };
            if !writes.is_empty() && !marks.dead_writes.contains(&statement_address) {
                return false;
            }
            loop_node.stmt.as_ref()
        }
        Node::StmtForeach(loop_node) => {
            if !marks.dead_foreach_writes.contains(&statement_address)
                || !marks.array_subjects.contains(&statement_address)
            {
                return false;
            }
            loop_node.stmt.as_ref()
        }
        _ => return false,
    };
    is_empty_body(body) && comment_text(statement).is_empty()
}

fn is_empty_body(body: Option<&Node<'_>>) -> bool {
    match body {
        Some(Node::StmtStmtList(list)) => list.stmts.as_ref().is_none_or(|stmts| stmts.is_empty()),
        Some(Node::StmtNop(_)) => true,
        _ => false,
    }
}

/// Whether a loop condition is written as `true` or `1`, a deliberate endless
/// loop.
fn is_literal_true(condition: Option<&Node<'_>>) -> bool {
    match condition {
        Some(expr @ Node::ExprConstFetch(_)) => token_text(expr).trim_start_matches('\\').eq_ignore_ascii_case("true"),
        Some(Node::ScalarLnumber(number)) => text(number.value) == "1",
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveDeadLoop::new(), source, expected);
    }

    #[test]
    fn drops_an_empty_for_loop_whose_counter_is_not_used_elsewhere() {
        check(
            r"<?php
class SomeClass
{
    public function run($values)
    {
        for ($i = 1; $i < count($values); ++$i) {
        }

        return $values;
    }
}",
            r"<?php
class SomeClass
{
    public function run($values)
    {
        return $values;
    }
}",
        );
    }

    #[test]
    fn drops_an_empty_while_loop_with_a_pure_condition() {
        check(
            "<?php\nfunction run($value)\n{\n    while ($value > 10) {\n    }\n    return $value;\n}",
            "<?php\nfunction run($value)\n{\n    return $value;\n}",
        );
    }

    #[test]
    fn keeps_the_blank_line_ahead_of_the_statement_after_a_removed_loop() {
        check(
            "<?php\nfunction run($value)\n{\n    $value = 1;\n    while ($value) {\n    }\n\n    return $value;\n}",
            "<?php\nfunction run($value)\n{\n    $value = 1;\n\n    return $value;\n}",
        );
    }

    #[test]
    fn drops_an_empty_do_while_loop_with_a_pure_condition() {
        check(
            "<?php\nfunction run($value)\n{\n    do {\n    } while ($value);\n    return $value;\n}",
            "<?php\nfunction run($value)\n{\n    return $value;\n}",
        );
    }

    #[test]
    fn drops_a_for_loop_with_an_empty_statement_body() {
        check(
            "<?php\nfunction run()\n{\n    for ($i = 0; $i < 10; $i++);\n    return 1;\n}",
            "<?php\nfunction run()\n{\n    return 1;\n}",
        );
    }

    #[test]
    fn keeps_a_for_loop_whose_counter_is_read_after_the_loop() {
        let source =
            "<?php\nfunction run($values)\n{\n    for ($i = 0; isset($values[$i]); $i++) {\n    }\n    return $i;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_for_loop_writing_a_parameter() {
        let source = "<?php\nfunction run(&$i)\n{\n    for (; $i < 10; $i++) {\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_for_loop_writing_a_variable_in_the_global_scope() {
        let source = "<?php\nfor ($i = 0; $i < 10; $i++) {\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_for_loop_in_a_scope_with_compact() {
        let source = "<?php\nfunction run()\n{\n    for ($i = 0; $i < 10; $i++) {\n    }\n    return compact('i');\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_loop_whose_condition_calls_a_method() {
        let source = "<?php\nfunction run($queue)\n{\n    while ($queue->pop()) {\n    }\n}";
        check(source, source);
    }

    #[test]
    fn drops_an_empty_while_and_do_while_loop_counting_an_unused_local_up_to_a_literal() {
        check(
            "<?php\nfunction run()\n{\n    while (++$i < 10) {\n    }\n    do {\n    } while (10 >= $j++);\n    echo 1;\n}",
            "<?php\nfunction run()\n{\n    echo 1;\n}",
        );
    }

    #[test]
    fn keeps_a_while_loop_whose_counter_is_read_after_the_loop() {
        let source = "<?php\nfunction run()\n{\n    while (++$i < 10) {\n    }\n    echo $i;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_while_loop_counting_a_parameter() {
        let source = "<?php\nfunction run($i)\n{\n    while (++$i < 10) {\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_while_loop_counting_down_which_may_never_end() {
        let source = "<?php\nfunction run()\n{\n    while (--$i > -10) {\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_while_loop_counting_up_to_a_non_literal() {
        let source = "<?php\nfunction run($limit)\n{\n    while (++$i < $limit) {\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_while_loop_counting_in_a_scope_with_compact() {
        let source = "<?php\nfunction run()\n{\n    while (++$i < 10) {\n    }\n    return compact('i');\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_endless_while_loop() {
        let source = "<?php\nfunction run()\n{\n    while (true) {\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_endless_for_loop() {
        let source = "<?php\nfunction run()\n{\n    for (;;) {\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_empty_foreach() {
        let source = "<?php\nfunction run($items)\n{\n    foreach ($items as $item) {\n    }\n}";
        check(source, source);
    }

    #[test]
    fn drops_an_empty_foreach_over_a_local_array_whose_value_is_not_read_after() {
        check(
            "<?php\nfunction run()\n{\n    $value = 5;\n    $values = ['a', 'b'];\n    foreach ($values as $value) {\n    }\n\n    return 1;\n}",
            "<?php\nfunction run()\n{\n    $value = 5;\n    $values = ['a', 'b'];\n\n    return 1;\n}",
        );
    }

    #[test]
    fn drops_an_empty_foreach_over_a_typed_array_parameter() {
        check(
            "<?php\nfunction run(array $values)\n{\n    foreach ($values as $value) {\n    }\n    return 1;\n}",
            "<?php\nfunction run(array $values)\n{\n    return 1;\n}",
        );
    }

    #[test]
    fn keeps_an_empty_foreach_over_a_nullable_array_parameter() {
        let source = "<?php\nfunction run(?array $values)\n{\n    foreach ($values as $value) {\n    }\n}";
        check(source, source);
    }

    #[test]
    fn drops_an_empty_foreach_over_an_array_literal_with_a_key() {
        check(
            "<?php\nfunction run()\n{\n    foreach ([1, 2] as $key => $value) {\n    }\n    return 1;\n}",
            "<?php\nfunction run()\n{\n    return 1;\n}",
        );
    }

    #[test]
    fn keeps_an_empty_foreach_whose_value_is_read_after_the_loop() {
        let source = "<?php\nfunction run()\n{\n    $values = ['a', 'b'];\n    foreach ($values as $value) {\n    }\n    return $value;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_empty_foreach_whose_key_is_read_after_the_loop() {
        let source = "<?php\nfunction run()\n{\n    $values = ['a', 'b'];\n    foreach ($values as $key => $value) {\n    }\n    return $key;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_empty_foreach_by_reference() {
        let source = "<?php\nfunction run()\n{\n    $values = ['a', 'b'];\n    foreach ($values as &$value) {\n    }\n    return 1;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_empty_foreach_over_a_generator_call() {
        let source = "<?php\nfunction run()\n{\n    foreach (items() as $value) {\n    }\n    return 1;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_empty_foreach_over_a_variable_also_assigned_a_non_array() {
        let source = "<?php\nfunction run()\n{\n    $values = ['a'];\n    $values = items();\n    foreach ($values as $value) {\n    }\n    return 1;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_empty_foreach_over_an_undefined_variable() {
        let source = "<?php\nfunction run()\n{\n    foreach ($values as $value) {\n    }\n    return 1;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_empty_foreach_whose_value_is_bound_by_reference_earlier() {
        let source = "<?php\nfunction run()\n{\n    $values = ['a'];\n    $alias = &$value;\n    foreach ($values as $value) {\n    }\n    return $alias;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_empty_foreach_whose_value_is_passed_to_a_call_earlier() {
        let source = "<?php\nfunction run()\n{\n    $values = ['a'];\n    keep($value);\n    foreach ($values as $value) {\n    }\n    return 1;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_empty_foreach_nested_in_another_loop() {
        let source = "<?php\nfunction run($items)\n{\n    $values = ['a'];\n    while ($items) {\n        echo $value;\n        foreach ($values as $value) {\n        }\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_empty_foreach_in_a_scope_with_compact() {
        let source = "<?php\nfunction run()\n{\n    $values = ['a'];\n    foreach ($values as $value) {\n    }\n    return compact('values');\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_loop_with_a_comment_in_its_body() {
        let source = "<?php\nfunction run($value)\n{\n    while ($value) {\n        // wait\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_the_comment_of_the_statement_after_a_removed_loop() {
        check(
            "<?php\nfunction run($value)\n{\n    while ($value) {\n    }\n\n    // done\n    return $value;\n}",
            "<?php\nfunction run($value)\n{\n\n    // done\n    return $value;\n}",
        );
    }

    #[test]
    fn keeps_loops_whose_variable_is_used_in_the_next_statement() {
        let source = r"<?php
final class SkipLoopVariableUsedNext
{
    public function firstNonSpace(string $text)
    {
        for ($i = 0; isset($text[$i]) && $text[$i] === ' '; ++$i) {
        }

        return substr($text, $i);
    }

    public function lastValue(array $pricesByDate)
    {
        foreach ($pricesByDate as $price) {
        }

        return $price ?? null;
    }

    public function lastKey(array $pricesByDate)
    {
        foreach ($pricesByDate as $date => $price) {
        }

        return $date;
    }

    public function destructured(array $items)
    {
        foreach ($items as [$id, $name]) {
        }

        return $name;
    }
}";
        check(source, source);
    }

    #[test]
    fn drops_loops_whose_variable_is_not_used_later() {
        check(
            r"<?php
final class UnusedLoopVariable
{
    public function run(array $values)
    {
        for ($i = 0; $i < count($values); ++$i) {
        }

        foreach ($values as $value) {
        }

        return $values;
    }
}",
            r"<?php
final class UnusedLoopVariable
{
    public function run(array $values)
    {
        return $values;
    }
}",
        );
    }

    #[test]
    fn drops_a_foreach_whose_variable_is_only_used_in_a_later_branch() {
        check(
            r"<?php
final class UnusedLoopVariableInBlock
{
    public function run(array $values)
    {
        if ($values !== []) {
            echo 'values';

            foreach ($values as $value) {
            }
        } else {
            $value = 'none';
            echo $value;
        }

        return $values;
    }
}",
            r"<?php
final class UnusedLoopVariableInBlock
{
    public function run(array $values)
    {
        if ($values !== []) {
            echo 'values';
        } else {
            $value = 'none';
            echo $value;
        }

        return $values;
    }
}",
        );
    }

    #[test]
    fn keeps_a_foreach_whose_variable_is_used_after_its_if() {
        let source = r"<?php
final class SkipValueUsedAfterIf
{
    public function run(array $values, bool $check)
    {
        if ($check) {
            foreach ($values as $value) {
            }
        } elseif ($values) {
            $value = 1;
        }

        return $value;
    }
}";
        check(source, source);
    }

    #[test]
    fn keeps_an_empty_foreach_over_a_generator_variable() {
        let source = r"<?php
final class SkipForeachOverGeneratorVariable
{
    public function run(iterable $rows)
    {
        $importedRows = $this->import($rows);
        foreach ($importedRows as $importedRow) {
        }
    }

    private function import(iterable $rows): \Generator
    {
        foreach ($rows as $row) {
            yield file_put_contents('rows.txt', $row, FILE_APPEND);
        }
    }
}";
        check(source, source);
    }

    #[test]
    fn keeps_a_non_empty_loop() {
        let source = "<?php\nfunction run()\n{\n    for ($i = 0; $i < 10; $i++) {\n        echo $i;\n    }\n}";
        check(source, source);
    }
}
