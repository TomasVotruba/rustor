//! Folds a searching foreach into one of the PHP 8.4 `array_any()`/`array_all()`/`array_find()`/
//! `array_find_key()` calls, shared by the four foreach-to-array-* rules.
//!
//! The loop must be an `if` as its only statement that either sets a result variable and breaks, or
//! returns a bool followed by the opposite bool return. The callback is an arrow function, so the
//! rewrite is only made when that cannot change what the condition reads or writes, the iterated
//! variable is provably an array and, unless a return follows the loop, the loop variables are not read after it.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{
    Arena, ExprArrowFunction, ExprBooleanNot, ExprBrackets, IntoNode, Node, Parameter, StmtForeach, StmtIf,
    Vec as ArenaVec,
};
use php_parser::token::TokenId;

use crate::classsignature::Collector;

use super::flow::{Atom, TypeMap};
use super::nodeutil::{identifier_name, node_id, text};
use super::nodewalk::{self, indentation, leading_token, set_leading_trivia};
use super::{
    arrayvariable, blankline, byrefargument, funccall, keptcomments, methodreturn, nativefunction, tokens,
    variablescope,
};

/// What the loop assigns to the result variable before breaking.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Found {
    True,
    False,
    Value,
    Key,
}

/// One of the four rewrites.
pub struct Shape {
    /// The PHP function the loop becomes, e.g. "array_any".
    pub function: &'static str,
    /// The constant the result variable holds before the loop.
    pub initial: &'static str,
    /// What the loop assigns to the result variable.
    pub found: Found,
    /// Turns the condition around, as array_all() keeps the items the loop does not break on.
    pub negate: bool,
    /// Also matches `foreach { if (cond) return X; } return !X;`, X being this constant; empty for none.
    pub early_return: &'static str,
}

/// What a loop is checked with.
struct Checks<'c> {
    types: &'c TypeMap,
    signatures: Option<&'c Collector>,
    shape: &'c Shape,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pattern {
    Assign,
    Return,
}

/// Folds every matching loop in root.
pub fn rewrite<'a>(
    arena: &'a Arena,
    root: &mut Node<'a>,
    types: &TypeMap,
    signatures: Option<&Collector>,
    shape: &Shape,
) {
    let mut decisions = HashMap::new();
    collect(
        root,
        None,
        &Checks {
            types,
            signatures,
            shape,
        },
        &mut decisions,
    );
    if decisions.is_empty() {
        return;
    }

    nodewalk::rewrite_statements(root, &mut |statements| {
        if !statements
            .iter()
            .any(|statement| decisions.contains_key(&node_id(statement)))
        {
            return;
        }
        let all = std::mem::replace(statements, ArenaVec::new_in(arena));
        let mut all = all.into_iter();
        let mut close_up_next = false;
        while let Some(mut statement) = all.next() {
            if std::mem::take(&mut close_up_next) {
                blankline::close_up(arena, &mut statement);
            }
            match decisions.get(&node_id(&statement)) {
                Some(Pattern::Assign) => {
                    let is_first = statements.len() == 1;
                    if let Some(mut initial) = statements.pop() {
                        if fold_assign(arena, &mut initial, &mut statement, shape) {
                            // Rector removes the two statements and adds the fold
                            blankline::place_added(arena, &mut initial, is_first, true);
                            close_up_next = is_first;
                            statements.push(initial);
                        } else {
                            statements.push(initial);
                            statements.push(statement);
                        }
                    } else {
                        statements.push(statement);
                    }
                }
                Some(Pattern::Return) => match all.next() {
                    Some(mut next) => {
                        if fold_return(arena, &mut statement, &mut next, shape) {
                            // Rector removes the loop and the return and adds the fold
                            let is_first = statements.is_empty();
                            blankline::place_added(arena, &mut next, is_first, true);
                            close_up_next = is_first;
                            statements.push(next);
                        } else {
                            statements.push(statement);
                            statements.push(next);
                        }
                    }
                    None => statements.push(statement),
                },
                None => statements.push(statement),
            }
        }
    });
}

/// Decides, before anything changes, which loops fold: every statement list inside a function,
/// method or closure body is scanned the way the rewrite walks it.
fn collect<'t, 'a>(
    node: &'t Node<'a>,
    function: Option<&'t Node<'a>>,
    checks: &Checks<'_>,
    decisions: &mut HashMap<usize, Pattern>,
) {
    nodewalk::inspect(node, &mut |child| {
        let is_root = std::ptr::eq(child, node);
        if !is_root
            && matches!(
                child,
                Node::StmtFunction(_) | Node::StmtClassMethod(_) | Node::ExprClosure(_) | Node::ExprArrowFunction(_)
            )
        {
            collect(child, Some(child), checks, decisions);
            return false;
        }
        if let (Some(function), Some(statements)) = (function, statements(child)) {
            decide(statements, function, checks, decisions);
        }
        true
    });
}

