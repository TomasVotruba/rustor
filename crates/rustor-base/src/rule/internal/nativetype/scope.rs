//! Tracks the writes of one function body to keep the kinds they preserve.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use php_parser::ast::{ExprAssign, ExprFunctionCall, ExprVariable, Node, ScalarString};

use super::{
    BY_VALUE_FUNCTIONS, Kind, Resolver, Scope, address, arithmetic, division, is_function_call,
    nullable_parameter_kind, parameter_kind, root_variable, slice, variable_name,
};
use crate::rule::internal::nodeutil::text;
use crate::rule::internal::nodewalk::inspect;
use crate::rule::internal::variablescope::has_hidden_access;
use crate::rule::internal::{funccall, nativefunction, phpstring};

/// Native functions, lowercased, that take an array by reference only to move
/// its internal pointer, so passing a variable to one keeps its kind and value.
const POINTER_FUNCTIONS: &[&str] = &["end", "next", "prev", "reset"];

/// How a write affects a variable's kind.
#[derive(Clone, Copy, PartialEq, Eq)]
enum WriteKind {
    Invalidate,
    Assign,
    Plus,
    Minus,
    Mul,
    Div,
    IncDec,
    Dim,
    Concat,
}

struct Write<'t, 'a> {
    name: String,
    kind: WriteKind,
    value: Option<&'t Node<'a>>,
    /// Where the written variable starts, to find the statement making the write
    position: Option<i32>,
}

struct Seed<'t, 'a> {
    name: &'a str,
    value: &'t Node<'a>,
    end: i32,
}

