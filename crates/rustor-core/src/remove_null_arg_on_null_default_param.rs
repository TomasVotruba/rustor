//! Drops trailing `null` arguments passed to a parameter whose default is
//! `null` already. Only callees whose signature is certain are touched: a
//! function declared once at the top level of the same namespace and called by
//! its bare name, and a method of the enclosing class called as `self::name()`,
//! `$this->name()` or `static::name()`, like Rector reads its declaration. Given
//! the project's class signatures, it also trims a static call, a `new` and a
//! method call on an object whose type names one class, as PHPStan resolves it
//! through properties, return types, `@var` tags and foreach values. The named
//! variant drops instead each `name: null` argument whose parameter
//! defaults to null.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Node, Root, StmtClass};
use php_parser::visitor::nsresolver::resolved_name;
use php_parser::visitor::walk::for_each_child;

use rustor_base::classsignature::{Collector, LiteralKind, Method};
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::docclass::{self, Imports};
use rustor_base::rule::internal::funccall::{is_constant, single_name_part};
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{comment_text, inspect, inspect_mut, leading_token, token_text};
use rustor_base::rule::internal::objecttype::{self, Scope};
use rustor_base::rule::internal::paramremove::{has_comment_after, remove_items};
use rustor_base::rule::internal::variablescope::has_hidden_access;

/// Functions that tell a passed null from a defaulted one.
const ARGUMENT_READERS: &[&str] = &[
    "func_get_args",
    "func_get_arg",
    "func_num_args",
    "debug_backtrace",
    "get_defined_vars",
];

/// Removes null arguments matching a null default.
#[derive(Default)]
pub struct RemoveNullArgOnNullDefaultParam {
    named: bool,
    collector: Option<Arc<Collector>>,
}

impl RemoveNullArgOnNullDefaultParam {
    pub fn new() -> Self {
        Self::default()
    }

    /// Like [`Self::new`], also reading the methods other files declare.
    pub fn with_collector(collector: Arc<Collector>) -> Self {
        RemoveNullArgOnNullDefaultParam {
            named: false,
            collector: Some(collector),
        }
    }

    /// The variant dropping named null arguments.
    pub fn new_named() -> Self {
        RemoveNullArgOnNullDefaultParam {
            named: true,
            collector: None,
        }
    }

    /// Like [`Self::new_named`], also reading the methods other files declare.
    pub fn named_with_collector(collector: Arc<Collector>) -> Self {
        RemoveNullArgOnNullDefaultParam {
            named: true,
            collector: Some(collector),
        }
    }
}

/// A callee's parameter as the trimming reads it.
struct Param {
    /// The variable name with `$`, none when the parameter has no plain one
    name: Option<String>,
    variadic: bool,
    by_reference: bool,
    null_default: bool,
}

/// A declaration's parameter list, and whether its body reads its arguments.
struct Callee {
    params: Vec<Param>,
    reads_arguments: bool,
}

impl Callee {
    fn of(params: Option<&[Node<'_>]>, body: Option<&[Node<'_>]>) -> Self {
        let params = params
            .unwrap_or_default()
            .iter()
            .map(|param| match param {
                Node::Parameter(parameter) => Param {
                    name: match &parameter.var {
                        Some(Node::ExprVariable(variable)) => {
                            identifier_name(variable.name.as_ref()).map(str::to_string)
                        }
                        _ => None,
                    },
                    variadic: parameter.variadic_tkn.is_some(),
                    by_reference: parameter.ampersand_tkn.is_some(),
                    null_default: parameter.default_value.as_ref().is_some_and(is_null),
                },
                _ => Param {
                    name: None,
                    variadic: true,
                    by_reference: false,
                    null_default: false,
                },
            })
            .collect();
        Callee {
            params,
            reads_arguments: body.unwrap_or_default().iter().any(reads_arguments),
        }
    }

    fn has_null_default(&self, index: usize) -> bool {
        self.params
            .get(index)
            .is_some_and(|param| !param.variadic && !param.by_reference && param.null_default)
    }

    fn parameter_index_by_name(&self, name: &str) -> Option<usize> {
        for (index, param) in self.params.iter().enumerate() {
            let variable_name = param.name.as_deref()?;
            if variable_name.strip_prefix('$') == Some(name) {
                return Some(index);
            }
        }
        None
    }
}

impl Rule for RemoveNullArgOnNullDefaultParam {
    fn name(&self) -> &'static str {
        if self.named {
            return "remove-null-named-arg-on-null-default-param";
        }
        "remove-null-arg-on-null-default-param"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let Node::Root(file) = root else {
            return false;
        };
        let mut drops: HashMap<usize, Vec<usize>> = HashMap::new();
        {
            let mut trim = |call: &Node<'_>, target: &Callee| {
                let Some(arguments) = call_arguments(call) else {
                    return;
                };
                let drop = if self.named {
                    trim_named_null_arguments(call, arguments, target)
                } else {
                    trim_null_arguments(call, arguments, target)
                };
                if let Some(drop) = drop {
                    drops.entry(address(call)).or_insert(drop);
                }
            };
            process_function_calls(file, &mut trim);
            let root: &Node<'_> = root;
            inspect(root, &mut |node| {
                if let Node::StmtClass(class) = node {
                    process_class(class, &mut trim);
                }
                true
            });
            if let Some(collector) = &self.collector {
                process_named_class_calls(collector, root, &mut trim);
                if !self.named {
                    process_typed_method_calls(collector, root, &mut trim);
                }
            }
        }
        if drops.is_empty() {
            return false;
        }

        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            let Some(drop) = drops.get(&address(node)) else {
                return true;
            };
            match node {
                Node::ExprFunctionCall(call) => remove_items(
                    arena,
                    &mut call.args,
                    &mut call.separator_tkns,
                    &mut call.close_parenthesis_tkn,
                    drop,
                ),
                Node::ExprMethodCall(call) => remove_items(
                    arena,
                    &mut call.args,
                    &mut call.separator_tkns,
                    &mut call.close_parenthesis_tkn,
                    drop,
                ),
                Node::ExprStaticCall(call) => remove_items(
                    arena,
                    &mut call.args,
                    &mut call.separator_tkns,
                    &mut call.close_parenthesis_tkn,
                    drop,
                ),
                Node::ExprNew(call) => remove_items(
                    arena,
                    &mut call.args,
                    &mut call.separator_tkns,
                    &mut call.close_parenthesis_tkn,
                    drop,
                ),
                _ => {}
            }
            true
        });
        true
    }
}

