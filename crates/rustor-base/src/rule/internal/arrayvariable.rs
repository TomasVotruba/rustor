//! Decides whether a method returns an array through a variable that provably
//! holds only array literals, and writes the `@return` tag Rector adds beside
//! the new `array` type.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Arena, ExprArrayDimFetch, ExprAssign, Node, Parameter, StmtClassMethod, StmtReturn};
use php_parser::token::{Token, TokenId};
use php_parser::visitor::nsresolver::resolved_name;
use php_parser::visitor::walk::walk;

use super::docblock;
use super::flow::{Atom, TypeMap};
use super::methodreturn::{body_write_count, collect_returns, is_written};
use super::nodeutil::{identifier_name, text};

/// Methods of the enclosing class declaring an `array` return type, by
/// lowercased name; the value marks one with no doc comment, whose items are
/// untyped.
pub type ArrayMethods = HashMap<String, bool>;

/// Approves an assigned call returning an array of untyped items.
pub type ArrayCall<'f> = Option<&'f dyn Fn(&Node<'_>) -> bool>;

/// Whether a method of a name may take the argument at a position, or a named
/// argument when none, by reference.
pub type MethodByReference<'f> = &'f dyn Fn(&str, Option<usize>) -> bool;

/// Whether a variable of a function body is assigned an array literal, and
/// whether it is written any other way. Passing the variable to a built-in
/// that only reads it, like count(), or to a method, constructor included,
/// that method_by_reference rules out taking it by reference, is no write.
pub fn writes_reading_by_value(
    body: &Node<'_>,
    name: &str,
    method_by_reference: MethodByReference<'_>,
) -> (bool, bool) {
    let writes = collect_writes_with(std::slice::from_ref(body), None, None, Some(method_by_reference));
    (writes.array_assigned.contains(name), writes.other_write.contains(name))
}

const BUILTIN_TYPE_NAMES: &[&str] = &[
    "int", "string", "float", "bool", "array", "iterable", "callable", "object", "mixed", "void", "null", "never",
    "false", "true", "self", "static", "parent",
];

/// `array` when every return yields an array and at least one does so through a
/// variable known to hold only array literals. A method whose returns are all
/// direct literals is left to the array-literal rules.
pub fn resolve_return_type(returns: &[&StmtReturn<'_>], method_body: &Node<'_>) -> Option<String> {
    let statements = std::slice::from_ref(method_body);
    resolve_from_writes(returns, statements, &collect_writes(statements, None, None))
}

/// Like [`resolve_return_type`], for a body given as its statements, such as a
/// closure's.
pub fn resolve_return_type_in(returns: &[&StmtReturn<'_>], statements: &[Node<'_>]) -> Option<String> {
    resolve_from_writes(returns, statements, &collect_writes(statements, None, None))
}

/// Like [`resolve_return_type`], also counting an assignment from a call of one
/// of array_methods through `$this->`, `self::` or `static::`, or from a call
/// array_call approves, as an array write.
pub fn resolve_return_type_with_array_methods(
    returns: &[&StmtReturn<'_>],
    method_body: &Node<'_>,
    array_methods: &ArrayMethods,
    array_call: ArrayCall<'_>,
) -> Option<String> {
    let statements = std::slice::from_ref(method_body);
    resolve_from_writes(
        returns,
        statements,
        &collect_writes(statements, Some(array_methods), array_call),
    )
}

fn resolve_from_writes(returns: &[&StmtReturn<'_>], statements: &[Node<'_>], writes: &WriteFacts) -> Option<String> {
    let top = match statements {
        [Node::StmtStmtList(list)] => list.stmts.as_deref().unwrap_or_default(),
        _ => statements,
    };
    // the index of the top-level statement holding each return, by address
    let mut return_positions = HashMap::new();
    for (index, statement) in top.iter().enumerate() {
        for return_node in collect_returns(statement) {
            return_positions.insert(std::ptr::from_ref(return_node) as usize, index);
        }
    }
    // as Rector, the variable is surely an array from a top-level array assignment on, so returned after one
    let assigned_before = |name: &str, position: usize| {
        top[..position].iter().any(|statement| {
            matches!(statement, Node::StmtExpression(expression)
                if matches!(&expression.expr, Some(Node::ExprAssign(assign))
                    if writes.array_assignments.contains(&(std::ptr::from_ref(&**assign) as usize))
                        && matches!(&assign.var, Some(Node::ExprVariable(variable))
                            if identifier_name(variable.name.as_ref()) == Some(name))))
        })
    };
    let mut saw_variable = false;
    for return_node in returns {
        match &return_node.expr {
            // a direct literal is allowed alongside a variable return
            Some(Node::ExprArray(_)) => {}
            Some(Node::ExprVariable(variable)) => {
                let name = identifier_name(variable.name.as_ref())?;
                if !writes.array_assigned.contains(name) || writes.other_write.contains(name) {
                    return None;
                }
                let position = return_positions.get(&(std::ptr::from_ref(*return_node) as usize))?;
                if !assigned_before(name, *position) {
                    return None;
                }
                saw_variable = true;
            }
            _ => return None,
        }
    }
    saw_variable.then(|| "array".to_string())
}

#[derive(Default)]
struct WriteFacts {
    array_assigned: HashSet<String>,
    /// The array assignments, by address.
    array_assignments: HashSet<usize>,
    /// Variables written by anything but a plain array literal assignment.
    other_write: HashSet<String>,
}

impl WriteFacts {
    fn mark_written(&mut self, node: Option<&Node<'_>>) {
        if let Some(Node::ExprVariable(variable)) = node
            && let Some(name) = identifier_name(variable.name.as_ref())
        {
            self.other_write.insert(name.to_string());
        }
    }

    /// Marks a write target, descending into a `list()` or `[...]` pattern.
    fn mark_destructured(&mut self, node: Option<&Node<'_>>) {
        let items = match node {
            Some(Node::ExprList(list)) => list.items.as_deref(),
            Some(Node::ExprArray(array)) => array.items.as_deref(),
            _ => return self.mark_written(node),
        };
        for item in items.unwrap_or_default() {
            if let Node::ExprArrayItem(item) = item {
                self.mark_destructured(item.val.as_ref());
            }
        }
    }
}

/// Records, per bare variable, whether it was assigned an array literal and
/// whether it was written any other way. Dim-fetch writes keep it an array.
fn collect_writes(
    statements: &[Node<'_>],
    array_methods: Option<&ArrayMethods>,
    array_call: ArrayCall<'_>,
) -> WriteFacts {
    collect_writes_with(statements, array_methods, array_call, None)
}

/// Built-ins that read an argument but never write it.
const BY_VALUE_FUNCTIONS: [&str; 7] = [
    "count",
    "sizeof",
    "in_array",
    "is_array",
    "implode",
    "array_key_exists",
    "key_exists",
];

/// Built-ins taking an array by reference at the first argument and leaving it an array.
pub(crate) const ARRAY_KEEPING_FUNCTIONS: [&str; 20] = [
    "array_multisort",
    "array_pop",
    "array_push",
    "array_shift",
    "array_splice",
    "array_unshift",
    "array_walk",
    "array_walk_recursive",
    "arsort",
    "asort",
    "krsort",
    "ksort",
    "natcasesort",
    "natsort",
    "rsort",
    "shuffle",
    "sort",
    "uasort",
    "uksort",
    "usort",
];

/// Whether expr is a call to a native function that returns an array on every input, since PHP 7.0.
fn is_native_array_call(expr: &Node<'_>) -> bool {
    super::nativefunction::return_type(expr) == Some("array")
        && !super::nativefunction::call_return_changed_in_php80(expr)
}

/// The arguments of a native function call that the function cannot leave anything but an array: those it takes by
/// value, and the array an [`ARRAY_KEEPING_FUNCTIONS`] entry sorts or fills.
fn native_array_safe_arguments(call: &php_parser::ast::ExprFunctionCall<'_>) -> Vec<usize> {
    let Some(part) = super::funccall::single_name_part(call.function.as_ref()) else {
        return Vec::new();
    };
    let name = text(part.value).to_lowercase();
    let Some(parameters) = super::nativefunction::parameters(&name) else {
        return Vec::new();
    };
    let keeps_array = ARRAY_KEEPING_FUNCTIONS.contains(&name.as_str());
    let mut safe = Vec::new();
    for (index, argument) in call.args.iter().flatten().enumerate() {
        let Node::Argument(node) = argument else {
            continue;
        };
        if node.name.is_some() || node.variadic_tkn.is_some() {
            continue;
        }
        let parameter = parameters
            .get(index)
            .or_else(|| parameters.last().filter(|parameter| parameter.variadic));
        let Some(parameter) = parameter else {
            continue;
        };
        if !parameter.by_reference || (keeps_array && index == 0) {
            safe.push(std::ptr::from_ref(argument.attributes()) as usize);
        }
    }
    safe
}

/// [`collect_writes`], where method_by_reference makes passing a variable to a
/// built-in that only reads it, like count(), or to a method it rules out
/// taking it by reference no write.
fn collect_writes_with(
    statements: &[Node<'_>],
    array_methods: Option<&ArrayMethods>,
    array_call: ArrayCall<'_>,
    method_by_reference: Option<MethodByReference<'_>>,
) -> WriteFacts {
    let mut facts = WriteFacts::default();
    let mut read_arguments = HashSet::new();
    let mut visit = |node: &Node<'_>| match node {
        Node::ExprFunctionCall(call) if method_by_reference.is_none() => {
            read_arguments.extend(native_array_safe_arguments(call));
        }
        Node::ExprFunctionCall(call) => {
            read_arguments.extend(native_array_safe_arguments(call));
            if super::funccall::single_name_part(call.function.as_ref())
                .is_some_and(|part| BY_VALUE_FUNCTIONS.contains(&text(part.value).to_lowercase().as_str()))
            {
                for argument in call.args.iter().flatten() {
                    read_arguments.insert(std::ptr::from_ref(argument.attributes()) as usize);
                }
            }
        }
        Node::ExprMethodCall(_) | Node::ExprNullsafeMethodCall(_) | Node::ExprStaticCall(_) | Node::ExprNew(_) => {
            let Some(method_by_reference) = method_by_reference else {
                return;
            };
            let (method, arguments) = match node {
                Node::ExprMethodCall(call) => (identifier_name(call.method.as_ref()), call.args.as_deref()),
                Node::ExprNullsafeMethodCall(call) => (identifier_name(call.method.as_ref()), call.args.as_deref()),
                Node::ExprStaticCall(call) => (identifier_name(call.call.as_ref()), call.args.as_deref()),
                Node::ExprNew(new) => (Some("__construct"), new.args.as_deref()),
                _ => return,
            };
            // a dynamic method name may reach any method
            let Some(method) = method else {
                return;
            };
            for (index, argument) in arguments.unwrap_or_default().iter().enumerate() {
                let position = match argument {
                    Node::Argument(argument) if argument.name.is_some() => None,
                    _ => Some(index),
                };
                if !method_by_reference(method, position) {
                    read_arguments.insert(std::ptr::from_ref(argument.attributes()) as usize);
                }
            }
        }
        Node::ExprAssign(node) => {
            let Some(Node::ExprVariable(variable)) = &node.var else {
                facts.mark_destructured(node.var.as_ref());
                return;
            };
            let Some(name) = identifier_name(variable.name.as_ref()) else {
                return;
            };
            let is_array = match &node.expr {
                Some(Node::ExprArray(_)) => true,
                Some(expr) => {
                    is_native_array_call(expr)
                        || array_call.is_some_and(|array_call| array_call(expr))
                        || array_method_call_name(expr, array_methods).is_some()
                }
                None => false,
            };
            if is_array {
                facts.array_assigned.insert(name.to_string());
                facts.array_assignments.insert(std::ptr::from_ref(&**node) as usize);
            } else {
                facts.other_write.insert(name.to_string());
            }
        }
        Node::Argument(argument) => {
            if !read_arguments.contains(&(std::ptr::from_ref(&argument.attributes) as usize))
                || argument.variadic_tkn.is_some()
            {
                facts.mark_written(argument.expr.as_ref());
            }
        }
        Node::ExprAssignReference(node) => {
            facts.mark_written(node.var.as_ref());
            facts.mark_written(node.expr.as_ref());
        }
        Node::ExprArrayItem(node) if node.ampersand_tkn.is_some() => facts.mark_written(node.val.as_ref()),
        Node::ExprClosureUse(node) if node.ampersand_tkn.is_some() => facts.mark_written(node.var.as_ref()),
        // the iterated array stays an array even when its items are taken by reference
        Node::StmtForeach(node) => {
            facts.mark_destructured(node.key.as_ref());
            facts.mark_destructured(node.var.as_ref());
        }
        Node::StmtCatch(node) => facts.mark_written(node.var.as_ref()),
        Node::StmtGlobal(node) => node.vars.iter().flatten().for_each(|var| facts.mark_written(Some(var))),
        Node::StmtStaticVar(node) => facts.mark_written(node.var.as_ref()),
        Node::StmtUnset(node) => node.vars.iter().flatten().for_each(|var| facts.mark_written(Some(var))),
        Node::ExprPreInc(node) => facts.mark_written(node.var.as_ref()),
        Node::ExprPreDec(node) => facts.mark_written(node.var.as_ref()),
        Node::ExprPostInc(node) => facts.mark_written(node.var.as_ref()),
        Node::ExprPostDec(node) => facts.mark_written(node.var.as_ref()),
        Node::ExprAssignBitwiseAnd(node) => facts.mark_written(node.var.as_ref()),
        Node::ExprAssignBitwiseOr(node) => facts.mark_written(node.var.as_ref()),
        Node::ExprAssignBitwiseXor(node) => facts.mark_written(node.var.as_ref()),
        Node::ExprAssignCoalesce(node) => facts.mark_written(node.var.as_ref()),
        Node::ExprAssignConcat(node) => facts.mark_written(node.var.as_ref()),
        Node::ExprAssignDiv(node) => facts.mark_written(node.var.as_ref()),
        Node::ExprAssignMinus(node) => facts.mark_written(node.var.as_ref()),
        Node::ExprAssignMod(node) => facts.mark_written(node.var.as_ref()),
        Node::ExprAssignMul(node) => facts.mark_written(node.var.as_ref()),
        Node::ExprAssignPlus(node) => facts.mark_written(node.var.as_ref()),
        Node::ExprAssignPow(node) => facts.mark_written(node.var.as_ref()),
        Node::ExprAssignShiftLeft(node) => facts.mark_written(node.var.as_ref()),
        Node::ExprAssignShiftRight(node) => facts.mark_written(node.var.as_ref()),
        _ => {}
    };
    for statement in statements {
        walk(statement, &mut visit);
    }
    facts
}

/// The lowercased name of the array_methods entry expr calls through
/// `$this->`, `self::` or `static::`.
fn array_method_call_name(expr: &Node<'_>, array_methods: Option<&ArrayMethods>) -> Option<String> {
    let array_methods = array_methods.filter(|array_methods| !array_methods.is_empty())?;
    let (method_name, arguments) = match expr {
        Node::ExprMethodCall(call) => {
            let Some(Node::ExprVariable(variable)) = &call.var else {
                return None;
            };
            if identifier_name(variable.name.as_ref()) != Some("$this") {
                return None;
            }
            (call.method.as_ref(), call.args.as_deref())
        }
        Node::ExprStaticCall(call) if is_self_or_static(call.class.as_ref()) => {
            (call.call.as_ref(), call.args.as_deref())
        }
        _ => return None,
    };
    let lowered = identifier_name(method_name)?.to_lowercase();
    if !array_methods.contains_key(&lowered) {
        return None;
    }
    // `$this->name(...)` is a first-class callable, yielding a Closure
    let first_class_callable = arguments.unwrap_or_default().iter().any(|argument| {
        matches!(argument, Node::Argument(argument) if argument.variadic_tkn.is_some() && argument.expr.is_none())
    });
    (!first_class_callable).then_some(lowered)
}

/// Whether a class reference is `self` (a name) or `static` (an identifier).
fn is_self_or_static(class: Option<&Node<'_>>) -> bool {
    let name = match class {
        Some(Node::Identifier(identifier)) => text(identifier.value),
        Some(Node::Name(name)) => match name.parts.as_deref() {
            Some([Node::NamePart(part)]) => text(part.value),
            _ => return false,
        },
        _ => "",
    };
    name.eq_ignore_ascii_case("self") || name.eq_ignore_ascii_case("static")
}

/// Adds the `@return` tag Rector writes beside a new `array` return type when
/// the returned variable's items have a provable type: `list<T>` for exactly
/// one item of type T, `mixed[]` for keyed writes of untyped values. A method
/// already carrying a comment gets no tag.
pub fn add_return_doc<'a>(arena: &'a Arena, method: &mut StmtClassMethod<'a>) {
    add_return_doc_with_array_methods(arena, method, None, None);
}

/// Like [`add_return_doc`], also writing `mixed[]` for a variable only ever set
/// to `[]` or to a call of an undocumented array method or one array_call
/// approves.
pub fn add_return_doc_with_array_methods<'a>(
    arena: &'a Arena,
    method: &mut StmtClassMethod<'a>,
    array_methods: Option<&ArrayMethods>,
    array_call: ArrayCall<'_>,
) {
    let Some(leading) = docblock::leading_token(method) else {
        return;
    };
    let trivia = leading.free_floating.unwrap_or_default();
    if trivia.is_empty() || trivia.iter().any(|token| token.id != TokenId::T_WHITESPACE) {
        return;
    }
    let Some(doc_type) = return_doc_type(method, array_methods, array_call) else {
        return;
    };
    let whitespace = text(trivia[trivia.len() - 1].value);
    let indent = &whitespace[whitespace.rfind('\n').map_or(0, |index| index + 1)..];
    let comment = format!("/**\n{indent} * @return {doc_type}\n{indent} */");
    let mut new_trivia: Vec<Token<'a>> = trivia.to_vec();
    new_trivia.push(*super::tokens::token(arena, TokenId::T_DOC_COMMENT, &comment));
    new_trivia.push(*super::tokens::token(
        arena,
        TokenId::T_WHITESPACE,
        &format!("\n{indent}"),
    ));
    let new_trivia: &'a [Token<'a>] = arena.alloc_slice_copy(&new_trivia);
    if let Some(slot) = docblock::leading_token_mut(method) {
        *slot = super::tokens::with_trivia(arena, slot, Some(new_trivia));
    }
}

/// One write into the returned variable: a plain assignment, an item write
/// `$values[key] = value`, or a property write on an item.
struct ArrayWrite<'t, 'a> {
    assign: &'t ExprAssign<'a>,
    dim_fetch: Option<&'t ExprArrayDimFetch<'a>>,
    property_write: bool,
}

fn return_doc_type(
    method: &StmtClassMethod<'_>,
    array_methods: Option<&ArrayMethods>,
    array_call: ArrayCall<'_>,
) -> Option<String> {
    let body = method.stmt.as_ref()?;
    let Node::StmtStmtList(list) = body else {
        return None;
    };
    let statements = list.stmts.as_deref().unwrap_or_default();
    let Some(Node::StmtReturn(last_return)) = statements.last() else {
        return None;
    };
    let Some(Node::ExprVariable(returned)) = &last_return.expr else {
        return None;
    };
    let name = identifier_name(returned.name.as_ref())?;

    // every other return must be a bare `[]`, which leaves the item type alone
    let returns = collect_returns(body);
    for return_node in &returns {
        if std::ptr::eq(*return_node, &**last_return) {
            continue;
        }
        match &return_node.expr {
            Some(Node::ExprArray(array)) if array.items.as_ref().is_none_or(|items| items.is_empty()) => {}
            _ => return None,
        }
    }

    let collector = collect_array_writes(body, name);
    // a native array call or a sort leaves the items untyped, whatever else writes them
    if collector.native_writes {
        return Some("mixed[]".to_string());
    }
    // any use besides the collected writes and the final return could change
    // the array in a way the walk does not model
    if collector.occurrences != collector.writes.len() + collector.iterations + 1 {
        return None;
    }

    let top_level: HashSet<usize> = statements
        .iter()
        .filter_map(|statement| match statement {
            Node::StmtExpression(expression) => match &expression.expr {
                Some(Node::ExprAssign(assign)) => Some(address(assign)),
                _ => None,
            },
            _ => None,
        })
        .collect();

    if undocumented_array_calls(&collector.writes, array_methods, array_call) {
        return Some("mixed[]".to_string());
    }

    let typer = ItemTyper { method };
    let all_plain = collector
        .writes
        .iter()
        .all(|write| !write.property_write && top_level.contains(&address(write.assign)));
    if returns.len() == 1 && all_plain {
        return typer.single_item_list(&collector.writes);
    }
    typer.untyped_keyed_array(&collector.writes, &top_level)
}

/// Whether every write sets the variable to `[]` or to a call of an
/// undocumented array method, at least once the latter.
fn undocumented_array_calls(
    writes: &[ArrayWrite<'_, '_>],
    array_methods: Option<&ArrayMethods>,
    array_call: ArrayCall<'_>,
) -> bool {
    let mut saw_call = false;
    for write in writes {
        if write.dim_fetch.is_some() || write.property_write {
            return false;
        }
        let Some(expr) = &write.assign.expr else {
            return false;
        };
        if let Node::ExprArray(array) = expr
            && array.items.as_ref().is_none_or(|items| items.is_empty())
        {
            continue;
        }
        if array_call.is_some_and(|array_call| array_call(expr)) {
            saw_call = true;
            continue;
        }
        let documented_free = array_method_call_name(expr, array_methods)
            .and_then(|method_name| array_methods?.get(&method_name).copied())
            .unwrap_or(false);
        if !documented_free {
            return false;
        }
        saw_call = true;
    }
    saw_call
}

struct ItemTyper<'t, 'a> {
    method: &'t StmtClassMethod<'a>,
}

impl<'t, 'a> ItemTyper<'t, 'a> {
    /// Replays straight-line writes the way PHPStan tracks a constant array,
    /// yielding `list<T>` when exactly one item remains.
    fn single_item_list(&self, writes: &[ArrayWrite<'_, '_>]) -> Option<String> {
        let mut item_types = Vec::new();
        for write in writes {
            let Some(dim_fetch) = write.dim_fetch else {
                let Some(Node::ExprArray(array)) = &write.assign.expr else {
                    return None;
                };
                item_types.clear();
                for item in array.items.iter().flatten() {
                    let Node::ExprArrayItem(item) = item else {
                        return None;
                    };
                    if item.key.is_some() || item.ellipsis_tkn.is_some() || item.ampersand_tkn.is_some() {
                        return None;
                    }
                    item_types.push(self.constant_type(item.val.as_ref()?)?);
                }
                continue;
            };
            if dim_fetch.dim.is_some() {
                return None;
            }
            item_types.push(self.constant_type(write.assign.expr.as_ref()?)?);
        }
        match item_types.as_slice() {
            [item_type] => Some(format!("list<{item_type}>")),
            _ => None,
        }
    }

    /// An array started empty and filled through computed keys with untyped
    /// values, which PHPStan generalizes to an array of mixed.
    fn untyped_keyed_array(&self, writes: &[ArrayWrite<'_, '_>], top_level: &HashSet<usize>) -> Option<String> {
        let mut saw_item_write = false;
        for write in writes {
            let Some(dim_fetch) = write.dim_fetch else {
                match &write.assign.expr {
                    Some(Node::ExprArray(array))
                        if array.items.as_ref().is_none_or(|items| items.is_empty())
                            && top_level.contains(&address(write.assign)) => {}
                    _ => return None,
                }
                continue;
            };
            if !self.is_computed_key(dim_fetch.dim.as_ref()) {
                return None;
            }
            if write.property_write {
                continue;
            }
            if !write.assign.expr.as_ref().is_some_and(|expr| self.is_untyped(expr)) {
                return None;
            }
            saw_item_write = true;
        }
        saw_item_write.then(|| "mixed[]".to_string())
    }

    /// A value described the way PHPStan prints its native type.
    fn constant_type(&self, expr: &Node<'_>) -> Option<String> {
        match expr {
            Node::ScalarString(node) => {
                let raw = text(node.value);
                let quote = raw.chars().next()?;
                if raw.len() < 2 || (quote != '\'' && quote != '"') || !raw.ends_with(quote) {
                    return None;
                }
                let content = &raw[1..raw.len() - 1];
                content
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "_ .,:;/-".contains(c))
                    .then(|| format!("'{content}'"))
            }
            Node::ScalarLnumber(node) => {
                let raw = text(node.value);
                let plain = raw == "0"
                    || (raw.starts_with(|c: char| ('1'..='9').contains(&c)) && raw.chars().all(|c| c.is_ascii_digit()));
                plain.then(|| raw.to_string())
            }
            Node::ExprNew(node) => class_name(node.class.as_ref()?),
            Node::ExprVariable(variable) => {
                let parameter = self.parameter(variable)?;
                let parameter_type = parameter.r#type.as_ref()?;
                if parameter.default_value.is_some()
                    || parameter.ampersand_tkn.is_some()
                    || parameter.variadic_tkn.is_some()
                {
                    return None;
                }
                // the parameter is read once, in this write, so nothing rebinds it first
                let name = identifier_name(variable.name.as_ref())?;
                if count_occurrences(self.method.stmt.as_ref()?, name) != 1 {
                    return None;
                }
                if let Node::Identifier(identifier) = parameter_type {
                    return scalar_type(text(identifier.value));
                }
                if let Some(scalar) = single_part_name(parameter_type).and_then(scalar_type) {
                    return Some(scalar);
                }
                class_name(parameter_type)
            }
            _ => None,
        }
    }

    /// Whether a value's native type is provably mixed: an untyped parameter,
    /// a foreach value taken from one, or a property or item read off either.
    fn is_untyped(&self, expr: &Node<'_>) -> bool {
        match expr {
            Node::ExprPropertyFetch(node) => node.var.as_ref().is_some_and(|var| self.is_untyped(var)),
            Node::ExprNullsafePropertyFetch(node) => node.var.as_ref().is_some_and(|var| self.is_untyped(var)),
            Node::ExprArrayDimFetch(node) => node.var.as_ref().is_some_and(|var| self.is_untyped(var)),
            Node::ExprVariable(variable) => {
                let Some(name) = identifier_name(variable.name.as_ref()) else {
                    return false;
                };
                let Some(body) = self.method.stmt.as_ref() else {
                    return false;
                };
                if let Some(parameter) = self.parameter(variable) {
                    return parameter.r#type.is_none()
                        && parameter.ampersand_tkn.is_none()
                        && parameter.variadic_tkn.is_none()
                        && !is_written(body, name);
                }
                if body_write_count(body, name) != 1 {
                    return false;
                }
                let mut found = None;
                walk(body, &mut |node| {
                    if let Node::StmtForeach(foreach) = node
                        && let Some(Node::ExprVariable(value)) = &foreach.var
                        && identifier_name(value.name.as_ref()) == Some(name)
                    {
                        found = Some(&**foreach);
                    }
                });
                found.is_some_and(|foreach| {
                    foreach.ampersand_tkn.is_none() && foreach.expr.as_ref().is_some_and(|expr| self.is_untyped(expr))
                })
            }
            _ => false,
        }
    }

    /// Whether an item key can never be a constant: an untyped value, or a
    /// concatenation built from one.
    fn is_computed_key(&self, key: Option<&Node<'_>>) -> bool {
        match key {
            None => false,
            Some(Node::ExprBinaryConcat(concat)) => {
                self.is_computed_key(concat.left.as_ref()) || self.is_computed_key(concat.right.as_ref())
            }
            Some(key) => self.is_untyped(key),
        }
    }

    fn parameter(&self, variable: &php_parser::ast::ExprVariable<'_>) -> Option<&'t Parameter<'a>> {
        let name = identifier_name(variable.name.as_ref());
        self.method
            .params
            .iter()
            .flatten()
            .find_map(|parameter| match parameter {
                Node::Parameter(parameter) => match &parameter.var {
                    Some(Node::ExprVariable(own)) if identifier_name(own.name.as_ref()) == name => Some(&**parameter),
                    _ => None,
                },
                _ => None,
            })
    }
}