impl<'t, 'a> Resolver<'t, 'a> {
    /// Records the kind of every typed parameter of one function body, and of
    /// every local first assigned by a top-level statement, that all writes
    /// keep at that type.
    pub(super) fn analyse(
        &mut self,
        params: &'t [Node<'a>],
        body: &'t [Node<'a>],
        by_value_call: Option<&dyn Fn(&Node<'a>) -> bool>,
    ) {
        let mut kinds = HashMap::new();
        let mut nullable = HashMap::new();
        let mut parameter_names = HashSet::new();
        for parameter in params {
            let Node::Parameter(parameter) = parameter else {
                continue;
            };
            if let Some(Node::ExprVariable(variable)) = &parameter.var {
                parameter_names.insert(variable_name(variable));
            }
            if let Some((name, kind)) = parameter_kind(parameter) {
                kinds.insert(name.to_string(), kind);
            }
            if let Some((name, kind)) = nullable_parameter_kind(parameter) {
                nullable.insert(name.to_string(), kind);
            }
        }
        let seeds = local_seeds(body, &parameter_names);
        if kinds.is_empty() && nullable.is_empty() && seeds.is_empty() && !body.iter().any(has_assignment) {
            return;
        }
        if body.iter().any(has_hidden_access) {
            return;
        }

        let index = self.facts.scopes.len();
        self.facts_mut().scopes.push(Scope {
            kinds,
            ..Scope::default()
        });
        let mut writes: Vec<Write<'t, 'a>> = Vec::new();
        let mut safe_arguments = HashSet::new();
        let mut opaque = false;

        for statement in body {
            let variable_scopes = &mut self.facts_mut().variable_scopes;
            inspect(statement, &mut |node| {
                match node {
                    Node::ExprVariable(variable) => {
                        if !variable_name(variable).is_empty() {
                            variable_scopes.insert(address(&**variable), index);
                        }
                    }
                    Node::StmtFunction(_) | Node::ExprArrowFunction(_) => return false,
                    Node::ExprClosure(closure) => {
                        for use_node in slice(&closure.uses) {
                            if let Node::ExprClosureUse(closure_use) = use_node
                                && closure_use.ampersand_tkn.is_some()
                            {
                                writes.extend(invalidate_all(closure_use.var.as_ref()));
                            }
                        }
                        return false;
                    }
                    Node::StmtClass(_) => {
                        opaque = true;
                        return false;
                    }
                    Node::ExprAssign(assign) => writes.extend(target_write(
                        assign.var.as_ref(),
                        WriteKind::Assign,
                        assign.expr.as_ref(),
                    )),
                    Node::ExprAssignPlus(assign) => {
                        writes.extend(target_write(assign.var.as_ref(), WriteKind::Plus, assign.expr.as_ref()))
                    }
                    Node::ExprAssignMinus(assign) => writes.extend(target_write(
                        assign.var.as_ref(),
                        WriteKind::Minus,
                        assign.expr.as_ref(),
                    )),
                    Node::ExprAssignMul(assign) => {
                        writes.extend(target_write(assign.var.as_ref(), WriteKind::Mul, assign.expr.as_ref()))
                    }
                    Node::ExprAssignDiv(assign) => {
                        writes.extend(target_write(assign.var.as_ref(), WriteKind::Div, assign.expr.as_ref()))
                    }
                    Node::ExprAssignConcat(assign) => {
                        writes.extend(target_write(assign.var.as_ref(), WriteKind::Concat, None))
                    }
                    Node::ExprAssignMod(assign) => writes.extend(invalidate_target(assign.var.as_ref())),
                    Node::ExprAssignPow(assign) => writes.extend(invalidate_target(assign.var.as_ref())),
                    Node::ExprAssignCoalesce(assign) => writes.extend(invalidate_target(assign.var.as_ref())),
                    Node::ExprAssignBitwiseAnd(assign) => writes.extend(invalidate_target(assign.var.as_ref())),
                    Node::ExprAssignBitwiseOr(assign) => writes.extend(invalidate_target(assign.var.as_ref())),
                    Node::ExprAssignBitwiseXor(assign) => writes.extend(invalidate_target(assign.var.as_ref())),
                    Node::ExprAssignShiftLeft(assign) => writes.extend(invalidate_target(assign.var.as_ref())),
                    Node::ExprAssignShiftRight(assign) => writes.extend(invalidate_target(assign.var.as_ref())),
                    Node::ExprAssignReference(assign) => {
                        writes.extend(invalidate_all(assign.var.as_ref()));
                        writes.extend(invalidate_target(assign.expr.as_ref()));
                    }
                    Node::ExprPreInc(step) => writes.extend(target_write(step.var.as_ref(), WriteKind::IncDec, None)),
                    Node::ExprPreDec(step) => writes.extend(target_write(step.var.as_ref(), WriteKind::IncDec, None)),
                    Node::ExprPostInc(step) => writes.extend(target_write(step.var.as_ref(), WriteKind::IncDec, None)),
                    Node::ExprPostDec(step) => writes.extend(target_write(step.var.as_ref(), WriteKind::IncDec, None)),
                    Node::StmtForeach(foreach) => {
                        writes.extend(invalidate_all(foreach.key.as_ref()));
                        writes.extend(invalidate_all(foreach.var.as_ref()));
                    }
                    Node::ExprList(_) | Node::StmtUnset(_) | Node::StmtGlobal(_) | Node::StmtStatic(_) => {
                        writes.extend(invalidate_all(Some(node)))
                    }
                    Node::ExprArrayItem(item) => {
                        if item.ampersand_tkn.is_some() {
                            writes.extend(invalidate_all(item.val.as_ref()));
                        }
                    }
                    Node::StmtCatch(catch) => writes.extend(invalidate_all(catch.var.as_ref())),
                    Node::ExprFunctionCall(call) => {
                        if is_function_call(call, BY_VALUE_FUNCTIONS) || is_function_call(call, POINTER_FUNCTIONS) {
                            mark_arguments(slice(&call.args), &mut safe_arguments);
                        } else {
                            mark_by_value_native_arguments(call, &mut safe_arguments);
                        }
                    }
                    Node::ExprMethodCall(call) => {
                        if by_value_call.is_some_and(|approve| approve(node)) {
                            mark_arguments(slice(&call.args), &mut safe_arguments);
                        }
                    }
                    Node::ExprStaticCall(call) => {
                        if by_value_call.is_some_and(|approve| approve(node)) {
                            mark_arguments(slice(&call.args), &mut safe_arguments);
                        }
                    }
                    Node::Argument(argument) => {
                        // an array literal, an interpolated string or a computed value
                        // cannot bind a by-reference parameter, so the variables inside it
                        // keep their kind; an `&$item` in an array is caught as an item
                        if !argument.expr.as_ref().is_some_and(is_rvalue_literal)
                            && !safe_arguments.contains(&address(&**argument))
                            && !argument.expr.as_ref().is_some_and(is_computed_value)
                        {
                            writes.extend(invalidate_target(argument.expr.as_ref()));
                        }
                    }
                    _ => {}
                }
                true
            });
        }
        if opaque {
            self.facts_mut().scopes[index].kinds.clear();
            return;
        }
        if self.options.native_functions {
            self.facts_mut().scopes[index].callees = callees(&writes, &parameter_names);
        }

        // a local holds its seed value only once the seed statement has run
        for seed in &seeds {
            self.facts_mut().scopes[index]
                .defined_from
                .insert(seed.name.to_string(), seed.end);
        }
        // the seed values come first: the kind of a seed may read an earlier one
        self.analyse_sole_writes(nullable, &seeds, &writes, index);
        for seed in &seeds {
            let kind = self.kind(seed.value);
            if kind != Kind::Unknown {
                self.facts_mut().scopes[index].kinds.insert(seed.name.to_string(), kind);
            }
        }

        // a write that only keeps the type given the other variables' types may
        // fall once one of those variables drops out, so repeat until stable
        let mut changed = true;
        while changed {
            changed = false;
            for write in &writes {
                let Some(&kind) = self.facts.scopes[index].kinds.get(&write.name) else {
                    continue;
                };
                if self.keeps(write, kind) {
                    continue;
                }
                self.facts_mut().scopes[index].kinds.remove(&write.name);
                changed = true;
            }
        }

        self.analyse_flow(params, body, &writes, index);
        if self.options.merged_writes && !body.iter().any(has_goto) {
            self.analyse_merged_writes(&writes, &parameter_names, index);
        }
    }

    /// Types the reads of a local that come after its first write when every
    /// write assigns it one kind, wherever the writes sit: whichever ran last,
    /// the local holds that kind.
    fn analyse_merged_writes(&mut self, writes: &[Write<'t, 'a>], parameter_names: &HashSet<&str>, index: usize) {
        let mut by_name: HashMap<&str, std::vec::Vec<&Write<'t, 'a>>> = HashMap::new();
        for write in writes {
            by_name.entry(write.name.as_str()).or_default().push(write);
        }
        by_name.retain(|name, writes| {
            !parameter_names.contains(name)
                && *name != "$this"
                && !self.facts.scopes[index].kinds.contains_key(*name)
                && writes.iter().all(|write| {
                    write.position.is_some() && matches!(write.kind, WriteKind::Assign | WriteKind::Concat)
                })
        });
        // a value may read another merged local, so repeat until stable
        let mut changed = true;
        while changed {
            changed = false;
            for (name, writes) in &by_name {
                if self.facts.scopes[index].merged.contains_key(*name) {
                    continue;
                }
                let mut kinds = writes.iter().map(|write| match write.kind {
                    WriteKind::Concat => Kind::String,
                    _ => self.kind_of(write.value),
                });
                let first = kinds.next().unwrap_or_default();
                if first == Kind::Unknown || !kinds.all(|kind| kind == first) {
                    continue;
                }
                let from = writes
                    .iter()
                    .filter_map(|write| write.position)
                    .min()
                    .unwrap_or_default();
                self.facts_mut().scopes[index]
                    .merged
                    .insert(name.to_string(), (first, from));
                changed = true;
            }
        }
    }

    /// Keeps the nullable parameters nothing writes, and records the seed
    /// value of each local no other write touches.
    fn analyse_sole_writes(
        &mut self,
        mut nullable: HashMap<String, Kind>,
        seeds: &[Seed<'t, 'a>],
        writes: &[Write<'t, 'a>],
        index: usize,
    ) {
        let mut write_counts: HashMap<&str, usize> = HashMap::new();
        for write in writes {
            *write_counts.entry(write.name.as_str()).or_default() += 1;
        }
        nullable.retain(|name, _| !write_counts.contains_key(name.as_str()));
        for seed in seeds {
            if write_counts.get(seed.name).copied() != Some(1) {
                continue;
            }
            if let Some(values) = self.values.get_mut() {
                values
                    .seeds
                    .entry(index)
                    .or_default()
                    .insert(seed.name.to_string(), seed.value);
            }
            if let Node::ExprMethodCall(call) = seed.value
                && let Some(&kind) = self.facts.nullable_method_calls.get(&address(&**call))
            {
                nullable.insert(seed.name.to_string(), kind);
            }
        }
        self.facts_mut().scopes[index].nullable = nullable;
    }

    /// Types the reads of a local that is reassigned, in the body or in any
    /// block, case or catch inside it: a read takes the kind and the value of
    /// the last assignment statement before it in the same statement list,
    /// when no other write to the local runs in between. A local written any
    /// other way (by reference, unset, foreach, ...) may be retyped through an
    /// alias, so it is left out, as is a by-reference parameter. A goto may
    /// jump past an assignment, so none count then.
    fn analyse_flow(&mut self, params: &'t [Node<'a>], body: &'t [Node<'a>], writes: &[Write<'t, 'a>], index: usize) {
        if body.iter().any(has_goto) {
            return;
        }
        let mut candidates: HashSet<&'a str> = HashSet::new();
        for statement in body {
            inspect(statement, &mut |node| match node {
                Node::StmtFunction(_) | Node::ExprArrowFunction(_) | Node::ExprClosure(_) | Node::StmtClass(_) => false,
                _ => {
                    if let Some((name, _)) = top_level_assign(node)
                        && !name.is_empty()
                        && name != "$this"
                        && !name.starts_with("$_")
                        && name != "$GLOBALS"
                    {
                        candidates.insert(name);
                    }
                    true
                }
            });
        }
        if candidates.is_empty() {
            return;
        }
        for parameter in params {
            if let Node::Parameter(parameter) = parameter
                && parameter.ampersand_tkn.is_some()
                && let Some(Node::ExprVariable(variable)) = &parameter.var
            {
                candidates.remove(variable_name(variable));
            }
        }
        for write in writes {
            if write.kind == WriteKind::Invalidate || write.kind == WriteKind::Dim || write.position.is_none() {
                candidates.remove(write.name.as_str());
            }
        }
        if candidates.is_empty() {
            return;
        }
        let mut positions: Vec<(i32, &str)> = writes
            .iter()
            .filter(|write| candidates.contains(write.name.as_str()))
            .filter_map(|write| Some((write.position?, write.name.as_str())))
            .collect();
        positions.sort_unstable();
        self.analyse_list_flow(body, &candidates, &positions, index);
    }

    /// Types the reads of one statement list, then of the lists nested in its statements.
    fn analyse_list_flow(
        &mut self,
        list: &'t [Node<'a>],
        candidates: &HashSet<&'a str>,
        positions: &[(i32, &str)],
        index: usize,
    ) {
        let mut kinds: HashMap<&str, Kind> = HashMap::new();
        let mut values: HashMap<&str, &'t Node<'a>> = HashMap::new();
        for statement in list {
            let Some(counts) = write_counts(statement, positions) else {
                kinds.clear();
                values.clear();
                continue;
            };
            let assigned = top_level_assign(statement).filter(|(name, _)| candidates.contains(name));
            let name = assigned.map(|(name, _)| name).unwrap_or_default();
            if !kinds.is_empty() || !values.is_empty() {
                let assigned_variable = match assigned.and_then(|(_, assign)| assign.var.as_ref()) {
                    Some(Node::ExprVariable(variable)) => Some(address(&**variable)),
                    _ => None,
                };
                let facts = Rc::make_mut(&mut self.facts);
                let variable_scopes = &facts.variable_scopes;
                let flow_kinds = &mut facts.flow_kinds;
                let mut flow_values = self.values.get_mut().map(|values| &mut values.flow);
                inspect(statement, &mut |node| match node {
                    Node::StmtFunction(_) | Node::ExprArrowFunction(_) | Node::ExprClosure(_) | Node::StmtClass(_) => {
                        false
                    }
                    Node::ExprVariable(variable) => {
                        let read_name = variable_name(variable);
                        let id = address(&**variable);
                        if variable_scopes.get(&id) == Some(&index)
                            && assigned_variable != Some(id)
                            && only_own_assignment(&counts, read_name, name)
                        {
                            if let Some(&kind) = kinds.get(read_name) {
                                flow_kinds.insert(id, kind);
                            }
                            if let Some(&value) = values.get(read_name)
                                && let Some(flow_values) = flow_values.as_mut()
                            {
                                flow_values.insert(id, value);
                            }
                        }
                        true
                    }
                    _ => true,
                });
            }
            for nested in nested_lists(statement) {
                self.analyse_list_flow(nested, candidates, positions, index);
            }
            for (&written, &count) in &counts {
                if count == 0 {
                    continue;
                }
                if written == name
                    && count == 1
                    && let Some((_, assign)) = assigned
                    && let Some(value) = assign.expr.as_ref()
                {
                    let kind = self.kind(value);
                    if kind == Kind::Unknown {
                        kinds.remove(written);
                    } else {
                        kinds.insert(written, kind);
                    }
                    values.insert(written, value);
                    continue;
                }
                values.remove(written);
                if self.options.merged_writes && count == 1 && top_level_concat_assign(statement) == Some(written) {
                    kinds.insert(written, Kind::String);
                    continue;
                }
                kinds.remove(written);
            }
        }
    }

    /// Whether a write leaves a variable of the given kind at it.
    fn keeps(&self, write: &Write<'t, 'a>, kind: Kind) -> bool {
        match write.kind {
            WriteKind::Assign => self.kind_of(write.value) == kind,
            WriteKind::Plus | WriteKind::Minus | WriteKind::Mul => arithmetic(kind, self.kind_of(write.value)) == kind,
            WriteKind::Div => division(kind, self.kind_of(write.value), write.value) == kind,
            WriteKind::IncDec => kind.is_number(),
            WriteKind::Dim => kind == Kind::Array,
            WriteKind::Concat => kind == Kind::String,
            WriteKind::Invalidate => false,
        }
    }
}

