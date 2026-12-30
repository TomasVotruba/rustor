//! Adds a return type to an arrow function whose expression has a syntactically
//! certain type: a literal, a cast, a comparison or boolean operator, a
//! concatenation, `new` of a plainly or fully qualified named class, of an
//! anonymous class (`object`) or, inside a class-like, of
//! `self`/`parent`/`static`, or a scalar, array or class typed parameter the body
//! never writes. A ternary types as the union of its branches, an untyped
//! parameter narrowed by an `is_*()` or `instanceof` check, a `match` as
//! that of its arms but the throwing ones, and `$param ?? $fallback`
//! as the parameter's type, joined with the fallback's when the parameter is
//! nullable. A key fetch on a parameter stays untyped, as Rector reads only native
//! types, not the shape a `@param` tag gives. Calls type
//! from the native return type they declare, as Rector reads it: a native function,
//! a method of a native class, or a project method called on a typed parameter,
//! `$this`, `new Foo()` or the class result of another call, a static method
//! of a named class, and a project function. An item of `explode()` and the other
//! lists of strings is a string, and `$value ?: throw ...` the value without `false`
//! and `null`. `throw` types as `never` and `null` alone on PHP 8.2+.
//! A union of several non-null types needs PHP 8.0+, as does `static`. A `mixed`
//! type is left out, it tells nothing new.
//! Requires PHP 7.4+.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{
    ExprArrowFunction, ExprClosure, ExprConstFetch, ExprFunctionCall, ExprMatch, ExprMethodCall, ExprNew,
    ExprPropertyFetch, ExprStaticCall, ExprTernary, ExprUnaryMinus, ExprUnaryPlus, Node,
};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::attributes_resolved_name;

use rustor_base::classsignature::{Collector, Method};
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::arraydoc::class_name;
use rustor_base::rule::internal::boolexpr;
use rustor_base::rule::internal::callarg::is_first_class_callable;
use rustor_base::rule::internal::doctrine::doc_comment;
use rustor_base::rule::internal::flow::{Atom, TypeMap};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::methodreturn::{
    expression_type, is_proven_array, is_written, type_identifier, type_text, write_count_in,
};
use rustor_base::rule::internal::nativefunction;
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier_name, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::scope;
use rustor_base::rule::internal::variablescope::has_hidden_access;

/// The built-in types a declared return type may name, lowercased.
const BUILTIN_TYPES: [&str; 12] = [
    "int", "float", "string", "bool", "array", "mixed", "null", "false", "true", "iterable", "object", "callable",
];

/// Types arrow functions from their expression.
#[derive(Default)]
pub struct AddArrowFunctionReturnType {
    php_version: Option<Version>,
    collector: Option<Arc<Collector>>,
}

impl AddArrowFunctionReturnType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddArrowFunctionReturnType {
            php_version,
            collector: None,
        }
    }

    /// Also reads the return types of methods the project declares.
    pub fn with_collector(php_version: Option<Version>, collector: Option<Arc<Collector>>) -> Self {
        AddArrowFunctionReturnType { php_version, collector }
    }

    fn allows(&self, major: u64, minor: u64) -> bool {
        self.php_version
            .is_none_or(|version| !version.less(&Version::new(major, minor)))
    }
}

/// The PHP versions the declarations need.
#[derive(Clone, Copy)]
pub(crate) struct Php {
    pub(crate) php80: bool,
    /// Closures take `never` on PHP 8.1+, arrow functions on 8.2+.
    pub(crate) never: bool,
    pub(crate) php82: bool,
}

/// Where an arrow function sits: the named class or enum it is declared in, and
/// whether `$this` is bound to an instance of it.
#[derive(Default, Clone)]
pub(crate) struct Scope {
    pub(crate) class: Option<String>,
    pub(crate) this_bound: bool,
}

impl Rule for AddArrowFunctionReturnType {
    fn name(&self) -> &'static str {
        "add-arrow-function-return-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if !self.allows(7, 4) {
            return false;
        }
        let php = Php {
            php80: self.allows(8, 0),
            never: self.allows(8, 2),
            php82: self.allows(8, 2),
        };
        let in_class_like = class_like_arrow_functions(root);
        let scopes = arrow_function_scopes(root);
        let captured = captured_variables(root);
        let items = array_map_items(root);
        let replacement_callbacks = replacement_callbacks(root);
        let no_scope = Scope::default();
        let flow = context.types(root, self.collector.as_deref());
        let passed = passed_callbacks(root, &flow);

        let mut types = HashMap::new();
        inspect(root, &mut |node| {
            if let Node::ExprArrowFunction(arrow_function) = node {
                let address = std::ptr::from_ref::<ExprArrowFunction<'_>>(arrow_function) as usize;
                if let Some(type_name) = arrow_function_type(
                    arrow_function,
                    in_class_like.contains(&address),
                    php,
                    scopes.get(&address).unwrap_or(&no_scope),
                    &KnownVariables {
                        captured: captured.get(&address),
                        items: items.get(&address),
                        never_null: arrow_function
                            .expr
                            .as_ref()
                            .is_some_and(|expr| is_never_null(expr, &flow)),
                        passed: passed.contains(&address),
                        is_array: arrow_function
                            .expr
                            .as_ref()
                            .is_some_and(|expr| is_proven_array(expr, &flow)),
                        proven: arrow_function.expr.as_ref().and_then(|expr| {
                            proven_members(expr, &flow, php).or_else(|| static_property_type(expr, &flow))
                        }),
                        object_cast: arrow_function
                            .expr
                            .as_ref()
                            .and_then(|expr| object_cast_type(expr, &flow)),
                    },
                    self.collector.as_deref(),
                ) && (type_name == "string" || !replacement_callbacks.contains(&address))
                {
                    types.insert(address, type_name);
                }
            }
            true
        });
        if types.is_empty() {
            return false;
        }

        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            if let Node::ExprArrowFunction(arrow_function) = node
                && let Some(type_name) =
                    types.get(&(std::ptr::from_ref::<ExprArrowFunction<'_>>(arrow_function) as usize))
            {
                arrow_function.return_type = Some(type_identifier(arena, type_name));
            }
            true
        });
        true
    }
}

/// What the surroundings of an arrow function tell of the variables it reads.
struct KnownVariables<'k> {
    captured: Option<&'k Captured>,
    items: Option<&'k MappedItems>,
    /// Set when a check on the path, `if ($value === null) { return; }`, rules null out.
    never_null: bool,
    /// Set when the arrow function is passed to a call, which may tell PHPStan what its parameters get.
    passed: bool,
    /// Set when the flow pass proves the value an array of any kind, which Rector declares as `array`.
    is_array: bool,
    /// The type the flow pass proves for the expression.
    proven: Option<Members>,
    /// The class an `(object)` cast returns, none inside where the flow pass knows none.
    object_cast: Option<Option<String>>,
}

/// The native type the flow pass proves for an expression, None for one that never completes. A union is taken
/// only where nothing is called but methods declaring it natively: a template a call returns may make one of its
/// types too wide.
pub(crate) fn proven_members(expr: &Node<'_>, flow: &TypeMap, php: Php) -> Option<Members> {
    // PHPStan reads the string part of the subject
    if flow.replaces_in_string(expr) {
        return Some(Members::from(["string".to_string()]));
    }
    let known = flow.get_defined(expr).filter(|known| !known.is_never())?.base();
    // PHP has no `resource` type to declare
    if known.atoms().contains(&Atom::Resource) {
        return None;
    }
    let mut members = Members::default();
    for member in known.members() {
        // PHPStan's native type of an anonymous class is `object`
        members.insert(match scope::is_anonymous_class(&member) {
            true => "object".to_string(),
            false => member,
        });
    }
    if members.contains("static") && !php.php80 {
        return None;
    }
    // a call's own union may be a template PHPStan resolves by the generics, a union of single-typed calls, as of
    // the branches of a ternary, is not
    if members.len() > 1 && has_union_call(expr, flow) {
        return None;
    }
    Some(members)
}

/// Whether a call the value may come from is not typed as one type. The condition of a ternary only selects a
/// branch.
fn has_union_call(expr: &Node<'_>, flow: &TypeMap) -> bool {
    let mut union_call = false;
    inspect(expr, &mut |node| {
        if let Node::ExprTernary(ternary) = node
            && ternary.if_true.is_some()
        {
            union_call |= [&ternary.if_true, &ternary.if_false]
                .into_iter()
                .flatten()
                .any(|branch| has_union_call(branch, flow));
            return false;
        }
        // the arguments do not change what a method declares
        let receiver = match node {
            Node::ExprMethodCall(call) => call.var.as_ref(),
            Node::ExprNullsafeMethodCall(call) => call.var.as_ref(),
            _ => None,
        };
        if let Some(receiver) = receiver
            && flow.is_declared_call(node)
        {
            union_call |= has_union_call(receiver, flow);
            return false;
        }
        // the sign of a mixed call, which the flow pass reads as an int or a float, unions nothing a call documents
        if let Node::ExprUnaryMinus(ExprUnaryMinus {
            expr: Some(operand), ..
        })
        | Node::ExprUnaryPlus(ExprUnaryPlus {
            expr: Some(operand), ..
        }) = node
            && flow.get(operand).is_none()
            && flow.get(node).is_some()
        {
            return false;
        }
        union_call |= matches!(
            node,
            Node::ExprFunctionCall(_)
                | Node::ExprMethodCall(_)
                | Node::ExprNullsafeMethodCall(_)
                | Node::ExprStaticCall(_)
        ) && flow.get(node).is_none_or(|known| known.base().members().len() != 1)
            && !is_exact_native_union(node)
            && !flow.is_declared_call(node);
        !union_call
    });
    union_call
}

/// Whether the call is to a native function declaring a union PHPStan does not narrow by the arguments.
fn is_exact_native_union(call: &Node<'_>) -> bool {
    nativefunction::union_return_type(call).is_some()
        && !nativefunction::is_json_encode_throwing(call)
        && funccall::named(call, "abs", 1).is_none()
}

/// The declared type of a static property, as the flow pass reads it.
fn static_property_type(expr: &Node<'_>, flow: &TypeMap) -> Option<Members> {
    let known = match expr {
        Node::ExprBrackets(node) => return static_property_type(node.expr.as_ref()?, flow),
        Node::ExprStaticPropertyFetch(_) => flow.bound(expr)?,
        _ => return None,
    };
    let mut members = Members::default();
    for member in known.members() {
        members.insert(member);
    }
    Some(members)
}

/// Whether the flow pass proves the value is not null.
pub(crate) fn is_never_null(expr: &Node<'_>, flow: &TypeMap) -> bool {
    flow.get_defined(expr)
        .is_some_and(|known| !known.is_never() && !known.atoms().contains(&Atom::Null))
}

fn arrow_function_type(
    arrow_function: &ExprArrowFunction<'_>,
    relative_allowed: bool,
    php: Php,
    scope: &Scope,
    known: &KnownVariables<'_>,
    collector: Option<&Collector>,
) -> Option<String> {
    if arrow_function.return_type.is_some() {
        return None;
    }
    let expr = arrow_function.expr.as_ref()?;
    let params = arrow_function.params.as_deref().unwrap_or_default();
    let mut resolver = TypeResolver {
        parameter_types: parameter_types(params, &|name| is_written(expr, name)),
        untyped_parameters: untyped_parameters(params, &|name| is_written(expr, name)),
        object_parameters: object_parameter_types(params, &|name| is_written(expr, name)),
        relative_allowed,
        static_allowed: php.php80,
        class: scope.class.clone(),
        this_class: (scope.this_bound && arrow_function.static_tkn.is_none())
            .then(|| scope.class.clone())
            .flatten(),
        interface_properties: false,
        collector,
    };
    if let Some(captured) = known.captured {
        let own = |name: &String| {
            !is_written(expr, name)
                && !params.iter().any(|parameter| {
                    matches!(parameter, Node::Parameter(parameter)
                        if matches!(&parameter.var, Some(Node::ExprVariable(variable))
                            if identifier_name(variable.name.as_ref()) == Some(name.as_str())))
                })
        };
        for (name, type_name) in &captured.scalars {
            if own(name) {
                resolver.parameter_types.insert(name.clone(), type_name.clone());
            }
        }
        for (name, type_name) in &captured.objects {
            if own(name) {
                resolver.object_parameters.insert(name.clone(), type_name.clone());
            }
        }
    }
    if let Some(items) = known.items {
        items.type_parameter(&mut resolver.untyped_parameters, &mut resolver.parameter_types);
    }
    // a `true` or `false` literal, or its assignment, is that type from PHP 8.2
    if php.php82
        && let Some(literal) = boolean_literal(expr)
    {
        return Some(literal.to_string());
    }
    if let Some(object_cast) = &known.object_cast {
        return object_cast.clone();
    }
    if !known.passed && replaces_in_mixed(expr, &resolver) {
        return render(&Members::from(["array".to_string(), "string".to_string()]), php);
    }
    let proven = || {
        let proven = known.proven.clone()?;
        (relative_allowed || !proven.contains("static")).then_some(proven)
    };
    let Some(mut members) = resolver.resolve(expr).or_else(proven) else {
        return known.is_array.then(|| "array".to_string());
    };
    if known.never_null && members.len() > 1 {
        members.remove("null");
    }
    render(&members, php)
}

/// The type of an expression casting to an object, as the flow pass reads it: the object cast, or a `stdClass`.
/// None for another expression, none inside where the pass knows no type.
pub(crate) fn object_cast_type(expr: &Node<'_>, flow: &TypeMap) -> Option<Option<String>> {
    match expr {
        Node::ExprBrackets(node) => object_cast_type(node.expr.as_ref()?, flow),
        Node::ExprCastObject(_) => Some(flow.get(expr).map(|known| known.members().join("|"))),
        _ => None,
    }
}