fn decide(statements: &[Node<'_>], function: &Node<'_>, checks: &Checks<'_>, decisions: &mut HashMap<usize, Pattern>) {
    let shape = checks.shape;
    let mut index = 0;
    while index < statements.len() {
        let foreach_node = &statements[index];
        if !matches!(foreach_node, Node::StmtForeach(_)) {
            index += 1;
            continue;
        }
        if index > 0 && assign_pattern(&statements[index - 1], foreach_node, function, checks) {
            decisions.insert(node_id(foreach_node), Pattern::Assign);
            index += 1;
            continue;
        }
        if !shape.early_return.is_empty()
            && let Some(next) = statements.get(index + 1)
            && return_pattern(foreach_node, next, function, checks)
        {
            decisions.insert(node_id(foreach_node), Pattern::Return);
            index += 2;
            continue;
        }
        index += 1;
    }
}

fn statements<'t, 'a>(node: &'t Node<'a>) -> Option<&'t [Node<'a>]> {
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
        _ => return None,
    };
    statements.as_deref()
}

/// A foreach whose only statement is a plain `if` without else branches.
struct Loop<'t, 'a> {
    foreach_node: &'t Node<'a>,
    foreach: &'t StmtForeach<'a>,
    value_name: &'a str,
    key_name: Option<&'a str>,
    if_statement: &'t Node<'a>,
    if_node: &'t StmtIf<'a>,
    body: &'t [Node<'a>],
}

impl<'t, 'a> Loop<'t, 'a> {
    /// The nodes whose leading comments go above the fold, in print order.
    fn commented(&self) -> Vec<&'t Node<'a>> {
        let mut nodes = vec![self.foreach_node, self.if_statement];
        nodes.extend(self.if_node.cond.as_ref());
        nodes.extend(self.body);
        nodes
    }

    fn is_loop_variable(&self, name: &str) -> bool {
        name == self.value_name || self.key_name == Some(name)
    }
}

/// A loop by reference is left alone: the condition can write the item, which an arrow function takes by value.
fn read_loop<'t, 'a>(foreach_node: &'t Node<'a>) -> Option<Loop<'t, 'a>> {
    let Node::StmtForeach(foreach) = foreach_node else {
        return None;
    };
    if foreach.colon_tkn.is_some() || foreach.ampersand_tkn.is_some() {
        return None;
    }
    let value_name = variable_name(foreach.var.as_ref())?;
    let key_name = match &foreach.key {
        Some(key) => {
            let key_name = variable_name(Some(key))?;
            if key_name == value_name {
                return None;
            }
            Some(key_name)
        }
        None => None,
    };

    let if_statement = only_statement(foreach.stmt.as_ref())?;
    let Node::StmtIf(if_node) = if_statement else {
        return None;
    };
    if if_node.colon_tkn.is_some()
        || !if_node.else_if.as_deref().unwrap_or_default().is_empty()
        || if_node.r#else.is_some()
    {
        return None;
    }
    let body = match &if_node.stmt {
        Some(Node::StmtStmtList(list)) => list.stmts.as_deref().unwrap_or_default(),
        Some(statement) => std::slice::from_ref(statement),
        None => &[],
    };
    Some(Loop {
        foreach_node,
        foreach,
        value_name,
        key_name,
        if_statement,
        if_node,
        body,
    })
}

/// Matches `$result = INITIAL; foreach (...) { if (cond) { $result = FOUND; break; } }`.
fn assign_pattern<'a>(previous: &Node<'a>, foreach_node: &Node<'a>, function: &Node<'_>, checks: &Checks<'_>) -> bool {
    let shape = checks.shape;
    let Node::StmtExpression(initial_statement) = previous else {
        return false;
    };
    let Some(Node::ExprAssign(initial_assign)) = &initial_statement.expr else {
        return false;
    };
    if !initial_assign
        .expr
        .as_ref()
        .is_some_and(|expr| funccall::is_constant(expr, shape.initial))
    {
        return false;
    }
    let Some(result_name) = variable_name(initial_assign.var.as_ref()) else {
        return false;
    };

    let Some(parts) = read_loop(foreach_node) else {
        return false;
    };
    if parts.body.len() != 2 || parts.is_loop_variable(result_name) {
        return false;
    }
    let Node::StmtBreak(break_node) = &parts.body[1] else {
        return false;
    };
    if break_node.expr.is_some() {
        return false;
    }
    let Node::StmtExpression(found_statement) = &parts.body[0] else {
        return false;
    };
    let Some(Node::ExprAssign(found_assign)) = &found_statement.expr else {
        return false;
    };
    if variable_name(found_assign.var.as_ref()) != Some(result_name) {
        return false;
    }
    if !is_found(found_assign.expr.as_ref(), &parts, shape.found) {
        return false;
    }
    // the result variable must be untouched by the condition and the iterated expression
    if variablescope::count_variable(foreach_node, result_name) != 1 {
        return false;
    }

    if !can_fold(&parts, function, checks, true) {
        return false;
    }
    let mut merged = parts.commented();
    merged.insert(0, previous);
    keptcomments::all_lead(&[previous, foreach_node], &merged)
}