/// The lowercased function names each local holds, when every write to it
/// assigns a plain function name literal; parameters left out.
fn callees(writes: &[Write<'_, '_>], parameter_names: &HashSet<&str>) -> HashMap<String, std::vec::Vec<String>> {
    let mut callees: HashMap<String, std::vec::Vec<String>> = HashMap::new();
    let mut rejected: HashSet<&str> = HashSet::new();
    for write in writes {
        let literal = match (write.kind, write.value) {
            (WriteKind::Assign, Some(Node::ScalarString(string))) => function_name_literal(string),
            _ => None,
        };
        match literal {
            Some(name) if !parameter_names.contains(write.name.as_str()) => {
                callees.entry(write.name.clone()).or_default().push(name)
            }
            _ => {
                rejected.insert(write.name.as_str());
            }
        }
    }
    callees.retain(|name, _| !rejected.contains(name.as_str()));
    callees
}

/// The lowercased function name a string literal holds, when it is a plain identifier.
fn function_name_literal(string: &ScalarString<'_>) -> Option<String> {
    let (value, _) = phpstring::decode(string.value.unwrap_or_default())?;
    let name = std::str::from_utf8(&value).ok()?;
    let mut bytes = name.bytes();
    let plain = bytes
        .next()
        .is_some_and(|first| first == b'_' || first.is_ascii_alphabetic())
        && bytes.all(|byte| byte == b'_' || byte.is_ascii_alphanumeric());
    plain.then(|| name.to_ascii_lowercase())
}

