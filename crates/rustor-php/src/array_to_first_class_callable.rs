//! Turns an array callable `[$object, 'method']` or `[Foo::class, 'method']`
//! into a first-class callable (PHP 8.1+), where the caller's class is known
//! and declares the method. The array is left where a Closure would not fit:
//! an argument whose parameter type rejects one or whose method reads it as
//! an array, the return of a function
//! declaring an array return type, a constant, property or parameter default,
//! an attribute, an unpacked argument, a `callback`/`factory`/
//! `validation_groups` config value, Symfony's `setFactory()`, an event
//! handler, which `off()` or `removeListener()` finds by `===`, `with()` on a
//! mock, which compares it with the passed argument, a Laravel
//! `AsCollection` cast map, serialized into the cast string, and an array
//! compared directly by an operator, a `match` arm, a `case`, `in_array()` or
//! `array_search()`, as every first-class callable is a new object. A method of
//! another object has to be public, and one named through another class's
//! `::class` has to be public and static. A class named by a string,
//! `['App\Foo', 'method']`, can be plain data, so it is converted only where a
//! callable is expected: an argument of a callable parameter or the return of
//! a function declaring a callable. There the constructor of the class does
//! not matter either, as PHP creates no object for a callable.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Arena, Argument, ExprArray, ExprMethodCall, ExprStaticCall, IntoNode, Node, Vec};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::classsignature::{self, Collector, Method, Parameter};
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callbackposition::callback_arguments;
use rustor_base::rule::internal::classscope::Kind;
use rustor_base::rule::internal::localcallee::is_this;
use rustor_base::rule::internal::localvalue::sole_definition;
use rustor_base::rule::internal::nativeclass;
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, has_modifier, identifier, identifier_name, text};
use rustor_base::rule::internal::nodewalk::{inspect, leading_token, replace, set_leading_trivia, token_text};
use rustor_base::rule::internal::scope::{self, Scope};
use rustor_base::rule::internal::tokens;
use rustor_base::rule::internal::types::Types;
use rustor_base::rule::internal::{docblock, docclass};

/// Replaces `[$this, 'name']` with `$this->name(...)`.
#[derive(Default)]
pub struct ArrayToFirstClassCallable {
    pub php_version: Option<Version>,
    collector: Option<Arc<Collector>>,
}

impl ArrayToFirstClassCallable {
    pub fn new(php_version: Option<Version>) -> Self {
        ArrayToFirstClassCallable {
            php_version,
            collector: None,
        }
    }

    /// Reads the classes, methods and signatures the project declares.
    pub fn with_collector(php_version: Option<Version>, collector: Arc<Collector>) -> Self {
        ArrayToFirstClassCallable {
            php_version,
            collector: Some(collector),
        }
    }
}

/// What an array callable becomes, the caller moved out of its first item.
enum Plan {
    /// `Class::method(...)`
    Static(String),
    /// `$caller->method(...)`
    Method(String),
}

impl Rule for ArrayToFirstClassCallable {
    fn name(&self) -> &'static str {
        "array-to-first-class-callable"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 1)))
        {
            return false;
        }
        let Some(collector) = self.collector.as_deref() else {
            return false;
        };
        let plans = plans(root, context, collector);
        if plans.is_empty() {
            return false;
        }

        let arena = context.arena;
        replace(root, &mut |node| {
            let plan = plans.get(&node_id(node))?;
            let trivia = leading_token(node).and_then(|token| token.free_floating);
            let Node::ExprArray(array) = node else {
                return None;
            };
            let Some(Node::ExprArrayItem(item)) = array.items.as_mut().and_then(|items| items.first_mut()) else {
                return None;
            };
            let caller = item.val.take()?;
            let mut replacement = build(arena, plan, caller)?;
            set_leading_trivia(arena, &mut replacement, trivia);
            Some(replacement)
        });
        true
    }
}

fn plans(root: &Node<'_>, context: &FileContext<'_>, collector: &Collector) -> HashMap<usize, Plan> {
    let mut converter = Converter {
        root,
        collector,
        resolver: context.file_object_types(root),
        skipped: skipped_arrays(root),
        expected_callables: HashSet::new(),
        static_this: static_this(root),
        var_tags: var_tag_classes(root),
        anonymous_classes: anonymous_class_methods(root),
        plans: HashMap::new(),
    };
    mark_returns(root, &mut converter.skipped, &is_array_not_accepting_closure);
    mark_returns(root, &mut converter.expected_callables, &is_callable_type);

    scope::walk(root, &mut |node, scope| match node {
        Node::ExprMethodCall(_)
        | Node::ExprNullsafeMethodCall(_)
        | Node::ExprStaticCall(_)
        | Node::ExprNew(_)
        | Node::ExprFunctionCall(_) => converter.mark_arguments(node, scope),
        Node::ExprArray(_) => {
            if let Some(plan) = converter.convert(node, scope) {
                converter.plans.insert(node_id(node), plan);
            }
        }
        _ => {}
    });
    converter.plans
}

fn build<'a>(arena: &'a Arena, plan: &Plan, caller: Node<'a>) -> Option<Node<'a>> {
    Some(match plan {
        Plan::Static(method) => {
            let class = match caller {
                Node::ExprClassConstFetch(fetch) => fetch.class.take(),
                caller => Some(fully_qualified_name(arena, &string_class(&caller)?, None)),
            };
            ExprStaticCall {
                class,
                double_colon_tkn: Some(tokens::token(arena, TokenId::T_PAAMAYIM_NEKUDOTAYIM, "::")),
                call: Some(identifier(arena, TokenId::T_STRING, method)),
                open_parenthesis_tkn: Some(tokens::char_token(arena, b'(')),
                args: Some(placeholder(arena)),
                close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
                ..Default::default()
            }
            .node(arena)
        }
        Plan::Method(method) => ExprMethodCall {
            var: Some(caller),
            object_operator_tkn: Some(tokens::token(arena, TokenId::T_OBJECT_OPERATOR, "->")),
            method: Some(identifier(arena, TokenId::T_STRING, method)),
            open_parenthesis_tkn: Some(tokens::char_token(arena, b'(')),
            args: Some(placeholder(arena)),
            close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
            ..Default::default()
        }
        .node(arena),
    })
}

struct Converter<'t, 'a, 'c> {
    root: &'t Node<'a>,
    collector: &'c Collector,
    resolver: Types<'t>,
    /// The arrays the context rules out
    skipped: HashSet<usize>,
    /// The arrays passed to a callable parameter or returned as a callable
    expected_callables: HashSet<usize>,
    /// The `$this` reads in a static method or closure, which have no object
    static_this: HashSet<usize>,
    /// The values assigned under a `@var` tag naming one class, with that class
    var_tags: HashMap<usize, String>,
    /// The methods each anonymous class declares, by its lowercased name
    anonymous_classes: HashMap<String, HashMap<String, Method>>,
    plans: HashMap<usize, Plan>,
}