type Trim<'f> = dyn FnMut(&Node<'_>, &Callee) + 'f;

fn call_arguments<'t, 'a>(call: &'t Node<'a>) -> Option<&'t [Node<'a>]> {
    let arguments = match call {
        Node::ExprFunctionCall(call) => &call.args,
        Node::ExprMethodCall(call) => &call.args,
        Node::ExprStaticCall(call) => &call.args,
        Node::ExprNew(call) => &call.args,
        _ => return None,
    };
    Some(arguments.as_deref().unwrap_or_default())
}

fn has_comment_after_argument(call: &Node<'_>, arguments: &[Node<'_>], index: usize) -> bool {
    let (separators, close) = match call {
        Node::ExprFunctionCall(call) => (&call.separator_tkns, call.close_parenthesis_tkn),
        Node::ExprMethodCall(call) => (&call.separator_tkns, call.close_parenthesis_tkn),
        Node::ExprStaticCall(call) => (&call.separator_tkns, call.close_parenthesis_tkn),
        Node::ExprNew(call) => (&call.separator_tkns, call.close_parenthesis_tkn),
        _ => return false,
    };
    has_comment_after(arguments, separators.as_deref(), close, index)
}

/// Trims `$object->method(...)` when the object's type names one class, as
/// PHPStan reads it, declaring the method.
fn process_typed_method_calls(collector: &Collector, root: &Node<'_>, trim: &mut Trim<'_>) {
    let receivers = Receivers {
        resolver: objecttype::Resolver::new(root, None),
        collector,
        imports: docclass::collect(root),
    };
    objecttype::walk(root, &mut |node, scope| {
        let Node::ExprMethodCall(call) = node else {
            return;
        };
        let Some(name) = identifier_name(call.method.as_ref()) else {
            return;
        };
        if is_this(call.var.as_ref()) {
            if let Some(target) = inherited_callee(collector, name, scope) {
                trim(node, &target);
            }
            return;
        }
        let Some(types) = call
            .var
            .as_ref()
            .and_then(|var| receivers.types(var, scope, &mut HashSet::new()))
        else {
            return;
        };
        let [class_name] = types.as_slice() else {
            return;
        };
        if is_explicit_default_getter(collector, class_name, name) {
            return;
        }
        if let Some(target) = collector.reachable_method(class_name, name).and_then(callee_of) {
            trim(node, &target);
        }
    });
}

/// Symfony `Request::get()`, `HeaderBag::get()` and `ParameterBag::get()` with its subclasses, e.g. `InputBag`: the explicit `null`
/// default of a request value reads as intended, so it stays.
const EXPLICIT_DEFAULT_GETTER_CLASSES: [&str; 3] = [
    "Symfony\\Component\\HttpFoundation\\HeaderBag",
    "Symfony\\Component\\HttpFoundation\\ParameterBag",
    "Symfony\\Component\\HttpFoundation\\Request",
];

fn is_explicit_default_getter(collector: &Collector, class_name: &str, method_name: &str) -> bool {
    method_name.eq_ignore_ascii_case("get")
        && EXPLICIT_DEFAULT_GETTER_CLASSES
            .iter()
            .any(|ancestor| collector.is_subtype_of(class_name, ancestor))
}

/// The parameters of the method a `$this->name()` call in a method of a named class reaches when the class does
/// not declare it, as its parents do.
fn inherited_callee(collector: &Collector, name: &str, scope: &Scope<'_, '_>) -> Option<Callee> {
    let Some(Node::StmtClass(declaration)) = scope.class_like else {
        return None;
    };
    if !matches!(scope.function, Some(Node::StmtClassMethod(_))) || declaration.name.is_none() {
        return None;
    }
    let declares = declaration.stmts.iter().flatten().any(|member| {
        matches!(member, Node::StmtClassMethod(method)
            if identifier_name(method.name.as_ref()).is_some_and(|own| own.eq_ignore_ascii_case(name)))
    });
    if declares {
        return None;
    }
    method_callee(collector, &scope.class_name, name)
}

/// Resolves the object classes an expression holds, null and scalars aside, as
/// PHPStan's getObjectClassNames() does: through typed and `@var` properties,
/// method return types and local variables.
struct Receivers<'t, 'a, 'c> {
    resolver: objecttype::Resolver<'t, 'a, 'c>,
    collector: &'c Collector,
    imports: Imports,
}