/// Marks the leading positional arguments of a native function call bound to a by-value parameter.
fn mark_by_value_native_arguments(call: &ExprFunctionCall<'_>, safe_arguments: &mut HashSet<usize>) {
    let Some(part) = funccall::single_name_part(call.function.as_ref()) else {
        return;
    };
    let Some(parameters) = nativefunction::parameters(text(part.value)) else {
        return;
    };
    for (position, argument) in slice(&call.args).iter().enumerate() {
        let Node::Argument(argument) = argument else {
            return;
        };
        if argument.name.is_some() || argument.variadic_tkn.is_some() {
            return;
        }
        let parameter = parameters
            .get(position)
            .or_else(|| parameters.last().filter(|parameter| parameter.variadic));
        match parameter {
            Some(parameter) if !parameter.by_reference => {
                safe_arguments.insert(address(&**argument));
            }
            _ => return,
        }
    }
}

fn mark_arguments(arguments: &[Node<'_>], safe_arguments: &mut HashSet<usize>) {
    for argument in arguments {
        if let Node::Argument(argument) = argument {
            safe_arguments.insert(address(&**argument));
        }
    }
}

/// Whether a statement writes a local at most by its own top-level
/// assignment, which runs after every read in it.
fn only_own_assignment(write_counts: &HashMap<&str, usize>, name: &str, assigned: &str) -> bool {
    let count = write_counts.get(name).copied().unwrap_or_default();
    count == 0 || (count == 1 && name == assigned)
}

/// How many times a statement writes each tracked local, from the sorted
/// positions of the writes; none for a statement without a position.
fn write_counts<'p>(statement: &Node<'_>, positions: &[(i32, &'p str)]) -> Option<HashMap<&'p str, usize>> {
    let span = statement.position()?;
    let first = positions.partition_point(|&(position, _)| position < span.start_pos);
    let mut counts = HashMap::new();
    for &(position, name) in &positions[first..] {
        if position >= span.end_pos {
            break;
        }
        *counts.entry(name).or_default() += 1;
    }
    Some(counts)
}

/// The statement lists right inside a statement - a block, a case, a try, a
/// catch or a finally - leaving out function, closure and class bodies and the
/// lists nested deeper inside those found.
fn nested_lists<'t, 'a>(statement: &'t Node<'a>) -> std::vec::Vec<&'t [Node<'a>]> {
    let mut lists = std::vec::Vec::new();
    inspect(statement, &mut |node| {
        let list = match node {
            Node::StmtFunction(_) | Node::ExprArrowFunction(_) | Node::ExprClosure(_) | Node::StmtClass(_) => {
                return false;
            }
            Node::StmtStmtList(block) => &block.stmts,
            Node::StmtCase(case) => &case.stmts,
            Node::StmtDefault(default) => &default.stmts,
            Node::StmtCatch(catch) => &catch.stmts,
            Node::StmtFinally(finally) => &finally.stmts,
            Node::StmtTry(statement) => {
                lists.push(slice(&statement.stmts));
                for catch in slice(&statement.catches) {
                    if let Node::StmtCatch(catch) = catch {
                        lists.push(slice(&catch.stmts));
                    }
                }
                if let Some(Node::StmtFinally(finally)) = &statement.finally {
                    lists.push(slice(&finally.stmts));
                }
                return false;
            }
            _ => return true,
        };
        lists.push(slice(list));
        false
    });
    lists
}

/// The variable a statement plainly assigns, with the assignment.
fn top_level_assign<'t, 'a>(statement: &'t Node<'a>) -> Option<(&'a str, &'t ExprAssign<'a>)> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let Some(Node::ExprAssign(assign)) = &expression.expr else {
        return None;
    };
    let Some(Node::ExprVariable(variable)) = &assign.var else {
        return None;
    };
    Some((variable_name(variable), assign))
}

/// The variable a statement plainly appends to with `.=`, which leaves a string.
fn top_level_concat_assign<'a>(statement: &Node<'a>) -> Option<&'a str> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let Some(Node::ExprAssignConcat(assign)) = &expression.expr else {
        return None;
    };
    let Some(Node::ExprVariable(variable)) = &assign.var else {
        return None;
    };
    Some(variable_name(variable))
}

