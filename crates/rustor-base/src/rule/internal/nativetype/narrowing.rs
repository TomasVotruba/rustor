//! Narrows a local to the native type its checks prove, as PHPStan does: an `is_*()` call or a `null`
//! comparison in an `if`/`elseif` condition, for the branch it guards, the branches after it, and the code
//! after the `if` where the branches that do not exit meet; a webmozart `Assert::*()` call, for the code after
//! it. A `false` comparison narrows a local assigned from a native function returning `T|false`. A loop, `switch`
//! or `try` forgets every local it writes; any other write forgets the local, a plain assignment of `null` makes it
//! null. An `int`
//! parameter an `if` condition proves truthy is remembered the same way.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{ExprStaticCall, ExprVariable, Node};
use php_parser::visitor::nsresolver::resolved_name;
use php_parser::visitor::walk::for_each_child;

use super::nativefunction;
use super::{
    BY_VALUE_FUNCTIONS, Kind, address, is_function_call, nullable_parameter_kind, parameter_kind, slice, variable_name,
};
use crate::rule::internal::funccall::{is_constant, single_name_part};
use crate::rule::internal::nodeutil::{identifier_name, text};
use crate::rule::internal::nodewalk::inspect;
use crate::rule::internal::variablescope::has_hidden_access;

/// The native types a local may hold, one bit each.
type Mask = u16;

const NULL: Mask = 1;
const TRUE: Mask = 1 << 1;
const FALSE: Mask = 1 << 8;
const BOOL: Mask = TRUE | FALSE;
const INT: Mask = 1 << 2;
const FLOAT: Mask = 1 << 3;
const STRING: Mask = 1 << 4;
const ARRAY: Mask = 1 << 5;
/// An object, a resource or a closed resource
const OTHER: Mask = 1 << 6;
const ALL: Mask = NULL | BOOL | INT | FLOAT | STRING | ARRAY | OTHER;
const SCALAR: Mask = BOOL | INT | FLOAT | STRING;
/// Not a type: the local is an `int` parameter proven truthy
const TRUTHY: Mask = 1 << 7;

/// The types each narrowed local may hold; a local not listed may hold any.
type State = HashMap<String, Mask>;

/// What the checks before a variable read prove about it, by the read's address.
#[derive(Default)]
pub struct Narrowings {
    /// The reads narrowed to a single scalar or array type
    pub(super) kinds: HashMap<usize, Kind>,
    /// The reads of an `int` parameter, never written, proven truthy: PHPStan types them
    /// `int<min, -1>|int<1, max>`
    pub(super) truthy_ints: HashSet<usize>,
}

pub(super) fn narrowings(root: &Node<'_>) -> Narrowings {
    let mut narrowed = Narrowings::default();
    inspect(root, &mut |node| {
        let (params, body) = match node {
            Node::StmtFunction(function) => (slice(&function.params), slice(&function.stmts)),
            Node::StmtClassMethod(method) => match &method.stmt {
                Some(Node::StmtStmtList(list)) => (slice(&method.params), slice(&list.stmts)),
                _ => return true,
            },
            Node::ExprClosure(closure) => (slice(&closure.params), slice(&closure.stmts)),
            _ => return true,
        };
        if body
            .iter()
            .any(|statement| has_hidden_access(statement) || has_goto(statement))
        {
            return true;
        }
        let written: HashSet<String> = body.iter().flat_map(written_names).collect();
        let int_params = params
            .iter()
            .filter_map(|parameter| match parameter {
                Node::Parameter(parameter) => parameter_kind(parameter).or_else(|| nullable_parameter_kind(parameter)),
                _ => None,
            })
            .filter(|&(name, kind)| kind == Kind::Int && !written.contains(name))
            .map(|(name, _)| name.to_string())
            .collect();
        let mut flow = Flow {
            aliased: aliased_names(params, body),
            int_params,
            narrowed: &mut narrowed,
        };
        flow.block(body, State::new());
        true
    });
    narrowed
}