/// `true` or `false` for an expression evaluating to that literal.
fn boolean_literal(expr: &Node<'_>) -> Option<&'static str> {
    match expr {
        Node::ExprBrackets(node) => boolean_literal(node.expr.as_ref()?),
        Node::ExprAssign(node) => boolean_literal(node.expr.as_ref()?),
        _ if boolexpr::is_true(expr) => Some("true"),
        _ if boolexpr::is_false(expr) => Some("false"),
        _ => None,
    }
}

/// What is known of the items an `array_map()` callback receives in its first parameter, or of the carry of an
/// `array_reduce()` one.
pub(crate) struct MappedItems {
    /// Named with its `$`.
    parameter: String,
    /// Set when every item is a string literal or the array is a native list of strings, `explode()`, else the items
    /// have a type left unresolved.
    strings: bool,
}

impl MappedItems {
    /// Types the untyped parameter as `string`, or stops it from being read as mixed: PHPStan knows the items and
    /// reports a type declared for a mixed one as too wide.
    pub(crate) fn type_parameter(&self, untyped: &mut HashSet<String>, types: &mut HashMap<String, String>) {
        if untyped.remove(&self.parameter) && self.strings {
            types.insert(self.parameter.clone(), "string".to_string());
        }
    }
}

/// Whether the expression is `str_replace()` or `str_ireplace()` on an untyped parameter, which PHPStan reads as
/// mixed and types the call as it declares, `array|string`.
pub(crate) fn replaces_in_mixed(expr: &Node<'_>, resolver: &TypeResolver<'_>) -> bool {
    let Node::ExprFunctionCall(call) = expr else {
        return false;
    };
    let Some(part) = funccall::single_name_part(call.function.as_ref()) else {
        return false;
    };
    let name = text(part.value).to_ascii_lowercase();
    resolver.static_allowed
        && (name == "str_replace" || name == "str_ireplace")
        && subject(call, 2).is_some_and(|subject| resolver.is_untyped_parameter(subject))
}

/// The arrow functions and closures, by address, passed to a call as an argument, whose parameters PHPStan may type
/// by the call. Not the callback of `array_map()` over an array parameter of unknown items, which PHPStan reads as
/// mixed.
pub(crate) fn passed_callbacks(root: &Node<'_>, flow: &TypeMap) -> HashSet<usize> {
    let mut passed = HashSet::new();
    inspect(root, &mut |node| {
        if let Node::Argument(argument) = node
            && let Some(address) = argument.expr.as_ref().and_then(callback_address)
        {
            passed.insert(address);
        }
        true
    });
    inspect(root, &mut |node| {
        let (params, statements) = match node {
            Node::StmtFunction(function) => (function.params.as_deref(), function.stmts.as_deref()),
            Node::StmtClassMethod(method) => match &method.stmt {
                Some(Node::StmtStmtList(body)) => (method.params.as_deref(), body.stmts.as_deref()),
                _ => return true,
            },
            _ => return true,
        };
        let statements = statements.unwrap_or_default();
        let documented = doc_comment(node);
        let written = |name: &str| statements.iter().any(|statement| is_written(statement, name));
        let arrays: HashSet<String> = parameter_types(params.unwrap_or_default(), &written)
            .into_iter()
            .filter(|(name, type_name)| type_name == "array" && documents_plain_array(documented, name))
            .map(|(name, _)| name)
            .collect();
        if arrays.is_empty() {
            return true;
        }
        for statement in statements {
            inspect(statement, &mut |node| {
                if let Some(call) = funccall::named(node, "array_map", 2)
                    && let Some(address) = subject(call, 0).and_then(callback_address)
                    && let Some(items @ Node::ExprVariable(variable)) = subject(call, 1)
                    && identifier_name(variable.name.as_ref()).is_some_and(|name| arrays.contains(name))
                    && flow
                        .documented(items)
                        .is_some_and(|known| known.atoms() == [Atom::ARRAY])
                {
                    passed.remove(&address);
                }
                !matches!(
                    node,
                    Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_)
                ) || std::ptr::eq(node, statement)
            });
        }
        true
    });
    passed
}

/// Whether every `@param` tag of the doc comment naming the parameter, with its `$`, types it as a plain `array`.
fn documents_plain_array(doc_comment: &str, name: &str) -> bool {
    doc_comment.lines().all(|line| {
        let mut words = line.trim_start().trim_start_matches(['/', '*']).split_whitespace();
        let (Some(tag), Some(type_name)) = (words.next(), words.next()) else {
            return true;
        };
        !(tag.starts_with('@') && tag.ends_with("param") && line.split_whitespace().any(|word| word == name))
            || type_name.eq_ignore_ascii_case("array")
    })
}