/// The first write of each non-parameter local when it is a plain assignment
/// standing as a top-level statement of the body, so it runs before any later
/// statement. A goto may jump past it, so none count then.
fn local_seeds<'t, 'a>(body: &'t [Node<'a>], parameter_names: &HashSet<&str>) -> Vec<Seed<'t, 'a>> {
    if !body.iter().any(|statement| top_level_assign(statement).is_some()) || body.iter().any(has_goto) {
        return Vec::new();
    }
    let mut seeds = Vec::new();
    let mut written: HashSet<&str> = HashSet::new();
    for statement in body {
        if let Node::StmtExpression(expression) = statement
            && let Some(position) = expression.position
            && let Some((name, assign)) = top_level_assign(statement)
            && !name.is_empty()
            && name != "$this"
            && !parameter_names.contains(name)
            && !written.contains(name)
            && let Some(value) = assign.expr.as_ref()
            && !mentions(value, name)
        {
            seeds.push(Seed {
                name,
                value,
                end: position.end_pos,
            });
        }
        // any mention before the seed may be a write, so the seed is not the first
        inspect(statement, &mut |node| {
            if let Node::ExprVariable(variable) = node {
                let name = variable_name(variable);
                if !name.is_empty() {
                    written.insert(name);
                }
            }
            true
        });
    }
    seeds
}