struct Flow<'m> {
    /// Locals bound by reference, which an alias may write behind the flow's back
    aliased: HashSet<String>,
    /// The `int` and `?int` parameters the body never writes
    int_params: HashSet<String>,
    narrowed: &'m mut Narrowings,
}

impl Flow<'_> {
    /// Runs the statements in order; none when they always exit.
    fn block(&mut self, statements: &[Node<'_>], mut state: State) -> Option<State> {
        for statement in statements {
            state = self.statement(statement, state)?;
        }
        Some(state)
    }

    fn statement(&mut self, statement: &Node<'_>, mut state: State) -> Option<State> {
        match statement {
            Node::StmtStmtList(list) => self.block(slice(&list.stmts), state),
            Node::StmtIf(if_statement) => {
                let mut branches = vec![(if_statement.cond.as_ref(), if_statement.stmt.as_ref())];
                for else_if in slice(&if_statement.else_if) {
                    if let Node::StmtElseIf(else_if) = else_if {
                        branches.push((else_if.cond.as_ref(), else_if.stmt.as_ref()));
                    }
                }
                let mut outcomes = Vec::new();
                for (condition, body) in branches {
                    let Some(condition) = condition else {
                        return Some(State::new());
                    };
                    let written = written_names(condition);
                    forget(&mut state, &written);
                    self.reads(condition, &state, &written);
                    let mut taken = state.clone();
                    self.narrow(condition, true, &mut taken);
                    outcomes.push(match body {
                        Some(body) => self.statement(body, taken),
                        None => Some(taken),
                    });
                    self.narrow(condition, false, &mut state);
                }
                outcomes.push(match &if_statement.r#else {
                    Some(Node::StmtElse(otherwise)) => match &otherwise.stmt {
                        Some(body) => self.statement(body, state),
                        None => Some(state),
                    },
                    _ => Some(state),
                });
                merge(outcomes)
            }
            Node::StmtReturn(_)
            | Node::StmtThrow(_)
            | Node::StmtBreak(_)
            | Node::StmtContinue(_)
            | Node::StmtExpression(_)
                if exits(statement) =>
            {
                self.reads(statement, &state, &written_names(statement));
                None
            }
            Node::StmtForeach(_)
            | Node::StmtWhile(_)
            | Node::StmtFor(_)
            | Node::StmtDo(_)
            | Node::StmtSwitch(_)
            | Node::StmtTry(_) => {
                forget(&mut state, &written_names(statement));
                for body in nested_blocks(statement) {
                    self.block(body, state.clone());
                }
                Some(state)
            }
            Node::StmtFunction(_)
            | Node::StmtClass(_)
            | Node::StmtInterface(_)
            | Node::StmtTrait(_)
            | Node::StmtEnum(_) => Some(state),
            Node::StmtExpression(expression)
                if let Some(Node::ExprStaticCall(call)) = &expression.expr
                    && let Some((name, mask)) = assertion(call) =>
            {
                self.reads(statement, &state, &HashSet::new());
                self.restrict(name, mask, &mut state);
                Some(state)
            }
            _ => {
                if let Node::StmtExpression(expression) = statement
                    && let Some(Node::ExprAssign(assign)) = &expression.expr
                    && let (Some(Node::ExprVariable(target)), Some(value)) = (&assign.var, &assign.expr)
                {
                    let written = written_names(value);
                    forget(&mut state, &written);
                    self.reads(value, &state, &written);
                    let name = variable_name(target);
                    if !name.is_empty() && !written.contains(name) {
                        if is_constant(value, "null") {
                            state.insert(name.to_string(), NULL);
                        } else if let Some(mask) = falsable_call_mask(value) {
                            state.insert(name.to_string(), mask);
                        } else {
                            state.remove(name);
                        }
                        return Some(state);
                    }
                }
                let written = written_names(statement);
                self.reads(statement, &state, &written);
                forget(&mut state, &written);
                Some(state)
            }
        }
    }

    /// Records the narrowed kind of the reads under node, but of the locals it writes.
    fn reads(&mut self, node: &Node<'_>, state: &State, written: &HashSet<String>) {
        if state.is_empty() {
            return;
        }
        inspect(node, &mut |child| match child {
            Node::StmtFunction(_)
            | Node::ExprClosure(_)
            | Node::ExprArrowFunction(_)
            | Node::StmtClass(_)
            | Node::StmtTrait(_)
            | Node::StmtInterface(_)
            | Node::StmtEnum(_) => false,
            Node::ExprVariable(variable) => {
                let variable: &ExprVariable<'_> = variable;
                let name = variable_name(variable);
                if !written.contains(name)
                    && !self.aliased.contains(name)
                    && let Some(&mask) = state.get(name)
                {
                    if let Some(kind) = single_kind(mask & !TRUTHY) {
                        self.narrowed.kinds.insert(address(variable), kind);
                    }
                    if mask & TRUTHY != 0 {
                        self.narrowed.truthy_ints.insert(address(variable));
                    }
                }
                true
            }
            _ => true,
        });
    }

    /// Narrows the state to the branch where condition is truth.
    fn narrow(&self, condition: &Node<'_>, truth: bool, state: &mut State) {
        match condition {
            Node::ExprBrackets(brackets) => {
                if let Some(inner) = &brackets.expr {
                    self.narrow(inner, truth, state);
                }
            }
            Node::ExprBooleanNot(not) => {
                if let Some(inner) = &not.expr {
                    self.narrow(inner, !truth, state);
                }
            }
            Node::ExprBinaryBooleanAnd(and) if truth => {
                for side in [&and.left, &and.right].into_iter().flatten() {
                    self.narrow(side, true, state);
                }
            }
            Node::ExprBinaryBooleanOr(or) if !truth => {
                for side in [&or.left, &or.right].into_iter().flatten() {
                    self.narrow(side, false, state);
                }
            }
            Node::ExprVariable(variable) if truth => {
                let name = variable_name(variable);
                if self.int_params.contains(name) && !self.aliased.contains(name) {
                    let current = state.get(name).copied().unwrap_or(ALL);
                    state.insert(name.to_string(), current | TRUTHY);
                }
            }
            Node::ExprBinaryIdentical(identical) => {
                if let Some((name, constant)) = constant_compared(identical.left.as_ref(), identical.right.as_ref()) {
                    self.restrict(name, if truth { constant } else { !constant }, state);
                }
            }
            Node::ExprBinaryNotIdentical(identical) => {
                if let Some((name, constant)) = constant_compared(identical.left.as_ref(), identical.right.as_ref()) {
                    self.restrict(name, if truth { !constant } else { constant }, state);
                }
            }
            Node::ExprFunctionCall(call) => {
                let Some(part) = single_name_part(call.function.as_ref()) else {
                    return;
                };
                let Some(name) = sole_variable_argument(slice(&call.args)) else {
                    return;
                };
                let Some((when_true, when_false)) = type_check(&text(part.value).to_ascii_lowercase()) else {
                    return;
                };
                self.restrict(name, if truth { when_true } else { !when_false }, state);
            }
            _ => {}
        }
    }

    fn restrict(&self, name: &str, mask: Mask, state: &mut State) {
        if self.aliased.contains(name) {
            return;
        }
        let current = state.get(name).copied().unwrap_or(ALL);
        state.insert(name.to_string(), current & (mask | TRUTHY));
    }
}