/// Matches `foreach (...) { if (cond) { return X; } } return !X;`.
fn return_pattern<'a>(foreach_node: &Node<'a>, next: &Node<'a>, function: &Node<'_>, checks: &Checks<'_>) -> bool {
    let shape = checks.shape;
    let Node::StmtReturn(final_return) = next else {
        return false;
    };
    if !final_return
        .expr
        .as_ref()
        .is_some_and(|expr| funccall::is_constant(expr, opposite_bool(shape.early_return)))
    {
        return false;
    }
    // the return right after the loop leaves its variables unread, so Rector does not check them
    let Some(parts) = read_loop(foreach_node) else {
        return false;
    };
    if parts.body.len() != 1 {
        return false;
    }
    let Node::StmtReturn(loop_return) = &parts.body[0] else {
        return false;
    };
    if !loop_return
        .expr
        .as_ref()
        .is_some_and(|expr| funccall::is_constant(expr, shape.early_return))
    {
        return false;
    }

    if !can_fold(&parts, function, checks, false) {
        return false;
    }
    let mut merged = parts.commented();
    merged.push(next);
    keptcomments::all_lead(&[foreach_node, next], &merged)
}

fn is_found(expr: Option<&Node<'_>>, parts: &Loop<'_, '_>, found: Found) -> bool {
    let Some(expr) = expr else {
        return false;
    };
    match found {
        Found::True => funccall::is_constant(expr, "true"),
        Found::False => funccall::is_constant(expr, "false"),
        Found::Value => variable_name(Some(expr)) == Some(parts.value_name),
        Found::Key => parts.key_name.is_some() && variable_name(Some(expr)) == parts.key_name,
    }
}

fn opposite_bool(constant: &str) -> &'static str {
    if constant == "true" { "false" } else { "true" }
}

/// The checks both patterns share: the loop iterates a provable array, its variables are not read
/// outside it where loop_variables asks, and the condition reads and writes the same things inside an arrow function.
fn can_fold(parts: &Loop<'_, '_>, function: &Node<'_>, checks: &Checks<'_>, loop_variables: bool) -> bool {
    let types = checks.types;
    if variablescope::has_hidden_access(function) {
        return false;
    }
    let Some(iterated) = parts.foreach.expr.as_ref() else {
        return false;
    };
    let is_array = match variable_name(Some(iterated)) {
        Some(iterated_name) if parts.is_loop_variable(iterated_name) => false,
        Some(iterated_name) => holds_array(iterated_name, function) || is_typed_array(iterated, types),
        None => is_typed_array(iterated, types),
    };
    if !is_array {
        return false;
    }
    for name in [Some(parts.value_name), parts.key_name]
        .into_iter()
        .flatten()
        .filter(|_| loop_variables)
    {
        if bound_by_reference(function, name, Some(node_id(parts.foreach_node)))
            || read_outside_loop(function, parts.foreach_node, name)
        {
            return false;
        }
    }
    parts
        .if_node
        .cond
        .as_ref()
        .is_some_and(|condition| condition_isolated(condition, parts, function, checks))
}

/// Whether the flow pass types the expression an array on every path, as Rector's native type check reads it.
fn is_typed_array(expr: &Node<'_>, types: &TypeMap) -> bool {
    types
        .get(expr)
        .is_some_and(|known| !known.is_never() && known.atoms().iter().all(Atom::is_array))
}