impl<'t, 'a, 'c> Converter<'t, 'a, 'c> {
    /// The first-class callable an array callable becomes.
    fn convert(&self, node: &Node<'_>, scope: &Scope<'t, 'a>) -> Option<Plan> {
        if self.skipped.contains(&node_id(node)) {
            return None;
        }
        let Node::ExprArray(array) = node else {
            return None;
        };
        let (caller, method_name) = callable_parts(array_items(array))?;
        if method_name == "__construct" {
            return None;
        }
        let is_expected = self.expected_callables.contains(&node_id(node));
        let class_name = if is_expected && let Some(class_name) = string_class(caller) {
            class_name
        } else {
            self.caller_class(caller, scope, is_expected)?
        };
        // a built-in class, as `[\Closure::class, 'fromCallable']`
        if matches!(caller, Node::ExprClassConstFetch(_) | Node::ScalarString(_))
            && !self.collector.is_class(&class_name)
        {
            return nativeclass::has_public_static_method(&class_name, &method_name)
                .then_some(Plan::Static(method_name));
        }
        let method = match self.anonymous_classes.get(&class_name.to_lowercase()) {
            Some(methods) => methods.get(&method_name.to_lowercase())?,
            None => self.collector.method(&class_name, &method_name)?,
        };

        match caller {
            Node::ExprClassConstFetch(fetch) => {
                if fetch.class.as_ref().is_some_and(is_named_class)
                    && !class_name.eq_ignore_ascii_case(&scope.class_name)
                    && (!method.is_static || method.visibility != "public")
                {
                    return None;
                }
                Some(Plan::Static(method_name))
            }
            Node::ScalarString(_) => {
                let is_own = class_name.eq_ignore_ascii_case(&scope.class_name);
                (is_own || (method.is_static && method.visibility == "public")).then_some(Plan::Static(method_name))
            }
            Node::ExprVariable(_) | Node::ExprPropertyFetch(_) => {
                if !is_this(Some(caller)) && !method.visibility.is_empty() && method.visibility != "public" {
                    return None;
                }
                Some(Plan::Method(method_name))
            }
            _ => None,
        }
    }

    /// The class of the first item: a `::class` of a class whose constructor
    /// needs no argument, unless a callable is expected, or an object of one
    /// known class.
    fn caller_class(&self, caller: &Node<'_>, scope: &Scope<'t, 'a>, is_expected: bool) -> Option<String> {
        let Node::ExprClassConstFetch(fetch) = caller else {
            if matches!(caller, Node::ExprVariable(_)) && self.static_this.contains(&node_id(caller)) {
                return None;
            }
            // Rector reads a caller typed with null as no class
            if self
                .resolver
                .nullable_object_type(caller, scope)
                .is_some_and(|(_, nullable)| nullable)
            {
                return None;
            }
            let Some(classes) = self.resolver.object_types(caller, scope) else {
                return self.documented_class(caller, scope);
            };
            let [class] = classes.as_slice() else {
                return None;
            };
            return Some(class.strip_prefix('\\').unwrap_or(class).to_string());
        };

        if !identifier_name(fetch.r#const.as_ref()).is_some_and(|constant| constant.eq_ignore_ascii_case("class")) {
            return None;
        }
        let class = fetch.class.as_ref()?;
        if !is_named_class(class) && scope.kind != Kind::Class {
            return None;
        }
        let classes = self.resolver.class_types(class, scope)?;
        let [class_name] = classes.as_slice() else {
            return None;
        };
        let class_name = class_name.strip_prefix('\\').unwrap_or(class_name).to_string();
        if !self.collector.is_class(&class_name) {
            return nativeclass::exists(&class_name).then_some(class_name);
        }
        if !is_expected
            && let Some(constructor) = self.collector.method(&class_name, "__construct")
            && constructor.params.iter().any(|param| !param.has_default)
        {
            return None;
        }
        Some(class_name)
    }

    /// The class the one value a local variable is assigned is documented as:
    /// by a `@var` tag, or by a `@template` static method given a `Foo::class`.
    fn documented_class(&self, caller: &Node<'_>, scope: &Scope<'t, 'a>) -> Option<String> {
        let Node::ExprVariable(variable) = caller else {
            return None;
        };
        let name = identifier_name(variable.name.as_ref())?;
        let (Some(value), None) = sole_definition(self.root, name, scope)? else {
            return None;
        };
        if let Some(class) = self.var_tags.get(&node_id(value)) {
            return Some(class.clone());
        }
        self.template_class(value, scope)
    }

    /// The class a `Factory::create(Foo::class)` call returns, for a method
    /// documenting `@return T` and the argument as `class-string<T>`.
    fn template_class(&self, value: &Node<'_>, scope: &Scope<'t, 'a>) -> Option<String> {
        let Node::ExprStaticCall(call) = value else {
            return None;
        };
        let classes = self.resolver.class_types(call.class.as_ref()?, scope)?;
        let [class_name] = classes.as_slice() else {
            return None;
        };
        let method = self.collector.method(
            class_name.strip_prefix('\\').unwrap_or(class_name),
            identifier_name(call.call.as_ref())?,
        )?;
        let Some(Node::Argument(argument)) = call.args.as_deref()?.get(method.class_string_param?) else {
            return None;
        };
        if argument.name.is_some() || argument.variadic_tkn.is_some() {
            return None;
        }
        let Some(Node::ExprClassConstFetch(fetch)) = &argument.expr else {
            return None;
        };
        if !identifier_name(fetch.r#const.as_ref()).is_some_and(|constant| constant.eq_ignore_ascii_case("class")) {
            return None;
        }
        let class = fetch.class.as_ref().filter(|class| is_named_class(class))?;
        let classes = self.resolver.class_types(class, scope)?;
        let [returned] = classes.as_slice() else {
            return None;
        };
        Some(returned.strip_prefix('\\').unwrap_or(returned).to_string())
    }

    /// Marks the array callables passed to a callable parameter, and skips the
    /// ones passed to a parameter whose declared type does not accept a
    /// Closure, or which the method reads as an array.
    fn mark_arguments(&mut self, call: &Node<'_>, scope: &Scope<'t, 'a>) {
        if let Node::ExprFunctionCall(typed) = call {
            for index in callback_arguments(typed) {
                if let Some(Node::Argument(argument)) = typed.args.as_deref().and_then(|args| args.get(index))
                    && let Some(array @ Node::ExprArray(_)) = &argument.expr
                {
                    self.expected_callables.insert(node_id(array));
                }
            }
        }
        let arguments = match call {
            Node::ExprMethodCall(typed) => &typed.args,
            Node::ExprNullsafeMethodCall(typed) => &typed.args,
            Node::ExprStaticCall(typed) => &typed.args,
            Node::ExprNew(typed) => &typed.args,
            Node::ExprFunctionCall(typed) => &typed.args,
            _ => return,
        };
        let mut called: Option<(String, &Method)> = None;
        for (position, argument) in arguments.iter().flatten().enumerate() {
            let Node::Argument(argument) = argument else {
                continue;
            };
            let Some(array_node @ Node::ExprArray(array)) = &argument.expr else {
                continue;
            };
            if array_items(array).len() != 2 {
                continue;
            }
            if called.is_none() {
                called = self.called_method(call, scope);
            }
            let Some((class_name, method)) = &called else {
                return;
            };
            let Some(param_position) = match_parameter(argument, position, &method.params) else {
                continue;
            };
            let param_type = &method.params[param_position].r#type.text;
            if !accepts_closure(param_type)
                || self.reads_as_array(class_name, method, param_position, &mut HashSet::new())
            {
                self.skipped.insert(node_id(array_node));
            } else if is_callable_text(param_type) {
                self.expected_callables.insert(node_id(array_node));
            }
        }
    }

    /// Whether a method reads the parameter as an array, itself or in a method of its class it passes it to.
    fn reads_as_array(
        &self,
        class_name: &str,
        method: &Method,
        position: usize,
        visited: &mut HashSet<(String, usize)>,
    ) -> bool {
        if method.params_read_as_array.contains(&position) {
            return true;
        }
        if !visited.insert((method.name.to_lowercase(), position)) {
            return false;
        }
        method
            .params_passed_on
            .iter()
            .filter(|(passed, ..)| *passed == position)
            .any(|(_, name, next_position)| {
                self.collector
                    .method(class_name, name)
                    .is_some_and(|next| self.reads_as_array(class_name, next, *next_position, visited))
            })
    }

