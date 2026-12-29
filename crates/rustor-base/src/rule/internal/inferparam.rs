//! The shared call-site tracing engine behind the inferred-param-type rules:
//! each traces every call argument through its scope to the one type all calls
//! agree on, and keeps only the types its accept predicate claims.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{ExprArray, ExprArrayDimFetch, ExprFunctionCall, Node};
use php_parser::position::Position;
use php_parser::typescope::{self, Scopes};
use php_parser::visitor::nsresolver::resolved_name;
use php_parser::visitor::walk::for_each_child;

use crate::classsignature::Collector;

use super::docblock;
use super::funccall::single_name_part;
use super::methodparam::{Call, Inferrer};
use super::nativefunction;
use super::nodeutil::{identifier_name, text};
use super::nodewalk::inspect;
use super::variablescope::has_hidden_access;

/// An inferrer resolving each call argument through the class's scopes to one
/// agreed type, reported only when accept claims it. The signatures, when
/// given, supply the native return types of project functions.
pub fn inferrer<'t, 'a: 't>(
    class: &'t Node<'a>,
    signatures: Option<Arc<Collector>>,
    accept: impl Fn(&str) -> bool + 't,
) -> Inferrer<'t, 'a> {
    let resolver = Flow::new(class, typescope::collect(class), signatures);
    Box::new(move |calls, index| infer_parameter_type(calls, index, &resolver).filter(|type_name| accept(type_name)))
}

/// A check whether a call argument may hold what a `$this->method()` call with
/// a nullable or union return type gave, which typescope reads as its inner
/// class name.
pub fn nullable_call_result_check<'t, 'a: 't>(
    class: &'t Node<'a>,
) -> impl Fn(&Node<'_>, Option<&Position>) -> bool + 't {
    let flow = Flow::new(class, typescope::collect(class), None);
    move |expr, call_position| flow.may_hold_nullable_call_result(expr, call_position)
}

/// The single type all calls resolve the argument at index to. A call set
/// passing a string literal at every position is left to the literal rule.
fn infer_parameter_type(calls: &[Call<'_, '_>], index: usize, resolver: &Flow<'_, '_>) -> Option<String> {
    let mut inferred = String::new();
    let mut all_string_literals = true;
    for call in calls {
        let Some(Node::Argument(argument)) = call.args.get(index) else {
            return None;
        };
        let expr = argument.expr.as_ref()?;
        if !matches!(expr, Node::ScalarString(_)) {
            all_string_literals = false;
        }
        let type_name = infer_call_argument_type(expr, call.position, resolver)?;
        if inferred.is_empty() {
            inferred = type_name;
        } else if inferred != type_name {
            return None;
        }
    }
    if all_string_literals || inferred.is_empty() {
        return None;
    }
    Some(inferred)
}

/// The type of a call argument: traced through its scope, else read from the
/// flow of its enclosing function.
fn infer_call_argument_type(
    expr: &Node<'_>,
    call_position: Option<&Position>,
    resolver: &Flow<'_, '_>,
) -> Option<String> {
    if let Some(type_name) = resolver.nullable_class_call_result(expr, call_position) {
        return Some(type_name);
    }
    if resolver.may_hold_nullable_call_result(expr, call_position) {
        return None;
    }
    if matches!(
        expr,
        Node::ScalarString(_)
            | Node::ExprFunctionCall(_)
            | Node::ExprVariable(_)
            | Node::ExprBinaryConcat(_)
            | Node::ExprBinaryMod(_)
            | Node::ExprBinaryPlus(_)
            | Node::ExprBinaryMinus(_)
            | Node::ExprBinaryMul(_)
            | Node::ExprBinaryPow(_)
    ) && !resolver.foreach_binds(expr, call_position)
        && let Some(type_name) = resolver.scopes.resolve_value(expr, call_position)
    {
        return Some(type_name);
    }
    match expr {
        Node::ExprVariable(_) | Node::ExprArrayDimFetch(_) => resolver.resolve(expr, call_position),
        Node::ExprFunctionCall(call) => resolver.project_function_return_type(call),
        Node::ExprClassConstFetch(_) => resolver.own_constant_type(expr),
        Node::ScalarEncapsed(_) => Some("string".to_string()),
        _ => None,
    }
}

/// Resolves the arguments typescope cannot pin from the flow of their
/// enclosing function: an early-exit guard, a local whose only write is a
/// native function call, and a literal-key fetch on a known array.
struct Flow<'t, 'a> {
    functions: Vec<Function<'t, 'a>>,
    scopes: Scopes<'t, 'a>,
    /// lowercased method name -> whether a declaration returns a nullable,
    /// union or intersection type, which typescope reads as its inner name
    widened_returns: HashMap<String, bool>,
    /// lowercased method name -> `?\Class` for a method declared once with a
    /// nullable class return type; None for any other declaration
    nullable_class_returns: HashMap<String, Option<String>>,
    class_name: String,
    signatures: Option<Arc<Collector>>,
    /// constant name -> value, for the constants the class itself declares
    constants: HashMap<&'a str, &'t Node<'a>>,
}

/// One function-like body of the class with its parameters and docblock.
struct Function<'t, 'a> {
    position: Position,
    params: &'t [Node<'a>],
    body: &'t [Node<'a>],
    comment: &'a str,
}

/// The constants a class declares in its own body, a name declared twice
/// dropped.
fn own_constants<'t, 'a>(class: &'t Node<'a>) -> HashMap<&'a str, &'t Node<'a>> {
    let mut constants = HashMap::new();
    let mut duplicated = HashSet::new();
    let Node::StmtClass(class) = class else {
        return constants;
    };
    for statement in class.stmts.iter().flatten() {
        let Node::StmtClassConstList(list) = statement else {
            continue;
        };
        for constant in list.consts.iter().flatten() {
            if let Node::StmtConstant(constant) = constant
                && let (Some(name), Some(value)) = (identifier_name(constant.name.as_ref()), constant.expr.as_ref())
                && constants.insert(name, value).is_some()
            {
                duplicated.insert(name);
            }
        }
    }
    for name in duplicated {
        constants.remove(name);
    }
    constants
}