fn scalar_type(type_name: &str) -> Option<String> {
    let lowered = type_name.to_lowercase();
    ["int", "string", "float", "bool"]
        .contains(&lowered.as_str())
        .then_some(lowered)
}

fn single_part_name<'a>(node: &Node<'a>) -> Option<&'a str> {
    let Node::Name(name) = node else {
        return None;
    };
    match name.parts.as_deref() {
        Some([Node::NamePart(part)]) => Some(text(part.value)),
        _ => None,
    }
}

/// Resolves a class reference to `\Fully\Qualified\Name`; relative class
/// names, built-in types and anything dynamic stay unresolved.
fn class_name(node: &Node<'_>) -> Option<String> {
    if !matches!(node, Node::Name(_) | Node::NameFullyQualified(_)) {
        return None;
    }
    // a built-in type such as `array` or `iterable` is spelled as a name too
    if single_part_name(node).is_some_and(|type_name| BUILTIN_TYPE_NAMES.contains(&type_name.to_lowercase().as_str())) {
        return None;
    }
    let resolved = resolved_name(node)?.trim_start_matches('\\');
    (!resolved.is_empty()).then(|| format!("\\{resolved}"))
}

/// The writes into one variable, with every occurrence of it counted so a use
/// outside those writes is caught.
struct ArrayWriteCollector<'t, 'a> {
    occurrences: usize,
    writes: Vec<ArrayWrite<'t, 'a>>,
    /// By-value foreach loops over the variable, which read it unchanged.
    iterations: usize,
    /// Whether a native array call is assigned to it or an [`ARRAY_KEEPING_FUNCTIONS`] entry takes it.
    native_writes: bool,
}