impl<'t, 'a> Receivers<'t, 'a, '_> {
    fn types(&self, expr: &Node<'_>, scope: &Scope<'t, 'a>, seen: &mut HashSet<String>) -> Option<Vec<String>> {
        match expr {
            Node::ExprBrackets(brackets) => self.types(brackets.expr.as_ref()?, scope, seen),
            Node::ExprAssign(assign) => self.types(assign.expr.as_ref()?, scope, seen),
            Node::ExprNew(_) => self.resolver.object_types(expr, scope),
            Node::ExprVariable(variable) => {
                if let Some(types) = self.resolver.object_types(expr, scope) {
                    return Some(types);
                }
                let name = identifier_name(variable.name.as_ref())?;
                if name == "$this" || !seen.insert(name.to_string()) {
                    return None;
                }
                self.variable_types(name, scope, seen)
            }
            Node::ExprPropertyFetch(fetch) => {
                if let Some(types) = self.resolver.object_types(expr, scope) {
                    return Some(types);
                }
                let property = identifier_name(fetch.prop.as_ref())?;
                let class_name = if is_this(fetch.var.as_ref()) {
                    scope.class_name.clone()
                } else {
                    let [class_name] = self.types(fetch.var.as_ref()?, scope, seen)?.try_into().ok()?;
                    class_name
                };
                if let Some(declared) = self.collector.read_property_type(&class_name, property)
                    && !(declared.text.is_empty() && declared.comparable)
                {
                    return native_classes(&declared.text, declared.comparable, &class_name);
                }
                doc_classes(self.collector.property_doc_type(&class_name, property)?, &class_name)
            }
            Node::ExprMethodCall(call) => {
                let method_name = identifier_name(call.method.as_ref())?;
                let [class_name] = self.types(call.var.as_ref()?, scope, seen)?.try_into().ok()?;
                let method = self.collector.reachable_method(&class_name, method_name)?;
                let declared = &method.return_type;
                if declared.text.is_empty() && declared.comparable {
                    return doc_classes(&method.doc_return_type, &class_name);
                }
                native_classes(&declared.text, declared.comparable, &class_name)
            }
            _ => None,
        }
    }

    /// The classes of a local variable that is only ever assigned plainly, each
    /// value read as its inline `@var` tag names or else resolved itself.
    fn variable_types(&self, name: &str, scope: &Scope<'t, 'a>, seen: &mut HashSet<String>) -> Option<Vec<String>> {
        let (statements, parameters): (&[Node<'_>], &[Node<'_>]) = match scope.function? {
            Node::StmtClassMethod(method) => match method.stmt.as_ref()? {
                Node::StmtStmtList(body) => (body.stmts.as_deref()?, method.params.as_deref().unwrap_or_default()),
                _ => return None,
            },
            Node::StmtFunction(function) => (
                function.stmts.as_deref()?,
                function.params.as_deref().unwrap_or_default(),
            ),
            _ => return None,
        };
        let is_parameter = parameters.iter().any(|parameter| {
            matches!(parameter, Node::Parameter(parameter)
                if matches!(&parameter.var, Some(Node::ExprVariable(variable))
                    if identifier_name(variable.name.as_ref()) == Some(name)))
        });
        if is_parameter || statements.iter().any(has_hidden_access) {
            return None;
        }
        let (values, written) = objecttype::assigned_values_in(statements, name);
        if written {
            return self.foreach_value_types(statements, name, scope, seen);
        }
        if values.is_empty() {
            return None;
        }
        let tagged = self.var_tags(statements, name);
        let mut types: Vec<String> = Vec::new();
        for value in values {
            let value_types = match tagged.get(&address(value)) {
                Some(tag) => doc_classes(tag, &scope.class_name)?,
                None if is_null(value) => continue,
                None => self.types(value, scope, seen)?,
            };
            for value_type in value_types {
                if !types.iter().any(|known| known.eq_ignore_ascii_case(&value_type)) {
                    types.push(value_type);
                }
            }
        }
        (!types.is_empty()).then_some(types)
    }

    /// The item class of a variable written only as the value of foreach loops,
    /// each over a method call returning `Item[]`.
    fn foreach_value_types(
        &self,
        statements: &[Node<'_>],
        name: &str,
        scope: &Scope<'t, 'a>,
        seen: &mut HashSet<String>,
    ) -> Option<Vec<String>> {
        if !statements
            .iter()
            .all(|statement| writes_only_as_foreach_value(statement, name))
        {
            return None;
        }
        let mut types: Vec<String> = Vec::new();
        for statement in statements {
            let mut iterated = Vec::new();
            inspect(statement, &mut |node| {
                if let Node::StmtForeach(foreach) = node
                    && is_variable(foreach.var.as_ref(), name)
                {
                    iterated.push(foreach.expr.as_ref());
                }
                !is_own_scope(node)
            });
            for expr in iterated {
                let item = self.item_type(expr?, scope, seen)?;
                if !types.iter().any(|known| known.eq_ignore_ascii_case(&item)) {
                    types.push(item);
                }
            }
        }
        (!types.is_empty()).then_some(types)
    }

    /// The item class of a method call documented to return `Item[]`.
    fn item_type(&self, expr: &Node<'_>, scope: &Scope<'t, 'a>, seen: &mut HashSet<String>) -> Option<String> {
        let Node::ExprMethodCall(call) = expr else {
            return None;
        };
        let method_name = identifier_name(call.method.as_ref())?;
        let [class_name] = self.types(call.var.as_ref()?, scope, seen)?.try_into().ok()?;
        let method = self.collector.reachable_method(&class_name, method_name)?;
        let native = method.return_type.text.trim_start_matches('?');
        if !(method.return_type.comparable && matches!(native, "" | "array" | "iterable"))
            || method.doc_return_item_type.is_empty()
        {
            return None;
        }
        Some(method.doc_return_item_type.clone())
    }

    /// By the address of the assigned value, the resolved `@var` type of the
    /// statements `/** @var Type $name */ $name = value;`.
    fn var_tags(&self, statements: &[Node<'_>], name: &str) -> HashMap<usize, String> {
        let mut tags = HashMap::new();
        for statement in statements {
            inspect(statement, &mut |node| {
                if let Node::StmtExpression(expression) = node
                    && let Some(Node::ExprAssign(assign)) = &expression.expr
                    && let Some(Node::ExprVariable(variable)) = &assign.var
                    && identifier_name(variable.name.as_ref()) == Some(name)
                    && let Some(value) = &assign.expr
                    && let Some(tag) = var_tag(node, name, &self.imports)
                {
                    tags.insert(address(value), tag);
                }
                !is_own_scope(node)
            });
        }
        tags
    }
}

/// Whether the node writes the variable only as the plain value of a foreach.
fn writes_only_as_foreach_value(node: &Node<'_>, name: &str) -> bool {
    let mut loops = false;
    inspect(node, &mut |inner| {
        loops |= matches!(inner, Node::StmtForeach(foreach) if is_variable(foreach.var.as_ref(), name));
        !loops && !is_own_scope(inner)
    });
    if !loops {
        return !objecttype::assigned_values(node, name).1;
    }
    if let Node::StmtForeach(foreach) = node
        && is_variable(foreach.var.as_ref(), name)
    {
        return foreach.ampersand_tkn.is_none()
            && !is_variable(foreach.key.as_ref(), name)
            && [&foreach.expr, &foreach.key, &foreach.stmt]
                .into_iter()
                .flatten()
                .all(|child| writes_only_as_foreach_value(child, name));
    }
    let mut only = true;
    for_each_child(node, &mut |child| {
        only &= !is_own_scope(child) && !is_variable(Some(child), name) && writes_only_as_foreach_value(child, name);
    });
    only
}

fn is_variable(node: Option<&Node<'_>>, name: &str) -> bool {
    matches!(node, Some(Node::ExprVariable(variable)) if identifier_name(variable.name.as_ref()) == Some(name))
}

/// Whether the node opens a scope of its own variables, or may reach them by reference.
fn is_own_scope(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::StmtFunction(_)
            | Node::StmtClass(_)
            | Node::StmtTrait(_)
            | Node::StmtInterface(_)
            | Node::StmtEnum(_)
            | Node::ExprClosure(_)
            | Node::ExprArrowFunction(_)
    )
}