/// The address of an arrow function or a closure.
fn callback_address(expr: &Node<'_>) -> Option<usize> {
    match expr {
        Node::ExprArrowFunction(callback) => Some(std::ptr::from_ref::<ExprArrowFunction<'_>>(callback) as usize),
        Node::ExprClosure(callback) => Some(std::ptr::from_ref::<ExprClosure<'_>>(callback) as usize),
        _ => None,
    }
}

/// The arrow functions, by address, passed to `preg_replace_callback()` or in the array of
/// `preg_replace_callback_array()`, which must return a string.
fn replacement_callbacks(root: &Node<'_>) -> HashSet<usize> {
    let mut callbacks = HashSet::new();
    inspect(root, &mut |node| {
        let Node::ExprFunctionCall(call) = node else {
            return true;
        };
        let Some(part) = funccall::single_name_part(call.function.as_ref()) else {
            return true;
        };
        let name = text(part.value).to_ascii_lowercase();
        if name != "preg_replace_callback" && name != "preg_replace_callback_array" {
            return true;
        }
        for argument in call.args.iter().flatten() {
            let Node::Argument(argument) = argument else {
                continue;
            };
            let values: Vec<&Node<'_>> = match &argument.expr {
                Some(Node::ExprArray(array)) => array
                    .items
                    .iter()
                    .flatten()
                    .filter_map(|item| match item {
                        Node::ExprArrayItem(item) => item.val.as_ref(),
                        _ => None,
                    })
                    .collect(),
                Some(expr) => vec![expr],
                None => continue,
            };
            for value in values {
                if let Node::ExprArrowFunction(callback) = value {
                    callbacks.insert(std::ptr::from_ref::<ExprArrowFunction<'_>>(callback) as usize);
                }
            }
        }
        true
    });
    callbacks
}

/// The callbacks, by address, of `array_map(callback, $items)` over an array literal, or over a variable the file
/// assigns an array literal to, and of `array_reduce()`, whose carry PHPStan knows.
pub(crate) fn array_map_items(root: &Node<'_>) -> HashMap<usize, MappedItems> {
    let mut literals = HashSet::new();
    inspect(root, &mut |node| {
        if let Node::ExprAssign(assign) = node
            && let (Some(Node::ExprVariable(variable)), Some(Node::ExprArray(array))) = (&assign.var, &assign.expr)
            && array.items.as_deref().is_some_and(|items| !items.is_empty())
            && let Some(name) = identifier_name(variable.name.as_ref())
        {
            literals.insert(name.to_string());
        }
        true
    });

    let mut callbacks = HashMap::new();
    inspect(root, &mut |node| {
        // PHPStan reads the carry of `array_reduce()` by the initial value and what the callback returns
        if let Some(call) =
            funccall::named(node, "array_reduce", 3).or_else(|| funccall::named(node, "array_reduce", 2))
        {
            let (address, params) = match subject(call, 1) {
                Some(Node::ExprArrowFunction(callback)) => (
                    std::ptr::from_ref::<ExprArrowFunction<'_>>(callback) as usize,
                    callback.params.as_deref(),
                ),
                Some(Node::ExprClosure(callback)) => (
                    std::ptr::from_ref::<ExprClosure<'_>>(callback) as usize,
                    callback.params.as_deref(),
                ),
                _ => return true,
            };
            if let Some(Node::Parameter(parameter)) = params.unwrap_or_default().first()
                && let Some(Node::ExprVariable(variable)) = &parameter.var
                && let Some(name) = identifier_name(variable.name.as_ref())
            {
                callbacks.insert(
                    address,
                    MappedItems {
                        parameter: name.to_string(),
                        strings: false,
                    },
                );
            }
            return true;
        }
        let Some(call) = funccall::named(node, "array_map", 2) else {
            return true;
        };
        let (address, params) = match subject(call, 0) {
            Some(Node::ExprArrowFunction(callback)) => (
                std::ptr::from_ref::<ExprArrowFunction<'_>>(callback) as usize,
                callback.params.as_deref(),
            ),
            Some(Node::ExprClosure(callback)) => (
                std::ptr::from_ref::<ExprClosure<'_>>(callback) as usize,
                callback.params.as_deref(),
            ),
            _ => return true,
        };
        let strings = match subject(call, 1) {
            Some(Node::ExprArray(array)) => {
                let items = array.items.as_deref().unwrap_or_default();
                !items.is_empty()
                    && items.iter().all(|item| {
                        matches!(item, Node::ExprArrayItem(item)
                            if item.ampersand_tkn.is_none() && matches!(&item.val, Some(Node::ScalarString(_))))
                    })
            }
            Some(Node::ExprVariable(variable))
                if identifier_name(variable.name.as_ref()).is_some_and(|name| literals.contains(name)) =>
            {
                false
            }
            Some(list) if nativefunction::returns_string_list(list) => true,
            _ => return true,
        };
        if let Some(Node::Parameter(parameter)) = params.unwrap_or_default().first()
            && let Some(Node::ExprVariable(variable)) = &parameter.var
            && let Some(name) = identifier_name(variable.name.as_ref())
        {
            callbacks.insert(
                address,
                MappedItems {
                    parameter: name.to_string(),
                    strings,
                },
            );
        }
        true
    });
    callbacks
}

/// Resolves an expression to the set of types it may evaluate to, "null" among
/// them when it may be null.
#[derive(Clone)]
pub(crate) struct TypeResolver<'c> {
    pub(crate) parameter_types: HashMap<String, String>,
    /// Untyped by-value parameters, named with their `$`, never written.
    pub(crate) untyped_parameters: HashSet<String>,
    /// Parameters declared with a class type, to that class fully qualified,
    /// prefixed with `?` when nullable.
    pub(crate) object_parameters: HashMap<String, String>,
    pub(crate) relative_allowed: bool,
    pub(crate) static_allowed: bool,
    /// The named class or enum the arrow function is declared in.
    pub(crate) class: Option<String>,
    /// The class `$this` is an instance of, when bound.
    pub(crate) this_class: Option<String>,
    /// Reads a property of an interface through its require-extends classes, as PHPStan does on PHP 8.2 and later.
    pub(crate) interface_properties: bool,
    pub(crate) collector: Option<&'c Collector>,
}

impl TypeResolver<'_> {
    pub(crate) fn resolve(&self, expr: &Node<'_>) -> Option<Members> {
        match expr {
            Node::ExprBrackets(node) => return self.resolve(node.expr.as_ref()?),
            Node::ExprErrorSuppress(node) => return self.resolve(node.expr.as_ref()?),
            Node::ExprArrowFunction(_) | Node::ExprClosure(_) => return Some(Members::from(["\\Closure".to_string()])),
            Node::ExprTernary(node) => {
                let Some(if_true) = node.if_true.as_ref() else {
                    return self.truthy_or_throw(node.cond.as_ref()?, node.if_false.as_ref()?);
                };
                if is_json_encode_throwing_branch(node) {
                    return None;
                }
                let narrowed = node.cond.as_ref().and_then(|condition| self.narrowed(condition));
                let mut members = narrowed.as_ref().unwrap_or(self).resolve(if_true)?;
                members.extend(self.resolve(node.if_false.as_ref()?)?);
                return Some(members);
            }
            Node::ExprMatch(node) => return self.match_type(node),
            Node::ExprBinaryCoalesce(node) => {
                let parameter_type = self.parameter_type(node.left.as_ref())?;
                let Some(non_null_type) = parameter_type.strip_prefix('?') else {
                    return Some(Members::from([parameter_type.to_string()]));
                };
                let mut members = Members::from([non_null_type.to_string()]);
                members.extend(self.resolve(node.right.as_ref()?)?);
                return Some(members);
            }
            Node::ExprVariable(variable) => {
                let Some(parameter_type) = self.parameter_type(Some(expr)) else {
                    let name = identifier_name(variable.name.as_ref())?;
                    return self
                        .object_parameters
                        .get(name)
                        .map(|type_name| nullable_members(type_name));
                };
                if let Some(non_null_type) = parameter_type.strip_prefix('?') {
                    return Some(Members::from([non_null_type.to_string(), "null".to_string()]));
                }
                return Some(Members::from([parameter_type.to_string()]));
            }
            Node::ExprConstFetch(node) if is_null(node) => return Some(Members::from(["null".to_string()])),
            Node::ExprConstFetch(_) if boolean_literal(expr).is_some() => {
                return boolean_literal(expr).map(|literal| Members::from([literal.to_string()]));
            }
            Node::ExprArrayDimFetch(node) => {
                if node.dim.is_some() && node.var.as_ref().is_some_and(nativefunction::returns_string_list) {
                    return Some(Members::from(["string".to_string()]));
                }
            }
            Node::ExprNew(node) => return Some(Members::from([self.classify_new(node)?])),
            Node::ExprThrow(_) => return Some(Members::from(["never".to_string()])),
            Node::ExprMethodCall(call) => return self.method_call_type(call),
            Node::ExprPropertyFetch(fetch) => return self.property_fetch_type(fetch),
            Node::ExprStaticCall(call) => return self.static_call_type(call),
            // an assignment evaluates to the assigned value
            Node::ExprAssign(node) => return self.resolve(node.expr.as_ref()?),
            Node::ExprUnaryMinus(node) => return self.numeric(node.expr.as_ref()?),
            Node::ExprUnaryPlus(node) => return self.numeric(node.expr.as_ref()?),
            Node::ExprBinaryMul(node) => return self.arithmetic(node.left.as_ref()?, node.right.as_ref()?, false),
            Node::ExprBinaryMinus(node) => return self.arithmetic(node.left.as_ref()?, node.right.as_ref()?, false),
            Node::ExprBinaryMod(node) => {
                return self
                    .arithmetic(node.left.as_ref()?, node.right.as_ref()?, false)
                    .map(|_| Members::from(["int".to_string()]));
            }
            // two integers may divide into a float
            Node::ExprBinaryDiv(node) => {
                let mut members = self.arithmetic(node.left.as_ref()?, node.right.as_ref()?, false)?;
                if members.contains("int") {
                    members.insert("float".to_string());
                }
                return Some(members);
            }
            // PHPStan puts the float first, and knows nothing of a mixed exponent
            Node::ExprBinaryPow(node) => {
                let right = node.right.as_ref()?;
                if self.is_mixed(right) {
                    return None;
                }
                let members = self.arithmetic(node.left.as_ref()?, right, false)?;
                let mut pow = Members::from(["float".to_string()]);
                if members.contains("int") {
                    pow.insert("int".to_string());
                }
                return Some(pow);
            }
            Node::ExprBinaryPlus(node) => {
                let (left, right) = (node.left.as_ref()?, node.right.as_ref()?);
                // `+` over two arrays is their union
                let is_array = |side: &Node<'_>| {
                    self.resolve(side)
                        .is_some_and(|members| members.len() == 1 && members.contains("array"))
                };
                if is_array(left) && is_array(right) {
                    return Some(Members::from(["array".to_string()]));
                }
                return self.arithmetic(left, right, true);
            }
            Node::ExprFunctionCall(call) => {
                if self.replaces_in_string(call) {
                    return Some(Members::from(["string".to_string()]));
                }
                if let Some(members) = self.native_call_type(call) {
                    return Some(members);
                }
                return function_call_type(expr).or_else(|| self.project_function_type(call));
            }
            _ => {}
        }
        Some(Members::from([expression_type(expr)?.to_string()]))
    }

    /// Types a `match` as the union of its arms; an arm that throws adds
    /// nothing, unless all do. None when the match may narrow an arm's type.
    fn match_type(&self, node: &ExprMatch<'_>) -> Option<Members> {
        let arms = node.arms.as_deref().filter(|arms| !arms.is_empty())?;
        let mut tested = variable_names(node.expr.as_ref()?);
        for arm in arms {
            if let Node::MatchArm(arm) = arm {
                tested.extend(arm.exprs.iter().flatten().flat_map(variable_names));
            }
        }

        let mut members = Members::default();
        for arm in arms {
            let Node::MatchArm(arm) = arm else {
                return None;
            };
            let value = arm.return_expr.as_ref()?;
            if matches!(value, Node::ExprThrow(_) | Node::ExprExit(_)) {
                continue;
            }
            if boolexpr::is_true(value) {
                members.insert("true".to_string());
                continue;
            }
            if boolexpr::is_false(value) {
                members.insert("false".to_string());
                continue;
            }
            let arm_members = self.resolve(value)?;
            if is_narrowable(value, &arm_members) && !tested.is_disjoint(&variable_names(value)) {
                return None;
            }
            members.extend(arm_members);
        }
        if members.len() == 0 {
            return Some(Members::from(["never".to_string()]));
        }
        Some(members.join_bool())
    }

    /// The single class, fully qualified, an expression's object is an instance
    /// of: a class typed parameter, a bound `$this`, `new` of a named class, or a
    /// call typed as one class.
    fn object_class(&self, expr: &Node<'_>) -> Option<String> {
        match expr {
            Node::ExprBrackets(node) => self.object_class(node.expr.as_ref()?),
            Node::ExprVariable(variable) => {
                let name = identifier_name(variable.name.as_ref())?;
                if name == "$this" {
                    return self.this_class.clone();
                }
                self.object_parameters
                    .get(name)
                    .filter(|type_name| !type_name.starts_with('?'))
                    .cloned()
            }
            Node::ExprNew(node) => class_name(node.class.as_ref()?),
            Node::ExprMethodCall(_) | Node::ExprStaticCall(_) | Node::ExprPropertyFetch(_) => {
                let members = self.resolve(expr)?;
                let [member] = members.iter().collect::<Vec<_>>()[..] else {
                    return None;
                };
                member.starts_with('\\').then(|| member.clone())
            }
            _ => None,
        }
    }

    /// Types `$object->method()` from the return type the object's class
    /// declares for the method.
    fn method_call_type(&self, call: &ExprMethodCall<'_>) -> Option<Members> {
        if is_first_class_callable(call.args.as_deref().unwrap_or_default()) {
            return None;
        }
        let method_name = identifier_name(call.method.as_ref())?;
        let object = call.var.as_ref()?;
        let class = self.object_class(object)?;
        if let Some(type_name) = nativefunction::method_return_type(&class, method_name) {
            return Some(Members::from([type_name.to_string()]));
        }
        let method = self.collector?.declared_method(&class, method_name)?;
        // a `static` return on `$this` stays `static`, as PHPStan types it
        if method.return_type.text.eq_ignore_ascii_case("static") && is_this(object) {
            return self.static_allowed.then(|| Members::from(["static".to_string()]));
        }
        self.declared_return_type(method, &class, method_name)
    }

    /// Types `$object->property` from the native type the object's class
    /// declares for the property.
    fn property_fetch_type(&self, fetch: &ExprPropertyFetch<'_>) -> Option<Members> {
        let property_name = identifier_name(fetch.prop.as_ref())?;
        let class = self.object_class(fetch.var.as_ref()?)?;
        // the properties native enum interfaces declare
        match (class.to_lowercase().as_str(), property_name) {
            ("\\backedenum", "value") => return Some(Members::from(["int".to_string(), "string".to_string()])),
            ("\\backedenum" | "\\unitenum", "name") => return Some(Members::from(["string".to_string()])),
            _ => {}
        }
        let collector = self.collector?;
        let declared_type = match collector.property_type(&class, property_name, false) {
            Some(declared_type) => declared_type,
            None if self.interface_properties => collector.interface_property_type(&class, property_name)?,
            None => return None,
        };
        declared_members(&declared_type.source)
    }

    /// Types `Foo::method()`, and `self::method()` or `static::method()` inside
    /// a class, from the return type the class declares for the static method.
    fn static_call_type(&self, call: &ExprStaticCall<'_>) -> Option<Members> {
        if is_first_class_callable(call.args.as_deref().unwrap_or_default()) {
            return None;
        }
        let class_node = call.class.as_ref()?;
        let class = match class_node {
            Node::Name(_) | Node::NameFullyQualified(_) => match class_name(class_node) {
                Some(class) => class,
                None => {
                    let keyword = type_text(class_node)?.to_lowercase();
                    if keyword != "self" && keyword != "static" {
                        return None;
                    }
                    self.class.clone()?
                }
            },
            Node::Identifier(identifier) if text(identifier.value).eq_ignore_ascii_case("static") => {
                self.class.clone()?
            }
            _ => return None,
        };
        let method_name = identifier_name(call.call.as_ref())?;
        let method = self.collector?.declared_method(&class, method_name)?;
        if !method.is_static {
            return None;
        }
        // an inherited `static` return on `Foo::method()` names `Foo`
        if method.return_type.text.eq_ignore_ascii_case("static")
            && !method.returns_template
            && class_name(class_node).is_some()
        {
            return Some(Members::from([class]));
        }
        self.declared_return_type(method, &class, method_name)
    }

    /// The members of a method's native return type; `self` and `static` name
    /// the called class when that class declares the method itself.
    fn declared_return_type(&self, method: &Method, class: &str, method_name: &str) -> Option<Members> {
        let collector = self.collector?;
        // PHPStan resolves a template `@return`, generics are not resolved here
        if method.returns_template {
            return None;
        }
        if method.returns_self || method.return_type.text.eq_ignore_ascii_case("static") {
            if collector
                .parent_method(class, method_name)
                .is_some_and(|inherited| std::ptr::eq(inherited, method))
            {
                return None;
            }
            return Some(Members::from([class.to_string()]));
        }
        // PHPStan skips a native `mixed` its generic `@return` resolves to null
        if method.return_type.text.eq_ignore_ascii_case("mixed")
            && !method.doc_return_type.is_empty()
            && !method.doc_return_type.eq_ignore_ascii_case("mixed")
        {
            return None;
        }
        declared_members(&method.return_type.source)
    }

    /// The members of an expression typed `int`, `float` or both.
    fn numeric(&self, expr: &Node<'_>) -> Option<Members> {
        if self.is_mixed(expr) {
            return Some(Members::from(["int".to_string(), "float".to_string()]));
        }
        let members = self.resolve(expr)?;
        members
            .iter()
            .all(|member| member == "int" || member == "float")
            .then_some(members)
    }

    /// Types `+`, `-` and `*` as PHPStan does: `int` over two integers, `float` when a side is a float, else
    /// `int|float`. `null` and the booleans count as integers, a mixed side, an untyped parameter or what it
    /// holds, as a number of any kind. `+` over two arrays is their union, over two mixed sides `float|int|array`.
    fn arithmetic<'n>(&self, left_node: &Node<'n>, right_node: &Node<'n>, plus: bool) -> Option<Members> {
        let (left_mixed, right_mixed) = (self.is_mixed(left_node), self.is_mixed(right_node));
        if left_mixed && right_mixed {
            return Some(if plus {
                Members::from(["float".to_string(), "int".to_string(), "array".to_string()])
            } else {
                Members::from(["int".to_string(), "float".to_string()])
            });
        }
        let operand = |node: &Node<'_>, mixed: bool| -> Option<(bool, bool)> {
            if mixed {
                return Some((true, true));
            }
            let members = self.resolve(node)?;
            let mut kinds = (false, false);
            for member in members.iter() {
                match member.as_str() {
                    "int" | "bool" | "true" | "false" | "null" => kinds.0 = true,
                    "float" => kinds.1 = true,
                    _ => return None,
                }
            }
            Some(kinds)
        };
        if plus && (left_mixed || right_mixed) {
            let other = if left_mixed { right_node } else { left_node };
            if self
                .resolve(other)
                .is_some_and(|members| members.len() == 1 && members.contains("array"))
            {
                return Some(Members::from(["array".to_string()]));
            }
        }
        let (left_int, left_float) = operand(left_node, left_mixed)?;
        let (right_int, right_float) = operand(right_node, right_mixed)?;
        let mut members = Members::default();
        if left_int && right_int {
            members.insert("int".to_string());
        }
        if left_float || right_float {
            members.insert("float".to_string());
        }
        (members.len() > 0).then_some(members)
    }

    /// Whether PHPStan reads the expression as mixed: an untyped parameter, a call of it, or a property, item or
    /// method call read from it.
    fn is_mixed(&self, expr: &Node<'_>) -> bool {
        match expr {
            Node::ExprBrackets(node) => node.expr.as_ref().is_some_and(|expr| self.is_mixed(expr)),
            Node::ExprVariable(_) => self.is_untyped_parameter(expr),
            Node::ExprMethodCall(node) => node.var.as_ref().is_some_and(|var| self.is_mixed(var)),
            Node::ExprNullsafeMethodCall(node) => node.var.as_ref().is_some_and(|var| self.is_mixed(var)),
            Node::ExprPropertyFetch(node) => node.var.as_ref().is_some_and(|var| self.is_mixed(var)),
            Node::ExprNullsafePropertyFetch(node) => node.var.as_ref().is_some_and(|var| self.is_mixed(var)),
            Node::ExprArrayDimFetch(node) => node.var.as_ref().is_some_and(|var| self.is_mixed(var)),
            Node::ExprFunctionCall(node) => node.function.as_ref().is_some_and(|function| self.is_mixed(function)),
            _ => false,
        }
    }

    fn is_untyped_parameter(&self, expr: &Node<'_>) -> bool {
        let Node::ExprVariable(variable) = expr else {
            return false;
        };
        identifier_name(variable.name.as_ref()).is_some_and(|name| self.untyped_parameters.contains(name))
    }

    /// Types the native calls whose PHP 8.0+ signature PHPStan reads, or
    /// narrows by an argument: `array_sum()`, `simplexml_import_dom()` and
    /// `preg_replace()` on a string one. `str_replace()` on an untyped subject is
    /// skipped: PHPStan often knows the subject from the callable context, e.g. `array_map()` items.
    fn native_call_type(&self, call: &ExprFunctionCall<'_>) -> Option<Members> {
        if !self.static_allowed || is_first_class_callable(call.args.as_deref().unwrap_or_default()) {
            return None;
        }
        let part = funccall::single_name_part(call.function.as_ref())?;
        let members = |types: &[&str]| {
            let mut members = Members::default();
            for type_name in types {
                members.insert((*type_name).to_string());
            }
            Some(members)
        };
        match text(part.value).to_ascii_lowercase().as_str() {
            "array_sum" => members(&["int", "float"]),
            "get_class" => members(self.get_class_type(call)?),
            "simplexml_import_dom" => members(&["\\SimpleXMLElement", "null"]),
            "preg_replace"
                if self
                    .resolve(subject(call, 2)?)
                    .is_some_and(|subject| subject.len() == 1 && subject.contains("string")) =>
            {
                members(&["string", "null"])
            }
            _ => None,
        }
    }

    /// Types `get_class()` as PHPStan does: `string` of an object, `string|false` of a value that may be anything -
    /// an untyped parameter or a native call returning `mixed`.
    fn get_class_type(&self, call: &ExprFunctionCall<'_>) -> Option<&'static [&'static str]> {
        let [Node::Argument(argument)] = call.args.as_deref()? else {
            return None;
        };
        if argument.name.is_some() || argument.variadic_tkn.is_some() || argument.placeholder_tkn.is_some() {
            return None;
        }
        let object = argument.expr.as_ref()?;
        if self.is_untyped_parameter(object) || nativefunction::call_return_type(object) == Some("mixed") {
            return Some(&["string", "false"]);
        }
        let Node::ExprVariable(variable) = object else {
            return None;
        };
        let class = self.object_parameters.get(identifier_name(variable.name.as_ref())?)?;
        (!class.starts_with('?')).then_some(&["string"])
    }

    /// Types a call to a function of the project by the return type it declares, as PHP resolves its name.
    fn project_function_type(&self, call: &ExprFunctionCall<'_>) -> Option<Members> {
        if is_first_class_callable(call.args.as_deref().unwrap_or_default()) {
            return None;
        }
        let collector = self.collector?;
        let declared = collector.called_function(call.function.as_ref()?)?;
        if declared.by_reference_return {
            return None;
        }
        declared_members(&collector.absorb_subtypes(&declared.return_type.source))
    }

    /// Types `$value ?: throw ...` as the value without its falsy `false` and `null`: `string|false` is `string`.
    fn truthy_or_throw(&self, condition: &Node<'_>, otherwise: &Node<'_>) -> Option<Members> {
        if !matches!(otherwise, Node::ExprThrow(_)) {
            return None;
        }
        let mut members = self.resolve(condition)?;
        members.remove("false");
        members.remove("null");
        let kept = members.len() > 0
            && members
                .iter()
                .all(|member| !matches!(member.as_str(), "bool" | "true" | "mixed" | "never" | "void"));
        kept.then_some(members)
    }

    /// Whether a call is `str_replace()` or `str_ireplace()` on a string subject,
    /// which PHPStan narrows from `array|string` to `string`.
    fn replaces_in_string(&self, call: &ExprFunctionCall<'_>) -> bool {
        let Some(part) = funccall::single_name_part(call.function.as_ref()) else {
            return false;
        };
        let name = text(part.value).to_ascii_lowercase();
        if name != "str_replace" && name != "str_ireplace" {
            return false;
        }
        subject(call, 2)
            .and_then(|expr| self.resolve(expr))
            .is_some_and(|members| members.len() == 1 && members.contains("string"))
    }

    /// The resolver for the branch a check of an untyped parameter selects:
    /// `is_string($value)` makes it a string, `$value instanceof Foo` a Foo.
    fn narrowed(&self, condition: &Node<'_>) -> Option<Self> {
        let untyped = |expr: Option<&Node<'_>>| match expr {
            Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref())
                .filter(|name| self.untyped_parameters.contains(*name))
                .map(str::to_string),
            _ => None,
        };
        let mut narrowed = self.clone();
        match condition {
            Node::ExprFunctionCall(call) => {
                let checked = match text(funccall::single_name_part(call.function.as_ref())?.value)
                    .to_ascii_lowercase()
                    .as_str()
                {
                    "is_string" => "string",
                    "is_int" | "is_integer" | "is_long" => "int",
                    "is_float" | "is_double" => "float",
                    "is_bool" => "bool",
                    "is_array" => "array",
                    _ => return None,
                };
                let [Node::Argument(argument)] = call.args.as_deref()? else {
                    return None;
                };
                let name = untyped(argument.expr.as_ref())?;
                narrowed.parameter_types.insert(name, checked.to_string());
            }
            Node::ExprInstanceOf(check) => {
                let name = untyped(check.expr.as_ref())?;
                narrowed
                    .object_parameters
                    .insert(name, class_name(check.class.as_ref()?)?);
            }
            _ => return None,
        }
        Some(narrowed)
    }

    fn parameter_type(&self, expr: Option<&Node<'_>>) -> Option<&str> {
        let Some(Node::ExprVariable(variable)) = expr else {
            return None;
        };
        let name = identifier_name(variable.name.as_ref())?;
        self.parameter_types.get(name).map(String::as_str)
    }

    /// Resolves `new Foo()` to `Foo`, `new \Foo\Bar()` to `\Foo\Bar`, an
    /// anonymous class to `object`, and - inside a class-like - `new self`,
    /// `new parent` and `new static` to that keyword.
    fn classify_new(&self, node: &ExprNew<'_>) -> Option<String> {
        match node.class.as_ref()? {
            Node::StmtClass(_) => Some("object".to_string()),
            class @ Node::NameFullyQualified(_) => type_text(class),
            // `new static` parses as an identifier
            Node::Identifier(class) => {
                (self.relative_allowed && self.static_allowed && text(class.value).eq_ignore_ascii_case("static"))
                    .then(|| "static".to_string())
            }
            class @ Node::Name(_) => {
                if let Some(class_name) = class_name(class) {
                    return Some(class_name);
                }
                let type_name = type_text(class)?;
                if !self.relative_allowed {
                    return None;
                }
                let lowered = type_name.to_lowercase();
                matches!(lowered.as_str(), "self" | "parent").then_some(lowered)
            }
            _ => None,
        }
    }
}