fn collect_array_writes<'t, 'a>(body: &'t Node<'a>, name: &str) -> ArrayWriteCollector<'t, 'a> {
    let mut collector = ArrayWriteCollector {
        occurrences: 0,
        writes: Vec::new(),
        iterations: 0,
        native_writes: false,
    };
    walk(body, &mut |node| match node {
        Node::StmtForeach(foreach) => {
            if let Some(Node::ExprVariable(variable)) = &foreach.expr
                && foreach.ampersand_tkn.is_none()
                && identifier_name(variable.name.as_ref()) == Some(name)
            {
                collector.iterations += 1;
            }
        }
        Node::ExprFunctionCall(call) => {
            if let Some(part) = super::funccall::single_name_part(call.function.as_ref())
                && ARRAY_KEEPING_FUNCTIONS.contains(&text(part.value).to_lowercase().as_str())
                && let Some(Node::Argument(argument)) = call.args.as_deref().and_then(<[_]>::first)
                && let Some(Node::ExprVariable(variable)) = &argument.expr
                && identifier_name(variable.name.as_ref()) == Some(name)
            {
                collector.native_writes = true;
            }
        }
        // a variable-variable may reach any variable, so it counts too
        Node::ExprVariable(variable) => {
            if identifier_name(variable.name.as_ref()).is_none_or(|own| own == name) {
                collector.occurrences += 1;
            }
        }
        Node::ExprAssign(assign) => {
            let (target, property_write) = match &assign.var {
                Some(Node::ExprPropertyFetch(fetch)) => (fetch.var.as_ref(), true),
                target => (target.as_ref(), false),
            };
            match target {
                Some(Node::ExprVariable(variable)) if !property_write => {
                    if identifier_name(variable.name.as_ref()) == Some(name) {
                        collector.native_writes |= assign.expr.as_ref().is_some_and(is_native_array_call);
                        collector.writes.push(ArrayWrite {
                            assign,
                            dim_fetch: None,
                            property_write: false,
                        });
                    }
                }
                Some(Node::ExprArrayDimFetch(dim_fetch)) => {
                    if let Some(Node::ExprVariable(variable)) = &dim_fetch.var
                        && identifier_name(variable.name.as_ref()) == Some(name)
                    {
                        collector.writes.push(ArrayWrite {
                            assign,
                            dim_fetch: Some(dim_fetch),
                            property_write,
                        });
                    }
                }
                _ => {}
            }
        }
        _ => {}
    });
    collector
}