/// `?\Class` for a nullable type of one class name.
fn nullable_class_type(type_node: Option<&Node<'_>>) -> Option<String> {
    let Some(Node::Nullable(nullable)) = type_node else {
        return None;
    };
    let inner = nullable.expr.as_ref()?;
    if !matches!(inner, Node::Name(_) | Node::NameFullyQualified(_)) {
        return None;
    }
    let resolved = resolved_name(inner)?;
    let resolved = resolved.strip_prefix('\\').unwrap_or(resolved);
    if typescope::is_builtin_type(&resolved.to_lowercase()) {
        return None;
    }
    Some(format!("?\\{resolved}"))
}

/// Whether a class reference is `self` or the class's own short name.
fn is_self_reference(class: Option<&Node<'_>>, class_name: &str) -> bool {
    let Some(Node::Name(name)) = class else {
        return false;
    };
    let [Node::NamePart(part)] = name.parts.as_deref().unwrap_or_default() else {
        return false;
    };
    let written = text(part.value);
    written.eq_ignore_ascii_case("self") || (!class_name.is_empty() && written.eq_ignore_ascii_case(class_name))
}

/// The type a value passing the negated type-check function holds.
fn guard_type_of(function: &str) -> Option<&'static str> {
    Some(match function {
        "is_array" => "array",
        "is_string" => "string",
        "is_int" => "int",
        "is_float" => "float",
        "is_bool" => "bool",
        "is_object" => "object",
        _ => return None,
    })
}

/// The type of a key the shape a one-argument native function returns always
/// holds.
fn shape_key_type(function: &str, key: &str) -> Option<&'static str> {
    match (function, key) {
        ("pathinfo", "basename" | "filename") => Some("string"),
        _ => None,
    }
}

impl<'t, 'a> Flow<'t, 'a> {
    fn new(class: &'t Node<'a>, scopes: Scopes<'t, 'a>, signatures: Option<Arc<Collector>>) -> Self {
        let mut functions = Vec::new();
        let mut widened_returns: HashMap<String, bool> = HashMap::new();
        let mut nullable_class_returns: HashMap<String, Option<String>> = HashMap::new();
        inspect(class, &mut |node| {
            match node {
                Node::StmtClassMethod(method) => {
                    if let Some(name) = identifier_name(method.name.as_ref()) {
                        let nullable_class = nullable_class_type(method.return_type.as_ref());
                        nullable_class_returns
                            .entry(name.to_lowercase())
                            .and_modify(|declared| *declared = None)
                            .or_insert(nullable_class);
                        let widened = matches!(
                            method.return_type,
                            Some(Node::Nullable(_) | Node::Union(_) | Node::Intersection(_))
                        );
                        *widened_returns.entry(name.to_lowercase()).or_default() |= widened;
                    }
                    if let (Some(Node::StmtStmtList(list)), Some(position)) = (&method.stmt, method.position) {
                        let comment = docblock::doc_comment(docblock::method_leading_token(method))
                            .map(|(_, comment)| comment)
                            .unwrap_or_default();
                        functions.push(Function {
                            position,
                            params: method.params.as_deref().unwrap_or_default(),
                            body: list.stmts.as_deref().unwrap_or_default(),
                            comment,
                        });
                    }
                }
                Node::ExprClosure(closure) => {
                    if let Some(position) = closure.position {
                        functions.push(Function {
                            position,
                            params: closure.params.as_deref().unwrap_or_default(),
                            body: closure.stmts.as_deref().unwrap_or_default(),
                            comment: "",
                        });
                    }
                }
                Node::StmtFunction(function) => {
                    if let Some(position) = function.position {
                        functions.push(Function {
                            position,
                            params: function.params.as_deref().unwrap_or_default(),
                            body: function.stmts.as_deref().unwrap_or_default(),
                            comment: "",
                        });
                    }
                }
                _ => {}
            }
            true
        });
        Flow {
            functions,
            scopes,
            widened_returns,
            nullable_class_returns,
            signatures,
            constants: own_constants(class),
            class_name: match class {
                Node::StmtClass(declared) => identifier_name(declared.name.as_ref()).unwrap_or_default().to_string(),
                _ => String::new(),
            },
        }
    }