    /// The method a call reaches, with the class it is called on.
    fn called_method(&self, call: &Node<'_>, scope: &Scope<'t, 'a>) -> Option<(String, &'c Method)> {
        let (classes, method_name) = match call {
            Node::ExprMethodCall(typed) => (
                self.resolver.object_types(typed.var.as_ref()?, scope)?,
                identifier_name(typed.method.as_ref())?.to_string(),
            ),
            Node::ExprNullsafeMethodCall(typed) => (
                self.resolver.object_types(typed.var.as_ref()?, scope)?,
                identifier_name(typed.method.as_ref())?.to_string(),
            ),
            Node::ExprStaticCall(typed) => (
                self.resolver.class_types(typed.class.as_ref()?, scope)?,
                identifier_name(typed.call.as_ref())?.to_string(),
            ),
            Node::ExprNew(typed) => (
                self.resolver.class_types(typed.class.as_ref()?, scope)?,
                "__construct".to_string(),
            ),
            // the collector holds no function signatures
            _ => return None,
        };
        let [class_name] = classes.as_slice() else {
            return None;
        };
        let class_name = class_name.strip_prefix('\\').unwrap_or(class_name);
        let method = self.collector.method(class_name, &method_name)?;
        Some((class_name.to_string(), method))
    }
}

/// The position of the parameter an argument binds to: by name, by position, or
/// the trailing variadic one.
fn match_parameter(argument: &Argument<'_>, position: usize, params: &[Parameter]) -> Option<usize> {
    if argument.name.is_some() {
        let name = identifier_name(argument.name.as_ref())?;
        let name = name.strip_prefix('$').unwrap_or(name);
        return params
            .iter()
            .position(|param| param.name.strip_prefix('$').unwrap_or(&param.name) == name);
    }
    if position < params.len() {
        return Some(position);
    }
    params.last().filter(|param| param.variadic).map(|_| params.len() - 1)
}

/// Whether a declared type takes a Closure: no type, or a type naming
/// callable, Closure, mixed or object.
fn accepts_closure(type_text: &str) -> bool {
    let type_text = type_text.strip_prefix('?').unwrap_or(type_text).to_lowercase();
    if type_text.is_empty() {
        return true;
    }
    type_text
        .split(['|', '(', ')'])
        .filter(|part| !part.is_empty())
        .any(|part| {
            let part = part.trim();
            matches!(
                part.strip_prefix('\\').unwrap_or(part),
                "callable" | "closure" | "mixed" | "object"
            )
        })
}

/// Whether a declared type takes only a callable, null aside.
fn is_callable_text(type_text: &str) -> bool {
    let type_text = type_text.strip_prefix('?').unwrap_or(type_text).to_lowercase();
    let mut is_callable = false;
    for part in type_text.split('|') {
        let part = part.trim();
        match part.strip_prefix('\\').unwrap_or(part) {
            "callable" | "closure" => is_callable = true,
            "null" => {}
            _ => return false,
        }
    }
    is_callable
}

/// Marks an array returned straight from a function whose return type matches.
fn mark_returns(root: &Node<'_>, marked: &mut HashSet<usize>, matches_type: &dyn Fn(Option<&Node<'_>>) -> bool) {
    inspect(root, &mut |node| {
        let (return_type, body) = match node {
            Node::StmtFunction(typed) => (typed.return_type.as_ref(), typed.stmts.as_deref()),
            Node::StmtClassMethod(typed) => (
                typed.return_type.as_ref(),
                match &typed.stmt {
                    Some(Node::StmtStmtList(list)) => list.stmts.as_deref(),
                    _ => None,
                },
            ),
            Node::ExprClosure(typed) => (typed.return_type.as_ref(), typed.stmts.as_deref()),
            Node::ExprArrowFunction(typed) => {
                if let Some(array @ Node::ExprArray(_)) = &typed.expr
                    && matches_type(typed.return_type.as_ref())
                {
                    marked.insert(node_id(array));
                }
                return true;
            }
            _ => return true,
        };
        if !matches_type(return_type) {
            return true;
        }
        for statement in body.unwrap_or_default() {
            inspect(statement, &mut |child| match child {
                Node::StmtFunction(_) | Node::StmtClass(_) | Node::ExprClosure(_) | Node::ExprArrowFunction(_) => false,
                Node::StmtReturn(typed) => {
                    if let Some(array @ Node::ExprArray(_)) = &typed.expr {
                        marked.insert(node_id(array));
                    }
                    true
                }
                _ => true,
            });
        }
        true
    });
}

/// Whether a return type is `callable` or `?callable`.
fn is_callable_type(return_type: Option<&Node<'_>>) -> bool {
    let return_type = match return_type {
        Some(Node::Nullable(nullable)) => nullable.expr.as_ref(),
        _ => return_type,
    };
    return_type.is_some_and(|return_type| token_text(return_type).trim().eq_ignore_ascii_case("callable"))
}

/// Whether a return type names array or iterable, and neither callable,
/// Closure, mixed nor object.
fn is_array_not_accepting_closure(return_type: Option<&Node<'_>>) -> bool {
    let mut return_type = return_type;
    if let Some(Node::Nullable(nullable)) = return_type {
        return_type = nullable.expr.as_ref();
    }
    let Some(return_type) = return_type else {
        return false;
    };
    let types: std::vec::Vec<&Node<'_>> = match return_type {
        Node::Union(union) => union.types.iter().flatten().collect(),
        _ => vec![return_type],
    };

    let mut is_array = false;
    for type_node in types {
        if !matches!(
            type_node,
            Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_) | Node::Identifier(_)
        ) {
            return false;
        }
        let written = token_text(type_node);
        let written = written.trim();
        match written.strip_prefix('\\').unwrap_or(written).to_lowercase().as_str() {
            "callable" | "closure" | "mixed" | "object" => return false,
            "array" | "iterable" => is_array = true,
            _ => {}
        }
    }
    is_array
}

/// The expressions a node compares with another value.
fn compared_exprs<'t, 'a>(node: &'t Node<'a>) -> std::vec::Vec<&'t Node<'a>> {
    match node {
        Node::ExprBinaryIdentical(typed) => typed.left.iter().chain(&typed.right).collect(),
        Node::ExprBinaryNotIdentical(typed) => typed.left.iter().chain(&typed.right).collect(),
        Node::ExprBinaryEqual(typed) => typed.left.iter().chain(&typed.right).collect(),
        Node::ExprBinaryNotEqual(typed) => typed.left.iter().chain(&typed.right).collect(),
        Node::MatchArm(typed) => typed.exprs.iter().flatten().collect(),
        Node::StmtCase(typed) => typed.cond.iter().collect(),
        Node::ExprFunctionCall(typed) => {
            let name = typed.function.as_ref().map(token_text).unwrap_or_default();
            let name = name.trim().trim_start_matches('\\').to_lowercase();
            if name != "in_array" && name != "array_search" {
                return std::vec::Vec::new();
            }
            let argument = |position: usize, name: &str| {
                typed
                    .args
                    .iter()
                    .flatten()
                    .enumerate()
                    .find_map(|(index, argument)| match argument {
                        Node::Argument(argument) => match identifier_name(argument.name.as_ref()) {
                            Some(named) => named == name,
                            None => index == position,
                        }
                        .then_some(argument.expr.as_ref())
                        .flatten(),
                        _ => None,
                    })
            };
            let mut compared: std::vec::Vec<_> = argument(0, "needle").into_iter().collect();
            if let Some(Node::ExprArray(haystack)) = argument(1, "haystack") {
                compared.extend(haystack.items.iter().flatten().filter_map(|item| match item {
                    Node::ExprArrayItem(item) => item.val.as_ref(),
                    _ => None,
                }));
            }
            compared
        }
        _ => std::vec::Vec::new(),
    }
}