fn count_occurrences(body: &Node<'_>, name: &str) -> usize {
    let mut count = 0;
    walk(body, &mut |node| {
        if let Node::ExprVariable(variable) = node
            && identifier_name(variable.name.as_ref()) == Some(name)
        {
            count += 1;
        }
    });
    count
}

/// Identifies an assignment by address.
fn address(assign: &ExprAssign<'_>) -> usize {
    std::ptr::from_ref(assign) as usize
}

/// Whether a variable of a function body is assigned an array literal, and
/// whether it is written any other way.
pub fn writes(body: &Node<'_>, name: &str) -> (bool, bool) {
    let facts = collect_writes(std::slice::from_ref(body), None, None);
    (facts.array_assigned.contains(name), facts.other_write.contains(name))
}

/// The variable reads where the variable surely holds an array, by address:
/// first assigned an array literal by a top-level statement of its function
/// body, never written any other way, and read by a later top-level statement.
/// Superglobals are never counted.
pub fn defined_reads(root: &Node<'_>) -> HashSet<usize> {
    let mut reads = HashSet::new();
    super::nodewalk::inspect(root, &mut |node| {
        match node {
            Node::StmtFunction(function) => collect_defined_reads(function.stmts.as_deref(), &mut reads),
            Node::StmtClassMethod(method) => {
                if let Some(Node::StmtStmtList(body)) = &method.stmt {
                    collect_defined_reads(body.stmts.as_deref(), &mut reads);
                }
            }
            Node::ExprClosure(closure) => collect_defined_reads(closure.stmts.as_deref(), &mut reads),
            _ => {}
        }
        true
    });
    reads
}