/// The types an `is_*()` call proves when true, and the types it rules out when false.
fn type_check(function: &str) -> Option<(Mask, Mask)> {
    let checked = match function {
        "is_null" => NULL,
        "is_bool" => BOOL,
        "is_int" | "is_integer" | "is_long" => INT,
        "is_float" | "is_double" => FLOAT,
        "is_string" => STRING,
        "is_array" => ARRAY,
        "is_scalar" => SCALAR,
        // a string may be numeric or not, so a false check keeps it
        "is_numeric" => return Some((INT | FLOAT | STRING, INT | FLOAT)),
        _ => return None,
    };
    Some((checked, checked))
}

/// The local a webmozart `Assert::*()` call checks, with the types it proves, as phpstan-webmozart-assert reads
/// them.
fn assertion<'a>(call: &ExprStaticCall<'a>) -> Option<(&'a str, Mask)> {
    if !is_assert_class(call) {
        return None;
    }
    let mask = match identifier_name(call.call.as_ref())?.to_ascii_lowercase().as_str() {
        "integer" | "positiveinteger" | "natural" => INT,
        "string" | "stringnotempty" => STRING,
        "float" => FLOAT,
        "boolean" => BOOL,
        "isarray" => ARRAY,
        "scalar" => SCALAR,
        "numeric" => INT | FLOAT | STRING,
        "null" => NULL,
        "notnull" => !NULL,
        _ => return None,
    };
    let arguments = slice(&call.args);
    let first = arguments.first().map(std::slice::from_ref).unwrap_or_default();
    let positional = arguments
        .iter()
        .all(|argument| matches!(argument, Node::Argument(argument) if argument.name.is_none() && argument.variadic_tkn.is_none()));
    if !positional {
        return None;
    }
    Some((sole_variable_argument(first)?, mask))
}