/// The type of the single `@var` tag of a statement's docblock, for the
/// variable or naming none, its class names fully qualified.
fn var_tag(statement: &Node<'_>, name: &str, imports: &Imports) -> Option<String> {
    let (_, comment) = docblock::doc_comment(leading_token(statement))?;
    if docblock::count_tags(comment, "@var") != 1 {
        return None;
    }
    let tag = comment
        .split('\n')
        .filter_map(docblock::parse_tag_line)
        .find(|tag| tag.name == "@var")?;
    let variable = tag.variable_name();
    if !variable.is_empty() && variable != name {
        return None;
    }
    let mut members = Vec::new();
    for member in tag.r#type.split('|') {
        let lowered = member.to_lowercase();
        if member.contains(['<', '[', '{', '(', '&']) {
            return None;
        }
        if is_non_object_type(&lowered) || matches!(lowered.as_str(), "self" | "static") {
            members.push(lowered);
            continue;
        }
        members.push(imports.resolve(member.strip_prefix('?').unwrap_or(member))?);
    }
    Some(members.join("|"))
}

/// The classes of a native type as the collector renders it, lowercased; a
/// type naming self, static or parent reads as the receiver.
fn native_classes(text: &str, comparable: bool, receiver: &str) -> Option<Vec<String>> {
    if text.contains(['&', '(']) {
        return None;
    }
    let mut names = Vec::new();
    for member in text.split('|') {
        let member = member.strip_prefix('?').unwrap_or(member);
        if member.is_empty() && !comparable || member == "static" {
            names.push(receiver.to_string());
            continue;
        }
        if member.is_empty() || is_opaque_type(member) {
            return None;
        }
        if is_non_object_type(member) {
            continue;
        }
        names.push(member.strip_prefix('\\').unwrap_or(member).to_string());
    }
    (!names.is_empty()).then_some(names)
}

/// The classes of a resolved docblock type; `self` and `static` read as the
/// receiver.
fn doc_classes(doc_type: &str, receiver: &str) -> Option<Vec<String>> {
    let mut names = Vec::new();
    for member in doc_type.split('|') {
        let lowered = member.to_lowercase();
        if matches!(lowered.as_str(), "self" | "static" | "$this") {
            names.push(receiver.to_string());
            continue;
        }
        if member.is_empty() || is_opaque_type(&lowered) {
            return None;
        }
        if is_non_object_type(&lowered) {
            continue;
        }
        names.push(member.to_string());
    }
    (!names.is_empty()).then_some(names)
}

/// Types that hold no object, so a union names the classes of its other members.
fn is_non_object_type(name: &str) -> bool {
    matches!(
        name,
        "null"
            | "false"
            | "true"
            | "bool"
            | "boolean"
            | "int"
            | "integer"
            | "float"
            | "double"
            | "string"
            | "array"
            | "void"
            | "never"
            | "resource"
    )
}

/// Types that may hold an object of any class.
fn is_opaque_type(name: &str) -> bool {
    matches!(name, "mixed" | "object" | "iterable" | "callable" | "parent")
}

/// Trims `Name::method(...)` and `new Name(...)`, whose callee the class name
/// fixes, against the declaration the collector holds.
fn process_named_class_calls(collector: &Collector, root: &Node<'_>, trim: &mut Trim<'_>) {
    inspect(root, &mut |node| {
        match node {
            Node::ExprStaticCall(call) => {
                if let Some(name) = identifier_name(call.call.as_ref())
                    && let Some(target) = named_callee(collector, call.class.as_ref(), name)
                {
                    trim(node, &target);
                }
            }
            Node::ExprNew(call) => {
                if let Some(target) = named_callee(collector, call.class.as_ref(), "__construct") {
                    trim(node, &target);
                }
            }
            _ => {}
        }
        true
    });
}

/// The parameters of a method of a class named outright, not self, static or
/// parent.
fn named_callee(collector: &Collector, class: Option<&Node<'_>>, method_name: &str) -> Option<Callee> {
    let class = class.filter(|class| {
        matches!(
            class,
            Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_)
        )
    })?;
    let class_name = resolved_name(class)?;
    let class_name = class_name.strip_prefix('\\').unwrap_or(class_name);
    if matches!(class_name.to_lowercase().as_str(), "self" | "static" | "parent") {
        return None;
    }
    method_callee(collector, class_name, method_name)
}