/// The types an expression may evaluate to, "null" among them when it may be
/// null, in the order PHPStan joins them: declared members in their source
/// order, the branches of a ternary or coalesce left to right. Rector prints a
/// native union in this order, with null last.
#[derive(Debug, Default, Clone)]
pub(crate) struct Members(Vec<String>);

impl Members {
    pub(crate) fn insert(&mut self, member: String) {
        if !self.0.contains(&member) {
            self.0.push(member);
        }
    }

    pub(crate) fn extend(&mut self, members: Members) {
        for member in members.0 {
            self.insert(member);
        }
    }

    /// Merges `true` and `false`, or either beside `bool`, into `bool`.
    fn join_bool(self) -> Self {
        let is_boolean = |member: &str| matches!(member, "bool" | "true" | "false");
        if self.iter().filter(|member| is_boolean(member)).count() < 2 {
            return self;
        }
        let mut joined = Members::default();
        for member in self.0 {
            joined.insert(if is_boolean(&member) {
                "bool".to_string()
            } else {
                member
            });
        }
        joined
    }

    fn remove(&mut self, member: &str) {
        self.0.retain(|known| known != member);
    }

    pub(crate) fn contains(&self, member: &str) -> bool {
        self.0.iter().any(|known| known == member)
    }

    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    pub(crate) fn iter(&self) -> std::slice::Iter<'_, String> {
        self.0.iter()
    }
}

impl<const N: usize> From<[String; N]> for Members {
    fn from(members: [String; N]) -> Self {
        let mut ordered = Members::default();
        for member in members {
            ordered.insert(member);
        }
        ordered
    }
}

/// Joins the member types into a declaration: `T`, `?T`, or a union in their
/// order with null last. A union of several non-null types needs PHP 8.0+. A
/// class-relative keyword is only rendered on its own, and `object` beside a
/// class name is a redundant union PHP rejects. `never`, and `null`,
/// `false` or `true` (8.2+) stand only on their own. `mixed` tells nothing new,
/// so it gives no declaration, as in Rector.
pub(crate) fn render(members: &Members, php: Php) -> Option<String> {
    let members = &bool_literals(members, php);
    if members.contains("mixed") || members.contains("never") || members.contains("void") {
        let [member] = members.iter().collect::<Vec<_>>()[..] else {
            return None;
        };
        return match member.as_str() {
            "never" if php.never => Some(member.clone()),
            _ => None,
        };
    }
    if members.len() == 1
        && let Some(member) = members.iter().next()
        && matches!(member.as_str(), "null" | "false" | "true")
    {
        return php.php82.then(|| member.clone());
    }
    if members.contains("true") && !php.php82 {
        return None;
    }
    let union_allowed = php.php80;
    let nullable = members.contains("null");
    let mut names = Vec::new();
    let (mut has_object, mut has_class, mut has_relative) = (false, false, false);
    for member in members.iter() {
        match member.to_lowercase().as_str() {
            "null" => continue,
            "object" => has_object = true,
            "self" | "parent" | "static" => has_relative = true,
            "string" | "int" | "float" | "bool" | "array" | "false" | "true" | "iterable" | "callable" => {}
            _ => has_class = true,
        }
        names.push(member.clone());
    }

    // intersections are of PHP 8.1, one beside other members a disjunctive normal form type of 8.2
    let has_intersection = names.iter().any(|name| name.contains('&'));
    if has_intersection && !php.never {
        return None;
    }
    if has_intersection && (nullable || names.len() > 1) {
        if !php.php82 || has_relative || has_object {
            return None;
        }
        for name in &mut names {
            if name.contains('&') {
                *name = format!("({name})");
            }
        }
        if nullable {
            names.push("null".to_string());
        }
        return Some(names.join("|"));
    }
    match names.len() {
        0 => return None,
        1 if !nullable => return names.pop(),
        1 => return Some(format!("?{}", names[0])),
        _ if !union_allowed || has_relative || (has_object && has_class) => return None,
        _ => {}
    }
    if !union_allowed {
        return None;
    }
    if nullable {
        names.push("null".to_string());
    }
    Some(names.join("|"))
}

/// The members with `true` and `false` as PHP declares them: beside each other or `bool` they are `bool`. Before PHP
/// 8.2 `true` is `bool`, and so is `false` with nothing but null beside it.
fn bool_literals(members: &Members, php: Php) -> Members {
    let members = members.clone().join_bool();
    if php.php82 {
        return members;
    }
    let false_alone = members.iter().all(|member| member == "false" || member == "null");
    let mut folded = Members::default();
    for member in members.iter() {
        folded.insert(match member.as_str() {
            "true" => "bool".to_string(),
            "false" if false_alone => "bool".to_string(),
            _ => member.clone(),
        });
    }
    folded
}

/// Splits a declared return type, written with class names fully qualified,
/// into its members; none for an intersection, `void`, a class-relative name or
/// an empty source.
pub(crate) fn declared_members(source: &str) -> Option<Members> {
    if source.is_empty() || source.contains(['&', '(']) {
        return None;
    }
    let (source, nullable) = match source.strip_prefix('?') {
        Some(rest) => (rest, true),
        None => (source, false),
    };
    let mut members = Members::default();
    for member in source.split('|') {
        let lowered = member.to_lowercase();
        let never_alone = lowered == "never" && !nullable && !source.contains('|');
        if BUILTIN_TYPES.contains(&lowered.as_str()) || never_alone {
            members.insert(lowered);
        } else if member.starts_with('\\') {
            members.insert(member.to_string());
        } else {
            return None;
        }
    }
    if nullable {
        members.insert("null".to_string());
    }
    Some(members)
}

/// The expression a call passes at a position, unnamed and not unpacked.
pub(crate) fn subject<'t, 'a>(call: &'t ExprFunctionCall<'a>, position: usize) -> Option<&'t Node<'a>> {
    let Some(Node::Argument(argument)) = call.args.as_deref().unwrap_or_default().get(position) else {
        return None;
    };
    if argument.name.is_some() || argument.variadic_tkn.is_some() || argument.placeholder_tkn.is_some() {
        return None;
    }
    argument.expr.as_ref()
}

/// The names of the variables an expression reads.
fn variable_names<'a>(expr: &Node<'a>) -> HashSet<&'a str> {
    let mut names = HashSet::new();
    inspect(expr, &mut |node| {
        if let Node::ExprVariable(variable) = node {
            names.extend(identifier_name(variable.name.as_ref()));
        }
        true
    });
    names
}

/// Whether a condition can leave the expression fewer types: PHPStan narrows
/// a union, a `bool` and an object, not `new` or a plain scalar.
fn is_narrowable(expr: &Node<'_>, members: &Members) -> bool {
    !matches!(expr, Node::ExprNew(_))
        && (members.len() > 1
            || members
                .iter()
                .any(|member| !matches!(member.as_str(), "int" | "float" | "string" | "array" | "null")))
}

/// A class type, `?` prefixed when nullable, as members.
fn nullable_members(type_name: &str) -> Members {
    match type_name.strip_prefix('?') {
        Some(class) => Members::from([class.to_string(), "null".to_string()]),
        None => Members::from([type_name.to_string()]),
    }
}

/// Whether a branch of the ternary calls `json_encode()` throwing on error: Rector reads it there by its native
/// `string|false`, too wide for what it returns, and declares no type.
pub(crate) fn is_json_encode_throwing_branch(ternary: &ExprTernary<'_>) -> bool {
    fn unwrapped<'t, 'a>(expr: &'t Node<'a>) -> &'t Node<'a> {
        match expr {
            Node::ExprBrackets(node) => node.expr.as_ref().map_or(expr, unwrapped),
            _ => expr,
        }
    }
    [&ternary.if_true, &ternary.if_false]
        .into_iter()
        .flatten()
        .any(|branch| nativefunction::is_json_encode_throwing(unwrapped(branch)))
}

/// Types a call to a native function by the return type PHPStan knows for it.
pub(crate) fn function_call_type(expr: &Node<'_>) -> Option<Members> {
    if boolexpr::is_bool(expr) {
        return Some(Members::from(["bool".to_string()]));
    }
    if nativefunction::is_json_encode_throwing(expr) {
        return Some(Members::from(["string".to_string()]));
    }
    if let Some(type_name) = nativefunction::return_type(expr) {
        return Some(Members::from([type_name.to_string()]));
    }
    let Node::ExprFunctionCall(call) = expr else {
        return None;
    };
    let part = funccall::single_name_part(call.function.as_ref())?;
    // PHPStan narrows abs() by its argument
    if text(part.value).eq_ignore_ascii_case("abs") {
        return None;
    }
    // the table holds the union in the order Rector prints it
    if let Some(type_name) = nativefunction::union_return_type(expr) {
        let mut members = Members::default();
        for member in type_name.split('|') {
            members.insert(member.to_string());
        }
        return Some(members);
    }
    if let Some(type_name) = nativefunction::call_return_type(expr)
        && !text(part.value).eq_ignore_ascii_case("json_decode")
    {
        let (nullable, type_name) = match type_name.strip_prefix('?') {
            Some(type_name) => (true, type_name),
            None => (false, type_name),
        };
        let mut members = Members::default();
        for member in type_name.split('|') {
            members.insert(member.to_string());
        }
        if nullable {
            members.insert("null".to_string());
        }
        return Some(members);
    }
    if !text(part.value).eq_ignore_ascii_case("json_decode")
        || is_first_class_callable(call.args.as_deref().unwrap_or_default())
    {
        return None;
    }
    // PHPStan types json_decode() of a constant string by the value it decodes to
    if !matches!(subject(call, 0), Some(Node::ScalarString(_))) {
        return Some(Members::from(["mixed".to_string()]));
    }
    decodes_to_object(call).then(|| Members::from(["\\stdClass".to_string()]))
}

/// Whether a `json_decode()` call has one argument, a constant string holding a
/// JSON object, which decodes to a `stdClass`.
fn decodes_to_object(call: &ExprFunctionCall<'_>) -> bool {
    let [Node::Argument(argument)] = call.args.as_deref().unwrap_or_default() else {
        return false;
    };
    if argument.name.is_some() || argument.variadic_tkn.is_some() {
        return false;
    }
    argument
        .expr
        .as_ref()
        .and_then(funccall::plain_string)
        .and_then(|json| serde_json::from_str::<serde_json::Value>(json).ok())
        .is_some_and(|value| value.is_object())
}

/// Each parameter, named with its `$`, declared with a plain or nullable scalar
/// or array type, lowercased. By-reference, variadic, implicitly nullable and
/// written parameters are left out.
pub(crate) fn parameter_types(params: &[Node<'_>], written: &dyn Fn(&str) -> bool) -> HashMap<String, String> {
    let mut types = HashMap::new();
    for parameter in params {
        let Node::Parameter(parameter) = parameter else {
            continue;
        };
        if parameter.ampersand_tkn.is_some() || parameter.variadic_tkn.is_some() {
            continue;
        }
        let Some(type_name) = parameter.r#type.as_ref().and_then(type_text) else {
            continue;
        };
        let type_name = type_name.to_lowercase();
        if !matches!(
            type_name.strip_prefix('?').unwrap_or(&type_name),
            "int" | "float" | "string" | "bool" | "array"
        ) {
            continue;
        }
        if let Some(Node::ExprConstFetch(default_value)) = &parameter.default_value
            && is_null(default_value)
            && !type_name.starts_with('?')
        {
            continue;
        }
        let Some(Node::ExprVariable(variable)) = &parameter.var else {
            continue;
        };
        let Some(name) = identifier_name(variable.name.as_ref()) else {
            continue;
        };
        if written(name) {
            continue;
        }
        types.insert(name.to_string(), type_name);
    }
    types
}