/// Whether the function may read a loop variable outside the loop, where it holds the last item the loop left:
/// a mention after the loop but as another foreach's target, or any mention once a loop around may run the code
/// before it again. A nested closure or arrow function taking it as a parameter has another variable.
fn read_outside_loop(function: &Node<'_>, foreach_node: &Node<'_>, name: &str) -> bool {
    let foreach_id = node_id(foreach_node);
    let repeated = nested_in_loop(function, foreach_id);
    let takes = |parameters: Option<&[Node<'_>]>| {
        parameters.unwrap_or_default().iter().any(
            |parameter| matches!(parameter, Node::Parameter(parameter) if variable_name(parameter.var.as_ref()) == Some(name)),
        )
    };
    let mut after = false;
    let mut targets = HashSet::new();
    let mut read = false;
    nodewalk::inspect(function, &mut |node| {
        if read || node_id(node) == foreach_id {
            after = true;
            return false;
        }
        match node {
            _ if std::ptr::eq(node, function) => {}
            Node::ExprClosure(closure) if takes(closure.params.as_deref()) => return false,
            Node::ExprArrowFunction(arrow) if takes(arrow.params.as_deref()) => return false,
            Node::StmtForeach(foreach) => {
                for target in [foreach.var.as_ref(), foreach.key.as_ref()].into_iter().flatten() {
                    if foreach.ampersand_tkn.is_none() && variable_name(Some(target)) == Some(name) {
                        targets.insert(node_id(target));
                    }
                }
            }
            Node::ExprVariable(_) if variable_name(Some(node)) == Some(name) => {
                read = (after || repeated) && !targets.contains(&node_id(node));
            }
            _ => {}
        }
        true
    });
    read
}

/// Whether a loop of the function around the node may run it again.
fn nested_in_loop(function: &Node<'_>, target: usize) -> bool {
    let mut nested = false;
    nodewalk::inspect(function, &mut |node| {
        let is_loop = matches!(
            node,
            Node::StmtFor(_) | Node::StmtForeach(_) | Node::StmtWhile(_) | Node::StmtDo(_)
        );
        if is_loop && node_id(node) != target {
            nodewalk::inspect(node, &mut |inner| {
                nested |= node_id(inner) == target;
                !nested
            });
        }
        !nested
    });
    nested
}

/// Whether a variable is provably an array: a parameter typed `array`, or a local only ever assigned
/// array literals, in either case written no other way in the function.
fn holds_array(name: &str, function: &Node<'_>) -> bool {
    let (array_assigned, other_write) = arrayvariable::writes(function, name);
    if other_write {
        return false;
    }

    for parameter in parameters(function) {
        let Node::Parameter(parameter) = parameter else {
            continue;
        };
        if variable_name(parameter.var.as_ref()) != Some(name) {
            continue;
        }
        return is_array_parameter(parameter);
    }
    if let Node::ExprClosure(closure) = function {
        for closure_use in closure.uses.as_deref().unwrap_or_default() {
            if let Node::ExprClosureUse(closure_use) = closure_use
                && variable_name(closure_use.var.as_ref()) == Some(name)
            {
                return false;
            }
        }
    }
    array_assigned
}

fn is_array_parameter(parameter: &Parameter<'_>) -> bool {
    let type_text = parameter.r#type.as_ref().and_then(methodreturn::type_text);
    type_text.is_some_and(|type_text| type_text.eq_ignore_ascii_case("array"))
        && parameter.variadic_tkn.is_none()
        && parameter.ampersand_tkn.is_none()
        && !parameter
            .default_value
            .as_ref()
            .is_some_and(|default| funccall::is_constant(default, "null"))
}

/// Functions that behave differently once moved into a closure.
const SCOPE_BOUND_FUNCTIONS: &[&str] = &["func_get_args", "func_get_arg", "func_num_args", "debug_backtrace"];