/// The arrays whose place rules out a Closure: inside an attribute, a class
/// constant, a property default or a parameter default, an unpacked argument,
/// a `callback`, `factory` or `validation_groups` config value, the first
/// argument of `setFactory()`, the arguments of register_shutdown_function(),
/// forward_static_call(), an event handler call and `with()` on a mock, a Yii
/// `events()` method and Laravel's `AsCollection::of()`/`using()`.
fn skipped_arrays(root: &Node<'_>) -> HashSet<usize> {
    let mut skipped = HashSet::new();
    let skip_all = |scope: Option<&Node<'_>>, skipped: &mut HashSet<usize>| {
        if let Some(scope) = scope {
            inspect(scope, &mut |node| {
                if matches!(node, Node::ExprArray(_)) {
                    skipped.insert(node_id(node));
                }
                true
            });
        }
    };
    let skip_argument = |argument: &Node<'_>, skipped: &mut HashSet<usize>| {
        if let Node::Argument(argument) = argument
            && let Some(array @ Node::ExprArray(_)) = &argument.expr
        {
            skipped.insert(node_id(array));
        }
    };

    inspect(root, &mut |node| {
        for compared in compared_exprs(node) {
            if matches!(compared, Node::ExprArray(_)) {
                skipped.insert(node_id(compared));
            }
        }
        match node {
            Node::AttributeGroup(_) | Node::StmtClassConstList(_) => skip_all(Some(node), &mut skipped),
            Node::StmtProperty(typed) => skip_all(typed.expr.as_ref(), &mut skipped),
            Node::Parameter(typed) => skip_all(typed.default_value.as_ref(), &mut skipped),
            Node::Argument(typed) => {
                if typed.variadic_tkn.is_some() {
                    skip_argument(node, &mut skipped);
                }
            }
            Node::ExprArrayItem(typed) => {
                if let Some(Node::ScalarString(key)) = &typed.key
                    && matches!(
                        text(key.value).trim_matches(['\'', '"']),
                        "callback" | "factory" | "validation_groups"
                    )
                    && let Some(array @ Node::ExprArray(_)) = &typed.val
                {
                    skipped.insert(node_id(array));
                }
            }
            Node::ExprMethodCall(typed) => {
                let name = identifier_name(typed.method.as_ref());
                if name == Some("setFactory")
                    && let Some(first) = typed.args.as_deref().and_then(<[_]>::first)
                {
                    skip_argument(first, &mut skipped);
                }
                if name.is_some_and(is_event_handler_call) || is_mock_with(name, typed.var.as_ref()) {
                    for argument in typed.args.iter().flatten() {
                        skip_argument(argument, &mut skipped);
                    }
                }
            }
            Node::ExprNullsafeMethodCall(typed) => {
                if identifier_name(typed.method.as_ref()).is_some_and(is_event_handler_call) {
                    for argument in typed.args.iter().flatten() {
                        skip_argument(argument, &mut skipped);
                    }
                }
            }
            Node::ExprStaticCall(typed) => {
                let name = identifier_name(typed.call.as_ref());
                if name.is_some_and(is_event_handler_call) || is_as_collection_cast(typed.class.as_ref(), name) {
                    for argument in typed.args.iter().flatten() {
                        skip_argument(argument, &mut skipped);
                    }
                }
            }
            Node::StmtClassMethod(typed) => {
                if identifier_name(typed.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("events")) {
                    skip_all(typed.stmt.as_ref(), &mut skipped);
                }
            }
            Node::ExprFunctionCall(typed) => {
                let name = typed.function.as_ref().map(token_text).unwrap_or_default();
                let name = name.strip_prefix('\\').unwrap_or(&name).to_lowercase();
                let name = name.trim();
                if name == "register_shutdown_function" || name == "forward_static_call" {
                    for argument in typed.args.iter().flatten() {
                        skip_argument(argument, &mut skipped);
                    }
                }
            }
            _ => {}
        }
        true
    });
    skipped
}

/// Whether a call adds or removes an event handler, which is removed again
/// only when it is `===` to the one added: Yii's `on()`/`off()`, Symfony's
/// `addListener()`/`removeListener()` and Laravel's `listen()`, which the
/// event fake's `assertListening()` compares as a `[class, method]` array.
fn is_event_handler_call(name: &str) -> bool {
    [
        "on",
        "off",
        "addListener",
        "removeListener",
        "listen",
        "assertListening",
    ]
    .iter()
    .any(|handler| name.eq_ignore_ascii_case(handler))
}

/// Whether a call is `with()` on a mock, after the call that sets or checks the
/// expectation: `$mock->expects('call')->once()->with([$object, 'run'])`.
fn is_mock_with(name: Option<&str>, caller: Option<&Node<'_>>) -> bool {
    if !name.is_some_and(|name| name.eq_ignore_ascii_case("with")) {
        return false;
    }
    let mut caller = caller;
    while let Some(Node::ExprMethodCall(call)) = caller {
        if identifier_name(call.method.as_ref()).is_some_and(is_mock_expectation) {
            return true;
        }
        caller = call.var.as_ref();
    }
    false
}

/// Whether a method sets or checks a call of a mock, in PHPUnit, Mockery or Laravel doubles.
fn is_mock_expectation(name: &str) -> bool {
    [
        "method",
        "expects",
        "allows",
        "received",
        "shouldReceive",
        "shouldNotReceive",
        "shouldHaveReceived",
        "shouldNotHaveReceived",
    ]
    .iter()
    .any(|expectation| name.eq_ignore_ascii_case(expectation))
}

/// Whether a call is Laravel's `AsCollection::of()` or `AsCollection::using()`,
/// which serialize the map callable into the cast string.
fn is_as_collection_cast(class: Option<&Node<'_>>, name: Option<&str>) -> bool {
    let class = class.map(token_text).unwrap_or_default();
    let class = class.trim();
    class
        .rsplit('\\')
        .next()
        .is_some_and(|short| short.eq_ignore_ascii_case("AsCollection"))
        && name.is_some_and(|name| name.eq_ignore_ascii_case("of") || name.eq_ignore_ascii_case("using"))
}