fn collect_defined_reads(statements: Option<&[Node<'_>]>, reads: &mut HashSet<usize>) {
    let statements = statements.unwrap_or_default();
    if statements.iter().any(super::variablescope::has_hidden_access) {
        return;
    }
    let writes = collect_writes_with(statements, None, None, Some(&|_, _| true));
    let mut defined = HashSet::new();
    let mut mentioned = HashSet::new();
    for statement in statements {
        let name = array_literal_assignment(statement).filter(|name| {
            !mentioned.contains(*name) && writes.array_assigned.contains(*name) && !writes.other_write.contains(*name)
        });
        super::nodewalk::inspect(statement, &mut |node| match node {
            Node::StmtFunction(_) | Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtClass(_) => false,
            Node::ExprVariable(variable) => {
                if let Some(read_name) = identifier_name(variable.name.as_ref()) {
                    if defined.contains(read_name) {
                        reads.insert(std::ptr::from_ref(node.attributes()) as usize);
                    }
                    mentioned.insert(read_name.to_string());
                }
                true
            }
            _ => true,
        });
        // a literal naming the variable itself reads it before it is defined
        if let Some(name) = name
            && super::variablescope::count_variable(statement, name) == 1
        {
            defined.insert(name.to_string());
        }
    }
}

/// The variable of a `$name = [...];` statement.
fn array_literal_assignment<'a>(statement: &Node<'a>) -> Option<&'a str> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let Some(Node::ExprAssign(assign)) = &expression.expr else {
        return None;
    };
    if !matches!(assign.expr, Some(Node::ExprArray(_))) {
        return None;
    }
    let Some(Node::ExprVariable(variable)) = &assign.var else {
        return None;
    };
    let name = identifier_name(variable.name.as_ref())?;
    (!name.is_empty() && !name.starts_with("$_") && name != "$GLOBALS" && name != "$this").then_some(name)
}