fn has_assignment(statement: &Node<'_>) -> bool {
    let mut found = false;
    inspect(statement, &mut |node| {
        found |= matches!(node, Node::ExprAssign(_));
        !found
    });
    found
}

fn has_goto(statement: &Node<'_>) -> bool {
    let mut found = false;
    inspect(statement, &mut |node| {
        found |= matches!(node, Node::StmtGoto(_));
        !found
    });
    found
}

fn mentions(expr: &Node<'_>, name: &str) -> bool {
    let mut found = false;
    inspect(expr, &mut |node| {
        found |= matches!(node, Node::ExprVariable(variable) if variable_name(variable) == name);
        !found
    });
    found
}

/// The write an assignment target takes: a plain variable takes the given
/// write, an array dim of one keeps only an array, a property drops it.
fn target_write<'t, 'a>(
    target: Option<&'t Node<'a>>,
    kind: WriteKind,
    value: Option<&'t Node<'a>>,
) -> Vec<Write<'t, 'a>> {
    let Some(target) = target else {
        return Vec::new();
    };
    if let Node::ExprVariable(variable) = target {
        let name = variable_name(variable);
        if name.is_empty() {
            return Vec::new();
        }
        return vec![write(variable, kind, value)];
    }
    let Some(variable) = root_variable(target) else {
        return invalidate_all(Some(target));
    };
    // any write into an element, compound or by reference, keeps an array an array
    if matches!(target, Node::ExprArrayDimFetch(_)) {
        return vec![write(variable, WriteKind::Dim, None)];
    }
    vec![write(variable, WriteKind::Invalidate, None)]
}