/// The values of `$name = value;` statements under a `/** @var Class $name */`
/// tag naming one class, with that class resolved.
fn var_tag_classes(root: &Node<'_>) -> HashMap<usize, String> {
    let imports = docclass::collect(root);
    let mut classes = HashMap::new();
    inspect(root, &mut |node| {
        if let Node::StmtExpression(statement) = node
            && let Some(Node::ExprAssign(assign)) = &statement.expr
            && let Some(Node::ExprVariable(variable)) = &assign.var
            && let Some(name) = identifier_name(variable.name.as_ref())
            && let Some(value) = &assign.expr
            && let Some((_, comment)) = docblock::doc_comment(leading_token(node))
            && docblock::count_tags(comment, "@var") == 1
            && let Some(tag) = comment
                .split('\n')
                .filter_map(docblock::parse_tag_line)
                .find(|tag| tag.name == "@var")
            && (tag.variable.is_empty() || tag.variable == name)
            && let Some(class) = imports.resolve(&tag.r#type)
        {
            classes.insert(node_id(value), class);
        }
        true
    });
    classes
}

/// The methods each anonymous class declares, by the name the object type
/// resolver gives it, lowercased.
fn anonymous_class_methods(root: &Node<'_>) -> HashMap<String, HashMap<String, Method>> {
    let mut classes = HashMap::new();
    inspect(root, &mut |node| {
        if let Node::ExprNew(new) = node
            && let Some(class @ Node::StmtClass(declaration)) = &new.class
        {
            let methods = declaration
                .stmts
                .iter()
                .flatten()
                .filter_map(|statement| match statement {
                    Node::StmtClassMethod(method) => classsignature::method(method),
                    _ => None,
                })
                .map(|method| (method.name.to_lowercase(), method))
                .collect();
            classes.insert(scope::class_like_name(class).to_lowercase(), methods);
        }
        true
    });
    classes
}

/// The `$this` reads inside a static method, closure or arrow function.
fn static_this(root: &Node<'_>) -> HashSet<usize> {
    let mut reads = HashSet::new();
    inspect(root, &mut |node| {
        let is_static = match node {
            Node::StmtClassMethod(typed) => has_modifier(typed, "static"),
            Node::ExprClosure(typed) => typed.static_tkn.is_some(),
            Node::ExprArrowFunction(typed) => typed.static_tkn.is_some(),
            _ => false,
        };
        if is_static {
            inspect(node, &mut |child| {
                if is_this(Some(child)) {
                    reads.insert(node_id(child));
                }
                true
            });
        }
        true
    });
    reads
}

/// The items of an array literal without the empty one a trailing comma leaves.
fn array_items<'t, 'a>(array: &'t ExprArray<'a>) -> &'t [Node<'a>] {
    let items = array.items.as_deref().unwrap_or_default();
    if let Some((Node::ExprArrayItem(last), rest)) = items.split_last()
        && last.val.is_none()
        && last.key.is_none()
    {
        return rest;
    }
    items
}

/// Splits `[caller, 'method']` into its caller and method name.
fn callable_parts<'t, 'a>(items: &'t [Node<'a>]) -> Option<(&'t Node<'a>, String)> {
    let [first, second] = items else {
        return None;
    };
    let mut values = [first, second].into_iter().map(|item| {
        let Node::ExprArrayItem(item) = item else {
            return None;
        };
        if item.key.is_some() || item.ellipsis_tkn.is_some() || item.ampersand_tkn.is_some() {
            return None;
        }
        item.val.as_ref()
    });
    let (caller, method) = (values.next()??, values.next()??);

    Some((caller, string_value(method)?))
}

/// The class a string names, `'App\Foo'` or `'\App\Foo'`.
fn string_class(caller: &Node<'_>) -> Option<String> {
    let value = string_value(caller)?.replace("\\\\", "\\");
    Some(value.strip_prefix('\\').unwrap_or(&value).to_string())
}

/// The text between the quotes of a plain string literal.
fn string_value(node: &Node<'_>) -> Option<String> {
    let Node::ScalarString(literal) = node else {
        return None;
    };
    if literal.minus_tkn.is_some() {
        return None;
    }
    let value = text(literal.value);
    let bytes = value.as_bytes();
    if bytes.len() < 2 || (bytes[0] != b'\'' && bytes[0] != b'"') || bytes[bytes.len() - 1] != bytes[0] {
        return None;
    }
    let name = &value[1..value.len() - 1];
    if bytes[0] == b'"' && name.contains(['\\', '$']) {
        return None;
    }
    Some(name.to_string())
}

/// Whether a class is named as written, as opposed to self, static or parent.
fn is_named_class(class: &Node<'_>) -> bool {
    match class {
        Node::Name(name) => match name.parts.as_deref().unwrap_or_default() {
            [part] => !matches!(token_text(part).to_lowercase().as_str(), "self" | "static" | "parent"),
            _ => true,
        },
        Node::NameFullyQualified(_) | Node::NameRelative(_) => true,
        _ => false,
    }
}

/// The `...` argument of a first-class callable.
fn placeholder<'a>(arena: &'a Arena) -> Vec<'a, Node<'a>> {
    let mut arguments = Vec::new_in(arena);
    arguments.push(
        Argument {
            variadic_tkn: Some(tokens::token(arena, TokenId::T_ELLIPSIS, "...")),
            ..Default::default()
        }
        .node(arena),
    );
    arguments
}