    /// The type of a `self::NAME` or own-class constant fetch whose value is
    /// a literal; `static::` may reach an override of another type.
    fn own_constant_type(&self, expr: &Node<'_>) -> Option<String> {
        let Node::ExprClassConstFetch(fetch) = expr else {
            return None;
        };
        if !is_self_reference(fetch.class.as_ref(), &self.class_name) {
            return None;
        }
        let value = self.constants.get(identifier_name(fetch.r#const.as_ref())?)?;
        self.scopes.resolve_value(value, value.position().as_ref())
    }

    /// The native return type a project function declares, when it is one
    /// plain type: `\simple_html_dom` for `getSimpleHTMLDOM()`. An unqualified
    /// name falls back to the global function, as PHP does.
    fn project_function_return_type(&self, call: &ExprFunctionCall<'_>) -> Option<String> {
        let signatures = self.signatures.as_deref()?;
        let function = call.function.as_ref()?;
        let declared = match signatures.function(resolved_name(function)?) {
            Some(declared) => declared,
            None => match function {
                Node::Name(_) => signatures.function(single_name_part(Some(function)).map(|part| text(part.value))?)?,
                _ => return None,
            },
        };
        let source = &declared.return_type.source;
        let plain = !source.is_empty()
            && !source.contains(['?', '|', '&', '('])
            && !matches!(
                source.to_lowercase().as_str(),
                "static" | "mixed" | "void" | "never" | "null" | "false" | "true"
            );
        plain.then(|| source.clone())
    }

    /// `?\Class` for a local whose only write is a `$this->method()` call
    /// declaring that nullable class return type.
    fn nullable_class_call_result(&self, expr: &Node<'_>, call_position: Option<&Position>) -> Option<String> {
        let Node::ExprVariable(variable) = expr else {
            return None;
        };
        let enclosing = self.enclosing(call_position?)?;
        if enclosing.body.iter().any(has_hidden_access) {
            return None;
        }
        let value = sole_write_value(enclosing, variable_name(expr)?, variable.position.as_ref())?;
        let Node::ExprMethodCall(call) = unwrap_brackets(value) else {
            return None;
        };
        if !is_this_variable(call.var.as_ref()) {
            return None;
        }
        let method = identifier_name(call.method.as_ref())?;
        self.nullable_class_returns.get(&method.to_lowercase())?.clone()
    }

    /// Whether a variable argument may hold what a `$this->method()` call with
    /// a nullable or union return type gave, directly or through another local.
    fn may_hold_nullable_call_result(&self, expr: &Node<'_>, call_position: Option<&Position>) -> bool {
        let (Some(name), Some(position)) = (variable_name(expr), call_position) else {
            return false;
        };
        let Some(enclosing) = self.enclosing(position) else {
            return false;
        };
        let mut pending = vec![name.to_string()];
        let mut seen: HashSet<String> = HashSet::new();
        while let Some(name) = pending.pop() {
            if !seen.insert(name.clone()) {
                continue;
            }
            let mut widened = false;
            for statement in enclosing.body {
                inspect(statement, &mut |node| {
                    if let Node::ExprAssign(assign) = node
                        && is_variable_named(assign.var.as_ref(), &name)
                        && let Some(value) = assign.expr.as_ref()
                    {
                        let value = unwrap_brackets(value);
                        match value {
                            Node::ExprMethodCall(call) if is_this_variable(call.var.as_ref()) => {
                                widened |= identifier_name(call.method.as_ref()).is_none_or(|method| {
                                    self.widened_returns
                                        .get(&method.to_lowercase())
                                        .copied()
                                        .unwrap_or(false)
                                });
                            }
                            Node::ExprVariable(_) => pending.extend(variable_name(value).map(str::to_string)),
                            _ => {}
                        }
                    }
                    !widened
                });
            }
            if widened {
                return true;
            }
        }
        false
    }

    /// The type of a call argument, or none.
    fn resolve(&self, expr: &Node<'_>, call_position: Option<&Position>) -> Option<String> {
        let enclosing = self.enclosing(call_position?)?;
        if enclosing.body.iter().any(has_hidden_access) {
            return None;
        }
        match expr {
            Node::ExprVariable(variable) => {
                let name = variable_name(expr)?;
                if let Some(type_name) = guarded_type(enclosing, name, variable.position.as_ref()) {
                    return Some(type_name.to_string());
                }
                let value = sole_write_value(enclosing, name, variable.position.as_ref())?;
                if let Some(type_name) = nativefunction::return_type(value) {
                    return Some(type_name.to_string());
                }
                match value {
                    Node::ExprFunctionCall(call) => self.project_function_return_type(call),
                    Node::ExprClassConstFetch(_) => self.own_constant_type(value),
                    _ => None,
                }
            }
            Node::ExprArrayDimFetch(fetch) => self.dim_fetch_type(enclosing, fetch),
            _ => None,
        }
    }

    /// The innermost function body holding a position.
    /// Whether a foreach before the call binds a parameter as its key or value: typescope still reads the
    /// parameter's declared type, but it holds the iterated items from then on.
    fn foreach_binds(&self, expr: &Node<'_>, call_position: Option<&Position>) -> bool {
        let (Some(name), Some(call_position)) = (variable_name(expr), call_position) else {
            return false;
        };
        let Some(enclosing) = self
            .enclosing(call_position)
            .filter(|enclosing| is_parameter(enclosing, name))
        else {
            return false;
        };
        let mut found = false;
        for statement in enclosing.body {
            inspect(statement, &mut |node| {
                match node {
                    Node::StmtFunction(_) | Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtClass(_) => {
                        return false;
                    }
                    Node::StmtForeach(foreach) => {
                        found |= foreach
                            .position
                            .is_some_and(|position| position.start_pos < call_position.start_pos)
                            && [foreach.key.as_ref(), foreach.var.as_ref()]
                                .into_iter()
                                .flatten()
                                .any(|target| mentions_variable(target, name));
                    }
                    _ => {}
                }
                !found
            });
        }
        found
    }

    fn enclosing(&self, target: &Position) -> Option<&Function<'t, 'a>> {
        let mut innermost: Option<&Function<'t, 'a>> = None;
        for candidate in &self.functions {
            if candidate.position.start_pos > target.start_pos || candidate.position.end_pos < target.end_pos {
                continue;
            }
            let span = candidate.position.end_pos - candidate.position.start_pos;
            if innermost.is_none_or(|current| span < current.position.end_pos - current.position.start_pos) {
                innermost = Some(candidate);
            }
        }
        innermost
    }

    /// Resolves `$name['key']` with a literal key: on the shape a native
    /// function returns, or on an array the function builds from a literal and
    /// literal-key writes before the read.
    fn dim_fetch_type(&self, enclosing: &Function<'t, 'a>, fetch: &ExprArrayDimFetch<'_>) -> Option<String> {
        let name = variable_name(fetch.var.as_ref()?)?;
        let position = fetch.position.as_ref()?;
        let key = literal_key(fetch.dim.as_ref()?)?;

        if let Some(value) = sole_write_value(enclosing, name, Some(position)) {
            let Node::ExprFunctionCall(call) = value else {
                return None;
            };
            if call.args.as_deref().unwrap_or_default().len() != 1 {
                return None;
            }
            return shape_key_type(&function_name(call), &key).map(str::to_string);
        }

        let value = built_array_value(enclosing, name, &key, fetch)?;
        self.scopes.resolve_value(value, Some(position))
    }
}

/// The type an early-exit guard pins a variable to before the read, when
/// nothing writes the variable between the guard and the read. A parameter
/// typed only by a docblock is left alone, as Rector reads it as mixed.
fn guarded_type(enclosing: &Function<'_, '_>, name: &str, read: Option<&Position>) -> Option<&'static str> {
    let read = read?;
    if is_docblock_only_parameter(enclosing, name) {
        return None;
    }
    let (guard_type, guard) = find_guard(enclosing.body, name, read)?;
    for written in writes(enclosing.body, name) {
        if let Some(position) = written.position
            && position.start_pos >= guard.end_pos
            && position.start_pos < read.start_pos
        {
            return None;
        }
        // a loop entered after the guard runs its writes before the read again
        if let Some(loop_position) = written.loop_position
            && loop_position.start_pos >= guard.end_pos
            && loop_position.start_pos < read.start_pos
            && loop_position.end_pos > read.end_pos
        {
            return None;
        }
    }
    Some(guard_type)
}

/// Walks the statement lists down to the read and returns the closest guard
/// preceding it.
fn find_guard(statements: &[Node<'_>], name: &str, read: &Position) -> Option<(&'static str, Position)> {
    for (index, statement) in statements.iter().enumerate() {
        let Some(position) = statement.position() else {
            continue;
        };
        if position.start_pos > read.start_pos || position.end_pos < read.end_pos {
            continue;
        }
        for nested in nested_statement_lists(statement) {
            if let Some(found) = find_guard(nested, name, read) {
                return Some(found);
            }
        }
        for previous in statements[..index].iter().rev() {
            if let Some(type_name) = guard_type(previous, name) {
                return Some((type_name, previous.position()?));
            }
        }
        return None;
    }
    None
}

/// Reads `if (! check($name)) { exit; }` with no else branch.
fn guard_type(statement: &Node<'_>, name: &str) -> Option<&'static str> {
    let Node::StmtIf(if_statement) = statement else {
        return None;
    };
    if if_statement.r#else.is_some()
        || !if_statement.else_if.as_deref().unwrap_or_default().is_empty()
        || !if_statement.stmt.as_ref().is_some_and(exits_early)
    {
        return None;
    }
    let Node::ExprBooleanNot(not) = unwrap_brackets(if_statement.cond.as_ref()?) else {
        return None;
    };
    match unwrap_brackets(not.expr.as_ref()?) {
        Node::ExprFunctionCall(check) => {
            let type_name = guard_type_of(&function_name(check))?;
            let [Node::Argument(argument)] = check.args.as_deref().unwrap_or_default() else {
                return None;
            };
            is_variable_named(argument.expr.as_ref(), name).then_some(type_name)
        }
        Node::ExprIsset(check) => {
            let [Node::ExprPropertyFetch(fetch)] = check.vars.as_deref().unwrap_or_default() else {
                return None;
            };
            is_variable_named(fetch.var.as_ref(), name).then_some("object")
        }
        _ => None,
    }
}

/// Whether a guard body only leaves: a return, continue, break or throw.
fn exits_early(body: &Node<'_>) -> bool {
    let body = match body {
        Node::StmtStmtList(list) => match list.stmts.as_deref().unwrap_or_default() {
            [single] => single,
            _ => return false,
        },
        _ => body,
    };
    match body {
        Node::StmtReturn(_) | Node::StmtContinue(_) | Node::StmtBreak(_) | Node::StmtThrow(_) => true,
        Node::StmtExpression(expression) => matches!(expression.expr, Some(Node::ExprThrow(_))),
        _ => false,
    }
}

/// The statement lists a statement runs.
fn nested_statement_lists<'t, 'a>(statement: &'t Node<'a>) -> Vec<&'t [Node<'a>]> {
    let bodies: Vec<Option<&'t Node<'a>>> = match statement {
        Node::StmtStmtList(list) => return vec![list.stmts.as_deref().unwrap_or_default()],
        Node::StmtTry(try_statement) => return vec![try_statement.stmts.as_deref().unwrap_or_default()],
        Node::StmtIf(if_statement) => {
            let mut bodies = vec![if_statement.stmt.as_ref()];
            for else_if in if_statement.else_if.iter().flatten() {
                if let Node::StmtElseIf(branch) = else_if {
                    bodies.push(branch.stmt.as_ref());
                }
            }
            if let Some(Node::StmtElse(branch)) = &if_statement.r#else {
                bodies.push(branch.stmt.as_ref());
            }
            bodies
        }
        Node::StmtForeach(foreach) => vec![foreach.stmt.as_ref()],
        Node::StmtFor(for_statement) => vec![for_statement.stmt.as_ref()],
        Node::StmtWhile(while_statement) => vec![while_statement.stmt.as_ref()],
        Node::StmtDo(do_statement) => vec![do_statement.stmt.as_ref()],
        _ => Vec::new(),
    };
    bodies
        .into_iter()
        .flatten()
        .map(|body| match body {
            Node::StmtStmtList(list) => list.stmts.as_deref().unwrap_or_default(),
            _ => std::slice::from_ref(body),
        })
        .collect()
}

/// Whether a variable is an untyped parameter whose `@param` tag declares a
/// type other than mixed.
fn is_docblock_only_parameter(enclosing: &Function<'_, '_>, name: &str) -> bool {
    for parameter in enclosing.params {
        let Node::Parameter(parameter) = parameter else {
            continue;
        };
        if parameter.var.as_ref().and_then(variable_name) != Some(name) {
            continue;
        }
        if parameter.r#type.is_some() {
            return false;
        }
        for tag in docblock::parse(enclosing.comment).params {
            if tag.name.strip_prefix('$').unwrap_or(&tag.name) == name
                && !tag.r#type.is_empty()
                && !tag.r#type.eq_ignore_ascii_case("mixed")
            {
                return true;
            }
        }
    }
    false
}