/// Whether a static call is on webmozart's `Assert`.
fn is_assert_class(call: &ExprStaticCall<'_>) -> bool {
    call.class.as_ref().and_then(resolved_name).is_some_and(|name| {
        name.trim_start_matches('\\')
            .eq_ignore_ascii_case("Webmozart\\Assert\\Assert")
    })
}

/// The kind of a mask holding a single scalar or array type, never null.
fn single_kind(mask: Mask) -> Option<Kind> {
    match mask {
        BOOL => Some(Kind::Bool),
        INT => Some(Kind::Int),
        FLOAT => Some(Kind::Float),
        STRING => Some(Kind::String),
        ARRAY => Some(Kind::Array),
        _ => None,
    }
}

/// The union of the states where the branches that do not exit end; a local stays truthy only when it is
/// in each.
fn merge(outcomes: Vec<Option<State>>) -> Option<State> {
    let outcomes: Vec<State> = outcomes.into_iter().flatten().collect();
    let first = outcomes.first()?;
    let mut merged = State::new();
    for name in first.keys() {
        let (types, truthy) = outcomes.iter().fold((0, TRUTHY), |(types, truthy), state| {
            let mask = state.get(name).copied().unwrap_or(ALL);
            (types | (mask & !TRUTHY), truthy & mask)
        });
        let mask = types | truthy;
        if mask != ALL {
            merged.insert(name.clone(), mask);
        }
    }
    Some(merged)
}

fn forget(state: &mut State, written: &HashSet<String>) {
    for name in written {
        state.remove(name);
    }
}

/// The local compared to `null` or `false` with `===` or `!==`, and the type of that constant.
fn constant_compared<'a>(left: Option<&Node<'a>>, right: Option<&Node<'a>>) -> Option<(&'a str, Mask)> {
    let ((Node::ExprVariable(variable), other) | (other, Node::ExprVariable(variable))) = (left?, right?) else {
        return None;
    };
    let constant = if is_constant(other, "null") {
        NULL
    } else if is_constant(other, "false") {
        FALSE
    } else {
        return None;
    };
    Some((variable_name(variable), constant)).filter(|(name, _)| !name.is_empty())
}

/// The types a call to a native function returning `T|false`, e.g. `json_encode()`, may give.
fn falsable_call_mask(value: &Node<'_>) -> Option<Mask> {
    let type_name = nativefunction::union_return_type(value).or_else(|| nativefunction::call_return_type(value))?;
    let members: Vec<&str> = type_name.split('|').collect();
    if !members.contains(&"false") {
        return None;
    }
    members.iter().try_fold(0, |mask, member| {
        Some(
            mask | match *member {
                "false" => FALSE,
                "null" => NULL,
                "bool" => BOOL,
                "int" => INT,
                "float" => FLOAT,
                "string" => STRING,
                "array" => ARRAY,
                _ => return None,
            },
        )
    })
}