/// The parameters of a class's method, keeping only names and null defaults.
fn method_callee(collector: &Collector, class_name: &str, method_name: &str) -> Option<Callee> {
    let method = collector.method(class_name, method_name)?;
    if method.is_abstract {
        return None;
    }
    callee_of(method)
}

/// The parameters of a method, keeping only names and null defaults; none when
/// its body reads its arguments.
fn callee_of(method: &Method) -> Option<Callee> {
    if method.reads_arguments {
        return None;
    }
    let params = method
        .params
        .iter()
        .map(|declared| Param {
            name: Some(format!("${}", declared.name)),
            variadic: declared.variadic,
            by_reference: declared.by_reference,
            null_default: declared.has_default && declared.default.kind == LiteralKind::Null,
        })
        .collect();
    Some(Callee {
        params,
        reads_arguments: false,
    })
}

/// Each top-level statement with its lowercased namespace.
fn top_level_statements<'t, 'a>(file: &'t Root<'a>) -> Vec<(String, &'t Node<'a>)> {
    let mut statements = Vec::new();
    let mut current = String::new();
    for statement in file.stmts.iter().flatten() {
        let Node::StmtNamespace(namespace) = statement else {
            statements.push((current.clone(), statement));
            continue;
        };
        let name = namespace
            .name
            .as_ref()
            .map(|name| token_text(name).trim().to_lowercase())
            .unwrap_or_default();
        if namespace.semi_colon_tkn.is_some() {
            current = name;
            continue;
        }
        for inner in namespace.stmts.iter().flatten() {
            statements.push((name.clone(), inner));
        }
    }
    statements
}

fn process_function_calls(file: &Root<'_>, trim: &mut Trim<'_>) {
    let mut declaration_count: HashMap<String, usize> = HashMap::new();
    for statement in file.stmts.iter().flatten() {
        inspect(statement, &mut |node| {
            if let Node::StmtFunction(function) = node
                && let Some(name) = identifier_name(function.name.as_ref())
            {
                *declaration_count.entry(name.to_lowercase()).or_default() += 1;
            }
            true
        });
    }

    let statements = top_level_statements(file);
    let mut functions = HashMap::new();
    for (namespace, statement) in &statements {
        let Node::StmtFunction(function) = statement else {
            continue;
        };
        let Some(name) = identifier_name(function.name.as_ref()) else {
            continue;
        };
        if declaration_count.get(&name.to_lowercase()) != Some(&1) {
            continue;
        }
        functions.insert(
            format!("{namespace}\\{}", name.to_lowercase()),
            Callee::of(function.params.as_deref(), function.stmts.as_deref()),
        );
    }
    if functions.is_empty() {
        return;
    }

    for (namespace, statement) in &statements {
        inspect(statement, &mut |node| {
            if let Node::ExprFunctionCall(call) = node
                && let Some(function @ Node::Name(_)) = &call.function
                && let Some(part) = single_name_part(Some(function))
                && let Some(target) = functions.get(&format!("{namespace}\\{}", text(part.value).to_lowercase()))
            {
                trim(node, target);
            }
            true
        });
    }
}

fn process_class(class: &StmtClass<'_>, trim: &mut Trim<'_>) {
    // lowercased name -> method
    let mut methods = HashMap::new();
    for statement in class.stmts.iter().flatten() {
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        let Some(Node::StmtStmtList(body)) = &method.stmt else {
            continue;
        };
        let Some(name) = identifier_name(method.name.as_ref()) else {
            continue;
        };
        methods.insert(
            name.to_lowercase(),
            Callee::of(method.params.as_deref(), body.stmts.as_deref()),
        );
    }
    if methods.is_empty() {
        return;
    }

    for statement in class.stmts.iter().flatten() {
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        let Some(body) = &method.stmt else {
            continue;
        };
        inspect(body, &mut |node| {
            match node {
                // another $this, or one a closure may be rebound to
                Node::StmtClass(_) | Node::ExprClosure(_) | Node::ExprArrowFunction(_) => return false,
                Node::ExprMethodCall(call) => {
                    let Some(name) = identifier_name(call.method.as_ref()) else {
                        return true;
                    };
                    if !is_this(call.var.as_ref()) {
                        return true;
                    }
                    if let Some(target) = methods.get(&name.to_lowercase()) {
                        trim(node, target);
                    }
                }
                Node::ExprStaticCall(call) => {
                    let Some(name) = identifier_name(call.call.as_ref()) else {
                        return true;
                    };
                    if class_reference(call.class.as_ref()).is_empty() {
                        return true;
                    }
                    if let Some(target) = methods.get(&name.to_lowercase()) {
                        trim(node, target);
                    }
                }
                _ => {}
            }
            true
        });
    }
}

/// The indexes of the trailing null arguments whose parameter defaults to
/// null, none when the call or callee is unsure.
fn trim_null_arguments(call: &Node<'_>, arguments: &[Node<'_>], target: &Callee) -> Option<Vec<usize>> {
    for argument in arguments {
        let Node::Argument(argument) = argument else {
            return None;
        };
        if argument.name.is_some()
            || argument.variadic_tkn.is_some()
            || argument.ampersand_tkn.is_some()
            || argument.expr.is_none()
        {
            return None;
        }
    }

    let mut drop = Vec::new();
    for (index, node) in arguments.iter().enumerate().rev() {
        let Node::Argument(argument) = node else {
            break;
        };
        if !argument.expr.as_ref().is_some_and(is_null)
            || !comment_text(node).is_empty()
            || has_comment_after_argument(call, arguments, index)
            || !target.has_null_default(index)
        {
            break;
        }
        drop.push(index);
    }
    let variadic = target.params.iter().any(|param| param.variadic);
    (!drop.is_empty() && !target.reads_arguments && !variadic).then_some(drop)
}