/// The value a literal key holds in an array local whose every write is a
/// top-level `$name = [...]` or `$name[key] = value` statement, replaying
/// those that run before the read.
fn built_array_value<'t, 'a>(
    enclosing: &Function<'t, 'a>,
    name: &str,
    key: &str,
    read: &ExprArrayDimFetch<'_>,
) -> Option<&'t Node<'a>> {
    let read_start = read.position.as_ref()?.start_pos;
    let mut allowed: HashSet<usize> = HashSet::new();
    allowed.insert(address(read.var.as_ref()?));
    let mut value: Option<&'t Node<'a>> = None;
    let mut seeded = false;
    for statement in enclosing.body {
        let Node::StmtExpression(expression) = statement else {
            continue;
        };
        let Some(Node::ExprAssign(assign)) = &expression.expr else {
            continue;
        };
        let before = assign.position.is_some_and(|position| position.end_pos <= read_start);
        match &assign.var {
            Some(target @ Node::ExprVariable(_)) => {
                let Some(Node::ExprArray(literal)) = &assign.expr else {
                    continue;
                };
                if !is_variable_named(Some(target), name) {
                    continue;
                }
                allowed.insert(address(target));
                if before {
                    seeded = true;
                    value = array_item_value(literal, key);
                }
            }
            Some(Node::ExprArrayDimFetch(target)) => {
                let Some(written_key) = target.dim.as_ref().and_then(literal_key) else {
                    continue;
                };
                let Some(target_var) = target.var.as_ref() else {
                    continue;
                };
                if !is_variable_named(Some(target_var), name) {
                    continue;
                }
                allowed.insert(address(target_var));
                if before && written_key == key {
                    value = assign.expr.as_ref();
                }
            }
            _ => {}
        }
    }
    if !seeded {
        return None;
    }
    let value = value?;

    // every other mention of the local may change it
    let mut clean = true;
    for statement in enclosing.body {
        inspect(statement, &mut |node| {
            if matches!(node, Node::ExprVariable(_))
                && is_variable_named(Some(node), name)
                && !allowed.contains(&address(node))
            {
                clean = false;
            }
            clean
        });
    }
    clean.then_some(value)
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node) as usize
}