/// Each untyped by-value, not variadic parameter, named with its `$`, the body
/// never writes.
pub(crate) fn untyped_parameters(params: &[Node<'_>], written: &dyn Fn(&str) -> bool) -> HashSet<String> {
    let mut names = HashSet::new();
    for parameter in params {
        let Node::Parameter(parameter) = parameter else {
            continue;
        };
        if parameter.r#type.is_some() || parameter.ampersand_tkn.is_some() || parameter.variadic_tkn.is_some() {
            continue;
        }
        let Some(Node::ExprVariable(variable)) = &parameter.var else {
            continue;
        };
        if let Some(name) = identifier_name(variable.name.as_ref())
            && !written(name)
        {
            names.insert(name.to_string());
        }
    }
    names
}

/// Each parameter, named with its `$`, declared with a plain or nullable class
/// type, to that class fully qualified, `?` prefixed when nullable. By-reference,
/// variadic, implicitly nullable and written parameters are left out.
pub(crate) fn object_parameter_types(params: &[Node<'_>], written: &dyn Fn(&str) -> bool) -> HashMap<String, String> {
    let mut types = HashMap::new();
    for parameter in params {
        let Node::Parameter(parameter) = parameter else {
            continue;
        };
        if parameter.ampersand_tkn.is_some() || parameter.variadic_tkn.is_some() {
            continue;
        }
        let type_name = match parameter.r#type.as_ref() {
            Some(Node::Nullable(nullable)) => match nullable.expr.as_ref().and_then(class_name) {
                Some(class) => format!("?{class}"),
                None => continue,
            },
            Some(type_node) => match class_name(type_node) {
                Some(class) => class,
                None => continue,
            },
            None => continue,
        };
        if parameter.default_value.is_some() && !type_name.starts_with('?') {
            continue;
        }
        let Some(Node::ExprVariable(variable)) = &parameter.var else {
            continue;
        };
        let Some(name) = identifier_name(variable.name.as_ref()) else {
            continue;
        };
        if written(name) {
            continue;
        }
        types.insert(name.to_string(), type_name);
    }
    types
}

/// The scope of each arrow function and closure, by address, declared in a named class or
/// enum: the class, and whether `$this` is bound - inside a non-static method
/// and no static closure or arrow function on the way.
pub(crate) fn arrow_function_scopes(root: &Node<'_>) -> HashMap<usize, Scope> {
    let mut scopes = HashMap::new();
    inspect(root, &mut |node| {
        let (attributes, statements) = match node {
            Node::StmtClass(class) => (&class.attributes, class.stmts.as_deref()),
            Node::StmtEnum(declaration) => (&declaration.attributes, declaration.stmts.as_deref()),
            _ => return true,
        };
        let Some(name) = attributes_resolved_name(attributes) else {
            return true;
        };
        let class = format!("\\{}", name.trim_start_matches('\\'));
        for statement in statements.unwrap_or_default() {
            let this_bound = match statement {
                Node::StmtClassMethod(method) => !has_modifier(method, "static"),
                _ => false,
            };
            collect_scopes(statement, &class, this_bound, &mut scopes);
        }
        true
    });
    scopes
}

fn collect_scopes(node: &Node<'_>, class: &str, this_bound: bool, scopes: &mut HashMap<usize, Scope>) {
    inspect(node, &mut |child| match child {
        // a nested class-like or function is a scope of its own
        Node::StmtClass(_)
        | Node::StmtTrait(_)
        | Node::StmtEnum(_)
        | Node::StmtInterface(_)
        | Node::StmtFunction(_) => false,
        Node::ExprClosure(closure) => {
            let bound = this_bound && closure.static_tkn.is_none();
            scopes.insert(
                std::ptr::from_ref::<ExprClosure<'_>>(closure) as usize,
                Scope {
                    class: Some(class.to_string()),
                    this_bound: bound,
                },
            );
            if bound == this_bound {
                return true;
            }
            if let Some(statements) = closure.stmts.as_deref() {
                for statement in statements {
                    collect_scopes(statement, class, false, scopes);
                }
            }
            false
        }
        Node::ExprArrowFunction(arrow_function) => {
            let address = std::ptr::from_ref::<ExprArrowFunction<'_>>(arrow_function) as usize;
            let bound = this_bound && arrow_function.static_tkn.is_none();
            scopes.insert(
                address,
                Scope {
                    class: Some(class.to_string()),
                    this_bound,
                },
            );
            if !bound && let Some(expr) = &arrow_function.expr {
                collect_scopes(expr, class, false, scopes);
                return false;
            }
            true
        }
        _ => true,
    });
}

/// An integer literal, possibly signed or in brackets.
fn is_this(node: &Node<'_>) -> bool {
    matches!(node, Node::ExprVariable(variable) if identifier_name(variable.name.as_ref()) == Some("$this"))
}

fn is_null(node: &ExprConstFetch<'_>) -> bool {
    let Some(Node::Name(name)) = &node.r#const else {
        return false;
    };
    matches!(name.parts.as_deref(), Some([Node::NamePart(part)]) if text(part.value).eq_ignore_ascii_case("null"))
}

/// The variables an arrow function captures from the function, method or
/// closure it is declared in, by name with its `$`: parameters of a plain or
/// nullable scalar, array or class type the body never writes, and locals
/// written only by `new` of a named class, the last such statement before the
/// arrow function's one deciding the class.
#[derive(Default)]
struct Captured {
    scalars: HashMap<String, String>,
    objects: HashMap<String, String>,
}

/// The variables each arrow function, by address, declared directly in a
/// function, method or closure body captures; nested arrow functions are left
/// out.
fn captured_variables(root: &Node<'_>) -> HashMap<usize, Captured> {
    let mut captured = HashMap::new();
    inspect(root, &mut |node| {
        let (params, statements) = match node {
            Node::StmtFunction(function) => (function.params.as_deref(), function.stmts.as_deref()),
            Node::StmtClassMethod(method) => match &method.stmt {
                Some(Node::StmtStmtList(body)) => (method.params.as_deref(), body.stmts.as_deref()),
                _ => return true,
            },
            Node::ExprClosure(closure) => (closure.params.as_deref(), closure.stmts.as_deref()),
            _ => return true,
        };
        let (params, statements) = (params.unwrap_or_default(), statements.unwrap_or_default());
        if statements.iter().any(has_hidden_access) {
            return true;
        }
        let mut variables = Captured::default();
        let mut assigned_at: HashMap<String, Vec<(usize, String)>> = HashMap::new();
        for (index, statement) in statements.iter().enumerate() {
            let scalars = parameter_types(params, &|name| is_written(statement, name));
            let objects = object_parameter_types(params, &|name| is_written(statement, name));
            if index == 0 {
                variables.scalars = scalars;
                variables.objects = objects;
            } else {
                variables.scalars.retain(|name, _| scalars.contains_key(name));
                variables.objects.retain(|name, _| objects.contains_key(name));
            }
            if let Some((name, class)) = new_assignment(statement)
                && !params.iter().any(|parameter| {
                    matches!(parameter, Node::Parameter(parameter)
                    if matches!(&parameter.var, Some(Node::ExprVariable(variable))
                        if identifier_name(variable.name.as_ref()) == Some(name)))
                })
            {
                assigned_at.entry(name.to_string()).or_default().push((index, class));
            }
        }
        // every write must be one of the `new` statements, so the last one before an arrow function holds
        assigned_at.retain(|name, assignments| {
            statements
                .iter()
                .map(|statement| write_count_in(statement, name))
                .sum::<usize>()
                == assignments.len()
        });
        for (index, statement) in statements.iter().enumerate() {
            inspect(statement, &mut |child| match child {
                Node::StmtFunction(_) | Node::ExprClosure(_) | Node::StmtClass(_) => false,
                Node::ExprArrowFunction(arrow_function) => {
                    let mut own = Captured {
                        scalars: variables.scalars.clone(),
                        objects: variables.objects.clone(),
                    };
                    for (name, assignments) in &assigned_at {
                        if let Some((_, class)) = assignments.iter().rev().find(|(assigned, _)| *assigned < index) {
                            own.objects.insert(name.clone(), class.clone());
                        }
                    }
                    captured.insert(
                        std::ptr::from_ref::<ExprArrowFunction<'_>>(arrow_function) as usize,
                        own,
                    );
                    false
                }
                _ => true,
            });
        }
        true
    });
    captured
}

/// The variable and the class, fully qualified, of a `$name = new Foo(...);`
/// statement.
fn new_assignment<'a>(statement: &Node<'a>) -> Option<(&'a str, String)> {
    let Node::StmtExpression(statement) = statement else {
        return None;
    };
    let Some(Node::ExprAssign(assign)) = &statement.expr else {
        return None;
    };
    let Some(Node::ExprVariable(variable)) = &assign.var else {
        return None;
    };
    let Some(Node::ExprNew(new)) = &assign.expr else {
        return None;
    };
    Some((
        identifier_name(variable.name.as_ref())?,
        class_name(new.class.as_ref()?)?,
    ))
}