/// The array return type Rector's strict new-array rule reads from native types: a variable a top-level statement
/// assigns an array, never assigned anything else, and every return an array, the variable itself when single.
pub fn resolve_from_flow(returns: &[&StmtReturn<'_>], method_body: &Node<'_>, types: &TypeMap) -> Option<String> {
    let is_array = |expr: &Node<'_>| {
        types
            .get(expr)
            .is_some_and(|found| !found.atoms().is_empty() && found.atoms().iter().all(|atom| *atom == Atom::Array))
    };
    let mut names: Vec<&str> = Vec::new();
    for statement in super::methodnever::body_statements(method_body) {
        if let Node::StmtExpression(expression) = statement
            && let Some(Node::ExprAssign(assign)) = &expression.expr
            && let Some(Node::ExprVariable(variable)) = &assign.var
            && let Some(name) = identifier_name(variable.name.as_ref())
            && assign.expr.as_ref().is_some_and(is_array)
        {
            names.push(name);
        }
    }
    if names.is_empty() || returns.iter().any(|return_node| return_node.expr.is_none()) {
        return None;
    }
    let mut overridden = HashSet::new();
    super::nodewalk::inspect(method_body, &mut |node| match node {
        Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => false,
        Node::ExprAssign(assign) => {
            if let Some(Node::ExprVariable(variable)) = &assign.var
                && let Some(name) = identifier_name(variable.name.as_ref())
                && let Some(expr) = &assign.expr
                && !matches!(expr, Node::ExprArray(_))
                && !is_array(expr)
            {
                overridden.insert(name);
            }
            true
        }
        _ => true,
    });
    names.retain(|name| !overridden.contains(name));
    if names.is_empty() {
        return None;
    }
    let exprs: Vec<&Node<'_>> = returns
        .iter()
        .filter_map(|return_node| return_node.expr.as_ref())
        .collect();
    if let [only] = exprs.as_slice() {
        let Node::ExprVariable(variable) = only else {
            return None;
        };
        if !identifier_name(variable.name.as_ref()).is_some_and(|name| names.contains(&name)) {
            return None;
        }
    }
    exprs.iter().all(|expr| is_array(expr)).then(|| "array".to_string())
}