/// The value an array literal holds at a literal key.
fn array_item_value<'t, 'a>(literal: &'t ExprArray<'a>, key: &str) -> Option<&'t Node<'a>> {
    let mut value = None;
    for item in literal.items.iter().flatten() {
        let Node::ExprArrayItem(item) = item else {
            continue;
        };
        if item
            .key
            .as_ref()
            .and_then(literal_key)
            .is_some_and(|item_key| item_key == key)
        {
            value = item.val.as_ref();
        }
    }
    value
}

/// An int or string literal key; a decimal string key such as '10' reads as
/// the int key PHP turns it into.
fn literal_key(dim: &Node<'_>) -> Option<String> {
    match dim {
        Node::ScalarLnumber(number) => text(number.value).parse::<i64>().ok().map(|number| number.to_string()),
        Node::ScalarString(string) => {
            let raw = text(string.value);
            let bytes = raw.as_bytes();
            if bytes.len() < 2 || (bytes[0] != b'\'' && bytes[0] != b'"') {
                return None;
            }
            let inner = &raw[1..raw.len() - 1];
            if inner.contains(['\\', '$']) {
                return None;
            }
            Some(inner.to_string())
        }
        _ => None,
    }
}

/// One write to a local: where it is, and the loop holding it.
struct Written {
    position: Option<Position>,
    loop_position: Option<Position>,
}

/// The value of a local's last write before the read, a `$name = value` statement that runs before it in a
/// statement list enclosing it, as in a loop body. No write after the read may run between the two.
fn sole_write_value<'t, 'a>(enclosing: &Function<'t, 'a>, name: &str, read: Option<&Position>) -> Option<&'t Node<'a>> {
    let read = read?;
    if is_parameter(enclosing, name) {
        return None;
    }
    let found = writes(enclosing.body, name);
    let (last, last_loop) = found
        .iter()
        .filter_map(|written| Some((written.position?, written.loop_position)))
        .filter(|(position, _)| position.start_pos < read.start_pos)
        .max_by_key(|(position, _)| position.start_pos)?;
    // a write after the read runs again before it only in a loop, unless the last write is in that loop too
    let runs_before_last = |written: &Written| match written.position {
        Some(position) => {
            position.start_pos <= last.start_pos
                || (position.start_pos > read.end_pos
                    && (written.loop_position.is_none() || written.loop_position == last_loop))
        }
        None => false,
    };
    if !found.iter().all(runs_before_last) {
        return None;
    }
    dominating_assign_value(enclosing.body, name, &last, read)
}

/// Walks the statement lists down to the read and returns the value of the
/// `$name = value` statement at the given position preceding it.
fn dominating_assign_value<'t, 'a>(
    statements: &'t [Node<'a>],
    name: &str,
    assign_position: &Position,
    read: &Position,
) -> Option<&'t Node<'a>> {
    for statement in statements {
        let Some(position) = statement.position() else {
            continue;
        };
        if position.end_pos <= read.start_pos {
            let Node::StmtExpression(expression) = statement else {
                continue;
            };
            let Some(Node::ExprAssign(assign)) = &expression.expr else {
                continue;
            };
            if assign.position.as_ref() == Some(assign_position) && is_variable_named(assign.var.as_ref(), name) {
                return assign.expr.as_ref();
            }
            continue;
        }
        if position.start_pos > read.start_pos || position.end_pos < read.end_pos {
            return None;
        }
        return nested_statement_lists(statement)
            .into_iter()
            .find_map(|nested| dominating_assign_value(nested, name, assign_position, read));
    }
    None
}