/// The local passed as the only, positional argument.
fn sole_variable_argument<'a>(arguments: &[Node<'a>]) -> Option<&'a str> {
    match arguments {
        [Node::Argument(argument)] if argument.name.is_none() && argument.variadic_tkn.is_none() => {
            match &argument.expr {
                Some(Node::ExprVariable(variable)) => Some(variable_name(variable)).filter(|name| !name.is_empty()),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Whether a statement always leaves the code after it.
fn exits(statement: &Node<'_>) -> bool {
    match statement {
        Node::StmtReturn(_) | Node::StmtThrow(_) | Node::StmtBreak(_) | Node::StmtContinue(_) => true,
        Node::StmtExpression(expression) => matches!(expression.expr, Some(Node::ExprThrow(_))),
        _ => false,
    }
}

/// The statement lists a loop, `switch` or `try` runs.
fn nested_blocks<'t, 'a>(statement: &'t Node<'a>) -> Vec<&'t [Node<'a>]> {
    let body = |body: &'t Option<Node<'a>>| -> &'t [Node<'a>] {
        match body {
            Some(Node::StmtStmtList(list)) => slice(&list.stmts),
            Some(body) => std::slice::from_ref(body),
            None => &[],
        }
    };
    match statement {
        Node::StmtForeach(foreach) => vec![body(&foreach.stmt)],
        Node::StmtWhile(while_statement) => vec![body(&while_statement.stmt)],
        Node::StmtFor(for_statement) => vec![body(&for_statement.stmt)],
        Node::StmtDo(do_statement) => vec![body(&do_statement.stmt)],
        Node::StmtSwitch(switch) => slice(&switch.cases)
            .iter()
            .filter_map(|case| match case {
                Node::StmtCase(case) => Some(slice(&case.stmts)),
                _ => None,
            })
            .collect(),
        Node::StmtTry(try_statement) => {
            let mut blocks = vec![slice(&try_statement.stmts)];
            for catch in slice(&try_statement.catches) {
                if let Node::StmtCatch(catch) = catch {
                    blocks.push(slice(&catch.stmts));
                }
            }
            if let Some(Node::StmtFinally(finally)) = &try_statement.finally {
                blocks.push(slice(&finally.stmts));
            }
            blocks
        }
        _ => Vec::new(),
    }
}

/// The locals a node may write: assigned, incremented, unset, a foreach or catch target, an array whose
/// element is written, one bound by reference, or passed to a function that may take it by reference. A nested
/// function writes none but what a closure imports by reference.
fn written_names(node: &Node<'_>) -> HashSet<String> {
    let mut names = HashSet::new();
    collect_written(node, None, &mut names);
    names
}

fn collect_written(node: &Node<'_>, parent: Option<&Node<'_>>, names: &mut HashSet<String>) {
    match node {
        Node::StmtFunction(_)
        | Node::ExprArrowFunction(_)
        | Node::StmtClass(_)
        | Node::StmtTrait(_)
        | Node::StmtInterface(_)
        | Node::StmtEnum(_) => return,
        Node::ExprClosure(closure) => {
            for closure_use in slice(&closure.uses) {
                if let Node::ExprClosureUse(used) = closure_use
                    && used.ampersand_tkn.is_some()
                    && let Some(Node::ExprVariable(variable)) = &used.var
                {
                    names.insert(variable_name(variable).to_string());
                }
            }
            return;
        }
        Node::ExprVariable(variable) => {
            if parent.is_some_and(|parent| writes(node, parent)) {
                names.insert(variable_name(variable).to_string());
            }
        }
        // native functions often take a variable by reference, a method rarely does: PHPStan reads both
        // from their signatures, the vendor ones rustor does not see
        Node::ExprFunctionCall(call) if !is_function_call(call, BY_VALUE_FUNCTIONS) => {
            passed_variables(slice(&call.args), names)
        }
        _ => {}
    }
    for_each_child(node, &mut |child| collect_written(child, Some(node), names));
}

fn passed_variables(arguments: &[Node<'_>], names: &mut HashSet<String>) {
    for argument in arguments {
        if let Node::Argument(argument) = argument
            && let Some(Node::ExprVariable(variable)) = &argument.expr
        {
            names.insert(variable_name(variable).to_string());
        }
    }
}

/// Whether parent may write the variable node it holds.
fn writes(node: &Node<'_>, parent: &Node<'_>) -> bool {
    let holds = |slot: &Option<Node<'_>>| slot.as_ref().is_some_and(|held| address(held) == address(node));
    match parent {
        Node::ExprAssignReference(_)
        | Node::ExprPreInc(_)
        | Node::ExprPreDec(_)
        | Node::ExprPostInc(_)
        | Node::ExprPostDec(_)
        | Node::ExprArrayItem(_)
        | Node::ExprList(_)
        | Node::StmtUnset(_)
        | Node::StmtGlobal(_)
        | Node::StmtStaticVar(_) => true,
        Node::ExprAssign(typed) => holds(&typed.var),
        Node::ExprAssignBitwiseAnd(typed) => holds(&typed.var),
        Node::ExprAssignBitwiseOr(typed) => holds(&typed.var),
        Node::ExprAssignBitwiseXor(typed) => holds(&typed.var),
        Node::ExprAssignCoalesce(typed) => holds(&typed.var),
        Node::ExprAssignConcat(typed) => holds(&typed.var),
        Node::ExprAssignDiv(typed) => holds(&typed.var),
        Node::ExprAssignMinus(typed) => holds(&typed.var),
        Node::ExprAssignMod(typed) => holds(&typed.var),
        Node::ExprAssignMul(typed) => holds(&typed.var),
        Node::ExprAssignPlus(typed) => holds(&typed.var),
        Node::ExprAssignPow(typed) => holds(&typed.var),
        Node::ExprAssignShiftLeft(typed) => holds(&typed.var),
        Node::ExprAssignShiftRight(typed) => holds(&typed.var),
        Node::ExprArrayDimFetch(typed) => holds(&typed.var),
        Node::StmtForeach(typed) => holds(&typed.key) || holds(&typed.var),
        Node::StmtCatch(typed) => holds(&typed.var),
        _ => false,
    }
}

/// The locals a function binds by reference: a by-reference parameter, `=&`, a by-reference closure import,
/// foreach value or array item, `global` and `static`.
fn aliased_names(params: &[Node<'_>], body: &[Node<'_>]) -> HashSet<String> {
    let mut names = HashSet::new();
    for parameter in params {
        if let Node::Parameter(parameter) = parameter
            && parameter.ampersand_tkn.is_some()
            && let Some(Node::ExprVariable(variable)) = &parameter.var
        {
            names.insert(variable_name(variable).to_string());
        }
    }
    for statement in body {
        inspect(statement, &mut |node| {
            let bound: Vec<Option<&Node<'_>>> = match node {
                Node::ExprAssignReference(assign) => vec![assign.var.as_ref(), assign.expr.as_ref()],
                Node::ExprClosureUse(used) if used.ampersand_tkn.is_some() => vec![used.var.as_ref()],
                Node::StmtForeach(foreach) if foreach.ampersand_tkn.is_some() => vec![foreach.var.as_ref()],
                Node::ExprArrayItem(item) if item.ampersand_tkn.is_some() => vec![item.val.as_ref()],
                Node::StmtGlobal(_) | Node::StmtStatic(_) => vec![Some(node)],
                _ => return true,
            };
            for bound in bound.into_iter().flatten() {
                inspect(bound, &mut |child| {
                    if let Node::ExprVariable(variable) = child {
                        names.insert(variable_name(variable).to_string());
                    }
                    true
                });
            }
            true
        });
    }
    names
}

fn has_goto(statement: &Node<'_>) -> bool {
    let mut found = false;
    inspect(statement, &mut |node| {
        found |= matches!(node, Node::StmtGoto(_) | Node::StmtLabel(_));
        !found
    });
    found
}