/// The indexes of each `name: null` argument whose parameter defaults to
/// null; the arguments left still bind by position or by name.
fn trim_named_null_arguments(call: &Node<'_>, arguments: &[Node<'_>], target: &Callee) -> Option<Vec<usize>> {
    let mut drop = Vec::new();
    for (index, node) in arguments.iter().enumerate() {
        let Node::Argument(argument) = node else {
            return None;
        };
        if argument.variadic_tkn.is_some() || argument.ampersand_tkn.is_some() || argument.expr.is_none() {
            return None;
        }
        let Some(name) = identifier_name(argument.name.as_ref()) else {
            continue;
        };
        if !argument.expr.as_ref().is_some_and(is_null)
            || !comment_text(node).is_empty()
            || has_comment_after_argument(call, arguments, index)
        {
            continue;
        }
        if target
            .parameter_index_by_name(name)
            .is_some_and(|parameter_index| target.has_null_default(parameter_index))
        {
            drop.push(index);
        }
    }
    (!drop.is_empty() && !target.reads_arguments).then_some(drop)
}

fn is_null(expr: &Node<'_>) -> bool {
    is_constant(expr, "null")
}

/// Whether a callee body can tell how many arguments it got.
fn reads_arguments(body: &Node<'_>) -> bool {
    let mut found = false;
    inspect(body, &mut |node| {
        match node {
            Node::ExprFunctionCall(call) => match single_name_part(call.function.as_ref()) {
                Some(part) if !ARGUMENT_READERS.contains(&text(part.value).to_lowercase().as_str()) => {}
                _ => found = true,
            },
            Node::ExprEval(_)
            | Node::ExprInclude(_)
            | Node::ExprIncludeOnce(_)
            | Node::ExprRequire(_)
            | Node::ExprRequireOnce(_) => found = true,
            _ => {}
        }
        !found
    });
    found
}

fn is_this(node: Option<&Node<'_>>) -> bool {
    matches!(node, Some(Node::ExprVariable(variable)) if identifier_name(variable.name.as_ref()) == Some("$this"))
}