/// Every write to a local in a function body, outside nested functions.
fn writes(body: &[Node<'_>], name: &str) -> Vec<Written> {
    let mut collector = Writes {
        name,
        found: Vec::new(),
        loops: Vec::new(),
    };
    for statement in body {
        collector.inspect(statement);
    }
    collector.found
}

struct Writes<'n> {
    name: &'n str,
    found: Vec<Written>,
    loops: Vec<Option<Position>>,
}

impl Writes<'_> {
    fn inspect(&mut self, node: &Node<'_>) {
        if self.visit(node) {
            for_each_child(node, &mut |child| self.inspect(child));
        }
    }

    fn record(&mut self, target: Option<&Node<'_>>, at: Option<Position>) {
        if root_variable_named(target, self.name) {
            self.found.push(Written {
                position: at,
                loop_position: self.loops.last().copied().flatten(),
            });
        }
    }

    /// Records the writes a node makes, reporting whether to descend.
    fn visit(&mut self, node: &Node<'_>) -> bool {
        match node {
            Node::StmtFunction(_) | Node::ExprArrowFunction(_) | Node::StmtClass(_) => false,
            Node::ExprClosure(closure) => {
                for use_node in closure.uses.iter().flatten() {
                    if let Node::ExprClosureUse(use_node) = use_node
                        && use_node.ampersand_tkn.is_some()
                    {
                        self.record(use_node.var.as_ref(), closure.position);
                    }
                }
                false
            }
            Node::StmtForeach(_) | Node::StmtFor(_) | Node::StmtWhile(_) | Node::StmtDo(_) => {
                self.loops.push(node.position());
                if let Node::StmtForeach(foreach) = node {
                    self.record(foreach.key.as_ref(), foreach.position);
                    self.record(foreach.var.as_ref(), foreach.position);
                    for child in [foreach.expr.as_ref(), foreach.stmt.as_ref()].into_iter().flatten() {
                        self.inspect(child);
                    }
                } else {
                    for_each_child(node, &mut |child| self.inspect(child));
                }
                self.loops.pop();
                false
            }
            Node::ExprAssign(assign) => {
                self.record(assign.var.as_ref(), assign.position);
                true
            }
            Node::ExprAssignReference(assign) => {
                self.record(assign.var.as_ref(), assign.position);
                self.record(assign.expr.as_ref(), assign.position);
                true
            }
            Node::ExprAssignPlus(_)
            | Node::ExprAssignMinus(_)
            | Node::ExprAssignMul(_)
            | Node::ExprAssignDiv(_)
            | Node::ExprAssignConcat(_)
            | Node::ExprAssignMod(_)
            | Node::ExprAssignPow(_)
            | Node::ExprAssignCoalesce(_)
            | Node::ExprAssignBitwiseAnd(_)
            | Node::ExprAssignBitwiseOr(_)
            | Node::ExprAssignBitwiseXor(_)
            | Node::ExprAssignShiftLeft(_)
            | Node::ExprAssignShiftRight(_)
            | Node::ExprPreInc(_)
            | Node::ExprPreDec(_)
            | Node::ExprPostInc(_)
            | Node::ExprPostDec(_)
            | Node::ExprList(_)
            | Node::StmtUnset(_)
            | Node::StmtGlobal(_)
            | Node::StmtStatic(_)
            | Node::StmtCatch(_) => {
                if mentions_variable(node, self.name) {
                    self.found.push(Written {
                        position: node.position(),
                        loop_position: None,
                    });
                }
                true
            }
            _ => true,
        }
    }
}

fn is_parameter(enclosing: &Function<'_, '_>, name: &str) -> bool {
    enclosing.params.iter().any(|parameter| {
        matches!(parameter, Node::Parameter(parameter) if parameter.var.as_ref().and_then(variable_name) == Some(name))
    })
}

fn mentions_variable(node: &Node<'_>, name: &str) -> bool {
    let mut found = false;
    inspect(node, &mut |child| {
        if is_variable_named(Some(child), name) {
            found = true;
        }
        !found
    });
    found
}

/// Whether a write target is the local or a dim or property fetch on it.
fn root_variable_named(mut target: Option<&Node<'_>>, name: &str) -> bool {
    loop {
        match target {
            Some(Node::ExprArrayDimFetch(fetch)) => target = fetch.var.as_ref(),
            Some(Node::ExprPropertyFetch(fetch)) => target = fetch.var.as_ref(),
            _ => return is_variable_named(target, name),
        }
    }
}

fn is_this_variable(node: Option<&Node<'_>>) -> bool {
    is_variable_named(node, "this")
}

fn is_variable_named(node: Option<&Node<'_>>, name: &str) -> bool {
    node.and_then(variable_name) == Some(name)
}

/// A plain variable's name without the `$`.
fn variable_name<'a>(node: &Node<'a>) -> Option<&'a str> {
    let Node::ExprVariable(variable) = node else {
        return None;
    };
    let name = identifier_name(variable.name.as_ref())?;
    Some(name.strip_prefix('$').unwrap_or(name))
}

fn unwrap_brackets<'t, 'a>(mut expr: &'t Node<'a>) -> &'t Node<'a> {
    while let Node::ExprBrackets(brackets) = expr {
        match &brackets.expr {
            Some(inner) => expr = inner,
            None => break,
        }
    }
    expr
}

