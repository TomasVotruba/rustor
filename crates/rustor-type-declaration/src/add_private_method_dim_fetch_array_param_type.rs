//! Ports Rector's StrictArrayParamDimFetchRector: adds an `array` type to an
//! untyped parameter of a method, function or closure whose body reads it
//! through an offset, unless the body also uses it as something else, its type
//! at an offset read is a string, a union or an ArrayAccess object, or a
//! private method's caller passes what is known not to be an array, or it is a closure
//! passed to a call, returned, held in an array or called with a value of an
//! unknown type, or it is a non-private trait method, or it is documented as
//! `mixed`. Requires PHP 5.1+.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{ExprArrayDimFetch, ExprAssign, ExprFunctionCall, Node, StmtClassMethod};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::flow::{Atom, Type};
use rustor_base::rule::internal::methodparam::add_type;
use rustor_base::rule::internal::methodreturn::file_registry;
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier_name, name_text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, leading_token};
use rustor_base::rule::internal::parentmethod::{self, method_address};

/// The native classes implementing ArrayAccess, lowercased.
const ARRAY_ACCESS_CLASSES: &[&str] = &[
    "arrayaccess",
    "arrayobject",
    "arrayiterator",
    "splfixedarray",
    "splobjectstorage",
    "spldoublylinkedlist",
    "splqueue",
    "splstack",
    "weakmap",
];

/// Types parameters read through an offset `array`.
#[derive(Default)]
pub struct AddPrivateMethodDimFetchArrayParamType {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
    signatures: Option<Arc<Collector>>,
}

impl AddPrivateMethodDimFetchArrayParamType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddPrivateMethodDimFetchArrayParamType {
            php_version,
            class_registry: None,
            signatures: None,
        }
    }

    /// Reads parent classes from the project-wide registry, and the types of passed calls from the signatures.
    pub fn with_registry(
        php_version: Option<Version>,
        class_registry: Arc<Registry>,
        signatures: Arc<Collector>,
    ) -> Self {
        AddPrivateMethodDimFetchArrayParamType {
            php_version,
            class_registry: Some(class_registry),
            signatures: Some(signatures),
        }
    }
}

impl Rule for AddPrivateMethodDimFetchArrayParamType {
    fn name(&self) -> &'static str {
        "add-private-method-dim-fetch-array-param-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(5, 1)))
        {
            return false;
        }
        let file_wide;
        let class_registry = match self.class_registry.as_deref() {
            Some(class_registry) => class_registry,
            None => {
                file_wide = file_registry(root);
                &file_wide
            }
        };

        let mut typed = HashSet::new();
        {
            let analysis = Analysis {
                class_registry,
                types: &|expr| {
                    context
                        .types(root, self.signatures.as_deref())
                        .documented(expr)
                        .cloned()
                },
                owners: parentmethod::owners(root),
            };
            // a closure passed to a call or returned gets its arguments from unknown code, e.g. a container passing itself
            let mut callbacks = HashSet::new();
            // the variable each assigned closure is held in
            let mut assigned = HashMap::new();
            inspect(root, &mut |node| {
                match node {
                    Node::Argument(php_parser::ast::Argument {
                        expr: Some(callback @ Node::ExprClosure(_)),
                        ..
                    })
                    | Node::StmtReturn(php_parser::ast::StmtReturn {
                        expr: Some(callback @ Node::ExprClosure(_)),
                        ..
                    }) => {
                        callbacks.insert(std::ptr::from_ref(callback) as usize);
                    }
                    // an array item is handed to whatever reads the array
                    Node::ExprArrayItem(php_parser::ast::ExprArrayItem {
                        val: Some(callback @ Node::ExprClosure(_)),
                        ..
                    }) => {
                        callbacks.insert(std::ptr::from_ref(callback) as usize);
                    }
                    // e.g. $container['service'] = function ($container) { ... };
                    Node::ExprAssign(ExprAssign {
                        var: Some(Node::ExprArrayDimFetch(_)),
                        expr: Some(callback @ Node::ExprClosure(_)),
                        ..
                    }) => {
                        callbacks.insert(std::ptr::from_ref(callback) as usize);
                    }
                    Node::ExprAssign(assign) => {
                        if let (Some(name), Some(callback @ Node::ExprClosure(_))) =
                            (variable_name(assign.var.as_ref()), &assign.expr)
                        {
                            assigned.insert(std::ptr::from_ref(callback) as usize, name);
                        }
                    }
                    Node::StmtClassMethod(method) => {
                        if let Some(Node::StmtStmtList(body)) = &method.stmt {
                            analysis.refactor(node, Some(method), &method.params, &body.stmts, &mut typed);
                        }
                    }
                    Node::StmtFunction(function) => {
                        analysis.refactor(node, None, &function.params, &function.stmts, &mut typed);
                    }
                    Node::ExprClosure(closure) if !callbacks.contains(&(std::ptr::from_ref(node) as usize)) => {
                        let mut accessed = HashSet::new();
                        analysis.refactor(node, None, &closure.params, &closure.stmts, &mut accessed);
                        let held_in = assigned.get(&(std::ptr::from_ref(node) as usize)).copied();
                        for (index, parameter) in closure.params.iter().flatten().enumerate() {
                            let address = std::ptr::from_ref(parameter) as usize;
                            if accessed.contains(&address)
                                && !held_in.is_some_and(|name| is_called_with_unknown(root, name, index))
                            {
                                typed.insert(address);
                            }
                        }
                    }
                    _ => {}
                }
                true
            });
        }
        if typed.is_empty() {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let address = std::ptr::from_ref::<Node<'a>>(node) as usize;
            if typed.contains(&address)
                && let Node::Parameter(parameter) = node
            {
                add_type(context.arena, parameter, "array");
                changed = true;
            }
            true
        });
        changed
    }
}