/// "self" or "static" for those class references, or "".
fn class_reference(node: Option<&Node<'_>>) -> &'static str {
    let value = match node {
        Some(Node::Name(_)) => match single_name_part(node) {
            Some(part) => text(part.value),
            None => return "",
        },
        Some(Node::Identifier(identifier)) => text(identifier.value),
        _ => return "",
    };
    match value.to_lowercase().as_str() {
        "self" => "self",
        "static" => "static",
        _ => "",
    }
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::RemoveNullArgOnNullDefaultParam;
    use rustor_base::classsignature::Collector;
    use rustor_base::testing::{assert_rule, with_root};

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveNullArgOnNullDefaultParam::new(), source, expected);
    }

    fn check_named(source: &str, expected: &str) {
        assert_rule(&RemoveNullArgOnNullDefaultParam::new_named(), source, expected);
    }

    fn collector(source: &str) -> Arc<Collector> {
        let mut collector = Collector::new();
        with_root(source, |_, root| collector.collect(root));
        Arc::new(collector)
    }

    #[test]
    fn drops_null_arguments_to_a_function_in_the_same_namespace() {
        check(
            "<?php
namespace App;

function run(?string $name = null, int $data = 1, $item = null, $other = null)
{
}

run(null);
run(null, 1, null, NULL);
run(null, 2, 'item', null);",
            "<?php
namespace App;

function run(?string $name = null, int $data = 1, $item = null, $other = null)
{
}

run();
run(null, 1);
run(null, 2, 'item');",
        );
    }

    #[test]
    fn drops_null_arguments_to_methods_of_the_same_class() {
        check(
            "<?php
class SomeClass
{
    public function run()
    {
        $this->privateOne(null);
        self::publicOne(1, null);
        static::privateOne(null);
    }

    private function privateOne($value = null)
    {
    }

    public function publicOne($value, $other = null)
    {
    }
}",
            "<?php
class SomeClass
{
    public function run()
    {
        $this->privateOne();
        self::publicOne(1);
        static::privateOne();
    }

    private function privateOne($value = null)
    {
    }

    public function publicOne($value, $other = null)
    {
    }
}",
        );
    }

    #[test]
    fn drops_null_arguments_to_a_public_method_of_a_class_using_a_trait() {
        check(
            "<?php
class Entry
{
    use EntityTimestampsTrait;

    public function updateArchived($isArchived = false): static
    {
        $this->setArchivedAt(null);
        static::setArchivedAt(null);

        if ($isArchived) {
            $this->setArchivedAt(new \\DateTime());
        }

        return $this;
    }

    public function setArchivedAt($archivedAt = null): static
    {
        return $this;
    }
}",
            "<?php
class Entry
{
    use EntityTimestampsTrait;

    public function updateArchived($isArchived = false): static
    {
        $this->setArchivedAt();
        static::setArchivedAt();

        if ($isArchived) {
            $this->setArchivedAt(new \\DateTime());
        }

        return $this;
    }

    public function setArchivedAt($archivedAt = null): static
    {
        return $this;
    }
}",
        );
    }

    #[test]
    fn keeps_calls_to_a_required_param_and_an_unknown_callee() {
        let source = "<?php
class SomeClass
{
    public function run($object)
    {
        $this->required(null);
        $object->privateOne(null);
        unknown(null);
    }

    private function required(?int $value)
    {
    }

    private function privateOne($value = null)
    {
    }
}";
        check(source, source);
    }

    #[test]
    fn keeps_named_arguments_and_callees_counting_their_arguments() {
        let source = "<?php
function named(?string $someClass = null)
{
}

function counted($a, $b = null)
{
    return func_num_args();
}

named(someClass: null);
counted(1, null);";
        check(source, source);
    }

    #[test]
    fn keeps_a_call_to_a_method_counting_its_arguments() {
        let source = "<?php
final class SkipWithUseOfFuncNumArgs
{
    private $b = 1;

    public function set($a, $b = null)
    {
        if (func_num_args() > 1) {
            $this->b = $b;
        }
    }

    public function get()
    {
        $this->set(1, null);
        return $this->b;
    }
}";
        check(source, source);
    }

    #[test]
    fn keeps_a_call_to_a_function_of_another_namespace() {
        let source = "<?php
namespace First {
    function run($value = null)
    {
    }
}

namespace Second {
    run(null);
}";
        check(source, source);
    }

    #[test]
    fn named_drops_named_null_arguments_in_any_position() {
        check_named(
            "<?php
function run(string $name, ?int $id = null, $other = null)
{
}

run(name: 'John', id: null);
run(id: null, name: 'John');
run('John', other: null, id: 5);",
            "<?php
function run(string $name, ?int $id = null, $other = null)
{
}

run(name: 'John');
run(name: 'John');
run('John', id: 5);",
        );
    }

    #[test]
    fn named_drops_a_named_null_argument_of_a_private_method() {
        check_named(
            "<?php
class Service
{
    public function run()
    {
        $this->load(item: null);
    }

    private function load($item = null)
    {
    }
}",
            "<?php
class Service
{
    public function run()
    {
        $this->load();
    }

    private function load($item = null)
    {
    }
}",
        );
    }

    #[test]
    fn named_keeps_a_named_null_argument_for_a_parameter_with_another_default() {
        let source = "<?php
function run($id = 1)
{
}

run(id: null);";
        check_named(source, source);
    }

    #[test]
    fn named_keeps_named_arguments_of_a_callee_reading_its_arguments() {
        let source = "<?php
function run($id = null)
{
    return func_get_args();
}

run(id: null);";
        check_named(source, source);
    }

    #[test]
    fn named_keeps_positional_null_arguments() {
        let source = "<?php
function run($id = null)
{
}

run(null);";
        check_named(source, source);
    }

    #[test]
    fn named_keeps_a_named_null_argument_followed_by_a_comment() {
        let source = "<?php
function run($id = null, $other = null)
{
}

run(
    id: null, // no id yet
    other: 5,
);
run(
    other: 5,
    id: null, // no id yet
);";
        check_named(source, source);
    }

    #[test]
    fn named_keeps_a_call_unpacking_arguments() {
        let source = "<?php
function run($id = null, ...$rest)
{
}

run(...$values, id: null);";
        check_named(source, source);
    }

    #[test]
    fn named_class_in_other_file() {
        let collector = collector(
            "<?php
namespace Source;
final class External
{
    public function __construct(string $name, ?int $id = null) {}
    public static function make(?int $id = null, int $data = 1, $other = 5) {}
}",
        );
        let source = "<?php\nuse Source\\External;\n$object = new External(id: null, name: 'John');\nExternal::make(id: null, other: null);";
        let expected =
            "<?php\nuse Source\\External;\n$object = new External(name: 'John');\nExternal::make(other: null);";
        assert_rule(
            &RemoveNullArgOnNullDefaultParam::named_with_collector(collector),
            source,
            expected,
        );
    }

    #[test]
    fn class_in_other_file() {
        let collector = collector(
            "<?php
namespace Source;
final class External
{
    public function __construct(string $name, ?int $id = null) {}
    public function call(?string $name = null) {}
    public static function make(?int $id = null, int $data = 1, ?string $name = null) {}
}
class Open
{
    public function call(?string $name = null) {}
}",
        );
        let source = "<?php\nuse Source\\External;\nuse Source\\Open;\nfunction run(External $external, Open $open) {\n    new External('John', null);\n    External::make(null, 1, null);\n    $external->call(null);\n    $open->call(null);\n}";
        let expected = "<?php\nuse Source\\External;\nuse Source\\Open;\nfunction run(External $external, Open $open) {\n    new External('John');\n    External::make(null, 1);\n    $external->call();\n    $open->call();\n}";
        assert_rule(
            &RemoveNullArgOnNullDefaultParam::with_collector(collector),
            source,
            expected,
        );
    }

    #[test]
    fn keeps_a_null_argument_with_a_comment() {
        let collector = collector(
            "<?php
final class Route
{
    public function __construct($key, $webspace = null, $parent = null) {}
}",
        );
        let source = "<?php
$routes[] = new Route(
    'key',
    $webspace,
    null, // history never has parents
);
new Route(
    'key',
    null,
    null /* no parent */
);
new Route(
    'key',
    null,
    // no parent
    null,
);
new Route(
    'key',
    $webspace,
    null,
);";
        let expected = "<?php
$routes[] = new Route(
    'key',
    $webspace,
    null, // history never has parents
);
new Route(
    'key',
    null,
    null /* no parent */
);
new Route(
    'key',
    null,
    // no parent
    null,
);
new Route(
    'key',
    $webspace,
);";
        assert_rule(
            &RemoveNullArgOnNullDefaultParam::with_collector(collector),
            source,
            expected,
        );
    }

    /// Checks the source against a collector of the declarations and the source itself, as a project run does.
    fn check_with_collector(declarations: &str, source: &str, expected: &str) {
        let mut collector = Collector::new();
        with_root(declarations, |_, root| collector.collect(root));
        with_root(source, |_, root| collector.collect(root));
        assert_rule(
            &RemoveNullArgOnNullDefaultParam::with_collector(Arc::new(collector)),
            source,
            expected,
        );
    }

    #[test]
    fn trims_a_call_on_a_property_with_hooks() {
        check_with_collector(
            "<?php namespace Http; class InputBag { public function get(string $key, mixed $default = null) {} } class Request { public InputBag $query { set { $this->query = $value; } } }",
            "<?php use Http\\Request; class A { public function run(Request $request) { return $request->query->get('locale', null); } }",
            "<?php use Http\\Request; class A { public function run(Request $request) { return $request->query->get('locale'); } }",
        );
    }

    #[test]
    fn keeps_a_null_default_of_a_symfony_request_or_parameter_bag_get() {
        let source = "<?php use Symfony\\Component\\HttpFoundation\\Request; class A { public function run(Request $request) { $a = $request->query->get('parentId', null); $b = $request->get('v', null); $c = $request->headers->get('h', null); return $request->query->all(null); } }";
        check_with_collector(
            "<?php namespace Symfony\\Component\\HttpFoundation; class ParameterBag { public function get(string $key, mixed $default = null) {} public function all(?string $key = null) {} } final class InputBag extends ParameterBag { public function get(string $key, mixed $default = null) {} } class HeaderBag { public function get(string $key, ?string $default = null) {} } class Request { public InputBag $query; public HeaderBag $headers; public function get(string $key, mixed $default = null) {} }",
            source,
            &source.replace("all(null)", "all()"),
        );
    }

    #[test]
    fn trims_a_call_to_a_method_the_parent_declares() {
        check_with_collector(
            "<?php namespace Loader; class FileLoader { public function import(mixed $resource, ?string $type = null, bool $ignoreErrors = false) {} }",
            "<?php use Loader\\FileLoader; class PortalLoader extends FileLoader { private function run($resource) { return $this->import($resource, null); } }",
            "<?php use Loader\\FileLoader; class PortalLoader extends FileLoader { private function run($resource) { return $this->import($resource); } }",
        );
    }

    #[test]
    fn keeps_a_call_to_an_abstract_parent_method_and_in_a_closure() {
        let source = "<?php use Loader\\FileLoader; class PortalLoader extends FileLoader { private function run($resource) { $this->load($resource, null); return function () use ($resource) { return $this->import($resource, null); }; } }";
        check_with_collector(
            "<?php namespace Loader; abstract class FileLoader { public function import(mixed $resource, ?string $type = null) {} abstract public function load(mixed $resource, ?string $type = null); }",
            source,
            source,
        );
    }

    const ACCOUNTS: &str = "<?php
