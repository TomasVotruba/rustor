//! Tracks the writes of one function body to keep the kinds they preserve.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{ExprAssign, ExprFunctionCall, Node};

use super::{
    BY_VALUE_FUNCTIONS, Kind, Resolver, Scope, address, arithmetic, division, is_function_call,
    nullable_parameter_kind, parameter_kind, root_variable, slice, variable_name,
};
use crate::rule::internal::nodeutil::text;
use crate::rule::internal::nodewalk::inspect;
use crate::rule::internal::variablescope::has_hidden_access;
use crate::rule::internal::{funccall, nativefunction};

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
    /// The index of the top-level statement making the write
    statement: usize,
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
        if kinds.is_empty() && nullable.is_empty() && seeds.is_empty() {
            return;
        }
        if body.iter().any(has_hidden_access) {
            return;
        }

        let index = self.scopes.len();
        self.scopes.push(Scope {
            kinds,
            ..Scope::default()
        });
        let mut writes: Vec<Write<'t, 'a>> = Vec::new();
        let mut safe_arguments = HashSet::new();
        let mut opaque = false;

        for (statement_index, statement) in body.iter().enumerate() {
            let writes_before = writes.len();
            let variable_scopes = &mut self.variable_scopes;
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
                        if is_function_call(call, BY_VALUE_FUNCTIONS) {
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
            for write in &mut writes[writes_before..] {
                write.statement = statement_index;
            }
        }
        if opaque {
            self.scopes[index].kinds.clear();
            return;
        }

        // a local holds its seed value only once the seed statement has run
        for seed in &seeds {
            self.scopes[index].defined_from.insert(seed.name.to_string(), seed.end);
            let kind = self.kind(seed.value);
            if kind != Kind::Unknown {
                self.scopes[index].kinds.insert(seed.name.to_string(), kind);
            }
        }

        self.analyse_sole_writes(nullable, &seeds, &writes, index);

        // a write that only keeps the type given the other variables' types may
        // fall once one of those variables drops out, so repeat until stable
        let mut changed = true;
        while changed {
            changed = false;
            for write in &writes {
                let Some(&kind) = self.scopes[index].kinds.get(&write.name) else {
                    continue;
                };
                if self.keeps(write, kind) {
                    continue;
                }
                self.scopes[index].kinds.remove(&write.name);
                changed = true;
            }
        }

        self.analyse_flow(params, body, &writes, index);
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
            self.scopes[index].values.insert(seed.name.to_string(), seed.value);
            if let Node::ExprMethodCall(call) = seed.value
                && let Some(&kind) = self.nullable_method_calls.get(&address(&**call))
            {
                nullable.insert(seed.name.to_string(), kind);
            }
        }
        self.scopes[index].nullable = nullable;
    }

    /// Types the reads of a local that is reassigned to another type: a read
    /// takes the kind of the last top-level assignment before it, when no
    /// other write to the local runs in between. A local written any other way
    /// (by reference, unset, foreach, ...) may be retyped through an alias, so
    /// it is left out, as is a by-reference parameter.
    fn analyse_flow(&mut self, params: &'t [Node<'a>], body: &'t [Node<'a>], writes: &[Write<'t, 'a>], index: usize) {
        let mut candidates: HashSet<&str> = HashSet::new();
        for statement in body {
            let Some((name, assign)) = top_level_assign(statement) else {
                continue;
            };
            if name.is_empty() || name == "$this" || name.starts_with("$_") || name == "$GLOBALS" {
                continue;
            }
            if self.scopes[index].kinds.contains_key(name) || self.kind_of(assign.expr.as_ref()) == Kind::Unknown {
                continue;
            }
            candidates.insert(name);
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
        let mut write_counts: HashMap<(&str, usize), usize> = HashMap::new();
        for write in writes {
            if !candidates.contains(write.name.as_str()) {
                continue;
            }
            if write.kind == WriteKind::Invalidate || write.kind == WriteKind::Dim {
                candidates.remove(write.name.as_str());
                continue;
            }
            *write_counts.entry((write.name.as_str(), write.statement)).or_default() += 1;
        }
        if candidates.is_empty() {
            return;
        }

        let mut current: HashMap<&str, Kind> = HashMap::new();
        for (statement_index, statement) in body.iter().enumerate() {
            let assigned = top_level_assign(statement);
            let name = assigned.map(|(name, _)| name).unwrap_or_default();
            if !current.is_empty() {
                let assigned_variable = match assigned.and_then(|(_, assign)| assign.var.as_ref()) {
                    Some(Node::ExprVariable(variable)) => Some(address(&**variable)),
                    _ => None,
                };
                let variable_scopes = &self.variable_scopes;
                let flow_kinds = &mut self.flow_kinds;
                inspect(statement, &mut |node| match node {
                    Node::StmtFunction(_) | Node::ExprArrowFunction(_) | Node::ExprClosure(_) | Node::StmtClass(_) => {
                        false
                    }
                    Node::ExprVariable(variable) => {
                        let read_name = variable_name(variable);
                        let id = address(&**variable);
                        if let Some(&kind) = current.get(read_name)
                            && variable_scopes.get(&id) == Some(&index)
                            && assigned_variable != Some(id)
                            && only_own_assignment(&write_counts, read_name, statement_index, name)
                        {
                            flow_kinds.insert(id, kind);
                        }
                        true
                    }
                    _ => true,
                });
            }
            for &candidate in &candidates {
                if write_counts
                    .get(&(candidate, statement_index))
                    .is_none_or(|&count| count == 0)
                {
                    continue;
                }
                if candidate == name
                    && only_own_assignment(&write_counts, candidate, statement_index, name)
                    && let Some((_, assign)) = assigned
                {
                    let kind = self.kind_of(assign.expr.as_ref());
                    if kind != Kind::Unknown {
                        current.insert(candidate, kind);
                        continue;
                    }
                }
                current.remove(candidate);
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
fn only_own_assignment(
    write_counts: &HashMap<(&str, usize), usize>,
    name: &str,
    statement: usize,
    assigned: &str,
) -> bool {
    let count = write_counts.get(&(name, statement)).copied().unwrap_or_default();
    count == 0 || (count == 1 && name == assigned)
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
/// write, an array dim or property of one keeps only an array.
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
        return vec![write(name, kind, value)];
    }
    let Some(variable) = root_variable(target) else {
        return invalidate_all(Some(target));
    };
    if matches!(target, Node::ExprArrayDimFetch(_)) && kind != WriteKind::Invalidate {
        return vec![write(variable_name(variable), WriteKind::Dim, None)];
    }
    vec![write(variable_name(variable), WriteKind::Invalidate, None)]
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
        if let Node::ExprVariable(variable) = child {
            let name = variable_name(variable);
            if !name.is_empty() {
                writes.push(write(name, WriteKind::Invalidate, None));
            }
        }
        true
    });
    writes
}

fn write<'t, 'a>(name: &str, kind: WriteKind, value: Option<&'t Node<'a>>) -> Write<'t, 'a> {
    Write {
        name: name.to_string(),
        kind,
        value,
        statement: 0,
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