/// The arrow functions, by address, declared inside a class, trait or enum
/// body, where `self`, `parent` and `static` name a class.
fn class_like_arrow_functions(root: &Node<'_>) -> HashSet<usize> {
    let mut arrow_functions = HashSet::new();
    inspect(root, &mut |node| {
        let statements = match node {
            Node::StmtClass(node) => node.stmts.as_deref(),
            Node::StmtTrait(node) => node.stmts.as_deref(),
            Node::StmtEnum(node) => node.stmts.as_deref(),
            _ => return true,
        };
        for statement in statements.unwrap_or_default() {
            inspect(statement, &mut |child| {
                if let Node::ExprArrowFunction(arrow_function) = child {
                    arrow_functions.insert(std::ptr::from_ref::<ExprArrowFunction<'_>>(arrow_function) as usize);
                }
                true
            });
        }
        true
    });
    arrow_functions
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::version::Version;

    use super::AddArrowFunctionReturnType;
    use rustor_base::classsignature::Collector;
    use rustor_base::testing::{assert_rule, with_root};

    const DECLARATIONS: &str = r#"
namespace App;

class Item
{
    public ?Item $parent = null;
    public function name(): string { return ''; }
    public function child(): Item { return $this; }
    public function maybe(): ?Item { return null; }
    public function with(): static { return $this; }
    public function nothing(): void {}
    /** @return T */
    public function generic(): mixed { return null; }
    public function anything(): mixed { return null; }
    public function findOrCreate(): Item|array { return []; }
    public function pathOrFalse(): string|false|null { return null; }
    public static function create(): self { return new self(); }
    public static function count(): int { return 0; }
}

abstract class Recipient
{
    public static function load(): static { return new static(); }
}

class KeyRecipient extends Recipient
{
}

/**
 * @template-covariant TParent of NodeParentInterface|null = null
 */
class NodeDefinition
{
    /** @return TParent */
    public function end(): ?NodeParentInterface { return null; }
}

interface NodeParentInterface
{
}

class NodeBuilder implements NodeParentInterface
{
    /** @return NodeDefinition<$this> */
    public function arrayNode(string $name): NodeDefinition { return new NodeDefinition(); }
}
"#;

    fn check_on(php_version: Option<Version>, body: &str, expected: &str) {
        let source = |body: &str| {
            format!(
                "<?php{DECLARATIONS}\nclass Report\n{{\n    public function run(): void\n    {{\n        {body};\n    }}\n}}"
            )
        };
        let mut collector = Collector::new();
        with_root(&source(body), |_, root| collector.collect(root));
        assert_rule(
            &AddArrowFunctionReturnType::with_collector(php_version, Some(Arc::new(collector))),
            &source(body),
            &source(expected),
        );
    }

    #[test]
    fn types_constants_enum_cases_and_objects_of_unknown_classes() {
        let declarations = "<?php\nnamespace App;\nenum Result: int { case Success = 1; }\nenum Suit { case Hearts; }\nclass Ranges { public const PRIVATE = ['10.0.0.0/8']; const ON = true; const OTHER = self::ON; }";
        let source = |types: [&str; 8]| {
            format!(
                "<?php\nnamespace App;\n\nfinal class Report\n{{\n    public function run(string $class, Suit $suit): array\n    {{\n        $extension = new class {{}};\n        return [\n            fn (){} => Result::Success->value,\n            fn (){} => Suit::Hearts,\n            fn (){} => $suit->name,\n            fn (){} => Ranges::PRIVATE,\n            fn (){} => Ranges::ON,\n            fn (){} => Ranges::OTHER,\n            fn (){} => $extension,\n            fn ($v){} => new $class($v),\n        ];\n    }}\n}}",
                types[0], types[1], types[2], types[3], types[4], types[5], types[6], types[7]
            )
        };
        let before = source([""; 8]);
        let mut collector = Collector::new();
        for file in [declarations, before.as_str()] {
            with_root(file, |_, root| collector.collect(root));
        }
        assert_rule(
            &AddArrowFunctionReturnType::with_collector(Some(Version::new(8, 4)), Some(Arc::new(collector))),
            &before,
            &source([
                ": int",
                ": \\App\\Suit",
                ": string",
                ": array",
                ": true",
                ": true",
                ": object",
                ": object",
            ]),
        );
    }

    #[test]
    fn types_project_function_calls_string_list_items_and_throwing_fallbacks() {
        let helpers = "<?php\nif (! function_exists('helper')) {\n    function helper($path = ''): string { return $path; }\n}\nfunction nothing(): void {}";
        let classes = "<?php\nnamespace App;\nclass Base {}\nclass Child extends Base {}\nfunction own(): Child|Base { return new Child(); }";
        let source = |types: [&str; 8]| {
            format!(
                "<?php\nnamespace App;\n\nfinal class Report\n{{\n    public function run($stream, $s): array\n    {{\n        return [\n            fn (){} => helper('x'),\n            fn (){} => own(),\n            fn (){} => explode('.', $s, 2)[0],\n            fn (){} => stream_get_contents($stream) ?: throw new \\Exception(),\n            fn (){} => base64_decode($s, true) ?: throw new \\Exception(),\n            fn (){} => $s ?: throw new \\Exception(),\n            fn (){} => nothing(),\n            fn (){} => missing(),\n        ];\n    }}\n}}",
                types[0], types[1], types[2], types[3], types[4], types[5], types[6], types[7]
            )
        };
        let before = source([""; 8]);
        let mut collector = Collector::new();
        for file in [helpers, classes, before.as_str()] {
            with_root(file, |_, root| collector.collect(root));
        }
        assert_rule(
            &AddArrowFunctionReturnType::with_collector(Some(Version::new(8, 3)), Some(Arc::new(collector))),
            &before,
            &source([
                ": string",
                ": \\App\\Base",
                ": string",
                ": string",
                ": string",
                "",
                "",
                "",
            ]),
        );
    }

    #[test]
    fn types_calls_by_the_declared_return_type() {
        let cases = [
            // method on a typed parameter
            (
                "fn (Item $item) => $item->name()",
                "fn (Item $item): string => $item->name()",
            ),
            // chained call
            (
                "fn (Item $item) => $item->child()->name()",
                "fn (Item $item): string => $item->child()->name()",
            ),
            // version_compare() by its argument count
            (
                "static fn (Item $a, Item $b) => version_compare((string) $a->name(), (string) $b->name())",
                "static fn (Item $a, Item $b): int => version_compare((string) $a->name(), (string) $b->name())",
            ),
            (
                "fn (Item $a) => version_compare($a->name(), '1.0', '>=')",
                "fn (Item $a): bool => version_compare($a->name(), '1.0', '>=')",
            ),
            // nullable return
            (
                "fn (Item $item) => $item->maybe()",
                "fn (Item $item): ?\\App\\Item => $item->maybe()",
            ),
            // a union a method declares, through a nullsafe call
            (
                "fn (Item $item) => $item->maybe()?->maybe()",
                "fn (Item $item): ?\\App\\Item => $item->maybe()?->maybe()",
            ),
            // static return on another object names its class
            (
                "fn (Item $item) => $item->with()",
                "fn (Item $item): \\App\\Item => $item->with()",
            ),
            // native enum interface property
            (
                "fn (\\BackedEnum $case) => $case->value",
                "fn (\\BackedEnum $case): int|string => $case->value",
            ),
            (
                "fn (\\UnitEnum $case) => $case->name",
                "fn (\\UnitEnum $case): string => $case->name",
            ),
            (
                "fn (\\UnitEnum $case) => $case->value",
                "fn (\\UnitEnum $case) => $case->value",
            ),
            // typed property
            (
                "fn (Item $item) => $item->parent",
                "fn (Item $item): ?\\App\\Item => $item->parent",
            ),
            // method on new
            ("fn () => (new Item())->name()", "fn (): string => (new Item())->name()"),
            // method on a parameter narrowed by instanceof
            (
                "fn ($value) => $value instanceof Item ? $value->name() : rawurlencode((string) $value)",
                "fn ($value): string => $value instanceof Item ? $value->name() : rawurlencode((string) $value)",
            ),
            // static method
            ("fn () => Item::count()", "fn (): int => Item::count()"),
            ("fn () => Item::create()", "fn (): \\App\\Item => Item::create()"),
            // a `static` return inherited from the parent names the called class
            (
                "fn () => KeyRecipient::load()",
                "fn (): \\App\\KeyRecipient => KeyRecipient::load()",
            ),
            // native mixed tells nothing new
            (
                "fn (Item $item) => $item->anything()",
                "fn (Item $item) => $item->anything()",
            ),
            // a declared union keeps its order, null last
            (
                "fn (Item $item) => $item->findOrCreate()",
                "fn (Item $item): \\App\\Item|array => $item->findOrCreate()",
            ),
            (
                "fn (Item $item) => $item->pathOrFalse()",
                "fn (Item $item): string|false|null => $item->pathOrFalse()",
            ),
            // generic mixed may resolve to null
            (
                "fn (Item $item) => $item->generic()",
                "fn (Item $item) => $item->generic()",
            ),
            // void
            (
                "fn (Item $item) => $item->nothing()",
                "fn (Item $item) => $item->nothing()",
            ),
            // unknown method
            (
                "fn (Item $item) => $item->missing()",
                "fn (Item $item) => $item->missing()",
            ),
            // first-class callable
            (
                "fn (Item $item) => $item->name(...)",
                "fn (Item $item): \\Closure => $item->name(...)",
            ),
            // nullable parameter
            (
                "fn (?Item $item) => $item->name()",
                "fn (?Item $item): string => $item->name()",
            ),
            // written parameter
            (
                "fn (Item $item) => ($item = new Item())->name()",
                "fn (Item $item): string => ($item = new Item())->name()",
            ),
            // native functions
            (
                "fn ($value) => \\sprintf('%s', $value)",
                "fn ($value): string => \\sprintf('%s', $value)",
            ),
            (
                "fn ($value) => \\in_array($value, [])",
                "fn ($value): bool => \\in_array($value, [])",
            ),
            (
                "fn ($values) => array_any($values, 'is_int')",
                "fn ($values): bool => array_any($values, 'is_int')",
            ),
            // pathinfo() with a flag returns one part of the path
            (
                "fn (string $p) => pathinfo($p, PATHINFO_FILENAME)",
                "fn (string $p): string => pathinfo($p, PATHINFO_FILENAME)",
            ),
            (
                "fn ($value) => json_decode($value)",
                "fn ($value) => json_decode($value)",
            ),
            (
                "fn ($value) => strpos($value, 'a')",
                "fn ($value): int|false => strpos($value, 'a')",
            ),
            (
                "fn (int|string $value) => hash('xxh128', (string) $value)",
                "fn (int|string $value): string => hash('xxh128', (string) $value)",
            ),
            // narrowed by the argument
            ("fn ($value) => abs($value)", "fn ($value) => abs($value)"),
            (
                "fn (string $part) => str_replace('/', '%2f', urldecode($part))",
                "fn (string $part): string => str_replace('/', '%2f', urldecode($part))",
            ),
            // PHPStan reads the string part of the subject
            (
                "fn (?string $part) => str_replace('/', '%2f', $part)",
                "fn (?string $part): string => str_replace('/', '%2f', $part)",
            ),
            (
                "fn (int|string $language) => str_ireplace('-', '_', $language)",
                "fn (int|string $language): string => str_ireplace('-', '_', $language)",
            ),
            // PHPStan reads the subject as mixed
            (
                "fn ($part) => str_ireplace('/', '%2f', $part)",
                "fn ($part): array|string => str_ireplace('/', '%2f', $part)",
            ),
            (
                "fn (int|string $field) => preg_replace('/(\\.\\d+)+$/', '', (string) $field)",
                "fn (int|string $field): ?string => preg_replace('/(\\.\\d+)+$/', '', (string) $field)",
            ),
            (
                "fn ($field) => preg_replace('/a/', '', $field)",
                "fn ($field) => preg_replace('/a/', '', $field)",
            ),
            (
                "fn (...$args) => array_sum($args)",
                "fn (...$args): int|float => array_sum($args)",
            ),
            (
                "fn (array $columns) => array_combine($columns, $columns) + ['row_num' => 1]",
                "fn (array $columns): array => array_combine($columns, $columns) + ['row_num' => 1]",
            ),
            (
                "fn (array $columns, $more) => $columns + $more",
                "fn (array $columns, $more): array => $columns + $more",
            ),
            (
                "fn (\\DOMNode $node) => simplexml_import_dom($node)",
                "fn (\\DOMNode $node): ?\\SimpleXMLElement => simplexml_import_dom($node)",
            ),
            (
                "fn () => json_decode('{\"mock\":true}')",
                "fn (): \\stdClass => json_decode('{\"mock\":true}')",
            ),
            ("fn () => json_decode('[1]')", "fn () => json_decode('[1]')"),
            ("fn ($json) => json_decode($json)", "fn ($json) => json_decode($json)"),
            (
                "fn (array $parts) => str_replace('/', '%2f', $parts)",
                "fn (array $parts) => str_replace('/', '%2f', $parts)",
            ),
            // a template return type PHPStan resolves
            (
                "fn () => (new NodeBuilder())->arrayNode('default_context')->end()",
                "fn () => (new NodeBuilder())->arrayNode('default_context')->end()",
            ),
            (
                "fn () => (new NodeBuilder())->arrayNode('default_context')",
                "fn (): \\App\\NodeDefinition => (new NodeBuilder())->arrayNode('default_context')",
            ),
            // a class name literal
            (
                "fn () => new (Item::class)()",
                "fn (): \\App\\Item => new (Item::class)()",
            ),
            // an item a check narrows
            (
                "fn (\\ArrayAccess $options) => isset($options['data']) && \\is_object($options['data']) ? $options['data']::class : null",
                "fn (\\ArrayAccess $options): ?string => isset($options['data']) && \\is_object($options['data']) ? $options['data']::class : null",
            ),
            // throw
            (
                "fn () => throw new \\Exception()",
                "fn (): never => throw new \\Exception()",
            ),
        ];
        for (body, expected) in cases {
            check_on(
                Some(Version::new(8, 2)),
                &format!("$callback = {body}"),
                &format!("$callback = {expected}"),
            );
        }
    }

    #[test]
    fn types_calls_on_a_local_reassigned_new_in_a_loop() {
        check_on(
            Some(Version::new(8, 2)),
            "$aes = new Item(); for ($i = 0; $i < 2; ++$i) { $f = fn () => $aes->name(); } \
             $aes = new Item(); for ($i = 0; $i < 2; ++$i) { $f = fn () => $aes->name(); } unset($i)",
            "$aes = new Item(); for ($i = 0; $i < 2; ++$i) { $f = fn (): string => $aes->name(); } \
             $aes = new Item(); for ($i = 0; $i < 2; ++$i) { $f = fn (): string => $aes->name(); } unset($i)",
        );
    }

    #[test]
    fn types_an_array_of_any_kind_as_array() {
        check_on(
            Some(Version::new(8, 3)),
            "$items = array_filter([$this->first, $this->second]); $callback = fn () => $items",
            "$items = array_filter([$this->first, $this->second]); $callback = fn (): array => $items",
        );
        check_on(
            Some(Version::new(8, 3)),
            "$callback = fn ($items) => is_array($items) ? $items : iterator_to_array($items)",
            "$callback = fn ($items): array => is_array($items) ? $items : iterator_to_array($items)",
        );
        let unknown = "$items = $this->load(); $callback = fn () => $items";
        check_on(Some(Version::new(8, 3)), unknown, unknown);
    }

    #[test]
    fn types_get_class_by_its_argument_and_a_silenced_call() {
        let source = |types: [&str; 5]| {
            format!(
                "$f = [fn ($job){} => get_class($job), fn ($job){} => get_class(unserialize($job)), \
                 fn (Item $item){} => get_class($item), fn (?Item $item){} => get_class($item), \
                 fn ($stream, $output){} => @fwrite($stream, $output)]",
                types[0], types[1], types[2], types[3], types[4]
            )
        };
        check_on(
            Some(Version::new(8, 2)),
            &source([""; 5]),
            &source([": string|false", ": string|false", ": string", "", ": int|false"]),
        );
    }

    #[test]
    fn types_captured_variables() {
        let source = |body: &str| {
            format!(
                "<?php\nnamespace App;\nclass Report\n{{\n    public function run(bool $set, ?Item $item, int $count, array $data): void\n    {{\n{body}\n    }}\n}}"
            )
        };
        let cases = [
            // a parameter of the method
            ("$f = fn() => $set;", "$f = fn(): bool => $set;"),
            ("$f = fn() => $item;", "$f = fn(): ?\\App\\Item => $item;"),
            // null ruled out by an earlier check
            (
                "if (null === $item) { return; }\n$f = fn() => $item;",
                "if (null === $item) { return; }\n$f = fn(): \\App\\Item => $item;",
            ),
            (
                "if ($set || null === $item) { throw new \\Exception(); }\n$f = [fn() => $item];",
                "if ($set || null === $item) { throw new \\Exception(); }\n$f = [fn(): \\App\\Item => $item];",
            ),
            (
                "$f = null === $item ? null : fn() => $item;",
                "$f = null === $item ? null : fn(): \\App\\Item => $item;",
            ),
            // checked on one path only
            (
                "if (null === $item) { $data = []; }\n$f = fn() => $item;",
                "if (null === $item) { $data = []; }\n$f = fn(): ?\\App\\Item => $item;",
            ),
            // a local assigned a new object in an earlier statement
            (
                "$cte = new Item();\n$f = fn($query) => $cte;",
                "$cte = new Item();\n$f = fn($query): \\App\\Item => $cte;",
            ),
            // assigned in the same statement
            (
                "$f = [$cte = new Item(), fn() => $cte];",
                "$f = [$cte = new Item(), fn(): \\App\\Item => $cte];",
            ),
            // assigned later
            (
                "$f = fn() => $cte;\n$cte = new Item();",
                "$f = fn() => $cte;\n$cte = new Item();",
            ),
            // assigned twice, the last earlier assignment holds
            (
                "$cte = new Item();\n$f = fn() => $cte;\n$cte = new Item();",
                "$cte = new Item();\n$f = fn(): \\App\\Item => $cte;\n$cte = new Item();",
            ),
            // also written by something else than `new`
            (
                "$cte = new Item();\n$cte = $cte->with();\n$f = fn() => $cte;",
                "$cte = new Item();\n$cte = $cte->with();\n$f = fn() => $cte;",
            ),
            // a written parameter
            (
                "$count++;\n$f = fn() => $count;",
                "$count++;\n$f = fn(): int => $count;",
            ),
            // shadowed by the arrow function's parameter
            ("$f = fn($set) => $set;", "$f = fn($set) => $set;"),
            // in a closure, which captures only what it uses
            (
                "$f = function () { return fn() => $set; };",
                "$f = function () { return fn() => $set; };",
            ),
            // a variable-variable may write any local
            ("$$name = 1;\n$f = fn() => $set;", "$$name = 1;\n$f = fn() => $set;"),
        ];
        for (body, expected) in cases {
            let mut collector = Collector::new();
            with_root(&source(body), |_, root| collector.collect(root));
            assert_rule(
                &AddArrowFunctionReturnType::with_collector(Some(Version::new(8, 2)), Some(Arc::new(collector))),
                &source(body),
                &source(expected),
            );
        }
    }

    #[test]
    fn types_array_map_callbacks_by_their_items() {
        let cases = [
            (
                "array_map(fn ($name) => str_replace('a', 'b', $name), ['first', 'second'])",
                "array_map(fn ($name): string => str_replace('a', 'b', $name), ['first', 'second'])",
            ),
            // the items of `$codes` are known to PHPStan, `array|string` would be too wide
            (
                "$codes = ['first', 'second'];\narray_map(fn ($code) => str_replace('a', 'b', $code), $codes)",
                "$codes = ['first', 'second'];\narray_map(fn ($code) => str_replace('a', 'b', $code), $codes)",
            ),
            // items PHPStan may know, `array|string` would be too wide
            (
                "array_map(fn ($name) => str_replace('a', 'b', $name), $names)",
                "array_map(fn ($name) => str_replace('a', 'b', $name), $names)",
            ),
            (
                "run(fn ($name) => str_replace('a', 'b', $name))",
                "run(fn ($name) => str_replace('a', 'b', $name))",
            ),
            (
                "$reformattedLanguages = array_map(static fn ($language) => str_replace('-', '_', $language), array_keys($files))",
                "$reformattedLanguages = array_map(static fn ($language) => str_replace('-', '_', $language), array_keys($files))",
            ),
            // `string|array|null` would be too wide
            (
                "$codes = ['00ad'];\narray_walk($codes, fn (&$code) => $code = preg_replace('/a/', 'b', $code))",
                "$codes = ['00ad'];\narray_walk($codes, fn (&$code) => $code = preg_replace('/a/', 'b', $code))",
            ),
        ];
        for (body, expected) in cases {
            check_on(Some(Version::new(8, 2)), body, expected);
        }
    }

    #[test]
    fn types_replacement_callbacks_only_as_string() {
        let cases = [
            (
                "$lastDeliveredId = preg_replace_callback('#\\d+$#', static fn (array $matches) => (int) $matches[0] + 1, array_key_last($range))",
                "$lastDeliveredId = preg_replace_callback('#\\d+$#', static fn (array $matches) => (int) $matches[0] + 1, array_key_last($range))",
            ),
            (
                "preg_replace_callback('#a#', static fn (array $matches) => strtoupper($matches[0]), $text)",
                "preg_replace_callback('#a#', static fn (array $matches): string => strtoupper($matches[0]), $text)",
            ),
            (
                "preg_replace_callback_array(['#a#' => static fn (array $matches) => \\count($matches)], $text)",
                "preg_replace_callback_array(['#a#' => static fn (array $matches) => \\count($matches)], $text)",
            ),
        ];
        for (body, expected) in cases {
            check_on(Some(Version::new(8, 2)), body, expected);
        }
    }

    #[test]
    fn types_a_static_property_of_another_class_by_its_declared_type() {
        let source = |return_type: &str| {
            format!(
                "<?php\nnamespace App;\nclass State\n{{\n    public static ?array $cached = null;\n    public static $any;\n}}\n$cached = static fn (){return_type} => State::$cached;\n$any = static fn () => State::$any;"
            )
        };
        let mut collector = Collector::new();
        with_root(&source(""), |_, root| collector.collect(root));
        let rule = AddArrowFunctionReturnType::with_collector(Some(Version::new(8, 2)), Some(Arc::new(collector)));
        assert_rule(&rule, &source(""), &source(": ?array"));
    }

    #[test]
    fn types_this_calls_in_the_class() {
        let source = |callback: &str| {
            format!(
                "<?php\nnamespace App;\nclass Item\n{{\n    public function with(): static {{ return $this; }}\n    public static function create(): string {{ return ''; }}\n    public function run(): void\n    {{\n        $callback = {callback};\n    }}\n    public static function make(): void\n    {{\n        $callback = {callback};\n    }}\n}}"
            )
        };
        let mut collector = Collector::new();
        with_root(&source("null"), |_, root| collector.collect(root));
        let rule = AddArrowFunctionReturnType::with_collector(Some(Version::new(8, 2)), Some(Arc::new(collector)));
        let cases = [
            // `$this` call keeps static
            ("fn () => $this->with()", "fn (): static => $this->with()"),
            // self:: static call
            ("fn () => self::create()", "fn (): string => self::create()"),
        ];
        for (callback, expected) in cases {
            let typed = source(callback).replacen(callback, expected, 1);
            // the static method binds no `$this`
            let expected_source = if callback.contains("$this") {
                typed
            } else {
                source(expected)
            };
            assert_rule(&rule, &source(callback), &expected_source);
        }
    }

    #[test]
    fn version_gates() {
        let cases = [
            (
                Version::new(8, 0),
                "fn () => throw new \\Exception()",
                "fn () => throw new \\Exception()",
            ),
            (
                Version::new(8, 1),
                "fn () => throw new \\Exception()",
                "fn () => throw new \\Exception()",
            ),
            (
                Version::new(8, 2),
                "fn () => throw new \\Exception()",
                "fn (): never => throw new \\Exception()",
            ),
            (Version::new(8, 1), "fn () => null", "fn () => null"),
            (Version::new(8, 2), "fn () => null", "fn (): null => null"),
            (
                Version::new(7, 4),
                "fn ($value) => json_decode($value)",
                "fn ($value) => json_decode($value)",
            ),
        ];
        for (version, body, expected) in cases {
            check_on(
                Some(version),
                &format!("$callback = {body}"),
                &format!("$callback = {expected}"),
            );
        }
    }

    #[test]
    fn applies() {
        let cases = [
            // array literal
            ("fn () => []", "fn (): array => []"),
            // string literal
            ("fn () => 'name'", "fn (): string => 'name'"),
            // interpolated string
            ("fn ($name) => \"hello $name\"", "fn ($name): string => \"hello $name\""),
            // concatenation
            (
                "fn ($name) => 'hello ' . $name",
                "fn ($name): string => 'hello ' . $name",
            ),
            // integer literal
            ("fn () => 0x1F", "fn (): int => 0x1F"),
            // float literal
            ("fn () => 1.5", "fn (): float => 1.5"),
            // assignment
            (
                "fn (string &$x) => $x = \"`{$x}`\"",
                "fn (string &$x): string => $x = \"`{$x}`\"",
            ),
            ("fn ($x) => $x = $x", "fn ($x) => $x = $x"),
            // negative number
            ("fn ($request) => -1", "fn ($request): int => -1"),
            ("fn () => -1.5", "fn (): float => -1.5"),
            ("fn ($value) => -$value", "fn ($value): int|float => -$value"),
            // arithmetic
            ("fn (int $n) => $n * 2", "fn (int $n): int => $n * 2"),
            ("fn (int $n) => $n - 1.5", "fn (int $n): float => $n - 1.5"),
            (
                "fn (int $n, float $m) => $n + $m",
                "fn (int $n, float $m): float => $n + $m",
            ),
            ("fn ($v) => $v * 2", "fn ($v): int|float => $v * 2"),
            ("fn ($v) => $v - 1", "fn ($v): int|float => $v - 1"),
            ("fn ($v) => $v + 1", "fn ($v): int|float => $v + 1"),
            ("fn ($v, int $n) => $v * $n", "fn ($v, int $n): int|float => $v * $n"),
            ("fn ($v, int $n) => $n * $v", "fn ($v, int $n): int|float => $n * $v"),
            ("fn ($v, float $f) => $v - $f", "fn ($v, float $f): float => $v - $f"),
            ("fn ($v, $w) => $v * $w", "fn ($v, $w): int|float => $v * $w"),
            ("fn ($v, $w) => $v + $w", "fn ($v, $w): float|int|array => $v + $w"),
            ("fn ($v) => $v->count() - 1", "fn ($v): int|float => $v->count() - 1"),
            ("fn ($v) => 2 ** ($v - 1)", "fn ($v): float|int => 2 ** ($v - 1)"),
            ("fn ($v) => 2 ** $v", "fn ($v) => 2 ** $v"),
            ("fn ($v) => $v % 3", "fn ($v): int => $v % 3"),
            ("fn (?int $n) => $n - 1", "fn (?int $n): int => $n - 1"),
            ("fn (int|false $n) => -$n", "fn (int|false $n): int => -$n"),
            ("fn (string $v) => $v * 2", "fn (string $v) => $v * 2"),
            ("fn (int $n) => $n / 2", "fn (int $n): int|float => $n / 2"),
            // boolean constant, its own type from PHP 8.2
            ("fn () => TRUE", "fn (): true => TRUE"),
            ("fn () => false", "fn (): false => false"),
            ("fn () => $this->sent = true", "fn (): true => $this->sent = true"),
            // an array literal cast to object is a stdClass
            (
                "fn ($m) => (object) ['m' => $m]",
                "fn ($m): \\stdClass => (object) ['m' => $m]",
            ),
            // json_encode() throwing on error gives no false
            (
                "fn ($m) => json_encode($m, JSON_THROW_ON_ERROR)",
                "fn ($m): string => json_encode($m, JSON_THROW_ON_ERROR)",
            ),
            // but by its native string|false in a ternary, too wide for what it returns
            (
                "fn ($m) => $m ? json_encode($m, JSON_THROW_ON_ERROR) : null",
                "fn ($m) => $m ? json_encode($m, JSON_THROW_ON_ERROR) : null",
            ),
            (
                "fn ($m) => $m ? 'a' : (json_encode($m, JSON_THROW_ON_ERROR))",
                "fn ($m) => $m ? 'a' : (json_encode($m, JSON_THROW_ON_ERROR))",
            ),
            // comparison
            (
                "fn ($first, $second) => $first === $second",
                "fn ($first, $second): bool => $first === $second",
            ),
            // negation
            ("fn ($value) => !$value", "fn ($value): bool => !$value"),
            // instanceof
            (
                "fn ($value) => $value instanceof Item",
                "fn ($value): bool => $value instanceof Item",
            ),
            // a parameter narrowed by the check
            (
                "fn ($id) => is_int($id) ? $id : (string) $id",
                "fn ($id): int|string => is_int($id) ? $id : (string) $id",
            ),
            (
                "fn ($value) => is_string($value) ? $value : 'Closure'",
                "fn ($value): string => is_string($value) ? $value : 'Closure'",
            ),
            // isset
            (
                "fn ($items) => isset($items[0])",
                "fn ($items): bool => isset($items[0])",
            ),
            // boolean operator
            (
                "fn ($first, $second) => $first && $second",
                "fn ($first, $second): bool => $first && $second",
            ),
            // spaceship
            (
                "fn ($first, $second) => $first <=> $second",
                "fn ($first, $second): int => $first <=> $second",
            ),
            // int cast
            ("fn ($value) => (int) $value", "fn ($value): int => (int) $value"),
            // the name of a class
            ("fn () => Item::class", "fn (): string => Item::class"),
            // object cast of what is no object, a stdClass
            (
                "fn ($value) => (object) $value",
                "fn ($value): \\stdClass => (object) $value",
            ),
            (
                "fn (array $value) => (object) $value",
                "fn (array $value): \\stdClass => (object) $value",
            ),
            // object cast of what may be an object
            (
                "fn (?Item $value) => (object) $value",
                "fn (?Item $value) => (object) $value",
            ),
            // new of a plain class
            (
                "static fn ($id) => new Item($id)",
                "static fn ($id): \\Item => new Item($id)",
            ),
            // integer literal overflowing to float
            ("fn () => 9223372036854775808", "fn (): float => 9223372036854775808"),
            // hex literal overflowing to float
            ("fn () => 0xFFFFFFFFFFFFFFFFF", "fn (): float => 0xFFFFFFFFFFFFFFFFF"),
            // arithmetic over mixed
            ("fn ($value) => $value + 1", "fn ($value): int|float => $value + 1"),
            // leaves null
            ("fn () => null", "fn (): null => null"),
            // leaves a call
            ("fn ($value) => strlen($value)", "fn ($value): int => strlen($value)"),
            // leaves a variable
            ("fn ($value) => $value", "fn ($value) => $value"),
            // ternary of one type
            (
                "fn ($value) => $value ? 100 : 500",
                "fn ($value): int => $value ? 100 : 500",
            ),
            // ternary with null
            (
                "fn () => rand(0, 1) ? [] : null",
                "fn (): ?array => rand(0, 1) ? [] : null",
            ),
            // ternary union sorted by name
            (
                "fn ($value, $other) => $value ? true : ($other ? [] : 0)",
                "fn ($value, $other): true|array|int => $value ? true : ($other ? [] : 0)",
            ),
            // ternary union with null last
            (
                "fn ($value) => $value ? 'one' : ($value ? 1 : null)",
                "fn ($value): string|int|null => $value ? 'one' : ($value ? 1 : null)",
            ),
            // anonymous class
            ("fn () => new class {}", "fn (): object => new class {}"),
            // ternary branches in their order
            (
                "fn ($value) => $value ? new class {} : true",
                "fn ($value): object|true => $value ? new class {} : true",
            ),
            // new of a fully qualified class
            ("fn () => new \\stdClass()", "fn (): \\stdClass => new \\stdClass()"),
            // typed parameter
            ("fn (int $value) => $value", "fn (int $value): int => $value"),
            // nullable parameter
            (
                "fn (?string $value) => $value",
                "fn (?string $value): ?string => $value",
            ),
            // coalesce of a non-nullable parameter
            (
                "fn (int $value) => $value ?? null",
                "fn (int $value): int => $value ?? null",
            ),
            // coalesce of a nullable parameter
            (
                "fn (?string $value) => $value ?? null",
                "fn (?string $value): ?string => $value ?? null",
            ),
            // coalesce of a nullable parameter with a fallback
            (
                "fn (?string $value) => $value ?? 1",
                "fn (?string $value): string|int => $value ?? 1",
            ),
            // leaves a short ternary
            ("fn ($value) => $value ?: 'one'", "fn ($value) => $value ?: 'one'"),
            // types a ternary falling back to a value of any type a check proves falsy
            (
                "fn ($value) => $value ? 1 : $value",
                "fn ($value): int|false|float|string|array|null => $value ? 1 : $value",
            ),
            // leaves a ternary of only null
            (
                "fn ($value) => $value ? null : null",
                "fn ($value): null => $value ? null : null",
            ),
            // leaves object beside a class
            (
                "fn ($value) => $value ? new class {} : new Item()",
                "fn ($value) => $value ? new class {} : new Item()",
            ),
            // leaves a written parameter
            (
                "fn (int $value) => $value++ ? 0 : $value",
                "fn (int $value): int => $value++ ? 0 : $value",
            ),
            // leaves a by-reference parameter
            ("fn (int &$value) => $value", "fn (int &$value): int => $value"),
            // types a variadic parameter as the array it holds
            (
                "fn (int ...$values) => $values",
                "fn (int ...$values): array => $values",
            ),
            // leaves an implicitly nullable parameter
            (
                "fn (int $value = null) => $value",
                "fn (int $value = null): ?int => $value",
            ),
            // leaves a class typed parameter
            ("fn (Item $value) => $value", "fn (Item $value): \\Item => $value"),
            // leaves coalesce of an untyped parameter
            ("fn ($value) => $value ?? 1", "fn ($value) => $value ?? 1"),
            // leaves new static outside a class
            ("fn () => new static()", "fn () => new static()"),
            // leaves new self outside a class
            ("fn () => new self()", "fn () => new self()"),
            // leaves new of a qualified class
            (
                "fn () => new Model\\Item()",
                "fn (): \\Model\\Item => new Model\\Item()",
            ),
            // leaves an already typed arrow function
            ("fn (): ?array => []", "fn (): ?array => []"),
            // types a by-reference arrow function, as Rector does
            ("fn &() => []", "fn &(): array => []"),
            // types nested arrow functions independently
            ("fn () => fn () => []", "fn (): \\Closure => fn (): array => []"),
            (
                "fn () => fn ($value) => $value",
                "fn (): \\Closure => fn ($value) => $value",
            ),
            (
                "fn (string $route) => fn (GroupUser $groupUser): array => [$route, $groupUser->user_id]",
                "fn (string $route): \\Closure => fn (GroupUser $groupUser): array => [$route, $groupUser->user_id]",
            ),
            (
                "static fn (?string $section = null) => static fn (Space $space): array => [$space->id, $section]",
                "static fn (?string $section = null): \\Closure => static fn (Space $space): array => [$space->id, $section]",
            ),
            ("fn () => function () {}", "fn (): \\Closure => function () {}"),
            (
                "fn ($value) => $value ? fn () => 1 : null",
                "fn ($value): ?\\Closure => $value ? fn (): int => 1 : null",
            ),
        ];
        for (source, expected) in cases {
            assert_rule(
                &AddArrowFunctionReturnType::new(None),
                &format!("<?php\n$callback = {source};"),
                &format!("<?php\n$callback = {expected};"),
            );
        }
    }

    #[test]
    fn skips_below_php74() {
        let source = "<?php\n$callback = fn () => [];";
        assert_rule(
            &AddArrowFunctionReturnType::new(Some(Version::new(7, 3))),
            source,
            source,
        );
    }

    #[test]
    fn class_relative_new() {
        let cases = [
            // new parent in a trait
            (
                "trait Lazy { function make() { return fn () => new parent(); } }",
                "trait Lazy { function make() { return fn (): parent => new parent(); } }",
            ),
            // new self in a class
            (
                "class Item { function make() { return fn () => new self(); } }",
                "class Item { function make() { return fn (): self => new self(); } }",
            ),
            // new static in a class
            (
                "class Item { function make() { return fn () => new static(); } }",
                "class Item { function make() { return fn (): static => new static(); } }",
            ),
            // leaves new self beside another type
            (
                "class Item { function make($flag) { return fn () => $flag ? new self() : 1; } }",
                "class Item { function make($flag) { return fn () => $flag ? new self() : 1; } }",
            ),
        ];
        for (source, expected) in cases {
            assert_rule(
                &AddArrowFunctionReturnType::new(None),
                &format!("<?php\n{source}"),
                &format!("<?php\n{expected}"),
            );
        }
    }

    #[test]
    fn types_a_boolean_constant_as_bool_below_php82() {
        assert_rule(
            &AddArrowFunctionReturnType::new(Some(Version::new(8, 1))),
            "<?php\n$callback = fn () => true;",
            "<?php\n$callback = fn (): bool => true;",
        );
    }

    #[test]
    fn skips_unions_and_static_below_php80() {
        let rule = AddArrowFunctionReturnType::new(Some(Version::new(7, 4)));
        for source in [
            "<?php\n$callback = fn ($value) => $value ? 1 : 'one';",
            "<?php\nclass Item { function make() { return fn () => new static(); } }",
        ] {
            assert_rule(&rule, source, source);
        }
        assert_rule(
            &rule,
            "<?php\n$callback = fn () => rand(0, 1) ? [] : null;",
            "<?php\n$callback = fn (): ?array => rand(0, 1) ? [] : null;",
        );
    }

    #[test]
    fn array_map_shape() {
        let cases = [
            // leaves a shape key fetch, the shape is no native type
            (
                "array<int, array{bar: int}>",
                "fn ($value) => $value['bar']",
                "fn ($value) => $value['bar']",
            ),
            // leaves a key of a list of shapes
            (
                "list<array{bar: string}>",
                "fn ($value) => $value['bar']",
                "fn ($value) => $value['bar']",
            ),
            // leaves an optional key
            (
                "array<int, array{bar?: int}>",
                "fn ($value) => $value['bar']",
                "fn ($value) => $value['bar']",
            ),
            // leaves a key the shape lacks
            (
                "array<int, array{bar: int}>",
                "fn ($value) => $value['baz']",
                "fn ($value) => $value['baz']",
            ),
        ];
        for (doc_type, callback, expected) in cases {
            let class = |callback: &str| {
                format!(
                    "<?php\nclass Report\n{{\n    /**\n     * @param {doc_type} $values\n     */\n    private function run(array $values): void\n    {{\n        $bars = array_map({callback}, $values);\n    }}\n}}"
                )
            };
            assert_rule(
                &AddArrowFunctionReturnType::new(Some(Version::new(8, 0))),
                &class(callback),
                &class(expected),
            );
        }
    }

    #[test]
    fn types_a_match_from_its_arms() {
        let cases = [
            ("($v)", "match ($v) { 1 => 'a', default => (string) $v }", "string"),
            (
                "($v)",
                "match ($v) { 1 => 'a', 2 => 5, default => null }",
                "string|int|null",
            ),
            ("($v)", "match ($v) { 1 => 'a', default => throw new E() }", "string"),
            ("($v)", "match ($v) { 1 => throw new E(), default => exit }", "never"),
            ("($v)", "match ($v) { 1 => true, default => false }", "bool"),
            ("($v)", "match ($v) { 1 => true, default => 'a' }", "true|string"),
            (
                "(int $v)",
                "match (true) { $v > 1 => $v, default => 'a' }",
                "int|string",
            ),
            (
                "(?string $v, $w)",
                "match ($w) { 1 => 1, default => $v }",
                "int|string|null",
            ),
        ];
        for (parameters, expression, type_name) in cases {
            assert_rule(
                &AddArrowFunctionReturnType::new(None),
                &format!("<?php\nfn {parameters} => {expression};"),
                &format!("<?php\nfn {parameters}: {type_name} => {expression};"),
            );
        }
    }

    #[test]
    fn types_what_only_the_flow_pass_proves() {
        let cases = [
            // a variable narrowed by the check around the arrow function
            (
                "$name = $_GET['name'];\n$f = is_string($name) ? fn () => $name : $name",
                "$name = $_GET['name'];\n$f = is_string($name) ? fn (): string => $name : $name",
            ),
            ("$f = fn () => static::class", "$f = fn (): string => static::class"),
            (
                "$f = fn ($text) => strtr($text, 'a', 'b')",
                "$f = fn ($text): string => strtr($text, 'a', 'b')",
            ),
            (
                "$f = fn (int|float $part) => $part",
                "$f = fn (int|float $part): int|float => $part",
            ),
            // a union of single-typed calls
            (
                "$f = fn (object $item) => $item instanceof Item ? $item->name() : null",
                "$f = fn (object $item): ?string => $item instanceof Item ? $item->name() : null",
            ),
            (
                "$f = fn ($part) => var_export($part, true)",
                "$f = fn ($part): string => var_export($part, true)",
            ),
            (
                "$f = preg_replace_callback('/(a)/', fn ($m) => isset($m[1]) ? '\\\\'.$m[1] : $m[0], 'a')",
                "$f = preg_replace_callback('/(a)/', fn ($m): string => isset($m[1]) ? '\\\\'.$m[1] : $m[0], 'a')",
            ),
            // an item of an array built from literals and item writes
            (
                "$aliases = ['header' => 'a.header'];\nif ($_GET) {\n    $aliases['query'] = 'a.query';\n}\n$f = static fn (string $name) => $aliases[$name] ?? $name",
                "$aliases = ['header' => 'a.header'];\nif ($_GET) {\n    $aliases['query'] = 'a.query';\n}\n$f = static fn (string $name): string => $aliases[$name] ?? $name",
            ),
            (
                "$items = [];\nforeach ($_GET as $key => $value) {\n    $items[$key] = new Item();\n}\n$f = static fn ($key) => $items[$key]",
                "$items = [];\nforeach ($_GET as $key => $value) {\n    $items[$key] = new Item();\n}\n$f = static fn ($key): \\App\\Item => $items[$key]",
            ),
            // the sign of a call of a callable, mixed to PHPStan
            (
                "$f = static fn (callable $sort, Item $a) => -$sort($a)",
                "$f = static fn (callable $sort, Item $a): float|int => -$sort($a)",
            ),
            (
                "$f = static fn (callable $sort) => +$sort()",
                "$f = static fn (callable $sort): int|float => +$sort()",
            ),
            // what a call documents may make one of several types too wide
            (
                "$f = fn ($part) => $kept = preg_replace('/a/', '', $part)",
                "$f = fn ($part) => $kept = preg_replace('/a/', '', $part)",
            ),
            (
                "$f = fn ($m) => $m ? json_encode($m, JSON_THROW_ON_ERROR) : null",
                "$f = fn ($m) => $m ? json_encode($m, JSON_THROW_ON_ERROR) : null",
            ),
        ];
        for (body, expected) in cases {
            check_on(None, body, expected);
        }
    }

    #[test]
    fn leaves_a_match_with_an_unproven_arm() {
        for source in [
            "<?php\nfn ($v) => match ($v) { 1 => 'a', default => $v };",
            "<?php\nfn (?string $v) => match ($v) { null => 'a', default => $v };",
            "<?php\nfn (bool $v) => match ($v) { true => $v, default => 'a' };",
            "<?php\nfn ($v) => match ($v) { 1 => 'a', default => unknown_call() };",
        ] {
            assert_rule(&AddArrowFunctionReturnType::new(None), source, source);
        }
    }

    #[test]
    fn types_a_union_parameter_a_ternary_narrows() {
        assert_rule(
            &AddArrowFunctionReturnType::new(None),
            "<?php\n$f = static fn (int|string $key) => \\is_string($key) ? $key : null;",
            "<?php\n$f = static fn (int|string $key): ?string => \\is_string($key) ? $key : null;",
        );
        assert_rule(
            &AddArrowFunctionReturnType::new(None),
            "<?php\n$f = static fn (string|int|float|bool|null $value) => is_string($value) ? $value : json_encode($value);",
            "<?php\n$f = static fn (string|int|float|bool|null $value): string|false => is_string($value) ? $value : json_encode($value);",
        );
    }

    #[test]
    fn types_this_by_the_object_a_call_binds_the_arrow_function_to() {
        // symfony/symfony src/Symfony/Component/Console/Command/TraceableCommand.php
        let source = |types: [&str; 4]| {
            format!(
                "<?php\nclass Invokable\n{{\n    private readonly \\ReflectionFunction $invokable;\n}}\nclass Traceable\n{{\n    public function run(callable $code, Invokable $known): void\n    {{\n        if ($code instanceof Invokable) {{\n            $a = \\Closure::bind(fn (){} => $this->invokable, $code, Invokable::class)();\n        }}\n        $b = (fn (){} => $this->invokable)->call($known);\n        $c = (fn (){} => $this->invokable)->bindTo($known, Invokable::class);\n        $d = \\Closure::bind(fn (){} => $this->invokable, null, Invokable::class);\n    }}\n}}",
                types[0], types[1], types[2], types[3]
            )
        };
        let mut collector = Collector::new();
        with_root(&source([""; 4]), |_, root| collector.collect(root));
        assert_rule(
            &AddArrowFunctionReturnType::with_collector(None, Some(Arc::new(collector))),
            &source([""; 4]),
            &source([": \\ReflectionFunction", ": \\ReflectionFunction", "", ""]),
        );
    }

    #[test]
    fn types_an_arrow_function_returning_by_reference() {
        // symfony/symfony src/Symfony/Component/DependencyInjection/Kernel/KernelTrait.php
        let source = |types: [&str; 6]| {
            format!(
                "<?php\nclass FileLoader\n{{\n    protected array $instanceof = [];\n}}\nclass Kernel\n{{\n    private ?string $name = null;\n    private $untyped;\n    public function run(FileLoader $loader, $value): void\n    {{\n        $instanceof = &\\Closure::bind(fn &(){} => $this->instanceof, $loader, $loader)();\n        $a = fn &(){} => $this->name;\n        $b = static fn &(int $x){} => $x;\n        $c = fn &(){} => throw new \\Exception();\n        $d = fn &(){} => fn &(){} => 'a';\n        $e = fn &() => $this->untyped;\n        $f = fn &($x) => $x;\n    }}\n}}",
                types[0], types[1], types[2], types[3], types[4], types[5]
            )
        };
        let mut collector = Collector::new();
        with_root(&source([""; 6]), |_, root| collector.collect(root));
        assert_rule(
            &AddArrowFunctionReturnType::with_collector(None, Some(Arc::new(collector))),
            &source([""; 6]),
            &source([": array", ": ?string", ": int", ": never", ": \\Closure", ": string"]),
        );
    }

    #[test]
    fn types_the_items_of_a_native_string_list_as_strings() {
        // symfony/symfony src/Symfony/Component/DependencyInjection/Dumper/PhpDumper.php
        assert_rule(
            &AddArrowFunctionReturnType::new(None),
            "<?php\n$c = array_map(static fn ($line) => $line ? '    '.$line : $line, explode(\"\\n\", $c));\n$p = array_map(fn ($p) => $p, preg_split('/,/', $c));",
            "<?php\n$c = array_map(static fn ($line): string => $line ? '    '.$line : $line, explode(\"\\n\", $c));\n$p = array_map(fn ($p) => $p, preg_split('/,/', $c));",
        );
    }

    #[test]
    fn types_a_replacement_in_a_mixed_parameter_as_declared() {
        // laravel/framework src/Illuminate/Validation/Validator.php: PHPStan reads `$field` as mixed; over a
        // documented or known array it reads the items, which the rule leaves alone
        let source = r#"<?php
final class Validator
{
    public function replace(array $parameters)
    {
        $a = fn ($field) => str_replace('a', 'b', $field);
        $b = array_map(fn ($field) => str_replace('a', 'b', $field), $parameters);
    }

    /**
     * @param string[] $parameters
     */
    public function documented(array $parameters)
    {
        $c = array_map(fn ($field) => str_replace('a', 'b', $field), $parameters);
    }

    public function exploded(array $parameters)
    {
        $parameters = explode(',', 'a,b');
        $d = array_map(fn ($field) => str_replace('a', 'b', $field), $parameters);
    }
}"#;
        let expected = r#"<?php
final class Validator
{
    public function replace(array $parameters)
    {
        $a = fn ($field): array|string => str_replace('a', 'b', $field);
        $b = array_map(fn ($field): array|string => str_replace('a', 'b', $field), $parameters);
    }

    /**
     * @param string[] $parameters
     */
    public function documented(array $parameters)
    {
        $c = array_map(fn ($field) => str_replace('a', 'b', $field), $parameters);
    }

    public function exploded(array $parameters)
    {
        $parameters = explode(',', 'a,b');
        $d = array_map(fn ($field) => str_replace('a', 'b', $field), $parameters);
    }
}"#;
        assert_rule(&AddArrowFunctionReturnType::new(None), source, expected);
    }
}
