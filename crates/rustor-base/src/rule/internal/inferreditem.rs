//! Infers the item type of an array expression from how the enclosing function builds it: literals, locals only
//! assigned and appended to, native array functions, declared types of `$this` properties and methods, and the items a
//! called method documents with `@return`. Items of other origin are scalars, arrays or null, ternaries of them and
//! int arithmetic, also on the array's own items; anything else is not inferred. A local counts with every value
//! written to it, so the type holds wherever the local is read. Sorting it keeps its items.

use std::collections::HashSet;

use php_parser::ast::{Argument, ExprFunctionCall, Node};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;

use super::flow::{self, Atom, TypeMap};
use super::funccall::{is_constant, single_name_part};
use super::methodreturn::{body_write_count, expression_type, merge_types, type_text};
use super::nativeclass;
use super::nativefunction;
use super::nodeutil::{identifier_name, node_id, text};
use super::nodewalk::inspect;
use super::variablescope::has_hidden_access;
use crate::classsignature::{Collector, Type};

/// Functions returning the items of their first argument.
const ITEM_KEEPING_FUNCTIONS: &[&str] = &[
    "array_filter",
    "array_reverse",
    "array_slice",
    "array_unique",
    "array_values",
];

/// Native functions sorting the array passed by reference, which keeps its items.
const SORTING_FUNCTIONS: &[&str] = &[
    "arsort",
    "asort",
    "krsort",
    "ksort",
    "natcasesort",
    "natsort",
    "rsort",
    "sort",
    "uasort",
    "uksort",
    "usort",
];

/// Native functions returning a list of strings.
const STRING_LIST_FUNCTIONS: &[&str] = &["explode", "str_split", "mb_str_split"];

/// The function-like an array is read in.
pub struct Scope<'t, 'a, 'c> {
    pub body: &'t [Node<'a>],
    pub function_like: &'t Node<'a>,
    /// The class `$this` and `self` stand for
    pub class_fqn: Option<&'c str>,
    pub collector: Option<&'c Collector>,
    /// The functions the file declares, which may shadow a native one
    pub declared_functions: &'c HashSet<String>,
    pub types: &'c TypeMap,
}

/// The distinct native types a value may have, in order of appearance.
type Members = Vec<String>;

/// How a local is written.
enum Write<'t, 'a> {
    /// `$name = <value>`
    Assign(&'t Node<'a>),
    /// `$name[] = <value>` or `$name['key'] = <value>`
    Item(&'t Node<'a>),
}