/// Whether the condition behaves the same inside an arrow function: it writes nothing, and every
/// outer variable it reads is a plain local the by-value capture sees unchanged.
fn condition_isolated(condition: &Node<'_>, parts: &Loop<'_, '_>, function: &Node<'_>, checks: &Checks<'_>) -> bool {
    let is_loop_variable = |name: &str| parts.is_loop_variable(name);
    let mut isolated = true;
    let mut outer_names: HashSet<String> = HashSet::new();
    nodewalk::inspect(condition, &mut |node| {
        if !isolated {
            return false;
        }
        // e.g. $this->isMatch($item, $counter), where isMatch() changes the $counter
        if byrefargument::takes_variable(node, checks.signatures, Some(checks.types), &|name| name != "$this") {
            isolated = false;
            return false;
        }
        match node {
            Node::ExprAssign(_)
            | Node::ExprAssignReference(_)
            | Node::ExprAssignBitwiseAnd(_)
            | Node::ExprAssignBitwiseOr(_)
            | Node::ExprAssignBitwiseXor(_)
            | Node::ExprAssignCoalesce(_)
            | Node::ExprAssignConcat(_)
            | Node::ExprAssignDiv(_)
            | Node::ExprAssignMinus(_)
            | Node::ExprAssignMod(_)
            | Node::ExprAssignMul(_)
            | Node::ExprAssignPlus(_)
            | Node::ExprAssignPow(_)
            | Node::ExprAssignShiftLeft(_)
            | Node::ExprAssignShiftRight(_)
            | Node::ExprPreInc(_)
            | Node::ExprPreDec(_)
            | Node::ExprPostInc(_)
            | Node::ExprPostDec(_)
            | Node::ExprClosure(_)
            | Node::ExprArrowFunction(_)
            | Node::ExprYield(_)
            | Node::ExprYieldFrom(_) => isolated = false,
            // the arrow function names itself {closure}
            Node::ScalarMagicConstant(magic) => {
                let magic = text(magic.value);
                if magic.eq_ignore_ascii_case("__FUNCTION__") || magic.eq_ignore_ascii_case("__METHOD__") {
                    isolated = false;
                }
            }
            Node::ExprVariable(_) => match variable_name(Some(node)) {
                None => isolated = false,
                Some(name) => {
                    if name != "$this" && !is_loop_variable(name) {
                        outer_names.insert(name.to_string());
                    }
                }
            },
            // a dynamic call may reach anything
            Node::ExprFunctionCall(call) => {
                if let Some(part) = funccall::single_name_part(call.function.as_ref()) {
                    let name = text(part.value).to_lowercase();
                    if SCOPE_BOUND_FUNCTIONS.contains(&name.as_str())
                        || writes_outer_argument(&name, call.args.as_deref(), &is_loop_variable)
                    {
                        isolated = false;
                    }
                }
            }
            _ => {}
        }
        isolated
    });
    if !isolated {
        return false;
    }
    !outer_names.iter().any(|name| bound_by_reference(function, name, None))
}

/// Whether a native function takes an outer variable, or an offset of one, other than a loop variable, by reference:
/// the arrow function would write its own copy. A variadic argument may land on any parameter.
fn writes_outer_argument(name: &str, arguments: Option<&[Node<'_>]>, is_loop_variable: &dyn Fn(&str) -> bool) -> bool {
    let Some(parameters) = nativefunction::parameters(name) else {
        return false;
    };
    for (position, argument) in arguments.unwrap_or_default().iter().enumerate() {
        let Node::Argument(argument) = argument else {
            continue;
        };
        let parameter = match &argument.name {
            Some(argument_name) => identifier_name(Some(argument_name))
                .and_then(|argument_name| parameters.iter().find(|parameter| parameter.name == argument_name)),
            None => parameters
                .get(position)
                .or_else(|| parameters.last().filter(|parameter| parameter.variadic)),
        };
        if !parameter.is_some_and(|parameter| parameter.by_reference) && argument.variadic_tkn.is_none() {
            continue;
        }
        let mut expr = argument.expr.as_ref();
        while let Some(Node::ExprArrayDimFetch(dim_fetch)) = expr {
            expr = dim_fetch.var.as_ref();
        }
        if let Some(variable) = variable_name(expr)
            && variable != "$this"
            && !is_loop_variable(variable)
        {
            return true;
        }
    }
    false
}

/// Whether a variable may change behind the loop's back: a by-reference parameter, a reference
/// assignment, a global or static binding, or a by-reference closure capture or foreach target other than the loop.
fn bound_by_reference(function: &Node<'_>, name: &str, folded: Option<usize>) -> bool {
    for parameter in parameters(function) {
        if let Node::Parameter(parameter) = parameter
            && parameter.ampersand_tkn.is_some()
            && variable_name(parameter.var.as_ref()) == Some(name)
        {
            return true;
        }
    }

    let is_name = |node: Option<&Node<'_>>| variable_name(node) == Some(name);
    let mut bound = false;
    nodewalk::inspect(function, &mut |node| {
        match node {
            Node::ExprAssignReference(assign) => {
                bound = bound || is_name(assign.var.as_ref()) || is_name(assign.expr.as_ref())
            }
            Node::StmtGlobal(global) => {
                for variable in global.vars.as_deref().unwrap_or_default() {
                    bound = bound || is_name(Some(variable));
                }
            }
            Node::StmtStaticVar(static_var) => bound = bound || is_name(static_var.var.as_ref()),
            Node::ExprClosureUse(closure_use) => {
                bound = bound || (closure_use.ampersand_tkn.is_some() && is_name(closure_use.var.as_ref()))
            }
            Node::StmtForeach(foreach) if folded != Some(node_id(node)) => {
                bound = bound || (foreach.ampersand_tkn.is_some() && is_name(foreach.var.as_ref()))
            }
            Node::ExprArrayItem(item) => bound = bound || (item.ampersand_tkn.is_some() && is_name(item.val.as_ref())),
            _ => {}
        }
        !bound
    });
    bound
}

/// Puts the folded call in place of the initial value of `$result = INITIAL;`.
fn fold_assign<'a>(arena: &'a Arena, initial: &mut Node<'a>, foreach_node: &mut Node<'a>, shape: &Shape) -> bool {
    let comments = read_loop(foreach_node)
        .map(|parts| keptcomments::leading(arena, &parts.commented(), &indentation(initial)))
        .unwrap_or_default();
    let loop_names = loop_names(foreach_node);
    let Node::StmtExpression(initial_statement) = initial else {
        return false;
    };
    let Some(Node::ExprAssign(initial_assign)) = &mut initial_statement.expr else {
        return false;
    };
    let Some(initial_expr) = &initial_assign.expr else {
        return false;
    };
    let trivia = leading_token(initial_expr).and_then(|leading| leading.free_floating);
    let Some(mut call) = build_call(arena, foreach_node, shape) else {
        return false;
    };
    set_leading_trivia(arena, &mut call, trivia);
    initial_assign.expr = Some(call);
    keptcomments::append(arena, initial, &comments);
    drop_loop_variable_docs(arena, initial, &loop_names);
    true
}