type Nodes<'a> = Option<php_parser::ast::Vec<'a, Node<'a>>>;

struct Analysis<'t, 'a, 'r> {
    class_registry: &'r Registry,
    /// Walks the file on the first call only.
    types: &'r dyn Fn(&Node<'a>) -> Option<Type>,
    owners: HashMap<usize, &'t Node<'a>>,
}

impl<'t, 'a> Analysis<'t, 'a, '_> {
    /// Collects, by node address, the parameters of a function-like to type.
    fn refactor(
        &self,
        function_like: &'t Node<'a>,
        method: Option<&'t StmtClassMethod<'a>>,
        parameters: &'t Nodes<'a>,
        statements: &'t Nodes<'a>,
        typed: &mut HashSet<usize>,
    ) {
        let parameters = parameters.as_deref().unwrap_or_default();
        let statements = statements.as_deref().unwrap_or_default();
        let candidates: Vec<&'t Node<'a>> = parameters
            .iter()
            .filter(|node| {
                matches!(node, Node::Parameter(parameter) if parameter.r#type.is_none() && parameter.variadic_tkn.is_none())
            })
            .collect();
        if candidates.is_empty() {
            return;
        }
        if let Some(method) = method {
            let owner = self.owners.get(&method_address(method)).copied();
            if parentmethod::has_parent_class_method(method, owner, self.class_registry) {
                return;
            }
        }

        let mut doc_types: HashMap<String, String> = HashMap::new();
        if let Some((_, comment)) = docblock::doc_comment(leading_token(function_like)) {
            for line in comment.split('\n') {
                if let Some(tag) = docblock::parse_tag_line(line)
                    && tag.name == "@param"
                    && !tag.variable.is_empty()
                {
                    doc_types.insert(tag.variable_name().to_string(), tag.r#type.clone());
                }
            }
        }

        for (index, node) in parameters.iter().enumerate() {
            if !candidates.iter().any(|candidate| std::ptr::eq(*candidate, node)) {
                continue;
            }
            let Node::Parameter(parameter) = node else {
                continue;
            };
            if parameter.ampersand_tkn.is_some() {
                continue;
            }
            if parameter
                .default_value
                .as_ref()
                .is_some_and(|default| !matches!(default, Node::ExprArray(_)))
            {
                continue;
            }
            let Some(Node::ExprVariable(variable)) = &parameter.var else {
                continue;
            };
            let Some(Node::Identifier(identifier)) = &variable.name else {
                continue;
            };
            if identifier.identifier_tkn.is_none() {
                continue;
            }
            let name = identifier_name(variable.name.as_ref()).unwrap_or_default();
            let doc_type = doc_types.get(name).map(String::as_str).unwrap_or_default();
            // documented to take anything, an ArrayAccess object included
            if doc_type.eq_ignore_ascii_case("mixed") {
                continue;
            }
            if !self.is_accessed_as_array(statements, name, doc_type) {
                continue;
            }
            if let Some(method) = method
                && has_modifier(method, "private")
                && self.is_called_with_non_array(method, index)
            {
                continue;
            }
            typed.insert(std::ptr::from_ref(node) as usize);
        }
    }

    /// Whether a call in the method's class passes anything but an array at the
    /// parameter's position, e.g. a string, false or an ArrayAccess object.
    fn is_called_with_non_array(&self, method: &StmtClassMethod<'a>, position: usize) -> bool {
        let Some(class_node @ Node::StmtClass(_)) = self.owners.get(&method_address(method)).copied() else {
            return false;
        };
        let Some(method_name) = identifier_name(method.name.as_ref()) else {
            return false;
        };

        let mut found = false;
        inspect(class_node, &mut |node| {
            let (name_node, arguments) = match node {
                Node::ExprMethodCall(call) => (call.method.as_ref(), call.args.as_deref()),
                Node::ExprStaticCall(call) => (call.call.as_ref(), call.args.as_deref()),
                _ => return !found,
            };
            let arguments = arguments.unwrap_or_default();
            if !identifier_name(name_node).is_some_and(|name| name.eq_ignore_ascii_case(method_name))
                || position >= arguments.len()
            {
                return !found;
            }
            let Node::Argument(argument) = &arguments[position] else {
                return !found;
            };
            let Some(expr) = &argument.expr else {
                return !found;
            };
            found |= (self.types)(expr).is_some_and(|passed| !passed.atoms().iter().all(Atom::is_array))
                // also where the types are unknown, e.g. next to compact()
                || self.object_class(class_node, expr).is_some_and(|class_name| self.is_array_access(class_name));
            !found
        });
        found
    }

    /// The class of an argument: a `new` expression, or a variable naming a
    /// class-typed parameter of the function-like around it.
    fn object_class(&self, class_node: &'t Node<'a>, expr: &Node<'a>) -> Option<&'a str> {
        match expr {
            Node::ExprNew(new) => resolved_name(new.class.as_ref()?),
            Node::ExprVariable(_) => {
                let name = variable_name(Some(expr))?;
                let at = expr.position();
                let mut type_node: Option<&'t Node<'a>> = None;
                inspect(class_node, &mut |node| {
                    let parameters = match node {
                        Node::StmtClassMethod(method) => method.params.as_deref(),
                        Node::ExprClosure(closure) => closure.params.as_deref(),
                        Node::ExprArrowFunction(arrow) => arrow.params.as_deref(),
                        _ => return true,
                    };
                    let (Some(at), Some(around)) = (at, node.position()) else {
                        return false;
                    };
                    if around.start_pos > at.start_pos || around.end_pos < at.end_pos {
                        return false;
                    }
                    for parameter in parameters.unwrap_or_default() {
                        if let Node::Parameter(parameter) = parameter
                            && variable_name(parameter.var.as_ref()) == Some(name)
                        {
                            type_node = parameter.r#type.as_ref();
                        }
                    }
                    true
                });
                resolved_name(type_node?)
            }
            _ => None,
        }
    }

    fn is_array_access(&self, class_name: &str) -> bool {
        let class_name = class_name.strip_prefix('\\').unwrap_or(class_name);
        ARRAY_ACCESS_CLASSES.contains(&class_name.to_lowercase().as_str())
            || self.class_registry.is_subtype_of(class_name, "ArrayAccess")
    }

    /// Mirrors Rector's isParamAccessedArrayDimFetch: the body reads the
    /// parameter through an offset and never uses it any way that stops the
    /// typing.
    fn is_accessed_as_array(&self, statements: &[Node<'_>], name: &str, doc_type: &str) -> bool {
        let mut accessed = false;
        let mut stopped = false;
        let reassignments = top_level_reassignments(statements, name);

        let mut visit = |node: &Node<'_>| {
            if stopped {
                return false;
            }
            if matches!(
                node,
                Node::StmtClass(_) | Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_)
            ) {
                return false;
            }
            // a later offset is read on the new value, not on the passed one
            if should_stop(node, name) || !accessed && is_reassigned_without_reading(node, name) {
                stopped = true;
                return false;
            }
            let Node::ExprArrayDimFetch(fetch) = node else {
                return true;
            };
            let Some(dim) = &fetch.dim else {
                return true;
            };
            if !is_variable(fetch.var.as_ref(), name) {
                return true;
            }
            let variable_type = type_at(fetch, doc_type, &reassignments);
            if variable_type == "string" {
                stopped = true;
                return false;
            }
            // a string accepts an integer offset too
            if (variable_type == "mixed" || variable_type == "union-string") && is_integer_expression(dim, statements) {
                return true;
            }
            if variable_type.starts_with("union")
                || (variable_type != "mixed"
                    && variable_type != "array"
                    && variable_type != "scalar"
                    && self.is_array_access(&variable_type))
            {
                stopped = true;
                return false;
            }
            accessed = true;
            true
        };
        for statement in statements {
            inspect(statement, &mut visit);
        }
        accessed && !stopped
    }
}

/// A plain assignment to the parameter made directly in the body, so it holds
/// for every statement after it.
struct Reassignment {
    end: i32,
    value_type: &'static str,
}

/// Whether a call of the closure held in the variable passes anything but an
/// array literal or cast at the position, e.g. a collection.
fn is_called_with_unknown(root: &Node<'_>, name: &str, position: usize) -> bool {
    let mut found = false;
    inspect(root, &mut |node| {
        if let Node::ExprFunctionCall(call) = node
            && is_variable(call.function.as_ref(), name)
            && let Some(Node::Argument(argument)) = call.args.as_deref().unwrap_or_default().get(position)
        {
            found |= !matches!(argument.expr, Some(Node::ExprArray(_) | Node::ExprCastArray(_)));
        }
        !found
    });
    found
}

fn top_level_reassignments(statements: &[Node<'_>], name: &str) -> Vec<Reassignment> {
    let mut reassignments = Vec::new();
    for statement in statements {
        let Node::StmtExpression(expression) = statement else {
            continue;
        };
        let Some(position) = expression.position else {
            continue;
        };
        match &expression.expr {
            Some(Node::ExprAssign(assign)) if is_variable(assign.var.as_ref(), name) => {
                reassignments.push(Reassignment {
                    end: position.end_pos,
                    value_type: value_type(assign.expr.as_ref()),
                });
            }
            Some(Node::ExprAssignConcat(assign)) if is_variable(assign.var.as_ref(), name) => {
                reassignments.push(Reassignment {
                    end: position.end_pos,
                    value_type: "string",
                });
            }
            _ => {}
        }
    }
    reassignments
}

/// The parameter's type at an offset read: the type of the last assignment
/// made before it, else its @param type, else mixed.
fn type_at(fetch: &ExprArrayDimFetch<'_>, doc_type: &str, reassignments: &[Reassignment]) -> String {
    if let Some(at) = fetch.position
        && let Some(reassignment) = reassignments
            .iter()
            .rev()
            .find(|reassignment| reassignment.end <= at.start_pos)
    {
        return reassignment.value_type.to_string();
    }
    docblock_type(doc_type)
}

/// Classifies a @param type the way the offset check reads it.
fn docblock_type(doc_type: &str) -> String {
    if doc_type.is_empty() || doc_type.eq_ignore_ascii_case("mixed") {
        return "mixed".to_string();
    }
    if let Some(nullable) = doc_type.strip_prefix('?') {
        return union_of(&["null", nullable]).to_string();
    }
    let members = top_level_members(doc_type);
    if members.len() > 1 {
        return union_of(&members).to_string();
    }
    let lower = doc_type.to_lowercase();
    if lower.ends_with("[]")
        || lower == "array"
        || lower.starts_with("array<")
        || lower.starts_with("array{")
        || lower == "list"
        || lower.starts_with("list<")
        || lower.starts_with("non-empty-array")
        || lower.starts_with("non-empty-list")
    {
        return "array".to_string();
    }
    if lower == "string" || lower.ends_with("-string") || lower.starts_with("class-string") {
        return "string".to_string();
    }
    if [
        "int", "integer", "float", "bool", "boolean", "null", "object", "callable", "iterable", "resource", "true",
        "false",
    ]
    .contains(&lower.as_str())
    {
        return "scalar".to_string();
    }
    doc_type.strip_prefix('\\').unwrap_or(doc_type).to_string()
}

/// `union-string` when a member may be a string, else `union`.
fn union_of(members: &[&str]) -> &'static str {
    if members.iter().any(|member| {
        let kind = docblock_type(member);
        kind == "string" || kind == "mixed"
    }) {
        "union-string"
    } else {
        "union"
    }
}

/// Splits a type on the `|` outside generics and shapes.
fn top_level_members(type_text: &str) -> Vec<&str> {
    let mut members = Vec::new();
    let mut depth = 0;
    let mut start = 0;
    for (index, character) in type_text.char_indices() {
        match character {
            '<' | '{' | '(' => depth += 1,
            '>' | '}' | ')' => depth -= 1,
            '|' if depth == 0 => {
                members.push(&type_text[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    members.push(&type_text[start..]);
    members
}

/// Classifies an assigned value: `string`, `array`, `union` for a ternary of
/// two kinds, `scalar` for another known scalar, else `mixed`.
fn value_type(expr: Option<&Node<'_>>) -> &'static str {
    match expr {
        Some(
            Node::ScalarString(_)
            | Node::ScalarEncapsed(_)
            | Node::ScalarHeredoc(_)
            | Node::ExprBinaryConcat(_)
            | Node::ExprCastString(_),
        ) => "string",
        Some(Node::ExprArray(_) | Node::ExprCastArray(_)) => "array",
        Some(
            Node::ScalarLnumber(_)
            | Node::ScalarDnumber(_)
            | Node::ExprCastInt(_)
            | Node::ExprCastDouble(_)
            | Node::ExprCastBool(_),
        ) => "scalar",
        Some(Node::ExprTernary(ternary)) => {
            let if_true = ternary.if_true.as_ref().or(ternary.cond.as_ref());
            let (left, right) = (value_type(if_true), value_type(ternary.if_false.as_ref()));
            if left == right {
                left
            } else if left == "mixed" || right == "mixed" {
                "mixed"
            } else if left == "string" || right == "string" {
                "union-string"
            } else {
                "union"
            }
        }
        _ => "mixed",
    }
}

/// Whether an offset is an integer: an integer literal or cast, a count, or a
/// variable every assignment of which is one.
fn is_integer_expression(expr: &Node<'_>, statements: &[Node<'_>]) -> bool {
    let both = |left: &Option<Node<'_>>, right: &Option<Node<'_>>| {
        left.as_ref()
            .is_some_and(|left| is_integer_expression(left, statements))
            && right
                .as_ref()
                .is_some_and(|right| is_integer_expression(right, statements))
    };
    match expr {
        Node::ScalarLnumber(_) | Node::ExprCastInt(_) => true,
        Node::ExprUnaryMinus(minus) => minus
            .expr
            .as_ref()
            .is_some_and(|inner| is_integer_expression(inner, statements)),
        Node::ExprBinaryMinus(binary) => both(&binary.left, &binary.right),
        Node::ExprBinaryPlus(binary) => both(&binary.left, &binary.right),
        Node::ExprFunctionCall(call) => function_name(call).is_some_and(|name| {
            ["count", "strlen", "mb_strlen", "sizeof"]
                .iter()
                .any(|counting| name.eq_ignore_ascii_case(counting))
        }),
        Node::ExprVariable(_) => {
            let Some(name) = variable_name(Some(expr)) else {
                return false;
            };
            let mut assigned = false;
            let mut integer = true;
            for statement in statements {
                inspect(statement, &mut |node| {
                    match node {
                        Node::ExprAssign(write) if is_variable(write.var.as_ref(), name) => {
                            assigned = true;
                            if !write
                                .expr
                                .as_ref()
                                .is_some_and(|value| is_integer_expression(value, &[]))
                            {
                                integer = false;
                            }
                        }
                        // left to the integer flag of a plain assignment only
                        Node::StmtForeach(foreach)
                            if is_variable(foreach.key.as_ref(), name) || is_variable(foreach.var.as_ref(), name) =>
                        {
                            integer = false;
                        }
                        _ => {}
                    }
                    integer
                });
            }
            assigned && integer
        }
        _ => false,
    }
}

/// The type checks that tell the parameter is not always an array.
const TYPE_CHECK_FUNCTIONS: [&str; 12] = [
    "is_array",
    "is_string",
    "is_int",
    "is_bool",
    "is_float",
    "is_null",
    "is_object",
    "is_callable",
    "is_iterable",
    "is_countable",
    "is_scalar",
    "is_numeric",
];

/// Mirrors Rector's StrictArrayParamDimFetchRector::shouldStop.
fn should_stop(node: &Node<'_>, name: &str) -> bool {
    let node_to_check = match node {
        Node::ExprFunctionCall(call) => function_name(call)
            .filter(|function| {
                TYPE_CHECK_FUNCTIONS
                    .iter()
                    .any(|check| function.eq_ignore_ascii_case(check))
            })
            .and_then(|_| first_argument(call.args.as_deref().unwrap_or_default())),
        Node::StmtExpression(expression) => expression.expr.as_ref(),
        Node::ExprBinaryCoalesce(coalesce) => coalesce.left.as_ref(),
        Node::ExprAssignCoalesce(coalesce) => coalesce.var.as_ref(),
        _ => None,
    };
    if let Some(Node::ExprMethodCall(call)) = node_to_check
        && is_variable(call.var.as_ref(), name)
    {
        return true;
    }
    if is_variable(node_to_check, name) {
        return true;
    }

    if is_checked_in_condition(node, name) {
        return true;
    }

    match node {
        Node::ExprEmpty(empty) => is_variable(empty.expr.as_ref(), name),
        Node::StmtEcho(echo) => echo.exprs.iter().flatten().any(|expr| is_variable(Some(expr), name)),
        Node::ExprCastArray(cast) => is_variable(cast.expr.as_ref(), name),
        Node::ExprPropertyFetch(fetch) => is_fetch_on(fetch.var.as_ref(), name),
        Node::ExprStaticPropertyFetch(fetch) => is_fetch_on(fetch.class.as_ref(), name),
        Node::ExprInstanceOf(instance_of) => is_variable(instance_of.expr.as_ref(), name),
        Node::ExprBinaryIdentical(n) => is_compared_with_non_array(n.left.as_ref(), n.right.as_ref(), name),
        Node::ExprBinaryNotIdentical(n) => is_compared_with_non_array(n.left.as_ref(), n.right.as_ref(), name),
        Node::ExprBinaryEqual(n) => is_compared_with_non_array(n.left.as_ref(), n.right.as_ref(), name),
        Node::ExprBinaryNotEqual(n) => is_compared_with_non_array(n.left.as_ref(), n.right.as_ref(), name),
        Node::ExprIsset(isset) => isset.vars.iter().flatten().any(|var| is_variable(Some(var), name)),
        Node::ExprAssign(assign) => is_reassign_and_use_as_arg(assign, name),
        // an array cannot be an array key
        Node::ExprArrayDimFetch(fetch) => is_variable(fetch.dim.as_ref(), name),
        _ => false,
    }
}

/// Whether one side of a comparison is the parameter and the other a constant or a scalar, e.g. `$param === null`,
/// which tells the parameter is not always an array.
fn is_compared_with_non_array(left: Option<&Node<'_>>, right: Option<&Node<'_>>, name: &str) -> bool {
    let is_constant_or_scalar = |node: Option<&Node<'_>>| {
        matches!(
            node,
            Some(
                Node::ExprConstFetch(_)
                    | Node::ScalarString(_)
                    | Node::ScalarLnumber(_)
                    | Node::ScalarDnumber(_)
                    | Node::ScalarEncapsed(_)
                    | Node::ScalarHeredoc(_)
                    | Node::ScalarMagicConstant(_)
            )
        )
    };
    (is_variable(left, name) && is_constant_or_scalar(right))
        || (is_variable(right, name) && is_constant_or_scalar(left))
}

fn is_fetch_on(fetched_on: Option<&Node<'_>>, name: &str) -> bool {
    matches!(fetched_on, Some(Node::ExprArrayDimFetch(fetch)) if is_variable(fetch.var.as_ref(), name))
}

/// Whether a condition reads the bare parameter, so it can be null or false.
fn is_checked_in_condition(node: &Node<'_>, name: &str) -> bool {
    let is_param = |expr: &Option<Node<'_>>| is_variable(expr.as_ref(), name);
    match node {
        Node::StmtIf(typed) => is_param(&typed.cond),
        Node::StmtElseIf(typed) => is_param(&typed.cond),
        Node::ExprTernary(typed) => is_param(&typed.cond),
        Node::StmtWhile(typed) => is_param(&typed.cond),
        Node::StmtDo(typed) => is_param(&typed.cond),
        Node::StmtFor(typed) => typed.cond.iter().flatten().any(|expr| is_variable(Some(expr), name)),
        Node::ExprBooleanNot(typed) => is_param(&typed.expr),
        Node::ExprBinaryBooleanAnd(typed) => is_param(&typed.left) || is_param(&typed.right),
        Node::ExprBinaryBooleanOr(typed) => is_param(&typed.left) || is_param(&typed.right),
        Node::ExprBinaryLogicalAnd(typed) => is_param(&typed.left) || is_param(&typed.right),
        Node::ExprBinaryLogicalOr(typed) => is_param(&typed.left) || is_param(&typed.right),
        _ => false,
    }
}

/// Whether the node assigns the parameter a value that does not read it.
fn is_reassigned_without_reading(node: &Node<'_>, name: &str) -> bool {
    let Node::ExprAssign(assign) = node else {
        return false;
    };
    if !is_variable(assign.var.as_ref(), name) {
        return false;
    }
    let mut reads = false;
    if let Some(expr) = &assign.expr {
        inspect(expr, &mut |child| {
            reads |= is_variable(Some(child), name);
            !reads
        });
    }
    !reads
}

fn is_reassign_and_use_as_arg(assign: &ExprAssign<'_>, name: &str) -> bool {
    if !is_variable(assign.var.as_ref(), name) {
        return false;
    }
    let arguments = match &assign.expr {
        Some(Node::ExprFunctionCall(call)) => call.args.as_deref(),
        Some(Node::ExprMethodCall(call)) => call.args.as_deref(),
        Some(Node::ExprNullsafeMethodCall(call)) => call.args.as_deref(),
        Some(Node::ExprStaticCall(call)) => call.args.as_deref(),
        Some(Node::ExprNew(call)) => call.args.as_deref(),
        _ => return false,
    };
    let arguments = arguments.unwrap_or_default();
    if is_first_class_callable(arguments) {
        return false;
    }
    arguments
        .iter()
        .any(|argument| matches!(argument, Node::Argument(argument) if is_variable(argument.expr.as_ref(), name)))
}

fn is_first_class_callable(arguments: &[Node<'_>]) -> bool {
    matches!(arguments, [Node::Argument(argument)] if argument.expr.is_none())
}

fn first_argument<'t, 'a>(arguments: &'t [Node<'a>]) -> Option<&'t Node<'a>> {
    if is_first_class_callable(arguments) {
        return None;
    }
    for (index, argument) in arguments.iter().enumerate() {
        let Node::Argument(argument) = argument else {
            continue;
        };
        if argument.name.is_some() {
            if identifier_name(argument.name.as_ref()) == Some("value") {
                return argument.expr.as_ref();
            }
            continue;
        }
        if index == 0 {
            return argument.expr.as_ref();
        }
    }
    None
}

fn function_name(call: &ExprFunctionCall<'_>) -> Option<String> {
    match &call.function {
        Some(name @ (Node::Name(_) | Node::NameFullyQualified(_))) => Some(name_text(name)),
        _ => None,
    }
}

fn variable_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    match node {
        Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()),
        _ => None,
    }
}

fn is_variable(node: Option<&Node<'_>>, name: &str) -> bool {
    variable_name(node) == Some(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(
            &AddPrivateMethodDimFetchArrayParamType::new(Some(Version::new(8, 0))),
            source,
            expected,
        );
    }

    #[test]
    fn types_a_parameter_read_by_a_string_offset() {
        check(
            r"<?php
class SomeClass
{
    private function resolve($item)
    {
        return $item['name'];
    }
}",
            r"<?php
class SomeClass
{
    private function resolve(array $item)
    {
        return $item['name'];
    }
}",
        );
    }

    #[test]
    fn types_a_parameter_read_under_isset_and_coalesce_with_an_array_default() {
        check(
            r"<?php
final class WithDefaultArrayType
{
    public function run()
    {
        $this->resolve(['bar' => 1]);
    }

    private function resolve($param = [])
    {
        if (isset($param['bar'])) {
            echo $param['bar'];
        }

        return $param['list'] ?? 'default';
    }
}",
            r"<?php
final class WithDefaultArrayType
{
    public function run()
    {
        $this->resolve(['bar' => 1]);
    }

    private function resolve(array $param = [])
    {
        if (isset($param['bar'])) {
            echo $param['bar'];
        }

        return $param['list'] ?? 'default';
    }
}",
        );
    }

    #[test]
    fn types_a_parameter_read_by_both_integer_and_string_offsets() {
        check(
            r"<?php
class BothIntegerAndStringIndex
{
    private function resolve($item)
    {
        if (rand(0, 1)) {
            return $item[0];
        }

        return $item['test'];
    }
}",
            r"<?php
class BothIntegerAndStringIndex
{
    private function resolve(array $item)
    {
        if (rand(0, 1)) {
            return $item[0];
        }

        return $item['test'];
    }
}",
        );
    }

    #[test]
    fn types_a_public_method_a_function_and_a_closure() {
        check(
            r"<?php
class SomeClass
{
    public function resolve($item)
    {
        return $item['name'];
    }
}

function resolve($item)
{
    return $item['name'];
}

$closure = function ($item) {
    return $item['name'];
};",
            r"<?php
class SomeClass
{
    public function resolve(array $item)
    {
        return $item['name'];
    }
}

function resolve(array $item)
{
    return $item['name'];
}

$closure = function (array $item) {
    return $item['name'];
};",
        );
    }

    #[test]
    fn skips_a_closure_passed_to_a_call_or_returned() {
        check(
            r"<?php
class SomeServiceProvider
{
    public function register()
    {
        $this->app->bind(RequirePassword::class, function ($app) {
            return new RequirePassword($app['config']['auth.password_timeout']);
        });

        array_map(function ($item) {
            return $item['name'];
        }, $items);
    }

    protected function requestRebinder()
    {
        return function ($app, $request) {
            $app['url']->setRequest($request);
        };
    }
}",
            r"<?php
class SomeServiceProvider
{
    public function register()
    {
        $this->app->bind(RequirePassword::class, function ($app) {
            return new RequirePassword($app['config']['auth.password_timeout']);
        });

        array_map(function ($item) {
            return $item['name'];
        }, $items);
    }

    protected function requestRebinder()
    {
        return function ($app, $request) {
            $app['url']->setRequest($request);
        };
    }
}",
        );
    }

    #[test]
    fn skips_a_method_its_interface_declares() {
        let source = r"<?php
interface SomeInterface
{
    public function go($item);
}

class SomeClass implements SomeInterface
{
    public function go($item)
    {
        return $item['name'];
    }
}";
        check(source, source);
    }

    #[test]
    fn types_a_protected_method_beside_an_interface_which_declares_public_ones_only() {
        check(
            r"<?php
class SomeClass implements SomeInterface
{
    protected function go($item)
    {
        return $item['name'];
    }
}",
            r"<?php
class SomeClass implements SomeInterface
{
    protected function go(array $item)
    {
        return $item['name'];
    }
}",
        );
    }

    #[test]
    fn types_every_method_of_a_trait() {
        check(
            r"<?php
trait SomeTrait
{
    protected function renderLink($block)
    {
        return $block['url'];
    }

    public function renderImage($block)
    {
        return $block['url'];
    }

    private function resolve($item)
    {
        return $item['name'];
    }
}",
            r"<?php
trait SomeTrait
{
    protected function renderLink(array $block)
    {
        return $block['url'];
    }

    public function renderImage(array $block)
    {
        return $block['url'];
    }

    private function resolve(array $item)
    {
        return $item['name'];
    }
}",
        );
    }

    #[test]
    fn skips_a_method_of_a_class_with_an_unknown_parent() {
        let source = r"<?php
class SomeClass extends UnknownParent
{
    public function go($item)
    {
        return $item['name'];
    }
}";
        check(source, source);
    }

    #[test]
    fn skips_a_parameter_documented_as_arrayaccess_or_reassigned_a_string() {
        let source = r#"<?php
class SomeClass
{
    /**
     * @param \ArrayAccess $item
     */
    public function resolve($item)
    {
        return $item['name'];
    }

    public function run($options)
    {
        $options = "hello";
        return $options['list'];
    }
}"#;
        check(source, source);
    }

    #[test]
    fn skips_integer_offsets_only_which_a_string_accepts() {
        let source = r"<?php
class SkipIntegerOffset
{
    private function resolve($item)
    {
        return $item[0];
    }
}";
        check(source, source);
    }

    #[test]
    fn skips_a_parameter_used_as_an_array_key() {
        let source = r"<?php
final class SkipParamUsedAsArrayKey
{
    public function edit($line, string $description): void
    {
        $items = $this->items;
        if (isset($items[$line])) {
            $line = &$items[$line];
            $line['description'] = $description;
        }
    }
}";
        check(source, source);
    }

    #[test]
    fn skips_a_parameter_compared_with_null_isset_or_checked_with_is_callable() {
        let source = r"<?php
final class SkipNotAlwaysArray
{
    private function earlyReturn($data)
    {
        if ($data === null) {
            return 'nothing';
        }

        return $data['name'];
    }

    private function yoda($data)
    {
        return false != $data ? $data['name'] : 'nothing';
    }

    private function issetParam($data)
    {
        return isset($data) ? $data['name'] : 'nothing';
    }

    private function callable($choice, $attr)
    {
        return is_callable($attr) ? $attr($choice) : ($attr[$choice] ?? []);
    }
}";
        check(source, source);
    }

    #[test]
    fn types_a_parameter_compared_with_an_empty_array() {
        check(
            r"<?php
final class ComparedWithEmptyArray
{
    private function run($data)
    {
        return $data === [] ? 'nothing' : $data['name'];
    }
}",
            r"<?php
final class ComparedWithEmptyArray
{
    private function run(array $data)
    {
        return $data === [] ? 'nothing' : $data['name'];
    }
}",
        );
    }

    #[test]
    fn skips_a_parameter_checked_with_is_string() {
        let source = r"<?php
final class SkipIsString
{
    private function getLabelsForIds($ids)
    {
        if (is_string($ids)) {
            $ids = explode(',', $ids);
        }

        return $ids['value'];
    }
}";
        check(source, source);
    }

    #[test]
    fn skips_a_call_passing_an_arrayaccess_object() {
        let source = r"<?php
class SkipPrivateMethodCalledWithArrayAccessArg
{
    public function run(\ArrayAccess $arrayAccess, array $data): void
    {
        $this->isTrue($arrayAccess);
        $this->isTrue($data);
    }

    private function isTrue($value): bool
    {
        return $value['asdf'] === true;
    }
}";
        check(source, source);
    }

    #[test]
    fn skips_a_call_passing_a_string_null_or_false() {
        for call in [
            "$this->resolve('uuid')",
            "$this->resolve($nullable)",
            "$this->resolve(openssl_x509_parse($name))",
            "$this->resolve($access); return compact('name')",
        ] {
            let source = format!(
                "<?php\nfinal class Some\n{{\n    public function run(string $name, ?array $nullable, \\ArrayAccess $access) {{ {call}; }}\n\n    private function resolve($data) {{ return $data['key']; }}\n}}"
            );
            check(&source, &source);
        }
    }

    #[test]
    fn types_a_parameter_called_with_an_array_or_an_unknown_value() {
        check(
            "<?php\nfinal class Some\n{\n    public function run(array $items, $unknown) { $this->resolve($items); $this->resolve($unknown); }\n\n    private function resolve($data) { return $data['key']; }\n}",
            "<?php\nfinal class Some\n{\n    public function run(array $items, $unknown) { $this->resolve($items); $this->resolve($unknown); }\n\n    private function resolve(array $data) { return $data['key']; }\n}",
        );
    }

    #[test]
    fn types_a_parameter_written_through_its_offset() {
        check(
            r"<?php
final class OffsetWrite
{
    private function run($productOptions)
    {
        $productOptions['list'] = $productOptions['list'] ?? 'list';
    }
}",
            r"<?php
final class OffsetWrite
{
    private function run(array $productOptions)
    {
        $productOptions['list'] = $productOptions['list'] ?? 'list';
    }
}",
        );
    }

    #[test]
    fn skips_a_parameter_with_a_property_fetched_on_its_offset() {
        let source = r"<?php
class SkipPropertyFetchOnDimFetch
{
    private function getDataForObject($object)
    {
        foreach ($object as $key => $value) {
            $object[0]->$key = $value;
        }

        return $object[0];
    }
}";
        check(source, source);
    }

    #[test]
    fn skips_a_non_array_default() {
        let source = r"<?php
final class SkipDefaultNotArrayType
{
    private function run($param = 'foo')
    {
        return $param['bar'];
    }
}";
        check(source, source);
    }

    #[test]
    fn skips_before_php51() {
        let source = r"<?php
class SomeClass
{
    private function resolve($item)
    {
        return $item['name'];
    }
}";
        assert_rule(
            &AddPrivateMethodDimFetchArrayParamType::new(Some(Version::new(5, 0))),
            source,
            source,
        );
    }

    #[test]
    fn skips_documented_union() {
        let source = r"<?php
class SkipArrayAccess
{
    /**
     * @param \ArrayAccess|array<string, string> $item
     */
    public function resolve($item)
    {
        return $item['name'];
    }
}";
        check(source, source);
    }

    /// laravel/framework: data_has() gets objects too.
    #[test]
    fn skips_a_parameter_documented_as_mixed() {
        let source = r"<?php
/**
 * @param  mixed  $target
 * @param  string  $key
 */
function data_has($target, $key): bool
{
    return isset($target['name']);
}";
        check(source, source);
    }

    /// laravel/framework: DatabaseEloquentFactoryTest passes a collection.
    #[test]
    fn skips_a_closure_called_with_a_value_of_an_unknown_type() {
        let source = r"<?php
$assert = function ($users) {
    return $users['first']->name;
};

$assert($class->factory()->create());";
        check(source, source);
    }

    #[test]
    fn types_a_closure_called_with_arrays() {
        check(
            r"<?php
$resolve = function ($item) {
    return $item['name'];
};

$resolve(['name' => 'Tom']);",
            r"<?php
$resolve = function (array $item) {
    return $item['name'];
};

$resolve(['name' => 'Tom']);",
        );
    }

    #[test]
    fn skips_a_closure_held_in_an_array() {
        let source = r"<?php
$definition = [
    'options' => function ($attributes) {
        return $attributes['name'].'-options';
    },
];";
        check(source, source);
    }

    /// rss-bridge: the container passes itself.
    #[test]
    fn skips_a_closure_assigned_to_an_array_offset() {
        let source = r"<?php
$container['cache'] = function ($c) {
    return $c['cache_factory'];
};";
        check(source, source);
    }

    #[test]
    fn leaves_a_parameter_checked_in_a_condition() {
        for body in [
            "if ($item) { return $item['name']; }",
            "if (! $item) { return ''; } return $item['name'];",
            "return $item ? $item['name'] : '';",
            "return $item && $item['name'];",
            "$item and print $item['name'];",
            "while ($item) { echo $item['name']; $item = $this->next(); }",
            "for (; $item;) { echo $item['name']; }",
        ] {
            let source = format!("<?php\nfinal class Some\n{{\n    private function run($item) {{ {body} }}\n}}");
            check(&source, &source);
        }
    }

    #[test]
    fn leaves_a_parameter_reassigned_before_the_offset_read() {
        let source = "<?php\nfinal class Some\n{\n    private function run($path) { $path = []; $path['a'] = 1; return $path['a']; }\n}";
        check(source, source);
    }
}