fn node_id(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{assert_rule, with_root};

    fn check(source: &str, expected: &str) {
        let mut collector = Collector::new();
        with_root(source, |_, root| collector.collect(root));
        assert_rule(
            &ArrayToFirstClassCallable::with_collector(None, Arc::new(collector)),
            source,
            expected,
        );
    }

    fn keeps(source: &str) {
        check(source, source);
    }

    /// Checks with the classes of a fake `vendor/` the project autoloads through Composer.
    fn check_with_vendor(name: &str, source: &str, expected: &str) {
        let root = std::env::temp_dir().join(format!("rustor-fcc-vendor-{}-{name}", std::process::id()));
        let files = [
            (
                "vendor/composer/autoload_classmap.php",
                "<?php\n\nreturn array(\n    'Illuminate\\\\Support\\\\Arr' => $vendorDir . '/laravel/Arr.php',\n);\n",
            ),
            (
                "vendor/composer/autoload_psr4.php",
                "<?php\n\nreturn array(\n    'yii\\\\' => array($vendorDir . '/yiisoft/yii2'),\n);\n",
            ),
            (
                "vendor/laravel/Arr.php",
                "<?php namespace Illuminate\\Support; class Arr { public static function flatten($array) {} }",
            ),
            (
                "vendor/yiisoft/yii2/helpers/BaseJson.php",
                "<?php namespace yii\\helpers; class BaseJson { public static function decode($json) {} public function encode($value) {} protected static function process($value) {} }",
            ),
        ];
        for (path, content) in files {
            let file = root.join(path);
            std::fs::create_dir_all(file.parent().expect("parent")).expect("create dir");
            std::fs::write(file, content).expect("write");
        }
        let mut collector = Collector::new();
        with_root(source, |_, root| collector.collect(root));
        collector.autoload_vendor(&root);
        assert_rule(
            &ArrayToFirstClassCallable::with_collector(None, Arc::new(collector)),
            source,
            expected,
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn converts_a_class_named_by_a_string_where_a_callable_is_expected() {
        check(
            r"<?php namespace App; class A { public function run($v) { usort($v, ['App\A', 'sort']); usort($v, ['\App\A', 'sort']); $this->set(['App\A', 'sort']); } private static function sort($a, $b) {} private function set(?callable $c) {} public function give(): ?callable { return ['App\A', 'sort']; } }",
            r"<?php namespace App; class A { public function run($v) { usort($v, \App\A::sort(...)); usort($v, \App\A::sort(...)); $this->set(\App\A::sort(...)); } private static function sort($a, $b) {} private function set(?callable $c) {} public function give(): ?callable { return \App\A::sort(...); } }",
        );
    }

    #[test]
    fn keeps_a_class_named_by_a_string_as_data() {
        keeps(
            r"<?php namespace App; class A { public function run() { $route = ['App\A', 'show']; $this->add(['App\A', 'show']); return ['App\A', 'show']; } public static function show() {} private function add(array|callable $r) {} public function give(): array|callable { return ['App\A', 'show']; } }",
        );
        keeps(
            r"<?php namespace App; class A { public function run($v) { usort($v, ['App\B', 'hidden']); usort($v, ['App\B', 'bound']); } } class B { private static function hidden($a, $b) {} public function bound($a, $b) {} }",
        );
    }

    #[test]
    fn converts_a_class_with_a_required_constructor_param_where_a_callable_is_expected() {
        check(
            "<?php class A { public function __construct(private int $d) {} public function run($v) { usort($v, [self::class, 'sort']); return [self::class, 'sort']; } public static function sort($a, $b) {} }",
            "<?php class A { public function __construct(private int $d) {} public function run($v) { usort($v, self::sort(...)); return [self::class, 'sort']; } public static function sort($a, $b) {} }",
        );
    }

    #[test]
    fn leaves_a_nullable_property_untouched() {
        keeps(
            "<?php class A { public function __construct(private ?B $b) {} public function run($items) { return array_map([$this->b, 'format'], $items); } } class B { public function format($item) {} }",
        );
    }

    #[test]
    fn converts_a_method_of_an_object_a_flag_check_proved_set() {
        let class = "class ErrorHandler { public function handleError() { return true; } public static function register(?self $handler = null) { BODY } }";
        let cases = [
            (
                "if ($handlerIsNew = null === $handler) { $handler = new static(); } set_error_handler([$handler, 'handleError']);",
                "if ($handlerIsNew = null === $handler) { $handler = new static(); } set_error_handler($handler->handleError(...));",
            ),
            (
                "$handlerIsNew = null === $handler; if ($handlerIsNew) { $handler = new static(); } set_error_handler([$handler, 'handleError']);",
                "$handlerIsNew = null === $handler; if ($handlerIsNew) { $handler = new static(); } set_error_handler($handler->handleError(...));",
            ),
            (
                "if (!$has = null !== $handler) { $handler = new static(); } set_error_handler([$handler, 'handleError']);",
                "if (!$has = null !== $handler) { $handler = new static(); } set_error_handler($handler->handleError(...));",
            ),
        ];
        for (body, expected) in cases {
            check(
                &format!("<?php {}", class.replace("BODY", body)),
                &format!("<?php {}", class.replace("BODY", expected)),
            );
        }
        keeps(&format!(
            "<?php {}",
            class.replace(
                "BODY",
                "$handlerIsNew = null === $handler; $handler = foo(); if ($handlerIsNew) { $handler = new static(); } set_error_handler([$handler, 'handleError']);"
            )
        ));
    }

    #[test]
    fn converts_a_public_static_method_of_a_vendor_class() {
        check_with_vendor(
            "classmap",
            "<?php use Illuminate\\Support\\Arr; class A { public function run($items) { return array_map([Arr::class, 'flatten'], $items); } }",
            "<?php use Illuminate\\Support\\Arr; class A { public function run($items) { return array_map(Arr::flatten(...), $items); } }",
        );
    }

    #[test]
    fn converts_a_public_static_method_a_vendor_parent_declares() {
        check_with_vendor(
            "parent",
            "<?php class Json extends yii\\helpers\\BaseJson {} class A { public function run($items) { return array_map([Json::class, 'decode'], $items); } }",
            "<?php class Json extends yii\\helpers\\BaseJson {} class A { public function run($items) { return array_map(Json::decode(...), $items); } }",
        );
    }

    #[test]
    fn leaves_a_vendor_method_that_is_not_public_and_static_untouched() {
        let source = "<?php class Json extends yii\\helpers\\BaseJson {} class A { public function run($items) { array_map([Json::class, 'encode'], $items); array_map([Json::class, 'process'], $items); array_map([Json::class, 'missing'], $items); } }";
        check_with_vendor("not-static", source, source);
    }

    #[test]
    fn converts_a_callback_of_array_map() {
        check(
            "<?php class A { public function run($items) { return array_map([$this, 'format'], $items); } private function format($item) {} }",
            "<?php class A { public function run($items) { return array_map($this->format(...), $items); } private function format($item) {} }",
        );
    }

    #[test]
    fn converts_a_callback_in_the_second_position() {
        check(
            "<?php class A { public function run($items) { usort($items, [$this, 'compare']); } public function compare($a, $b) {} }",
            "<?php class A { public function run($items) { usort($items, $this->compare(...)); } public function compare($a, $b) {} }",
        );
    }

    #[test]
    fn converts_the_long_array_syntax() {
        check(
            "<?php class A { public function run($items) { return array_filter($items, array($this, 'keep')); } private function keep($item) {} }",
            "<?php class A { public function run($items) { return array_filter($items, $this->keep(...)); } private function keep($item) {} }",
        );
    }

    #[test]
    fn keeps_the_spacing_before_the_callback() {
        check(
            "<?php class A { public function run($items) { return array_map(\n    [$this, 'format'],\n    $items\n); } private function format($item) {} }",
            "<?php class A { public function run($items) { return array_map(\n    $this->format(...),\n    $items\n); } private function format($item) {} }",
        );
    }

    #[test]
    fn converts_inside_a_non_static_closure() {
        check(
            "<?php class A { public function run($items) { return function () use ($items) { return array_map([$this, 'format'], $items); }; } private function format($item) {} }",
            "<?php class A { public function run($items) { return function () use ($items) { return array_map($this->format(...), $items); }; } private function format($item) {} }",
        );
    }

    #[test]
    fn converts_a_static_method_of_a_final_class_through_self() {
        check(
            "<?php final class A { public function run($items) { return array_map([self::class, 'format'], $items); } private static function format($item) {} }",
            "<?php final class A { public function run($items) { return array_map(self::format(...), $items); } private static function format($item) {} }",
        );
    }

    #[test]
    fn converts_a_public_static_method_through_static() {
        check(
            "<?php class A { public static function run($items) { return array_map([static::class, 'format'], $items); } protected static function format($item) {} }",
            "<?php class A { public static function run($items) { return array_map(static::format(...), $items); } protected static function format($item) {} }",
        );
    }

    #[test]
    fn converts_an_assigned_array() {
        check(
            "<?php class A { public function run() { $callback = [$this, 'format']; } private function format() {} }",
            "<?php class A { public function run() { $callback = $this->format(...); } private function format() {} }",
        );
    }

    #[test]
    fn converts_a_returned_array() {
        check(
            "<?php class A { public function run() { return [$this, 'format']; } private function format() {} }",
            "<?php class A { public function run() { return $this->format(...); } private function format() {} }",
        );
    }

    #[test]
    fn converts_an_argument_to_a_function_not_declaring_its_parameter() {
        check(
            "<?php class A { public function run() { spl_autoload_register([$this, 'load']); } public function load($class) {} }",
            "<?php class A { public function run() { spl_autoload_register($this->load(...)); } public function load($class) {} }",
        );
    }

    #[test]
    fn converts_an_argument_to_a_method_of_an_unknown_object() {
        check(
            "<?php class A { public function run($container) { $container->call([$this, 'format']); } private function format() {} }",
            "<?php class A { public function run($container) { $container->call($this->format(...)); } private function format() {} }",
        );
    }

    #[test]
    fn leaves_a_method_the_class_does_not_declare_untouched() {
        keeps(
            "<?php class A extends B { public function run($items) { return array_map([$this, 'format'], $items); } }",
        );
    }

    #[test]
    fn leaves_another_object_untouched() {
        keeps(
            "<?php class A { public function run($items) { return array_map([$this->formatter, 'format'], $items); } private function format($item) {} }",
        );
    }

    #[test]
    fn converts_self_of_a_non_final_class() {
        check(
            "<?php class A { public function run($items) { return array_map([self::class, 'format'], $items); } public static function format($item) {} }",
            "<?php class A { public function run($items) { return array_map(self::format(...), $items); } public static function format($item) {} }",
        );
    }

    #[test]
    fn converts_self_naming_a_non_static_method() {
        check(
            "<?php final class A { public function run($items) { return array_map([self::class, 'format'], $items); } public function format($item) {} }",
            "<?php final class A { public function run($items) { return array_map(self::format(...), $items); } public function format($item) {} }",
        );
    }

    #[test]
    fn converts_static_naming_a_private_method() {
        check(
            "<?php class A { public function run($items) { return array_map([static::class, 'format'], $items); } private static function format($item) {} }",
            "<?php class A { public function run($items) { return array_map(static::format(...), $items); } private static function format($item) {} }",
        );
    }

    #[test]
    fn leaves_this_in_a_static_method_untouched() {
        keeps(
            "<?php class A { public static function run($items) { return array_map([$this, 'format'], $items); } private function format($item) {} }",
        );
    }

    #[test]
    fn leaves_this_in_a_static_closure_untouched() {
        keeps(
            "<?php class A { public function run($items) { return static fn () => array_map([$this, 'format'], $items); } private function format($item) {} }",
        );
    }

    #[test]
    fn converts_a_named_argument() {
        check(
            "<?php class A { public function run($items) { return array_filter($items, callback: [$this, 'keep']); } private function keep($item) {} }",
            "<?php class A { public function run($items) { return array_filter($items, callback: $this->keep(...)); } private function keep($item) {} }",
        );
    }

    #[test]
    fn converts_a_callable_with_a_comment_dropping_it_as_rector_does() {
        check(
            "<?php class A { public function run($items) { return array_map([$this, /* format */ 'format'], $items); } private function format($item) {} }",
            "<?php class A { public function run($items) { return array_map($this->format(...), $items); } private function format($item) {} }",
        );
    }

    #[test]
    fn leaves_a_parent_method_string_untouched() {
        keeps(
            "<?php class A { public function run($items) { return array_map([$this, 'parent::format'], $items); } private function format($item) {} }",
        );
    }

    #[test]
    fn leaves_code_outside_a_class_untouched() {
        keeps("<?php array_map([$object, 'format'], $items);");
    }

    #[test]
    fn leaves_an_argument_whose_parameter_type_rejects_a_closure() {
        keeps(
            "<?php class B { public function take(array $value) {} } class A { public function run(B $other) { $other->take([$this, 'name']); } public function name() {} }",
        );
    }

    #[test]
    fn leaves_an_argument_the_method_reads_as_an_array() {
        for body in [
            "$object = $callback[0];",
            "[$object, $name] = $callback;",
            "list($object, $name) = $callback;",
            "$this->store($callback);",
            "self::store($callback);",
        ] {
            for param in ["$callback", "callable $callback"] {
                keeps(&format!(
                    "<?php class B {{ public function take($type, {param}) {{ {body} }} private function store($stored) {{ return $stored[1]; }} }} class A {{ public function run(B $other) {{ $other->take(1, [$this, 'name']); $other->take(callback: [$this, 'name'], type: 1); }} public function name() {{}} }}"
                ));
            }
        }
    }

    #[test]
    fn converts_an_argument_the_method_only_calls_or_passes_on() {
        check(
            "<?php class B { public function take($callback, $items) { $callback($items[0]); $this->take($callback, $items); } } class A { public function run(B $other) { $other->take([$this, 'name'], []); } public function name() {} }",
            "<?php class B { public function take($callback, $items) { $callback($items[0]); $this->take($callback, $items); } } class A { public function run(B $other) { $other->take($this->name(...), []); } public function name() {} }",
        );
    }

    #[test]
    fn leaves_an_array_returned_from_a_method_returning_array() {
        keeps("<?php class A { public function run(): array { return [$this, 'name']; } public function name() {} }");
    }

    #[test]
    fn leaves_a_callback_keyed_config_value() {
        keeps(
            "<?php class A { public function run() { return ['callback' => [$this, 'name']]; } public function name() {} }",
        );
    }

    #[test]
    fn leaves_a_private_method_of_another_object() {
        keeps(
            "<?php class B { private function name() {} } class A { public function run() { $other = new B(); return [$other, 'name']; } }",
        );
    }

    #[test]
    fn converts_a_public_static_method_of_another_class() {
        check(
            "<?php class B { public static function name() {} public function other() {} } class A { public function run() { $first = [B::class, 'name']; $second = [B::class, 'other']; } }",
            "<?php class B { public static function name() {} public function other() {} } class A { public function run() { $first = B::name(...); $second = [B::class, 'other']; } }",
        );
    }

    #[test]
    fn converts_a_public_static_method_of_a_built_in_class() {
        check(
            "<?php $s->factory([\\Closure::class, 'fromCallable']);",
            "<?php $s->factory(\\Closure::fromCallable(...));",
        );
    }

    #[test]
    fn leaves_a_built_in_method_that_is_not_static_untouched() {
        let source = "<?php $s->factory([\\Closure::class, 'call']); $t->factory([\\ArrayObject::class, 'count']);";
        check(source, source);
    }

    #[test]
    fn leaves_a_handler_of_on_and_off_untouched() {
        keeps(
            "<?php class A { public function run($config) { $config->on(Config::EVENT_ADD_ITEM, [$this, 'onStart'], ['label' => 'adding'], false); $config->off(Config::EVENT_ADD_ITEM, [$this, 'onStart']); } public function onStart($event) {} }",
        );
    }

    #[test]
    fn leaves_a_handler_of_a_nullsafe_off_untouched() {
        keeps(
            "<?php class A { public function run($response) { $response?->off(Response::EVENT_AFTER_PREPARE, [$this, 'handleResponse']); } public function handleResponse($event) {} }",
        );
    }

    #[test]
    fn leaves_a_handler_of_static_on_and_off_untouched() {
        keeps(
            "<?php class A { public function setUp() { Event::on(Dashboard::class, Dashboard::EVENT_REGISTER, [$this, 'register']); } public function tearDown() { Event::off(Dashboard::class, Dashboard::EVENT_REGISTER, [$this, 'register']); } public function register($event) {} }",
        );
    }

    #[test]
    fn leaves_a_listener_of_symfony_dispatcher_untouched() {
        keeps(
            "<?php class A { public function run($dispatcher) { $dispatcher->addListener('kernel.request', [$this, 'onRequest']); $dispatcher->removeListener('kernel.request', [$this, 'onRequest']); } public function onRequest($event) {} }",
        );
    }

    #[test]
    fn leaves_the_handlers_of_a_behavior_events_method_untouched() {
        keeps(
            "<?php class A extends Behavior { public function events(): array { return [Element::EVENT_AFTER_PROPAGATE => [$this, 'handleSave'], Element::EVENT_AFTER_DELETE => [$this, 'handleDelete']]; } public function handleSave($event) {} public function handleDelete($event) {} }",
        );
    }

    #[test]
    fn converts_an_action_of_define_actions() {
        check(
            "<?php class A { protected function defineActions(): array { return ['remove-2fa' => [$this, 'remove2fa']]; } public function remove2fa() {} }",
            "<?php class A { protected function defineActions(): array { return ['remove-2fa' => $this->remove2fa(...)]; } public function remove2fa() {} }",
        );
    }

    #[test]
    fn leaves_a_listener_of_laravel_event_fake_untouched() {
        keeps(
            "<?php class PostEventSubscriber { public static function handlePostCreated($event) {} public function subscribe(Dispatcher $events) { $events->listen('post-created', [PostEventSubscriber::class, 'handlePostCreated']); } } class A { public function run() { Event::assertListening('post-created', [PostEventSubscriber::class, 'handlePostCreated']); } }",
        );
    }

    #[test]
    fn leaves_an_argument_of_with_on_a_mock_untouched() {
        keeps(
            "<?php class ATest { public function test($mock) { $mock->expects($this->once())->method('call')->with([$this, 'run']); $mock->shouldReceive('call')->once()->with([$this, 'run'], []); $mock->expects('call')->with([$this, 'run']); $mock->received('call')->times(1)->with([$this, 'run'], []); } public function run() {} }",
        );
    }

    #[test]
    fn converts_an_argument_of_with_on_another_object() {
        check(
            "<?php class A { public function test($query) { $query->latest()->with([$this, 'run']); } public function run() {} }",
            "<?php class A { public function test($query) { $query->latest()->with($this->run(...)); } public function run() {} }",
        );
    }

    #[test]
    fn leaves_a_map_of_as_collection_cast_untouched() {
        keeps(
            "<?php class FluentWithCallback { public static function make() {} } class A { protected function casts(): array { return ['collection' => AsCollection::of([FluentWithCallback::class, 'make']), 'custom' => AsCollection::using(CustomCollection::class, [FluentWithCallback::class, 'make'])]; } }",
        );
    }

    #[test]
    fn converts_a_callable_of_gate_define_once_and_group_by() {
        check(
            "<?php class MyClass { public static function staticRand() {} } class A { public function run($gate, $data) { $gate->define('foo', [MyClass::class, 'staticRand']); once([MyClass::class, 'staticRand']); $data->groupBy([$this, 'sortByRating']); } public function sortByRating() {} }",
            "<?php class MyClass { public static function staticRand() {} } class A { public function run($gate, $data) { $gate->define('foo', MyClass::staticRand(...)); once(MyClass::staticRand(...)); $data->groupBy($this->sortByRating(...)); } public function sortByRating() {} }",
        );
    }

    #[test]
    fn converts_a_multi_line_callable_with_a_trailing_comma() {
        check(
            "<?php class CacheTokenParser { public function parse() { $nodes['body'] = $this->parser->subparse([\n            $this,\n            'decideCacheEnd',\n        ], true); } public function decideCacheEnd(Token $token): bool {} }",
            "<?php class CacheTokenParser { public function parse() { $nodes['body'] = $this->parser->subparse($this->decideCacheEnd(...), true); } public function decideCacheEnd(Token $token): bool {} }",
        );
    }

    #[test]
    fn converts_an_object_also_read_as_an_array_item() {
        check(
            "<?php class R { public function saveTag() {} } class A { public function run() { $resolver = new R(); $inputs = [$resolver, [$resolver]]; return ['resolve' => [$resolver, 'saveTag']]; } }",
            "<?php class R { public function saveTag() {} } class A { public function run() { $resolver = new R(); $inputs = [$resolver, [$resolver]]; return ['resolve' => $resolver->saveTag(...)]; } }",
        );
    }

    #[test]
    fn leaves_an_object_destructured_into_untouched() {
        keeps(
            "<?php class R { public function saveTag() {} } class A { public function run($list) { $resolver = new R(); [$resolver] = $list; return [$resolver, 'saveTag']; } }",
        );
    }

    #[test]
    fn converts_an_object_typed_by_a_var_tag() {
        check(
            "<?php class AssetResolver { public function saveAsset() {} } class Asset { public static function createSaveMutation(): array { /** @var AssetResolver $resolver */\n        $resolver = Craft::createObject(AssetResolver::class); return ['resolve' => [$resolver, 'saveAsset']]; } }",
            "<?php class AssetResolver { public function saveAsset() {} } class Asset { public static function createSaveMutation(): array { /** @var AssetResolver $resolver */\n        $resolver = Craft::createObject(AssetResolver::class); return ['resolve' => $resolver->saveAsset(...)]; } }",
        );
    }

    #[test]
    fn leaves_an_object_typed_by_a_var_tag_of_another_variable_untouched() {
        keeps(
            "<?php class AssetResolver { public function saveAsset() {} } class Asset { public static function create(): array { /** @var AssetResolver $other */\n        $resolver = Craft::createObject(AssetResolver::class); return ['resolve' => [$resolver, 'saveAsset']]; } }",
        );
    }

    #[test]
    fn converts_a_public_method_of_an_anonymous_class() {
        check(
            "<?php class ExtensionTest { public function testSandbox(): void { $obj = new class() { public function getSecret(): string {} private function hidden() {} }; $argSets = [[[$obj, 'getSecret']], [[$obj, 'hidden']]]; } }",
            "<?php class ExtensionTest { public function testSandbox(): void { $obj = new class() { public function getSecret(): string {} private function hidden() {} }; $argSets = [[$obj->getSecret(...)], [[$obj, 'hidden']]]; } }",
        );
    }

    #[test]
    fn converts_an_object_a_template_factory_creates() {
        check(
            "<?php class Craft { /**\n * @template T\n * @param class-string<T>|array{class:class-string<T>}|callable():T $type\n * @return T\n */\n public static function createObject($type, array $params = []) {} } class EntryResolver { public function deleteEntry() {} } class Entry { public static function getMutations(): array { $resolver = Craft::createObject(EntryResolver::class); return ['resolve' => [$resolver, 'deleteEntry']]; } }",
            "<?php class Craft { /**\n * @template T\n * @param class-string<T>|array{class:class-string<T>}|callable():T $type\n * @return T\n */\n public static function createObject($type, array $params = []) {} } class EntryResolver { public function deleteEntry() {} } class Entry { public static function getMutations(): array { $resolver = Craft::createObject(EntryResolver::class); return ['resolve' => $resolver->deleteEntry(...)]; } }",
        );
    }

    #[test]
    fn leaves_an_object_of_a_factory_without_template_untouched() {
        keeps(
            "<?php class Craft { /**\n * @param class-string $type\n * @return object\n */\n public static function createObject($type) {} } class EntryResolver { public function deleteEntry() {} } class Entry { public static function getMutations(): array { $resolver = Craft::createObject(EntryResolver::class); return ['resolve' => [$resolver, 'deleteEntry']]; } }",
        );
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php class A { public function run($items) { return array_map([$this, 'format'], $items); } private function format($item) {} }";
        let mut collector = Collector::new();
        with_root(source, |_, root| collector.collect(root));
        assert_rule(
            &ArrayToFirstClassCallable::with_collector(Some(Version::new(8, 0)), Arc::new(collector)),
            source,
            source,
        );
    }

    #[test]
    fn keeps_an_array_compared_with_another_callable() {
        for compared in [
            "$callable === [$this, 'name']",
            "[$this, 'name'] != $callable",
            "match ($callable) { [$this, 'name'] => 1, default => 2 }",
            "in_array([$this, 'name'], $callables, true)",
            "\\array_search($callable, [[$this, 'name']], true)",
            "array_search(haystack: $callables, needle: [$this, 'name'])",
        ] {
            keeps(&format!(
                "<?php\nfinal class Some\n{{\n    public function run($callable, $callables) {{ return {compared}; }}\n    public function name() {{}}\n}}"
            ));
        }
        keeps(
            "<?php\nfinal class Some\n{\n    public function run($callable) { switch ($callable) { case [$this, 'name']: return 1; } }\n    public function name() {}\n}",
        );
    }
}