/// Puts the folded call in the final `return`, which takes over the loop's leading trivia.
fn fold_return<'a>(arena: &'a Arena, foreach_node: &mut Node<'a>, next: &mut Node<'a>, shape: &Shape) -> bool {
    let indent = indentation(foreach_node);
    let mut comments = read_loop(foreach_node)
        .map(|parts| keptcomments::leading(arena, &parts.commented()[1..], &indent))
        .unwrap_or_default();
    comments.extend(keptcomments::leading(arena, &[&*next], &indent));
    let loop_names = loop_names(foreach_node);
    let Node::StmtForeach(foreach) = &*foreach_node else {
        return false;
    };
    let trivia = foreach.foreach_tkn.and_then(|token| token.free_floating);
    let Node::StmtReturn(final_return) = next else {
        return false;
    };
    let Some(return_tkn) = final_return.return_tkn else {
        return false;
    };
    let Some(mut call) = build_call(arena, foreach_node, shape) else {
        return false;
    };
    final_return.return_tkn = Some(tokens::with_trivia(arena, return_tkn, trivia));
    set_leading_trivia(arena, &mut call, tokens::whitespace(arena, " "));
    final_return.expr = Some(call);
    keptcomments::append(arena, next, &comments);
    drop_loop_variable_docs(arena, next, &loop_names);
    true
}

/// The key and value variables of the loop.
fn loop_names<'a>(foreach_node: &Node<'a>) -> Vec<&'a str> {
    read_loop(foreach_node)
        .map(|parts| parts.key_name.into_iter().chain([parts.value_name]).collect())
        .unwrap_or_default()
}

/// Drops a lone `/** @var Type $item */` naming a loop variable, which does not exist outside the arrow function. One
/// with a description stays.
fn drop_loop_variable_docs<'a>(arena: &'a Arena, statement: &mut Node<'a>, loop_names: &[&str]) {
    keptcomments::drop_docs(arena, statement, &|doc| {
        let Some(inner) = doc.strip_prefix("/**").and_then(|doc| doc.strip_suffix("*/")) else {
            return false;
        };
        let inner = inner.trim_matches(|character: char| character.is_whitespace() || character == '*');
        let Some(tag) = inner
            .strip_prefix("@var")
            .filter(|tag| tag.starts_with(char::is_whitespace))
        else {
            return false;
        };
        !tag.contains(['@', '\n'])
            && tag
                .rsplit_once(char::is_whitespace)
                .is_some_and(|(type_text, name)| !type_text.trim().is_empty() && loop_names.contains(&name))
    });
}