namespace App;
interface AccountInterface
{
    public function setParent(?self $parent = null): static;
    public function setMainContact(?Contact $mainContact = null): static;
}
class AccountContact
{
    public function getAccount(): AccountInterface {}
    public function setPosition(?Position $position = null): static {}
}
abstract class AbstractManager
{
    use RelationTrait;

    /**
     * @return AccountContact|false
     */
    public function getMainAccountContact($contact) {}
}
class Localization
{
    /**
     * @return Localization[]
     */
    public function getChildren() {}
    public function toArray($depth = null) {}
    public function merge(?string $first = null, ...$rest) {}
}";

    #[test]
    fn drops_null_arguments_to_a_method_of_an_interface_typed_parameter() {
        check_with_collector(
            ACCOUNTS,
            "<?php
namespace App;
function run($data, AccountInterface $account) {
    $account->setParent(null);
}",
            "<?php
namespace App;
function run($data, AccountInterface $account) {
    $account->setParent();
}",
        );
    }

    #[test]
    fn drops_null_arguments_through_method_return_types() {
        check_with_collector(
            ACCOUNTS,
            "<?php
namespace App;
class ContactManager extends AbstractManager
{
    public function save($contact, $account)
    {
        $mainAccountContact = $this->getMainAccountContact($contact);
        if ($mainAccountContact) {
            $mainAccountContact->getAccount()->setMainContact(null);
        }
        $created = new AccountContact();
        $created->setPosition(null);
    }
}",
            "<?php
namespace App;
class ContactManager extends AbstractManager
{
    public function save($contact, $account)
    {
        $mainAccountContact = $this->getMainAccountContact($contact);
        if ($mainAccountContact) {
            $mainAccountContact->getAccount()->setMainContact();
        }
        $created = new AccountContact();
        $created->setPosition();
    }
}",
        );
    }

    #[test]
    fn drops_null_arguments_on_doc_typed_properties_and_variables() {
        check_with_collector(
            ACCOUNTS,
            "<?php
namespace App;
class Api
{
    /**
     * @var AccountContact
     */
    protected $entity;

    public function run($media)
    {
        $this->entity->setPosition(null);
        /** @var AccountInterface $account */
        $account = $media->getEntity();
        $account->setMainContact(null);
    }
}",
            "<?php
namespace App;
class Api
{
    /**
     * @var AccountContact
     */
    protected $entity;

    public function run($media)
    {
        $this->entity->setPosition();
        /** @var AccountInterface $account */
        $account = $media->getEntity();
        $account->setMainContact();
    }
}",
        );
    }

    #[test]
    fn drops_null_arguments_on_a_foreach_value_of_a_documented_array() {
        check_with_collector(
            ACCOUNTS,
            "<?php
namespace App;
function run(Localization $localization) {
    foreach ($localization->getChildren() as $child) {
        $child->toArray(null);
    }
}",
            "<?php
namespace App;
function run(Localization $localization) {
    foreach ($localization->getChildren() as $child) {
        $child->toArray();
    }
}",
        );
    }

    #[test]
    fn keeps_null_arguments_on_unsure_receivers() {
        let source = "<?php
namespace App;
function run(Localization $localization, AccountContact|Localization $either, $flag) {
    $localization->merge(null);
    $either->toArray(null);
    $written = new AccountContact();
    $written = $flag;
    $written->setPosition(null);
    foreach ($localization->getChildren() as &$child) {
        $child->toArray(null);
    }
}";
        check_with_collector(ACCOUNTS, source, source);
    }
}