/// A plain function call's lowercased name, or empty.
fn function_name(call: &ExprFunctionCall<'_>) -> String {
    single_name_part(call.function.as_ref())
        .map(|part| text(part.value).to_lowercase())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::super::methodparam::type_parameters;
    use super::inferrer;
    use crate::testing::{print, with_root};

    fn apply_and_print(source: &str) -> String {
        with_root(source, |arena, root| {
            type_parameters(arena, root, &|_| false, &|class| inferrer(class, None, |_| true));
            print(root)
        })
    }

    fn check(source: &str, expected: &str) {
        let actual = apply_and_print(source);
        assert_eq!(actual, expected, "\nexpected:\n{expected}\n\ngot:\n{actual}");
    }

    fn check_flow(body: &str, expected: &str) {
        let source = format!(
            "<?php
class Repository
{{
    public function run($data, $items)
    {{
        {body}
    }}

    private function handle($value)
    {{
    }}
}}"
        );
        let actual = apply_and_print(&source);
        assert!(
            actual.contains(&format!("private function handle({expected})")),
            "expected handle({expected}), got:\n{actual}"
        );
    }

    #[test]
    fn types_from_a_variable_assigned_an_int_literal() {
        check(
            r"<?php
class Repository
{
    public function run()
    {
        $action = 1000;
        $this->handle($action);
    }

    private function handle($value)
    {
        return $value;
    }
}",
            r"<?php
class Repository
{
    public function run()
    {
        $action = 1000;
        $this->handle($action);
    }

    private function handle(int $value)
    {
        return $value;
    }
}",
        );
    }

    #[test]
    fn types_from_a_variable_assigned_a_string_literal() {
        check(
            r"<?php
class Repository
{
    public function run()
    {
        $label = 'total';
        $this->handle($label);
    }

    private function handle($value)
    {
        return $value;
    }
}",
            r"<?php
class Repository
{
    public function run()
    {
        $label = 'total';
        $this->handle($label);
    }

    private function handle(string $value)
    {
        return $value;
    }
}",
        );
    }

    #[test]
    fn types_from_a_variable_assigned_a_sprintf_result() {
        check(
            r"<?php
class Repository
{
    public function run()
    {
        $command = sprintf('echo %s', 'hi');
        $this->handle($command);
    }

    private function handle($value)
    {
        return $value;
    }
}",
            r"<?php
class Repository
{
    public function run()
    {
        $command = sprintf('echo %s', 'hi');
        $this->handle($command);
    }

    private function handle(string $value)
    {
        return $value;
    }
}",
        );
    }

    #[test]
    fn types_from_a_mix_of_string_literals_and_a_sprintf_result() {
        check(
            r"<?php
class Repository
{
    public function run()
    {
        $this->handle('literal');
    }

    public function again()
    {
        $command = sprintf('echo %s', 'hi');
        $this->handle($command);
    }

    private function handle($value)
    {
        return $value;
    }
}",
            r"<?php
class Repository
{
    public function run()
    {
        $this->handle('literal');
    }

    public function again()
    {
        $command = sprintf('echo %s', 'hi');
        $this->handle($command);
    }

    private function handle(string $value)
    {
        return $value;
    }
}",
        );
    }

    #[test]
    fn leaves_a_call_set_of_only_string_literals_to_the_string_rule() {
        let source = r"<?php
class Repository
{
    public function run()
    {
        $this->handle('first');
    }

    public function again()
    {
        $this->handle('second');
    }

    private function handle($value)
    {
        return $value;
    }
}";
        check(source, source);
    }

    #[test]
    fn reuses_the_enclosing_method_s_typed_parameter() {
        check(
            r"<?php
class Repository
{
    public function run(int $id)
    {
        $this->handle($id);
    }

    private function handle($value)
    {
        return $value;
    }
}",
            r"<?php
class Repository
{
    public function run(int $id)
    {
        $this->handle($id);
    }

    private function handle(int $value)
    {
        return $value;
    }
}",
        );
    }

    #[test]
    fn reuses_an_enclosing_class_typed_parameter() {
        check(
            r"<?php
class Repository
{
    public function run(Money $money)
    {
        $this->handle($money);
    }

    private function handle($value)
    {
        return $value;
    }
}",
            r"<?php
class Repository
{
    public function run(Money $money)
    {
        $this->handle($money);
    }

    private function handle(Money $value)
    {
        return $value;
    }
}",
        );
    }

    #[test]
    fn types_a_concatenation_argument_as_string() {
        check(
            r"<?php
class Repository
{
    public function run($first, $last)
    {
        $this->handle($first . $last);
    }

    private function handle($value)
    {
        return $value;
    }
}",
            r"<?php
class Repository
{
    public function run($first, $last)
    {
        $this->handle($first . $last);
    }

    private function handle(string $value)
    {
        return $value;
    }
}",
        );
    }

    #[test]
    fn types_a_concatenation_mixing_a_ternary_and_an_interpolated_string_as_string() {
        check(
            r#"<?php
class Repository
{
    public function run($deleted, $label)
    {
        $this->handle("status is " . ($deleted ? "gone" : "here") . ". change to {$label}?");
    }

    private function handle($value)
    {
        return $value;
    }
}"#,
            r#"<?php
class Repository
{
    public function run($deleted, $label)
    {
        $this->handle("status is " . ($deleted ? "gone" : "here") . ". change to {$label}?");
    }

    private function handle(string $value)
    {
        return $value;
    }
}"#,
        );
    }

    #[test]
    fn types_an_int_arithmetic_argument_as_int() {
        check(
            r"<?php
class Repository
{
    public function run(int $count)
    {
        $this->handle($count + 1);
    }

    private function handle($value)
    {
        return $value;
    }
}",
            r"<?php
class Repository
{
    public function run(int $count)
    {
        $this->handle($count + 1);
    }

    private function handle(int $value)
    {
        return $value;
    }
}",
        );
    }

    #[test]
    fn types_a_mixed_int_and_float_arithmetic_argument_as_float() {
        check(
            r"<?php
class Repository
{
    public function run(int $count)
    {
        $this->handle($count * 1.5);
    }

    private function handle($value)
    {
        return $value;
    }
}",
            r"<?php
class Repository
{
    public function run(int $count)
    {
        $this->handle($count * 1.5);
    }

    private function handle(float $value)
    {
        return $value;
    }
}",
        );
    }

    #[test]
    fn types_a_modulo_argument_as_int() {
        check(
            r"<?php
class Repository
{
    public function run($a, $b)
    {
        $this->handle($a % $b);
    }

    private function handle($value)
    {
        return $value;
    }
}",
            r"<?php
class Repository
{
    public function run($a, $b)
    {
        $this->handle($a % $b);
    }

    private function handle(int $value)
    {
        return $value;
    }
}",
        );
    }

    #[test]
    fn types_from_consistent_variables_across_several_calls() {
        check(
            r"<?php
class Repository
{
    public function run()
    {
        $first = 1;
        $this->handle($first);
    }

    public function again()
    {
        $second = 2;
        $this->handle($second);
    }

    private function handle($value)
    {
        return $value;
    }
}",
            r"<?php
class Repository
{
    public function run()
    {
        $first = 1;
        $this->handle($first);
    }

    public function again()
    {
        $second = 2;
        $this->handle($second);
    }

    private function handle(int $value)
    {
        return $value;
    }
}",
        );
    }

    #[test]
    fn leaves_a_direct_literal_argument_to_the_scalar_rule() {
        let source = r"<?php
class Repository
{
    public function run()
    {
        $this->handle(1000);
    }

    private function handle($value)
    {
        return $value;
    }
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_parameter_untyped_when_the_variable_has_two_assignments() {
        let source = r"<?php
class Repository
{
    public function run()
    {
        $action = 1000;
        $action = 2000;
        $this->handle($action);
    }

    private function handle($value)
    {
        return $value;
    }
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_parameter_untyped_when_the_enclosing_parameter_is_untyped() {
        let source = r"<?php
class Repository
{
    public function run($id)
    {
        $this->handle($id);
    }

    private function handle($value)
    {
        return $value;
    }
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_parameter_untyped_when_the_enclosing_parameter_is_nullable() {
        let source = r"<?php
class Repository
{
    public function run(?int $id)
    {
        $this->handle($id);
    }

    private function handle($value)
    {
        return $value;
    }
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_parameter_untyped_when_the_variable_is_defined_in_another_scope() {
        let source = r"<?php
class Repository
{
    public function seed()
    {
        $action = 1000;
    }

    public function run()
    {
        $this->handle($action);
    }

    private function handle($value)
    {
        return $value;
    }
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_parameter_untyped_when_a_reassigned_parameter_is_passed() {
        let source = r"<?php
class Repository
{
    public function run(int $id)
    {
        $id = 'text';
        $this->handle($id);
    }

    private function handle($value)
    {
        return $value;
    }
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_parameter_untyped_when_variables_disagree_across_calls() {
        let source = r"<?php
class Repository
{
    public function run()
    {
        $number = 1;
        $this->handle($number);
    }

    public function again()
    {
        $label = 'text';
        $this->handle($label);
    }

    private function handle($value)
    {
        return $value;
    }
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_public_method_untouched() {
        let source = r"<?php
class Repository
{
    public function run()
    {
        $action = 1000;
        $this->handle($action);
    }

    public function handle($value)
    {
        return $value;
    }
}";
        check(source, source);
    }

    #[test]
    fn leaves_an_already_typed_parameter_untouched() {
        let source = r"<?php
class Repository
{
    public function run()
    {
        $action = 1000;
        $this->handle($action);
    }

    private function handle(string $value)
    {
        return $value;
    }
}";
        check(source, source);
    }

    #[test]
    fn skips_the_whole_method_when_a_call_uses_named_arguments() {
        let source = r"<?php
class Repository
{
    public function run()
    {
        $action = 1000;
        $this->handle(value: $action);
    }

    private function handle($value)
    {
        return $value;
    }
}";
        check(source, source);
    }

    #[test]
    fn flow_narrows_a_variable_by_an_is_array_guard() {
        check_flow(
            r"foreach ($items as $item) {
            if (! is_array($item)) {
                continue;
            }
            $this->handle($item);
        }",
            "array $value",
        );
    }

    #[test]
    fn flow_narrows_a_parameter_by_an_isset_property_guard() {
        check_flow(
            r"if (! isset($data->type)) {
            return;
        }
        $this->handle($data);",
            "object $value",
        );
    }

    #[test]
    fn flow_keeps_a_guarded_variable_written_before_the_call() {
        check_flow(
            r"if (! is_array($data)) {
            return;
        }
        $data = 5 . $data;
        $data = 'x';
        $this->handle($data);",
            "$value",
        );
    }

    #[test]
    fn flow_keeps_a_guarded_variable_written_in_a_loop_around_the_call() {
        check_flow(
            r"if (! is_array($data)) {
            return;
        }
        while (true) {
            $this->handle($data);
            $data = null;
        }",
            "$value",
        );
    }

    #[test]
    fn flow_types_from_a_native_function_s_return() {
        check_flow(
            r"$merged = array_merge($data, []);
        $this->handle($merged);",
            "array $value",
        );
    }

    #[test]
    fn flow_types_a_pathinfo_key() {
        check_flow(
            r"$shape = pathinfo('/www/lib.php');
        $this->handle($shape['basename']);",
            "string $value",
        );
    }

    #[test]
    fn flow_keeps_an_optional_pathinfo_key() {
        check_flow(
            r"$shape = pathinfo('/www/lib.php');
        $this->handle($shape['extension']);",
            "$value",
        );
    }

    #[test]
    fn flow_types_a_key_of_an_array_built_by_literal_key_writes() {
        check_flow(
            r"$built = [];
        $built[10] = 'foo';
        $this->handle($built[10]);",
            "string $value",
        );
    }

    #[test]
    fn flow_keeps_a_key_of_an_array_written_elsewhere() {
        check_flow(
            r"$built = [];
        $built[10] = 'foo';
        $built[] = 5;
        $this->handle($built[10]);",
            "$value",
        );
    }
}