/// Turns the loop into `function($items, fn($value[, $key]) => cond)`.
fn build_call<'a>(arena: &'a Arena, foreach_node: &mut Node<'a>, shape: &Shape) -> Option<Node<'a>> {
    let foreach_indent = indentation(foreach_node);
    let Node::StmtForeach(foreach) = foreach_node else {
        return None;
    };
    let if_slot = only_statement_mut(foreach.stmt.as_mut())?;
    let if_indent = indentation(if_slot);
    let Node::StmtIf(if_node) = if_slot else {
        return None;
    };
    foreach.expr.as_ref()?;
    let value_parameter = parameter(arena, foreach.var.as_ref()?, None);
    let key_used = variable_name(foreach.key.as_ref()).is_some_and(|key_name| {
        if_node
            .cond
            .as_ref()
            .is_some_and(|condition| variablescope::count_variable(condition, key_name) > 0)
    });

    let mut condition = if_node.cond.take()?;
    nodewalk::reindent(arena, &mut condition, &if_indent, &foreach_indent);
    if shape.negate {
        condition = negate(arena, condition);
    }
    set_leading_trivia(arena, &mut condition, tokens::whitespace(arena, " "));

    let mut parameters = ArenaVec::new_in(arena);
    parameters.push(value_parameter);
    let mut separators = ArenaVec::new_in(arena);
    if key_used && let Some(key) = foreach.key.as_ref() {
        parameters.push(parameter(arena, key, Some(" ")));
        separators.push(tokens::char_token(arena, b','));
    }

    let arrow_function = ExprArrowFunction {
        fn_tkn: Some(tokens::with_trivia(
            arena,
            tokens::token(arena, TokenId::T_FN, "fn"),
            tokens::whitespace(arena, " "),
        )),
        open_parenthesis_tkn: Some(tokens::char_token(arena, b'(')),
        params: Some(parameters),
        separator_tkns: (!separators.is_empty()).then_some(separators),
        close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
        double_arrow_tkn: Some(tokens::with_trivia(
            arena,
            tokens::token(arena, TokenId::T_DOUBLE_ARROW, "=>"),
            tokens::whitespace(arena, " "),
        )),
        expr: Some(condition),
        ..Default::default()
    }
    .node(arena);

    let mut iterated = foreach.expr.take()?;
    set_leading_trivia(arena, &mut iterated, None);

    Some(funccall::new(arena, shape.function, vec![iterated, arrow_function]))
}

/// Flips a condition, dropping an existing `!` (and the parentheses it held) rather than stacking a
/// second one.
fn negate<'a>(arena: &'a Arena, condition: Node<'a>) -> Node<'a> {
    let mut condition = match condition {
        Node::ExprBooleanNot(not) => {
            let inner = not.expr.take();
            return match inner {
                Some(Node::ExprBrackets(brackets)) => match brackets.expr.take() {
                    Some(expr) => expr,
                    None => Node::ExprBrackets(brackets),
                },
                Some(expr) => expr,
                None => Node::ExprBooleanNot(not),
            };
        }
        other => other,
    };
    if !binds_tighter_than_not(&condition) {
        condition = wrap(arena, condition);
    }
    ExprBooleanNot {
        exclamation_tkn: Some(tokens::char_token(arena, b'!')),
        expr: Some(condition),
        ..Default::default()
    }
    .node(arena)
}