impl<'t, 'a> Scope<'t, 'a, '_> {
    /// The parameter type every item of the array fits, null last.
    pub fn item_type(&self, array: &'t Node<'a>, php_version: Option<&Version>) -> Option<String> {
        if self.body.iter().any(has_hidden_access) {
            return None;
        }
        let mut members = self.items(array, &mut Vec::new())?;
        let nullable = members.iter().any(|member| member == "null");
        members.retain(|member| member != "null");
        match members.as_slice() {
            [] => None,
            [only] if nullable => Some(format!("?{only}")),
            _ => {
                if nullable {
                    members.push("null".to_string());
                }
                merge_types(&members, php_version)
            }
        }
    }

    /// The types of the items of an array, none for an array holding nothing.
    fn items(&self, array: &'t Node<'a>, visiting: &mut Vec<&'a str>) -> Option<Members> {
        match array {
            Node::ExprBrackets(brackets) => self.items(brackets.expr.as_ref()?, visiting),
            Node::ExprArray(array) => {
                let mut members = Members::new();
                for item in array.items.iter().flatten() {
                    let Node::ExprArrayItem(item) = item else {
                        return None;
                    };
                    if item.ellipsis_tkn.is_some() || item.ampersand_tkn.is_some() {
                        return None;
                    }
                    // a trailing comma leaves an empty item
                    if let Some(value) = &item.val {
                        add(&mut members, self.value(value, visiting)?);
                    }
                }
                Some(members)
            }
            Node::ExprVariable(variable) => self.local_items(identifier_name(variable.name.as_ref())?, visiting),
            Node::ExprFunctionCall(call) => self.call_items(call, visiting),
            Node::ExprMethodCall(call) => {
                self.documented_items(&self.object_class(call.var.as_ref()?)?, call.method.as_ref())
            }
            Node::ExprStaticCall(call) => {
                let class = resolved_name(call.class.as_ref()?)?;
                let is_own = ["self", "static"].iter().any(|own| class.eq_ignore_ascii_case(own));
                self.documented_items(if is_own { self.class_fqn? } else { class }, call.call.as_ref())
            }
            _ => None,
        }
    }

    /// The one class an object is of, also read from the `@var` tag of an untyped property.
    fn object_class(&self, object: &Node<'_>) -> Option<String> {
        if let Some(known) = self.types.bound(object) {
            return self.only_class(known);
        }
        let collector = self.collector?;
        let declared = match object {
            Node::ExprPropertyFetch(fetch) => {
                let class_fqn = self.object_class(fetch.var.as_ref()?)?;
                collector.property_doc_type(&class_fqn, identifier_name(fetch.prop.as_ref())?)?
            }
            Node::ExprMethodCall(call) => {
                let class_fqn = self.object_class(call.var.as_ref()?)?;
                let method = collector.declared_method(&class_fqn, identifier_name(call.method.as_ref())?)?;
                if method.return_type.source == "static" {
                    return Some(class_fqn);
                }
                &method.return_type.source
            }
            _ => return None,
        };
        self.only_class(&flow::Type::parse(declared)?)
    }

    fn only_class(&self, known: &flow::Type) -> Option<String> {
        match known.without_null().atoms() {
            [Atom::Static] => self.class_fqn.map(str::to_string),
            [Atom::Class(name)] => Some(name.to_string()),
            _ => None,
        }
    }

    /// The items of the array the called method documents with `@return`.
    fn documented_items(&self, class_fqn: &str, method: Option<&Node<'_>>) -> Option<Members> {
        let method = self.collector?.declared_method(class_fqn, identifier_name(method)?)?;
        // Rector reads a non-empty array as an array of mixed
        if method.doc_return_non_empty {
            return None;
        }
        let items = method.doc_return_array_items.as_str();
        let (core, nullable) = match items.strip_prefix('?') {
            Some(core) => (core, true),
            None => (items, false),
        };
        // a name of no known class may be a `@phpstan-type` alias
        let is_known = |member: &str| {
            !member.starts_with('\\')
                || nativeclass::exists(member)
                || self.collector.is_some_and(|all| all.uses_traits(member).is_some())
        };
        if core.is_empty() || !core.split('|').all(is_known) {
            return None;
        }
        Some(
            core.split('|')
                .chain(nullable.then_some("null"))
                .map(str::to_string)
                .collect(),
        )
    }

    fn local_items(&self, name: &'a str, visiting: &mut Vec<&'a str>) -> Option<Members> {
        // `$items = array_filter($items)` adds no item
        if visiting.contains(&name) {
            return Some(Members::new());
        }
        let writes = self.writes(name, false)?;
        visiting.push(name);
        let mut assigned = Members::new();
        let mut appended = Members::new();
        for write in writes {
            match write {
                Write::Assign(value) if is_constant(value, "null") => {}
                Write::Assign(value) => {
                    let members = self.items(value, visiting)?;
                    if members.is_empty() {
                        continue;
                    }
                    // a local reused for another array has no single item type
                    if !assigned.is_empty() && assigned != members {
                        return None;
                    }
                    assigned = members;
                }
                Write::Item(value) => add(&mut appended, self.value(value, visiting)?),
            }
        }
        visiting.pop();
        add(&mut assigned, appended);
        Some(assigned)
    }

    fn call_items(&self, call: &'t ExprFunctionCall<'a>, visiting: &mut Vec<&'a str>) -> Option<Members> {
        let name = self.native_name(call)?;
        let arguments = call
            .args
            .iter()
            .flatten()
            .map(|argument| match argument {
                Node::Argument(argument) => positional(argument),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()?;
        if STRING_LIST_FUNCTIONS.contains(&name.as_str()) {
            return Some(vec!["string".to_string()]);
        }
        if name == "array_keys" {
            return Some(vec!["int".to_string(), "string".to_string()]);
        }
        if ITEM_KEEPING_FUNCTIONS.contains(&name.as_str()) {
            return self.items(arguments.first()?, visiting);
        }
        match arguments.as_slice() {
            [callback, _] if name == "array_map" => self.callback_return(callback),
            _ => None,
        }
    }

    /// The type a callback returns: declared by a closure or arrow function, or of `trim(...)`.
    fn callback_return(&self, callback: &Node<'a>) -> Option<Members> {
        let return_type = match callback {
            Node::ExprClosure(closure) => type_text(closure.return_type.as_ref()?)?,
            Node::ExprArrowFunction(arrow) => type_text(arrow.return_type.as_ref()?)?,
            Node::ExprFunctionCall(call) => {
                let [Node::Argument(placeholder)] = call.args.as_deref()? else {
                    return None;
                };
                if placeholder.variadic_tkn.is_none() || placeholder.expr.is_some() {
                    return None;
                }
                nativefunction::named_return_type(&self.native_name(call)?)?.to_string()
            }
            _ => return None,
        };
        members_of(&return_type)
    }

    /// The types a single value may have.
    fn value(&self, expr: &'t Node<'a>, visiting: &mut Vec<&'a str>) -> Option<Members> {
        if let Some(type_name) = expression_type(expr) {
            return members_of(type_name);
        }
        match expr {
            Node::ExprBrackets(brackets) => self.value(brackets.expr.as_ref()?, visiting),
            Node::ExprConstFetch(_) => is_constant(expr, "null").then(|| vec!["null".to_string()]),
            Node::ExprFunctionCall(call) => {
                self.native_name(call)?;
                members_of(nativefunction::return_type(expr)?)
            }
            Node::ExprVariable(variable) => {
                let name = identifier_name(variable.name.as_ref())?;
                let mut members = match self.truthy_test(expr, name) {
                    None => return self.local_value(name, visiting),
                    // the value the `if` assigned, whatever is written to the local elsewhere
                    Some((Node::ExprAssign(assign), body))
                        if self.keeps_by_value(std::slice::from_ref(body), name, false) =>
                    {
                        self.value(assign.expr.as_ref()?, visiting)?
                    }
                    Some(_) => self.local_value(name, visiting)?,
                };
                members.retain(|member| member != "null");
                Some(members)
            }
            Node::ExprPropertyFetch(fetch) => {
                if !is_this(fetch.var.as_ref()) {
                    return None;
                }
                let name = identifier_name(fetch.prop.as_ref())?;
                declared_members(self.collector?.property_type(self.class_fqn?, name, false)?)
            }
            Node::ExprMethodCall(call) if is_this(call.var.as_ref()) => {
                self.method_return(identifier_name(call.method.as_ref())?)
            }
            Node::ExprTernary(ternary) => {
                let mut members = self.value(ternary.if_true.as_ref()?, visiting)?;
                add(&mut members, self.value(ternary.if_false.as_ref()?, visiting)?);
                Some(members)
            }
            // an item of the array being inferred adds no type of its own
            Node::ExprArrayDimFetch(fetch) if fetch.dim.is_some() => match &fetch.var {
                Some(Node::ExprVariable(variable))
                    if identifier_name(variable.name.as_ref()).is_some_and(|name| visiting.contains(&name)) =>
                {
                    Some(Members::new())
                }
                _ => None,
            },
            Node::ExprBinaryPlus(binary) => self.int_math(binary.left.as_ref()?, binary.right.as_ref()?, visiting),
            Node::ExprBinaryMinus(binary) => self.int_math(binary.left.as_ref()?, binary.right.as_ref()?, visiting),
            Node::ExprBinaryMul(binary) => self.int_math(binary.left.as_ref()?, binary.right.as_ref()?, visiting),
            _ => None,
        }
    }

    /// An int, when `+`, `-` or `*` combines ints, or an int with an item of the array being inferred.
    fn int_math(&self, left: &'t Node<'a>, right: &'t Node<'a>, visiting: &mut Vec<&'a str>) -> Option<Members> {
        let left = self.value(left, visiting)?;
        let right = self.value(right, visiting)?;
        let ints = |members: &Members| members.iter().all(|member| member == "int");
        (ints(&left) && ints(&right) && !(left.is_empty() && right.is_empty())).then(|| vec!["int".to_string()])
    }

    fn method_return(&self, method_name: &str) -> Option<Members> {
        let (class_fqn, collector) = (self.class_fqn?, self.collector?);
        if let Some(method) = collector.method(class_fqn, method_name) {
            return declared_members(&method.return_type);
        }
        // final methods of PHP's own throwables
        if !collector.is_subtype_of(class_fqn, "throwable") {
            return None;
        }
        let return_type = match method_name.to_lowercase().as_str() {
            "getmessage" | "getfile" | "gettraceasstring" => "string",
            "getline" => "int",
            "gettrace" => "array",
            _ => return None,
        };
        members_of(return_type)
    }

    /// The types a local or an unwritten parameter may hold.
    fn local_value(&self, name: &'a str, visiting: &mut Vec<&'a str>) -> Option<Members> {
        if visiting.contains(&name) {
            return None;
        }
        if let Some(parameter) = self.parameter(name) {
            if parameter.ampersand_tkn.is_some() || parameter.variadic_tkn.is_some() || self.write_count(name) > 0 {
                return None;
            }
            let mut members = members_of(&type_text(parameter.r#type.as_ref()?)?)?;
            if parameter
                .default_value
                .as_ref()
                .is_some_and(|default| is_constant(default, "null"))
            {
                add(&mut members, vec!["null".to_string()]);
            }
            return self.keeps_by_value(self.body, name, false).then_some(members);
        }
        let writes = self.writes(name, true)?;
        visiting.push(name);
        let mut members = Members::new();
        for write in &writes {
            if let Write::Assign(value) = write {
                add(&mut members, self.value(value, visiting)?);
            }
        }
        visiting.pop();
        // only an array stays what it is when items are added
        let grows =
            writes.iter().any(|write| matches!(write, Write::Item(_))) || !self.keeps_by_value(self.body, name, false);
        (!grows || members == ["array"]).then_some(members)
    }

    /// Every write of a local, when each is a plain assign of it or of one of its items, array_push() aside
    /// when allowed.
    fn writes(&self, name: &str, allow_push: bool) -> Option<Vec<Write<'t, 'a>>> {
        if name == "$this"
            || self.parameter(name).is_some()
            || self.is_captured(name)
            || !self.keeps_by_value(self.body, name, allow_push)
        {
            return None;
        }
        let mut writes = Vec::new();
        let mut assigns = 0;
        let mut nested = false;
        for statement in self.body {
            inspect(statement, &mut |node| {
                match node {
                    Node::StmtFunction(_) | Node::StmtClass(_) | Node::ExprClosure(_) | Node::ExprArrowFunction(_) => {
                        return false;
                    }
                    Node::ExprAssign(assign) => match (&assign.var, &assign.expr) {
                        (Some(target), Some(value)) if is_variable(Some(target), name) => {
                            assigns += 1;
                            writes.push(Write::Assign(value));
                        }
                        (Some(Node::ExprArrayDimFetch(fetch)), Some(value)) => {
                            if is_variable(fetch.var.as_ref(), name) {
                                writes.push(Write::Item(value));
                            } else {
                                nested |= fetch.var.as_ref().is_some_and(|target| is_rooted_in(target, name));
                            }
                        }
                        _ => {}
                    },
                    _ => {}
                }
                true
            });
        }
        (assigns > 0 && !nested && assigns == self.write_count(name)).then_some(writes)
    }

    fn write_count(&self, name: &str) -> usize {
        self.body
            .iter()
            .map(|statement| body_write_count(statement, name))
            .sum()
    }

    /// Whether nothing can change the variable or its items besides a plain assign: no argument passed by
    /// reference, no reference to an item, no compound assign or `++` of one. An array_push() of the variable
    /// may be allowed.
    fn keeps_by_value(&self, statements: &[Node<'_>], name: &str, allow_push: bool) -> bool {
        let mut safe = true;
        for statement in statements {
            inspect(statement, &mut |node| {
                let rooted = |target: Option<&Node<'_>>| target.is_some_and(|target| is_rooted_in(target, name));
                let item = |target: Option<&Node<'_>>| !is_variable(target, name) && rooted(target);
                let changed = match node {
                    Node::ExprFunctionCall(call) => {
                        let function = self.native_name(call);
                        let pushes = allow_push && function.as_deref() == Some("array_push");
                        !pushes && !self.sorts(call, function.as_deref(), name) && self.passes_by_reference(call, name)
                    }
                    Node::ExprMethodCall(call) => {
                        self.method_takes_reference(call.method.as_ref(), call.args.as_deref(), name)
                    }
                    Node::ExprNullsafeMethodCall(call) => {
                        self.method_takes_reference(call.method.as_ref(), call.args.as_deref(), name)
                    }
                    Node::ExprStaticCall(call) => {
                        self.method_takes_reference(call.call.as_ref(), call.args.as_deref(), name)
                    }
                    Node::ExprNew(new) => argument_positions(new.args.as_deref(), name).any(|position| {
                        self.collector
                            .is_none_or(|collector| collector.any_method_takes_by_reference("__construct", position))
                    }),
                    Node::ExprAssignReference(assign) => rooted(assign.var.as_ref()) || rooted(assign.expr.as_ref()),
                    Node::ExprArrayItem(array_item) => {
                        array_item.ampersand_tkn.is_some() && rooted(array_item.val.as_ref())
                    }
                    Node::StmtForeach(foreach) => {
                        (foreach.ampersand_tkn.is_some() && rooted(foreach.expr.as_ref()))
                            || item(foreach.var.as_ref())
                            || item(foreach.key.as_ref())
                    }
                    Node::ExprAssign(assign) => match &assign.var {
                        Some(list @ (Node::ExprList(_) | Node::ExprArray(_))) => mentions(list, name),
                        _ => false,
                    },
                    Node::ExprPreInc(node) => item(node.var.as_ref()),
                    Node::ExprPreDec(node) => item(node.var.as_ref()),
                    Node::ExprPostInc(node) => item(node.var.as_ref()),
                    Node::ExprPostDec(node) => item(node.var.as_ref()),
                    Node::ExprAssignBitwiseAnd(node) => item(node.var.as_ref()),
                    Node::ExprAssignBitwiseOr(node) => item(node.var.as_ref()),
                    Node::ExprAssignBitwiseXor(node) => item(node.var.as_ref()),
                    Node::ExprAssignCoalesce(node) => item(node.var.as_ref()),
                    Node::ExprAssignConcat(node) => item(node.var.as_ref()),
                    Node::ExprAssignDiv(node) => item(node.var.as_ref()),
                    Node::ExprAssignMinus(node) => item(node.var.as_ref()),
                    Node::ExprAssignMod(node) => item(node.var.as_ref()),
                    Node::ExprAssignMul(node) => item(node.var.as_ref()),
                    Node::ExprAssignPlus(node) => item(node.var.as_ref()),
                    Node::ExprAssignPow(node) => item(node.var.as_ref()),
                    Node::ExprAssignShiftLeft(node) => item(node.var.as_ref()),
                    Node::ExprAssignShiftRight(node) => item(node.var.as_ref()),
                    _ => false,
                };
                safe &= !changed;
                safe
            });
        }
        safe
    }

    /// Whether a call sorts the variable itself, which keeps its items, and passes it nothing else.
    fn sorts(&self, call: &ExprFunctionCall<'_>, function: Option<&str>, name: &str) -> bool {
        let arguments = call.args.as_deref().unwrap_or_default();
        function.is_some_and(|function| SORTING_FUNCTIONS.contains(&function))
            && matches!(arguments.first(), Some(Node::Argument(first)) if positional(first).is_some_and(|expr| is_variable(Some(expr), name)))
            && argument_positions(Some(arguments), name).count() == 1
    }

    /// Whether a function call may take the variable or an item of it by reference; an unknown function may.
    fn passes_by_reference(&self, call: &ExprFunctionCall<'_>, name: &str) -> bool {
        let mut positions = argument_positions(call.args.as_deref(), name).peekable();
        if positions.peek().is_none() {
            return false;
        }
        let Some(function_name) = single_name_part(call.function.as_ref()).map(|part| text(part.value).to_lowercase())
        else {
            return true;
        };
        if self.declared_functions.contains(&function_name) {
            return true;
        }
        let Some(parameters) = nativefunction::parameters(&function_name) else {
            return true;
        };
        positions.any(|position| match position {
            Some(position) => parameters
                .get(position)
                .or_else(|| parameters.last().filter(|parameter| parameter.variadic))
                .is_none_or(|parameter| parameter.by_reference),
            None => parameters.iter().any(|parameter| parameter.by_reference),
        })
    }

    fn method_takes_reference(&self, method: Option<&Node<'_>>, arguments: Option<&[Node<'_>]>, name: &str) -> bool {
        argument_positions(arguments, name).any(|position| match (identifier_name(method), self.collector) {
            (Some(method), Some(collector)) => collector.any_method_takes_by_reference(method, position),
            _ => true,
        })
    }

    /// The condition and body of an `if ($name)` or `if ($name = ...)` the variable is read inside, when the body
    /// does not write it again.
    fn truthy_test(&self, read: &Node<'_>, name: &str) -> Option<(&'t Node<'a>, &'t Node<'a>)> {
        let read_address = node_id(read);
        let mut test = None;
        for statement in self.body {
            inspect(statement, &mut |node| {
                let Node::StmtIf(if_statement) = node else {
                    return true;
                };
                let (Some(cond), Some(body)) = (&if_statement.cond, &if_statement.stmt) else {
                    return true;
                };
                let tested = match cond {
                    Node::ExprAssign(assign) => assign.var.as_ref(),
                    _ => Some(cond),
                };
                if is_variable(tested, name) && body_write_count(body, name) == 0 {
                    inspect(body, &mut |inner| {
                        if node_id(inner) == read_address {
                            test = Some((cond, body));
                        }
                        true
                    });
                }
                true
            });
        }
        test
    }

    /// The name of the native function a call reaches, lowercased.
    fn native_name(&self, call: &ExprFunctionCall<'_>) -> Option<String> {
        let name = text(single_name_part(call.function.as_ref())?.value).to_lowercase();
        (!self.declared_functions.contains(&name)).then_some(name)
    }

    fn parameter(&self, name: &str) -> Option<&'t php_parser::ast::Parameter<'a>> {
        let parameters = match self.function_like {
            Node::StmtFunction(function) => function.params.as_deref(),
            Node::StmtClassMethod(method) => method.params.as_deref(),
            Node::ExprClosure(closure) => closure.params.as_deref(),
            _ => None,
        };
        parameters
            .unwrap_or_default()
            .iter()
            .find_map(|parameter| match parameter {
                Node::Parameter(parameter) if is_variable(parameter.var.as_ref(), name) => Some(&**parameter),
                _ => None,
            })
    }

    /// Whether a closure takes the variable from outside with `use`.
    fn is_captured(&self, name: &str) -> bool {
        let Node::ExprClosure(closure) = self.function_like else {
            return false;
        };
        closure
            .uses
            .iter()
            .flatten()
            .any(|used| matches!(used, Node::ExprClosureUse(used) if is_variable(used.var.as_ref(), name)))
    }
}

fn add(members: &mut Members, added: Members) {
    for member in added {
        if !members.contains(&member) {
            members.push(member);
        }
    }
}

fn declared_members(declared: &Type) -> Option<Members> {
    if declared.comparable {
        members_of(&declared.text)
    } else {
        None
    }
}

/// The members of a type naming only scalars, array and null.
fn members_of(type_name: &str) -> Option<Members> {
    let lowered = type_name.to_lowercase();
    let (core, nullable) = match lowered.strip_prefix('?') {
        Some(core) => (core, true),
        None => (lowered.as_str(), false),
    };
    let mut members = Members::new();
    for member in core.split('|').chain(nullable.then_some("null")) {
        if !matches!(member, "string" | "int" | "float" | "bool" | "array" | "null") {
            return None;
        }
        add(&mut members, vec![member.to_string()]);
    }
    Some(members)
}

/// The expression of an argument passed by position.
fn positional<'t, 'a>(argument: &'t Argument<'a>) -> Option<&'t Node<'a>> {
    if argument.name.is_some() || argument.variadic_tkn.is_some() {
        return None;
    }
    argument.expr.as_ref()
}

/// The positions the variable or an item of it is passed at, None for a named or spread argument.
fn argument_positions<'n>(
    arguments: Option<&'n [Node<'_>]>,
    name: &'n str,
) -> impl Iterator<Item = Option<usize>> + 'n {
    arguments
        .unwrap_or_default()
        .iter()
        .enumerate()
        .filter_map(move |(position, argument)| match argument {
            Node::Argument(argument) if argument.expr.as_ref().is_some_and(|expr| is_rooted_in(expr, name)) => {
                Some(positional(argument).map(|_| position))
            }
            _ => None,
        })
}

fn is_variable(node: Option<&Node<'_>>, name: &str) -> bool {
    matches!(node, Some(Node::ExprVariable(variable)) if identifier_name(variable.name.as_ref()) == Some(name))
}

fn is_this(node: Option<&Node<'_>>) -> bool {
    is_variable(node, "$this")
}

/// Whether the expression is the variable or an item of it at any depth.
fn is_rooted_in(node: &Node<'_>, name: &str) -> bool {
    match node {
        Node::ExprArrayDimFetch(fetch) => fetch.var.as_ref().is_some_and(|inner| is_rooted_in(inner, name)),
        _ => is_variable(Some(node), name),
    }
}

fn mentions(node: &Node<'_>, name: &str) -> bool {
    let mut found = false;
    inspect(node, &mut |inner| {
        found |= is_variable(Some(inner), name);
        !found
    });
    found
}