fn invalidate_target<'t, 'a>(target: Option<&'t Node<'a>>) -> Vec<Write<'t, 'a>> {
    target_write(target, WriteKind::Invalidate, None)
}

/// Drops every variable a subtree names.
fn invalidate_all<'t, 'a>(node: Option<&Node<'a>>) -> Vec<Write<'t, 'a>> {
    let mut writes = Vec::new();
    let Some(node) = node else {
        return writes;
    };
    inspect(node, &mut |child| {
        if let Node::ExprVariable(variable) = child
            && !variable_name(variable).is_empty()
        {
            writes.push(write(variable, WriteKind::Invalidate, None));
        }
        true
    });
    writes
}

fn write<'t, 'a>(variable: &ExprVariable<'_>, kind: WriteKind, value: Option<&'t Node<'a>>) -> Write<'t, 'a> {
    Write {
        name: variable_name(variable).to_string(),
        kind,
        value,
        position: variable.position.map(|position| position.start_pos),
    }
}

/// Whether an argument is a literal no by-reference parameter can bind: an array or an interpolated string.
fn is_rvalue_literal(expr: &Node<'_>) -> bool {
    matches!(expr, Node::ExprArray(_) | Node::ScalarEncapsed(_))
}

/// Whether an argument is a value computed by a cast or an operator, which a by-reference parameter cannot
/// bind to the variables it reads.
fn is_computed_value(expr: &Node<'_>) -> bool {
    matches!(
        expr,
        Node::ExprBooleanNot(_)
            | Node::ExprBitwiseNot(_)
            | Node::ExprUnaryMinus(_)
            | Node::ExprUnaryPlus(_)
            | Node::ExprInstanceOf(_)
            | Node::ExprBinaryBitwiseAnd(_)
            | Node::ExprBinaryBitwiseOr(_)
            | Node::ExprBinaryBitwiseXor(_)
            | Node::ExprBinaryBooleanAnd(_)
            | Node::ExprBinaryBooleanOr(_)
            | Node::ExprBinaryCoalesce(_)
            | Node::ExprBinaryPipe(_)
            | Node::ExprBinaryConcat(_)
            | Node::ExprBinaryDiv(_)
            | Node::ExprBinaryEqual(_)
            | Node::ExprBinaryGreater(_)
            | Node::ExprBinaryGreaterOrEqual(_)
            | Node::ExprBinaryIdentical(_)
            | Node::ExprBinaryLogicalAnd(_)
            | Node::ExprBinaryLogicalOr(_)
            | Node::ExprBinaryLogicalXor(_)
            | Node::ExprBinaryMinus(_)
            | Node::ExprBinaryMod(_)
            | Node::ExprBinaryMul(_)
            | Node::ExprBinaryNotEqual(_)
            | Node::ExprBinaryNotIdentical(_)
            | Node::ExprBinaryPlus(_)
            | Node::ExprBinaryPow(_)
            | Node::ExprBinaryShiftLeft(_)
            | Node::ExprBinaryShiftRight(_)
            | Node::ExprBinarySmaller(_)
            | Node::ExprBinarySmallerOrEqual(_)
            | Node::ExprBinarySpaceship(_)
            | Node::ExprCastArray(_)
            | Node::ExprCastBool(_)
            | Node::ExprCastDouble(_)
            | Node::ExprCastInt(_)
            | Node::ExprCastObject(_)
            | Node::ExprCastString(_)
            | Node::ExprCastUnset(_)
            | Node::ExprCastVoid(_)
    )
}