/// Whether an expression stays one operand behind a `!`: it and every operand along its right edge
/// bind tighter.
fn binds_tighter_than_not(node: &Node<'_>) -> bool {
    match node {
        Node::ExprThrow(_)
        | Node::ExprArrowFunction(_)
        | Node::ExprInclude(_)
        | Node::ExprIncludeOnce(_)
        | Node::ExprRequire(_)
        | Node::ExprRequireOnce(_)
        | Node::ExprBinaryLogicalOr(_)
        | Node::ExprBinaryLogicalXor(_)
        | Node::ExprBinaryLogicalAnd(_)
        | Node::ExprPrint(_)
        | Node::ExprYield(_)
        | Node::ExprYieldFrom(_)
        | Node::ExprAssign(_)
        | Node::ExprAssignReference(_)
        | Node::ExprAssignBitwiseAnd(_)
        | Node::ExprAssignBitwiseOr(_)
        | Node::ExprAssignBitwiseXor(_)
        | Node::ExprAssignCoalesce(_)
        | Node::ExprAssignConcat(_)
        | Node::ExprAssignDiv(_)
        | Node::ExprAssignMinus(_)
        | Node::ExprAssignMod(_)
        | Node::ExprAssignMul(_)
        | Node::ExprAssignPlus(_)
        | Node::ExprAssignPow(_)
        | Node::ExprAssignShiftLeft(_)
        | Node::ExprAssignShiftRight(_)
        | Node::ExprTernary(_)
        | Node::ExprBinaryCoalesce(_)
        | Node::ExprBinaryBooleanOr(_)
        | Node::ExprBinaryBooleanAnd(_)
        | Node::ExprBinaryBitwiseOr(_)
        | Node::ExprBinaryBitwiseXor(_)
        | Node::ExprBinaryBitwiseAnd(_)
        | Node::ExprBinaryEqual(_)
        | Node::ExprBinaryNotEqual(_)
        | Node::ExprBinaryIdentical(_)
        | Node::ExprBinaryNotIdentical(_)
        | Node::ExprBinarySpaceship(_)
        | Node::ExprBinarySmaller(_)
        | Node::ExprBinarySmallerOrEqual(_)
        | Node::ExprBinaryGreater(_)
        | Node::ExprBinaryGreaterOrEqual(_)
        | Node::ExprBinaryConcat(_)
        | Node::ExprBinaryShiftLeft(_)
        | Node::ExprBinaryShiftRight(_)
        | Node::ExprBinaryPlus(_)
        | Node::ExprBinaryMinus(_)
        | Node::ExprBinaryMul(_)
        | Node::ExprBinaryDiv(_)
        | Node::ExprBinaryMod(_)
        | Node::ExprBooleanNot(_) => false,
        Node::ExprBitwiseNot(n) => n.expr.as_ref().is_none_or(binds_tighter_than_not),
        Node::ExprUnaryMinus(n) => n.expr.as_ref().is_none_or(binds_tighter_than_not),
        Node::ExprUnaryPlus(n) => n.expr.as_ref().is_none_or(binds_tighter_than_not),
        Node::ExprErrorSuppress(n) => n.expr.as_ref().is_none_or(binds_tighter_than_not),
        Node::ExprCastArray(n) => n.expr.as_ref().is_none_or(binds_tighter_than_not),
        Node::ExprCastBool(n) => n.expr.as_ref().is_none_or(binds_tighter_than_not),
        Node::ExprCastDouble(n) => n.expr.as_ref().is_none_or(binds_tighter_than_not),
        Node::ExprCastInt(n) => n.expr.as_ref().is_none_or(binds_tighter_than_not),
        Node::ExprCastObject(n) => n.expr.as_ref().is_none_or(binds_tighter_than_not),
        Node::ExprCastString(n) => n.expr.as_ref().is_none_or(binds_tighter_than_not),
        Node::ExprCastUnset(n) => n.expr.as_ref().is_none_or(binds_tighter_than_not),
        Node::ExprBinaryPow(n) => n.right.as_ref().is_none_or(binds_tighter_than_not),
        Node::ExprClone(n) => n.expr.as_ref().is_none_or(binds_tighter_than_not),
        _ => true,
    }
}

/// Puts parentheses around an expression, the opening one taking over its leading trivia.
fn wrap<'a>(arena: &'a Arena, mut expr: Node<'a>) -> Node<'a> {
    let trivia = leading_token(&expr).and_then(|leading| leading.free_floating);
    set_leading_trivia(arena, &mut expr, None);
    ExprBrackets {
        open_parenthesis_tkn: Some(tokens::with_trivia(arena, tokens::char_token(arena, b'('), trivia)),
        expr: Some(expr),
        close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
        ..Default::default()
    }
    .node(arena)
}

fn parameter<'a>(arena: &'a Arena, variable: &Node<'a>, leading: Option<&str>) -> Node<'a> {
    let mut cloned = nodewalk::clone(arena, variable);
    let trivia = leading.and_then(|leading| tokens::whitespace(arena, leading));
    set_leading_trivia(arena, &mut cloned, trivia);
    Parameter {
        var: Some(cloned),
        ..Default::default()
    }
    .node(arena)
}

fn parameters<'t, 'a>(function: &'t Node<'a>) -> &'t [Node<'a>] {
    let parameters = match function {
        Node::StmtFunction(node) => &node.params,
        Node::StmtClassMethod(node) => &node.params,
        Node::ExprClosure(node) => &node.params,
        Node::ExprArrowFunction(node) => &node.params,
        _ => return &[],
    };
    parameters.as_deref().unwrap_or_default()
}

/// Unwraps a block holding a single statement.
fn only_statement<'t, 'a>(node: Option<&'t Node<'a>>) -> Option<&'t Node<'a>> {
    match node? {
        Node::StmtStmtList(list) => match list.stmts.as_deref().unwrap_or_default() {
            [only] => Some(only),
            _ => None,
        },
        other => Some(other),
    }
}

fn only_statement_mut<'t, 'a>(node: Option<&'t mut Node<'a>>) -> Option<&'t mut Node<'a>> {
    match node? {
        Node::StmtStmtList(list) => match list.stmts.as_deref_mut().unwrap_or_default() {
            [only] => Some(only),
            _ => None,
        },
        other => Some(other),
    }
}

fn variable_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::ExprVariable(variable)) = node else {
        return None;
    };
    identifier_name(variable.name.as_ref())
}
