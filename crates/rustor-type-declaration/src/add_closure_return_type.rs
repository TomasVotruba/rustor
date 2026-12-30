//! Adds a return type to a closure whose every return yields a value of one
//! type its syntax fixes: a literal, a cast, `+`, `-`, `*` or `%` over numbers
//! or untyped parameters with `int` and `float` joined in PHPStan's order, `/`
//! or `**` that a float makes a float, a bool expression, a native function call by the
//! return type PHPStan knows, a returned closure, a concatenation, `new` of a
//! named class, printed fully qualified, `new self`/`new parent` (and `new static` on PHP 8.0+)
//! inside a class-like, a scalar typed parameter the body never writes, a
//! local variable by its last `=` or `.=` statement in a block enclosing the
//! read, a ternary whose branches share a type, a
//! `$this->name` read of a natively typed property in a closure bound to the
//! class, an array variable, a call to a static method of a named class the
//! project declares with a scalar, class or `self` return type, or on PHP 8.0+
//! a method of a known native class called on a local assigned a `new` of it.
//! A `preg_replace_callback()` callback without flags reads its matches as
//! strings: `$matches[0]`, or any offset with a string `??` fallback.
//! Variables captured by `use` are typed as the method or function creating
//! the closure knows them: a typed parameter, or a local assigned once ahead.
//! A returned variable narrowed first by `assert($value instanceof Foo)`, an
//! `if (!$value instanceof Foo)` that throws, or inside a PHPUnit test case
//! `assertInstanceOf(Foo::class, $value)`, is typed `Foo`. Otherwise the returns
//! are typed as the arrow function rule types its expression - typed
//! parameters, a local assigned a `new` once, method calls by their declared
//! return types, `null`, a property of a variable a ternary narrows with
//! instanceof, on PHP 8.2+ also through an interface's
//! `@phpstan-require-extends` class, else the type the flow pass proves - joined in the order they appear, as Rector
//! does; never `mixed`. `str_replace()` on a parameter PHPStan reads as mixed is `array|string`.
//! Every path must return. Requires PHP 7.0+; the `object` type
//! needs 7.2+.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use php_parser::ast::{
    ExprClassConstFetch, ExprClosure, ExprFunctionCall, ExprMethodCall, ExprNew, ExprPropertyFetch, ExprStaticCall,
    Node, StmtReturn,
};
use php_parser::position::Position;
use php_parser::version::Version;
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::{Collector, Method};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::arraydoc::class_name;
use rustor_base::rule::internal::arrayvariable;
use rustor_base::rule::internal::boolexpr;
use rustor_base::rule::internal::byrefvariable::ByRefVariables;
use rustor_base::rule::internal::callarg::is_first_class_callable;
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::flow::{Type, TypeMap};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::infer;
use rustor_base::rule::internal::methodreturn;
use rustor_base::rule::internal::nativefunction;
use rustor_base::rule::internal::nodeutil::{has_modifier, has_return_annotation, identifier_name, text};
use rustor_base::rule::internal::nodewalk::{comment_text, inspect, inspect_mut, leading_token, token_comments};
use rustor_base::rule::internal::nullargument;
use rustor_base::rule::internal::phpunit::TestClasses;
use rustor_base::rule::internal::variablescope::has_hidden_access;

use crate::add_arrow_function_return_type::{
    Members, Php, Scope, TypeResolver, array_map_items, arrow_function_scopes, declared_members, function_call_type,
    is_json_encode_throwing_branch, is_never_null, object_cast_type, object_parameter_types, parameter_types,
    passed_callbacks, proven_members as flow_members, render, replaces_in_mixed, subject, untyped_parameters,
};

/// Types closures returning one syntax-fixed type.
#[derive(Default)]
pub struct AddClosureReturnType {
    php_version: Option<Version>,
    collector: Option<Arc<Collector>>,
    class_registry: Option<Arc<Registry>>,
}

impl AddClosureReturnType {
    /// Also reads the return types of static methods declared in other files.
    pub fn with_collector(php_version: Option<Version>, collector: Option<Arc<Collector>>) -> Self {
        AddClosureReturnType {
            php_version,
            collector,
            class_registry: None,
        }
    }

    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }

    fn allows(&self, major: u64, minor: u64) -> bool {
        self.php_version
            .is_none_or(|version| !version.less(&Version::new(major, minor)))
    }
}

/// The declared type of each property a closure bound to the class may read
/// through `$this`, qualified; None for a type no closure may declare.
type PropertyTypes = HashMap<String, Option<String>>;

/// What the closures of a file know of their surroundings, by address.
#[derive(Default)]
struct ClosureScopes {
    in_class_like: HashSet<usize>,
    this_properties: HashMap<usize, Rc<PropertyTypes>>,
    in_test_case: HashSet<usize>,
    in_trait: HashSet<usize>,
    /// Closures inside a mixin method, one returning only closures, with the
    /// lowercased names of the mixin methods of the same class-like.
    mixin_methods: HashMap<usize, Rc<HashSet<String>>>,
}

fn closure_address(closure: &ExprClosure<'_>) -> usize {
    std::ptr::from_ref(closure) as usize
}

impl Rule for AddClosureReturnType {
    fn name(&self) -> &'static str {
        "add-closure-return-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if !self.allows(7, 0) {
            return false;
        }
        let object_allowed = self.allows(7, 2);
        let static_allowed = self.allows(8, 0);
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let scopes = closure_scopes(root, &test_classes);
        let class_scopes = arrow_function_scopes(root);
        let no_scope = Scope::default();
        let php = Php {
            php80: static_allowed,
            never: self.allows(8, 1),
            php82: self.allows(8, 2),
        };
        let captured = captured_types(root, php, self.collector.as_deref());
        let flow = context.types(root, self.collector.as_deref());
        let inferred = if has_untyped_closure(root) {
            infer::returned_members(root, context, self.class_registry.as_deref(), self.collector.as_deref())
        } else {
            HashMap::new()
        };
        let match_callbacks = match_callbacks(root);
        let mapped_items = array_map_items(root);
        let passed = passed_callbacks(root, &flow);
        let no_properties = PropertyTypes::new();
        let by_ref_variables = ByRefVariables::collect(root);
        let var_tagged = var_tagged_variables(root);
        let mut changed = false;

        inspect_mut(root, &mut |node| {
            let Node::ExprClosure(closure) = node else {
                return true;
            };
            if closure.return_type.is_some() || closure.ampersand_tkn.is_some() {
                return true;
            }
            if has_return_annotation(closure.static_tkn) || has_return_annotation(closure.function_tkn) {
                return true;
            }
            let address = closure_address(closure);
            let statements = closure.stmts.as_deref().unwrap_or_default();
            if statements.iter().any(methodreturn::contains_yield) {
                return true;
            }
            let returns: Vec<_> = statements.iter().flat_map(methodreturn::collect_returns).collect();
            if returns.is_empty()
                || !statements
                    .last()
                    .is_some_and(|last| methodreturn::always_returns(last) || never_completes(last, &flow))
            {
                return true;
            }
            // the value can be changed from outside, e.g. after the closure is created; isset() and empty() stay bool
            if returns
                .iter()
                .filter_map(|node| node.expr.as_ref())
                .any(|expr| by_ref_variables.mentioned_outside_isset(expr))
            {
                return true;
            }
            // a closure of a mixin is bound to another object, where `$this->method()` is a macro of that object
            if scopes
                .mixin_methods
                .get(&address)
                .is_some_and(|methods| calls_mixin_method(&returns, methods))
            {
                return true;
            }
            let relative_allowed = scopes.in_class_like.contains(&address);
            let own_captured = captured.get(&address);
            let mut parameter_types = methodreturn::scalar_parameter_types(closure.params.as_deref());
            for (name, type_name) in own_captured.iter().flat_map(|captured| &captured.scalars) {
                if !type_name.starts_with('?') {
                    parameter_types.insert(name.clone(), type_name.clone());
                }
            }
            let scope = class_scopes.get(&address).unwrap_or(&no_scope);
            let this_class = (scope.this_bound && closure.static_tkn.is_none())
                .then(|| scope.class.clone())
                .flatten();
            let hidden_access = statements.iter().any(has_hidden_access) || statements.iter().any(contains_goto);
            let matches_parameter = match_callbacks.get(&address).filter(|(name, _)| {
                !hidden_access && reads_only_offsets(statements, name, self.collector.as_deref(), this_class.as_deref())
            });
            let (offset_matches_parameter, matches_parameter) = match matches_parameter {
                Some((name, true)) => (Some(name.clone()), None),
                Some((name, false)) => (None, Some(name.clone())),
                None => (None, None),
            };
            let mut classifier = ReturnClassifier {
                matches_parameter,
                offset_matches_parameter,
                documented_strings: own_captured
                    .map(|captured| captured.documented_strings.clone())
                    .unwrap_or_default(),
                this_class,
                parameter_types,
                untyped_parameters: untyped_parameters(closure.params.as_deref().unwrap_or_default(), &|name| {
                    statements
                        .iter()
                        .any(|statement| methodreturn::is_written(statement, name))
                }),
                hidden_access,
                references: reference_names(closure),
                statements,
                relative_allowed,
                this_properties: scopes
                    .this_properties
                    .get(&address)
                    .map_or(&no_properties, |properties| &**properties),
                static_allowed,
                collector: self.collector.as_deref(),
                native_methods: static_allowed,
            };
            let mut resolver = closure_resolver(
                closure,
                &returns,
                scope,
                relative_allowed,
                php,
                self.collector.as_deref(),
            );
            if let Some(own_captured) = own_captured {
                resolver.parameter_types.extend(own_captured.scalars.clone());
                resolver.object_parameters.extend(own_captured.objects.clone());
            }
            if let Some(items) = mapped_items.get(&address) {
                items.type_parameter(&mut classifier.untyped_parameters, &mut classifier.parameter_types);
                items.type_parameter(&mut resolver.untyped_parameters, &mut resolver.parameter_types);
            }
            let narrowed = narrowed_instance_type(
                closure,
                &returns,
                scopes.in_test_case.contains(&address),
                scopes.in_trait.contains(&address),
                &resolver,
            );
            // only `true` returned is `true` from PHP 8.2
            let only_true = php.php82
                && returns
                    .iter()
                    .all(|node| node.expr.as_ref().is_some_and(boolexpr::is_true));
            // `str_replace()` on a parameter PHPStan reads as mixed is typed as declared
            let replaces_mixed = !passed.contains(&address)
                && returns.iter().all(|node| {
                    node.expr
                        .as_ref()
                        .is_some_and(|expr| replaces_in_mixed(expr, &resolver))
                });
            // every return an `(object)` cast: the one class the flow pass reads, or none
            let object_casts: Option<Vec<Option<String>>> = returns
                .iter()
                .map(|node| object_cast_type(node.expr.as_ref()?, &flow))
                .collect();
            let type_name = match narrowed {
                Some(narrowed) => narrowed,
                None if only_true => Some("true".to_string()),
                None if replaces_mixed => Some("array|string".to_string()),
                None if object_casts.is_some() => object_casts
                    .unwrap_or_default()
                    .into_iter()
                    .reduce(|known, other| known.filter(|known| Some(known) == other.as_ref()))
                    .flatten(),
                None => classifier
                    .resolve_returns(&returns)
                    .or_else(|| arrayvariable::resolve_return_type_in(&returns, statements))
                    .or_else(|| resolved_type(&returns, &resolver, php))
                    .or_else(|| {
                        // PHPStan reads the matches by the pattern, and `assertInstanceOf()` only in a test case
                        let wide = !match_callbacks.contains_key(&address)
                            && (scopes.in_test_case.contains(&address)
                                || !asserts_returned_instance(statements, &returns));
                        proven_type(&returns, &resolver, &flow, &var_tagged, php, wide)
                    })
                    .or_else(|| {
                        self.allows(7, 1)
                            .then(|| classifier.resolve_nullable_returns(&returns))
                            .flatten()
                    })
                    .or_else(|| {
                        // Rector declares any arrays the returns hold as `array`
                        let is_array = |node: &&StmtReturn<'_>| {
                            node.expr
                                .as_ref()
                                .is_some_and(|expr| methodreturn::is_proven_array(expr, &flow))
                        };
                        returns.iter().all(is_array).then(|| "array".to_string())
                    })
                    .or_else(|| proven_new_locals(statements, &returns, &inferred, php)),
            };
            let Some(mut type_name) = type_name else {
                return true;
            };
            let never_null = |node: &&StmtReturn<'_>| node.expr.as_ref().is_some_and(|expr| is_never_null(expr, &flow));
            if returns.iter().all(never_null) {
                type_name = without_null(&type_name).to_string();
            }
            if without_null(&type_name) == "object" && !object_allowed {
                return true;
            }
            closure.return_type = Some(methodreturn::type_identifier(context.arena, &type_name));
            changed = true;
            true
        });
        changed
    }
}

fn has_untyped_closure(root: &Node<'_>) -> bool {
    let mut found = false;
    inspect(root, &mut |node| {
        found |= matches!(node, Node::ExprClosure(closure) if closure.return_type.is_none());
        !found
    });
    found
}

/// The class, or the union of classes, of returned locals the body assigns a `new` once, as the flow pass proves
/// them at the return: one passed on to a method taking it by value stays that class.
fn proven_new_locals(
    statements: &[Node<'_>],
    returns: &[&StmtReturn<'_>],
    inferred: &HashMap<usize, infer::Members>,
    php: Php,
) -> Option<String> {
    let mut members = infer::Members::new();
    for return_node in returns {
        let expr = return_node.expr.as_ref()?;
        let name = match expr {
            Node::ExprVariable(variable) => identifier_name(variable.name.as_ref())?,
            _ => return None,
        };
        if !is_assigned_new_once(statements, name) {
            return None;
        }
        members.extend(inferred.get(&std::ptr::from_ref(expr).addr())?.iter().cloned());
    }
    if !members.iter().all(|member| member.starts_with('\\')) {
        return None;
    }
    let type_name = infer::type_text(&members)?;
    (php.php80 || !type_name.contains('|')).then_some(type_name)
}

/// Whether the only write of a local is a top-level `$name = new ...;` statement.
fn is_assigned_new_once(statements: &[Node<'_>], name: &str) -> bool {
    let writes: usize = statements
        .iter()
        .map(|statement| methodreturn::body_write_count(statement, name))
        .sum();
    writes == 1
        && statements.iter().any(|statement| {
            matches!(statement, Node::StmtExpression(expression)
                if matches!(&expression.expr, Some(Node::ExprAssign(assign))
                    if is_variable_named(assign.var.as_ref(), name) && matches!(assign.expr, Some(Node::ExprNew(_)))))
        })
}

/// A rendered type without its null: `T` for `?T`, `A|B` for `A|B|null`.
fn without_null(type_name: &str) -> &str {
    type_name
        .strip_prefix('?')
        .or_else(|| type_name.strip_suffix("|null"))
        .unwrap_or(type_name)
}

/// The types of the variables a closure captures by value from the method or
/// function it is declared in, by name with its `$`: scalars as the
/// parameter types map holds them, objects as the class, `?` prefixed when
/// nullable.
#[derive(Default)]
struct Captured {
    scalars: HashMap<String, String>,
    objects: HashMap<String, String>,
    /// Untyped parameters the method documents `@param string`, which PHPStan reads as a string.
    documented_strings: HashSet<String>,
}

/// The variables each closure declared directly in a method or function body
/// captures by `use ($name)`, whose type is known where the closure is
/// created: a typed parameter the body never writes, or a local assigned once,
/// by a top-level statement ahead of the closure, a value of one known type.
/// The variable must not be bound by reference or passed to a call that could
/// take it so.
fn captured_types(root: &Node<'_>, php: Php, collector: Option<&Collector>) -> HashMap<usize, Captured> {
    let mut captured = HashMap::new();
    let mut visit = |params: &[Node<'_>],
                     statements: &[Node<'_>],
                     doc: &str,
                     class: Option<&String>,
                     this_bound: bool| {
        if statements.iter().any(has_hidden_access) {
            return;
        }
        let written = |name: &str| {
            statements
                .iter()
                .any(|statement| methodreturn::is_written(statement, name))
        };
        let resolver = TypeResolver {
            parameter_types: parameter_types(params, &written),
            untyped_parameters: HashSet::new(),
            object_parameters: object_parameter_types(params, &written),
            relative_allowed: class.is_some(),
            static_allowed: php.php80,
            class: class.cloned(),
            this_class: class.filter(|_| this_bound).cloned(),
            interface_properties: php.php82,
            collector,
        };
        for (index, statement) in statements.iter().enumerate() {
            for closure in direct_closures(statement) {
                let mut types = Captured::default();
                for closure_use in closure.uses.iter().flatten() {
                    let Node::ExprClosureUse(closure_use) = closure_use else {
                        continue;
                    };
                    let Some(name) = variable_name(closure_use.var.as_ref()).map(|name| format!("${name}")) else {
                        continue;
                    };
                    if closure_use.ampersand_tkn.is_some()
                        || closure
                            .stmts
                            .iter()
                            .flatten()
                            .any(|inner| methodreturn::is_written(inner, &name))
                    {
                        continue;
                    }
                    if is_documented_string(params, doc, &name) && !written(&name) {
                        types.documented_strings.insert(name.clone());
                    }
                    let members = if let Some(type_name) = resolver.parameter_types.get(&name) {
                        Members::from([type_name.clone()])
                    } else if let Some(class) = resolver.object_parameters.get(&name) {
                        Members::from([class.clone()])
                    } else if !params.iter().any(|parameter| {
                        matches!(parameter, Node::Parameter(parameter) if is_variable_named(parameter.var.as_ref(), &name))
                    }) && let Some(members) = assigned_once_type(statements, index, &name, &resolver)
                    {
                        members
                    } else {
                        continue;
                    };
                    if statements.iter().any(|inner| binds_by_reference(inner, &name))
                        || statements
                            .iter()
                            .any(|inner| passes_by_reference(inner, &name, collector, resolver.this_class.as_deref()))
                    {
                        continue;
                    }
                    let mut values = members.iter().filter(|member| *member != "null");
                    let (Some(value), None) = (values.next(), values.next()) else {
                        continue;
                    };
                    let prefix = if members.contains("null") { "?" } else { "" };
                    if value.starts_with('\\') {
                        types.objects.insert(name, format!("{prefix}{value}"));
                    } else if ["int", "float", "string", "bool", "array"].contains(&value.as_str()) {
                        types.scalars.insert(name, format!("{prefix}{value}"));
                    }
                }
                captured.insert(closure_address(closure), types);
            }
        }
    };
    inspect(root, &mut |node| {
        let (statements, name) = match node {
            Node::StmtClass(class) => (
                class.stmts.as_deref(),
                attributes_resolved_name(&class.attributes).map(|name| format!("\\{}", name.trim_start_matches('\\'))),
            ),
            // the class using a trait is unknown
            Node::StmtTrait(declaration) => (declaration.stmts.as_deref(), None),
            Node::StmtFunction(function) => {
                visit(
                    function.params.as_deref().unwrap_or_default(),
                    function.stmts.as_deref().unwrap_or_default(),
                    "",
                    None,
                    false,
                );
                return true;
            }
            _ => return true,
        };
        for statement in statements.unwrap_or_default() {
            let Node::StmtClassMethod(method) = statement else {
                continue;
            };
            let Some(Node::StmtStmtList(body)) = &method.stmt else {
                continue;
            };
            let doc = docblock::doc_comment(docblock::method_leading_token(method)).map_or("", |(_, doc)| doc);
            visit(
                method.params.as_deref().unwrap_or_default(),
                body.stmts.as_deref().unwrap_or_default(),
                doc,
                name.as_ref(),
                !has_modifier(method, "static"),
            );
        }
        true
    });
    captured
}

/// Whether the parameter of the name, with its `$`, is untyped and documented `@param string`.
fn is_documented_string(params: &[Node<'_>], doc: &str, name: &str) -> bool {
    let untyped = params.iter().any(|parameter| {
        matches!(parameter, Node::Parameter(parameter)
            if parameter.r#type.is_none() && parameter.variadic_tkn.is_none() && parameter.ampersand_tkn.is_none()
                && is_variable_named(parameter.var.as_ref(), name))
    });
    untyped
        && docblock::parse(doc)
            .params
            .iter()
            .any(|tag| tag.name == name && tag.r#type.eq_ignore_ascii_case("string"))
}

/// The closures a statement declares outside any nested function-like or
/// class, whose `use` reads the statement's own scope.
fn direct_closures<'t, 'a>(statement: &'t Node<'a>) -> Vec<&'t ExprClosure<'a>> {
    let mut closures = Vec::new();
    inspect(statement, &mut |node| match node {
        Node::ExprClosure(closure) => {
            closures.push(&**closure);
            false
        }
        Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => false,
        _ => true,
    });
    closures
}

/// The type of a local the body writes once, by a top-level `$name = value;`
/// statement ahead of the statement at index, without a `@var` tag.
fn assigned_once_type(
    statements: &[Node<'_>],
    index: usize,
    name: &str,
    resolver: &TypeResolver<'_>,
) -> Option<Members> {
    let writes: usize = statements
        .iter()
        .map(|statement| methodreturn::write_count_in(statement, name))
        .sum();
    if writes != 1 {
        return None;
    }
    statements[..index].iter().find_map(|statement| {
        let Node::StmtExpression(expression) = statement else {
            return None;
        };
        let Some(Node::ExprAssign(assign)) = &expression.expr else {
            return None;
        };
        if !is_variable_named(assign.var.as_ref(), name) || comment_text(statement).contains("@var") {
            return None;
        }
        let value = assign.expr.as_ref()?;
        resolver
            .resolve(value)
            .or_else(|| this_trait_call_type(value, resolver))
    })
}

/// Types `$this->name()` by the return type a trait the class uses declares
/// for the method, when that is a plain type other than `self` or `static`.
fn this_trait_call_type(expr: &Node<'_>, resolver: &TypeResolver<'_>) -> Option<Members> {
    let Node::ExprMethodCall(call) = expr else {
        return None;
    };
    if !is_variable_named(call.var.as_ref(), "$this")
        || is_first_class_callable(call.args.as_deref().unwrap_or_default())
    {
        return None;
    }
    let method = resolver
        .collector?
        .trait_method(resolver.this_class.as_ref()?, identifier_name(call.method.as_ref())?)?;
    if method.is_static || method.returns_self || method.return_type.text.eq_ignore_ascii_case("static") {
        return None;
    }
    declared_members(&method.return_type.source)
}

/// Whether a call takes the variable as an argument where it could be bound
/// by reference. Safe are only calls whose signature is known: a native
/// function, a static call naming its class, or a `$this` call inside a known
/// class.
/// Nested closures and functions are left out, they hold a copy.
fn passes_by_reference(
    statement: &Node<'_>,
    name: &str,
    collector: Option<&Collector>,
    this_class: Option<&str>,
) -> bool {
    let mut passed = false;
    inspect(statement, &mut |node| {
        let arguments = match node {
            Node::ExprMethodCall(call) => call.args.as_deref(),
            Node::ExprNullsafeMethodCall(call) => call.args.as_deref(),
            Node::ExprStaticCall(call) => call.args.as_deref(),
            Node::ExprNew(new) => new.args.as_deref(),
            Node::ExprFunctionCall(call) => call.args.as_deref(),
            // a nested scope gets its own copy
            Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => {
                return false;
            }
            _ => return !passed,
        };
        for (position, argument) in arguments.unwrap_or_default().iter().enumerate() {
            let Node::Argument(argument) = argument else {
                continue;
            };
            if !is_variable_named(argument.expr.as_ref(), name) {
                continue;
            }
            passed |= argument.name.is_some()
                || argument.variadic_tkn.is_some()
                || call_takes_by_reference(node, position, collector, this_class);
        }
        !passed
    });
    passed
}

/// Whether a call may take the argument at the position by reference: true
/// unless the signature is known, of a native function or a method
/// [`known_method`] finds.
fn call_takes_by_reference(
    call: &Node<'_>,
    position: usize,
    collector: Option<&Collector>,
    this_class: Option<&str>,
) -> bool {
    let at = |by_reference: bool, variadic: bool, index: usize| {
        by_reference && (index == position || (variadic && index < position))
    };
    if let Node::ExprFunctionCall(function) = call {
        let Some(part) = funccall::single_name_part(function.function.as_ref()) else {
            return true;
        };
        return nativefunction::parameters(text(part.value)).is_none_or(|parameters| {
            parameters
                .iter()
                .enumerate()
                .any(|(index, parameter)| at(parameter.by_reference, parameter.variadic, index))
        });
    }
    known_method(call, collector, this_class).is_none_or(|method| {
        method
            .params
            .iter()
            .enumerate()
            .any(|(index, parameter)| at(parameter.by_reference, parameter.variadic, index))
    })
}

/// The signature of a static call naming its class, or of a `$this` call
/// inside a known class, own, inherited or from a trait.
fn known_method<'c>(call: &Node<'_>, collector: Option<&'c Collector>, this_class: Option<&str>) -> Option<&'c Method> {
    let collector = collector?;
    match call {
        Node::ExprStaticCall(call) => {
            let class = call.class.as_ref()?;
            if !matches!(class, Node::Name(_) | Node::NameFullyQualified(_)) {
                return None;
            }
            collector.declared_method(&class_name(class)?, identifier_name(call.call.as_ref())?)
        }
        Node::ExprMethodCall(call) if is_variable_named(call.var.as_ref(), "$this") => {
            let class = this_class?;
            let method_name = identifier_name(call.method.as_ref())?;
            collector
                .declared_method(class, method_name)
                .or_else(|| collector.trait_method(class, method_name))
        }
        _ => None,
    }
}

/// The closures passed as the callback of `preg_replace_callback()` without
/// flags or with `PREG_OFFSET_CAPTURE` alone, by address, with the name of the
/// by-value parameter receiving the matches, untyped or typed `array`, and
/// whether each match comes with its offset.
fn match_callbacks(root: &Node<'_>) -> HashMap<usize, (String, bool)> {
    let mut callbacks = HashMap::new();
    inspect(root, &mut |node| {
        let Node::ExprFunctionCall(call) = node else {
            return true;
        };
        if !funccall::single_name_part(call.function.as_ref())
            .is_some_and(|part| text(part.value).eq_ignore_ascii_case("preg_replace_callback"))
        {
            return true;
        }
        let arguments = call.args.as_deref().unwrap_or_default();
        // a sixth argument passes flags that change the matches
        let offset_capture = arguments.get(5).and_then(positional_argument).flatten().map(|flags| {
            matches!(flags, Node::ExprConstFetch(fetch)
            if fetch.r#const.as_ref().and_then(methodreturn::type_text).is_some_and(|name| {
                name.trim_start_matches('\\') == "PREG_OFFSET_CAPTURE"
            }))
        });
        if !(3..=6).contains(&arguments.len())
            || offset_capture == Some(false)
            || !arguments
                .iter()
                .all(|argument| positional_argument(argument).flatten().is_some())
        {
            return true;
        }
        let Some(Some(Node::ExprClosure(closure))) = arguments.get(1).and_then(positional_argument) else {
            return true;
        };
        let Some(Node::Parameter(parameter)) = closure.params.as_deref().unwrap_or_default().first() else {
            return true;
        };
        let typed_array = parameter.r#type.as_ref().is_none_or(|type_node| {
            methodreturn::type_text(type_node).is_some_and(|type_name| type_name.eq_ignore_ascii_case("array"))
        });
        if parameter.ampersand_tkn.is_some() || parameter.variadic_tkn.is_some() || !typed_array {
            return true;
        }
        if let Some(name) = variable_name(parameter.var.as_ref()) {
            callbacks.insert(closure_address(closure), (format!("${name}"), offset_capture.is_some()));
        }
        true
    });
    callbacks
}

/// Whether the body reads the variable only by offset, never writing it or an
/// offset of it, and passes an offset only to a method known to take it by
/// value.
fn reads_only_offsets(
    statements: &[Node<'_>],
    name: &str,
    collector: Option<&Collector>,
    this_class: Option<&str>,
) -> bool {
    let mut mentions = 0;
    let mut offsets = 0;
    let mut written = false;
    for statement in statements {
        inspect(statement, &mut |node| {
            let target = match node {
                Node::ExprVariable(_) => {
                    mentions += usize::from(is_variable_named(Some(node), name));
                    return true;
                }
                Node::ExprArrayDimFetch(fetch) => {
                    offsets += usize::from(fetch.dim.is_some() && is_variable_named(fetch.var.as_ref(), name));
                    return true;
                }
                Node::ExprAssign(assign) => assign.var.as_ref(),
                Node::ExprAssignReference(assign) => {
                    written |= assign.expr.as_ref().is_some_and(|value| mentions_variable(value, name));
                    assign.var.as_ref()
                }
                Node::ExprAssignConcat(assign) => assign.var.as_ref(),
                Node::ExprAssignCoalesce(assign) => assign.var.as_ref(),
                Node::ExprAssignPlus(assign) => assign.var.as_ref(),
                Node::ExprAssignMinus(assign) => assign.var.as_ref(),
                Node::ExprAssignMul(assign) => assign.var.as_ref(),
                Node::ExprAssignDiv(assign) => assign.var.as_ref(),
                Node::ExprAssignMod(assign) => assign.var.as_ref(),
                Node::ExprAssignPow(assign) => assign.var.as_ref(),
                Node::ExprAssignBitwiseAnd(assign) => assign.var.as_ref(),
                Node::ExprAssignBitwiseOr(assign) => assign.var.as_ref(),
                Node::ExprAssignBitwiseXor(assign) => assign.var.as_ref(),
                Node::ExprAssignShiftLeft(assign) => assign.var.as_ref(),
                Node::ExprAssignShiftRight(assign) => assign.var.as_ref(),
                Node::ExprPreInc(node) => node.var.as_ref(),
                Node::ExprPreDec(node) => node.var.as_ref(),
                Node::ExprPostInc(node) => node.var.as_ref(),
                Node::ExprPostDec(node) => node.var.as_ref(),
                Node::ExprArrayItem(item) if item.ampersand_tkn.is_some() => item.val.as_ref(),
                Node::StmtUnset(_) | Node::StmtForeach(_) | Node::StmtGlobal(_) | Node::StmtStaticVar(_) => {
                    written |= mentions_variable(node, name);
                    return true;
                }
                Node::ExprMethodCall(_)
                | Node::ExprNullsafeMethodCall(_)
                | Node::ExprStaticCall(_)
                | Node::ExprFunctionCall(_)
                | Node::ExprNew(_) => {
                    written |= passes_offset(node, name, collector, this_class);
                    return true;
                }
                _ => return true,
            };
            written |= target.is_some_and(|target| mentions_variable(target, name));
            true
        });
    }
    !written && mentions == offsets
}

/// Whether a call takes an offset of the variable as an argument where it
/// could be bound by reference.
fn passes_offset(call: &Node<'_>, name: &str, collector: Option<&Collector>, this_class: Option<&str>) -> bool {
    let arguments = match call {
        Node::ExprMethodCall(call) => call.args.as_deref(),
        Node::ExprNullsafeMethodCall(call) => call.args.as_deref(),
        Node::ExprStaticCall(call) => call.args.as_deref(),
        Node::ExprFunctionCall(call) => call.args.as_deref(),
        Node::ExprNew(new) => new.args.as_deref(),
        _ => return false,
    };
    for (position, argument) in arguments.unwrap_or_default().iter().enumerate() {
        let Node::Argument(argument) = argument else {
            continue;
        };
        let mut root = argument.expr.as_ref();
        while let Some(Node::ExprArrayDimFetch(fetch)) = root {
            root = fetch.var.as_ref();
        }
        if !is_variable_named(root, name) {
            continue;
        }
        if argument.name.is_some()
            || argument.variadic_tkn.is_some()
            || call_takes_by_reference(call, position, collector, this_class)
        {
            return true;
        }
    }
    false
}

/// Whether the statement is an `if ($name === null)` without other branches
/// whose body always returns or throws.
fn exits_on_null(statement: &Node<'_>, name: &str) -> bool {
    let Node::StmtIf(node) = statement else {
        return false;
    };
    if node.else_if.as_ref().is_some_and(|branches| !branches.is_empty()) || node.r#else.is_some() {
        return false;
    }
    let Some(Node::ExprBinaryIdentical(identical)) = node.cond.as_ref().map(unbracketed) else {
        return false;
    };
    let is_null = |side: Option<&Node<'_>>| {
        matches!(side, Some(Node::ExprConstFetch(fetch)) if fetch.r#const.as_ref().and_then(methodreturn::type_text)
            .is_some_and(|constant| constant.eq_ignore_ascii_case("null")))
    };
    let (left, right) = (identical.left.as_ref(), identical.right.as_ref());
    let compares =
        (is_variable_named(left, name) && is_null(right)) || (is_null(left) && is_variable_named(right, name));
    compares && node.stmt.as_ref().is_some_and(methodreturn::always_returns)
}

/// A write to a local: `=` of a value, `.=`, or `+=`, `-=` or `*=` of a value.
#[derive(Clone, Copy)]
enum Write<'t, 'a> {
    Value(&'t Node<'a>),
    Concat,
    Arithmetic(&'t Node<'a>),
}

fn mentions_variable(node: &Node<'_>, name: &str) -> bool {
    let mut found = false;
    inspect(node, &mut |inner| {
        found |= is_variable_named(Some(inner), name);
        !found
    });
    found
}

/// An arithmetic operand as PHPStan types it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Operand {
    Mixed,
    /// An integer literal or class constant.
    ConstInt,
    /// A parameter declared `int`.
    Int,
    /// Any other integer, possibly a constant.
    OtherInt,
    Float,
    IntFloat,
    FloatInt,
    /// An `int` or `float` of unknown kind.
    Numeric,
}

/// Types a closure's returned expressions, knowing its scalar parameters and
/// whether it sits in a class-like, where `self`, `parent` and `static` name a
/// class.
struct ReturnClassifier<'t, 'a> {
    parameter_types: HashMap<String, String>,
    /// Untyped parameters the body never writes, of PHPStan's native type mixed.
    untyped_parameters: HashSet<String>,
    /// Whether the body may reach variables unseen, like `$$name` or
    /// extract(), or jump with goto.
    hidden_access: bool,
    /// Parameters and uses bound by reference, named with their `$`.
    references: HashSet<String>,
    statements: &'t [Node<'a>],
    relative_allowed: bool,
    this_properties: &'t PropertyTypes,
    /// The class `$this` is bound to, when known.
    this_class: Option<String>,
    /// The parameter receiving the matches of `preg_replace_callback()`,
    /// every one a string, when the body only reads offsets of it.
    matches_parameter: Option<String>,
    /// The same with `PREG_OFFSET_CAPTURE`, every match a pair of a string and its offset.
    offset_matches_parameter: Option<String>,
    /// Captured variables documented as strings, see [`Captured`].
    documented_strings: HashSet<String>,
    static_allowed: bool,
    collector: Option<&'t Collector>,
    /// Allows native class methods, whose PHP 8.0+ signatures are known.
    native_methods: bool,
}

impl ReturnClassifier<'_, '_> {
    /// The one type every return yields.
    fn resolve_returns(&self, returns: &[&StmtReturn<'_>]) -> Option<String> {
        let mut type_name: Option<String> = None;
        for return_node in returns {
            let return_type = self.classify(return_node.expr.as_ref()?)?;
            if type_name.as_ref().is_some_and(|type_name| *type_name != return_type) {
                return None;
            }
            type_name = Some(return_type);
        }
        type_name
    }

    /// `?T` for returns of one type `T` beside `null` literals.
    fn resolve_nullable_returns(&self, returns: &[&StmtReturn<'_>]) -> Option<String> {
        let (nulls, values): (Vec<_>, Vec<_>) = returns
            .iter()
            .partition(|node| node.expr.as_ref().is_some_and(nullargument::is_null));
        if nulls.is_empty() {
            return None;
        }
        let type_name = self.resolve_returns(&values)?;
        (!type_name.contains('|')).then(|| format!("?{type_name}"))
    }

    fn classify(&self, expr: &Node<'_>) -> Option<String> {
        if let Node::ExprNew(node) = expr {
            return self.new_class(node);
        }
        if let Some(type_name) = methodreturn::expression_type(expr) {
            return Some(type_name.to_string());
        }
        match expr {
            Node::ExprVariable(variable) => {
                let name = identifier_name(variable.name.as_ref())?;
                if let Some(type_name) = self.parameter_types.get(name)
                    && !self.is_written(name)
                {
                    return Some(type_name.clone());
                }
                return self.local_type(name, expr.position()?);
            }
            // the short `?:` yields its condition, whose type is not known
            Node::ExprTernary(node) => {
                let if_true = self.classify(node.if_true.as_ref()?)?;
                return (self.classify(node.if_false.as_ref()?)? == if_true).then_some(if_true);
            }
            _ => {}
        }
        if boolexpr::is_bool(expr) {
            return Some("bool".to_string());
        }
        match expr {
            Node::ExprArrayDimFetch(fetch) if self.whole_match(fetch) => Some("string".to_string()),
            Node::ExprArrayDimFetch(fetch) => self.whole_match_with_offset(fetch).map(str::to_string),
            // a set match is a string
            Node::ExprBinaryCoalesce(node) => {
                let Some(Node::ExprArrayDimFetch(fetch)) = &node.left else {
                    return None;
                };
                (fetch.dim.is_some()
                    && self.is_matches(fetch.var.as_ref())
                    && self.classify(node.right.as_ref()?).as_deref() == Some("string"))
                .then(|| "string".to_string())
            }
            Node::ExprPropertyFetch(fetch) => self.this_property_type(fetch),
            Node::ExprStaticCall(call) => self.static_call_type(call),
            Node::ExprMethodCall(call) if self.native_methods => self.native_method_call_type(call),
            Node::ExprMethodCall(_) => None,
            Node::ExprFunctionCall(call) if self.replaces_in_string(call) => Some("string".to_string()),
            Node::ExprFunctionCall(_) => self.function_call_type(expr),
            Node::ExprClosure(_) | Node::ExprArrowFunction(_) => Some("\\Closure".to_string()),
            Node::ExprUnaryMinus(node) => self.number_type(node.expr.as_ref()?),
            Node::ExprUnaryPlus(node) => self.number_type(node.expr.as_ref()?),
            Node::ExprBrackets(node) => self.classify(node.expr.as_ref()?),
            Node::ExprBinaryPlus(node) => {
                let (left, right) = (node.left.as_ref()?, node.right.as_ref()?);
                if self.is_mixed(left) && self.is_mixed(right) {
                    // two arrays add up to an array
                    return self.static_allowed.then(|| "float|int|array".to_string());
                }
                self.arithmetic_type(self.operand(left)?, self.operand(right)?)
            }
            Node::ExprBinaryMinus(node) => {
                self.arithmetic_type(self.operand(node.left.as_ref()?)?, self.operand(node.right.as_ref()?)?)
            }
            Node::ExprBinaryMul(node) => {
                self.arithmetic_type(self.operand(node.left.as_ref()?)?, self.operand(node.right.as_ref()?)?)
            }
            // a float on either side makes the quotient a float
            Node::ExprBinaryDiv(node) => {
                let (left, right) = (self.operand(node.left.as_ref()?)?, self.operand(node.right.as_ref()?)?);
                let known = |operand: Operand| operand != Operand::Mixed;
                ((left == Operand::Float || right == Operand::Float) && known(left) && known(right))
                    .then(|| "float".to_string())
            }
            // a float raised to a number stays a float
            Node::ExprBinaryPow(node) => {
                let (base, exponent) = (self.operand(node.left.as_ref()?)?, self.operand(node.right.as_ref()?)?);
                (base == Operand::Float && matches!(exponent, Operand::ConstInt | Operand::Int | Operand::Float))
                    .then(|| "float".to_string())
            }
            Node::ExprBinaryMod(node) => {
                let is_operand = |operand: &Node<'_>| {
                    self.is_mixed(operand) || matches!(self.classify(operand).as_deref(), Some("int" | "float"))
                };
                (is_operand(node.left.as_ref()?) && is_operand(node.right.as_ref()?)).then(|| "int".to_string())
            }
            _ => None,
        }
    }

    /// `str_replace()` or `str_ireplace()` on a string subject, which PHPStan narrows from `array|string` to `string`.
    fn replaces_in_string(&self, call: &ExprFunctionCall<'_>) -> bool {
        let replaces = funccall::single_name_part(call.function.as_ref()).is_some_and(|part| {
            let name = text(part.value);
            name.eq_ignore_ascii_case("str_replace") || name.eq_ignore_ascii_case("str_ireplace")
        });
        let is_string = |subject: &Node<'_>| {
            // a group's match is a string too
            let is_match = matches!(subject, Node::ExprArrayDimFetch(fetch)
                if self.is_matches(fetch.var.as_ref()) && matches!(fetch.dim, Some(Node::ScalarLnumber(_))));
            let is_documented = matches!(subject, Node::ExprVariable(variable)
                if identifier_name(variable.name.as_ref())
                    .is_some_and(|name| self.documented_strings.contains(name) && !self.is_written(name)));
            is_match || is_documented || matches!(self.classify(subject).as_deref(), Some("string" | "?string"))
        };
        replaces && subject(call, 2).is_some_and(is_string)
    }

    /// `$matches[0]`, the whole match `preg_replace_callback()` passes.
    fn whole_match(&self, fetch: &php_parser::ast::ExprArrayDimFetch<'_>) -> bool {
        self.is_matches(fetch.var.as_ref())
            && matches!(&fetch.dim, Some(Node::ScalarLnumber(number)) if text(number.value) == "0")
    }

    /// `$matches[0][0]` and `$matches[0][1]` with `PREG_OFFSET_CAPTURE`: the whole match and its offset.
    fn whole_match_with_offset(&self, fetch: &php_parser::ast::ExprArrayDimFetch<'_>) -> Option<&'static str> {
        let is_number = |dim: &Option<Node<'_>>, value: &str| matches!(dim, Some(Node::ScalarLnumber(number)) if text(number.value) == value);
        let Some(Node::ExprArrayDimFetch(whole)) = fetch.var.as_ref() else {
            return None;
        };
        let is_whole = is_number(&whole.dim, "0")
            && self
                .offset_matches_parameter
                .as_deref()
                .is_some_and(|name| is_variable_named(whole.var.as_ref(), name));
        if !is_whole {
            return None;
        }
        if is_number(&fetch.dim, "0") {
            Some("string")
        } else if is_number(&fetch.dim, "1") {
            Some("int")
        } else {
            None
        }
    }

    fn is_matches(&self, node: Option<&Node<'_>>) -> bool {
        self.matches_parameter
            .as_deref()
            .is_some_and(|name| is_variable_named(node, name))
    }

    /// An untyped parameter, or a key fetch on one, typed mixed.
    fn is_mixed(&self, expr: &Node<'_>) -> bool {
        match expr {
            Node::ExprVariable(variable) => {
                identifier_name(variable.name.as_ref()).is_some_and(|name| self.untyped_parameters.contains(name))
            }
            Node::ExprArrayDimFetch(fetch) => {
                fetch.dim.is_some() && fetch.var.as_ref().is_some_and(|var| self.is_mixed(var))
            }
            Node::ExprBrackets(node) => node.expr.as_ref().is_some_and(|inner| self.is_mixed(inner)),
            _ => false,
        }
    }

    /// Types a local variable read at target from the last statement that
    /// assigns it, `$name = value;` or `$name .= value;`, in a statement list
    /// enclosing the read, so it runs on every path there. Every write after it
    /// must give the same type, and nothing may bind the variable by reference,
    /// pass it to a call that might take it so, or give it a `@var` tag.
    fn local_type(&self, name: &str, target: Position) -> Option<String> {
        if name == "$this" || self.hidden_access || self.references.contains(name) || self.passed_as_argument(name) {
            return None;
        }
        // PHPStan reads a `@var` tag over the assignment instead
        if self.statements.iter().any(|statement| {
            let comments = comment_text(statement);
            comments.contains("@var") && comments.contains(name)
        }) {
            return None;
        }
        let mut writes: Vec<(i32, Write<'_, '_>)> = Vec::new();
        for statement in self.statements {
            inspect(statement, &mut |node| {
                let (position, write) = match node {
                    Node::ExprAssign(assign) if is_variable_named(assign.var.as_ref(), name) => {
                        (assign.position, assign.expr.as_ref().map(Write::Value))
                    }
                    Node::ExprAssignConcat(assign) if is_variable_named(assign.var.as_ref(), name) => {
                        (assign.position, Some(Write::Concat))
                    }
                    Node::ExprAssignPlus(assign) if is_variable_named(assign.var.as_ref(), name) => {
                        (assign.position, assign.expr.as_ref().map(Write::Arithmetic))
                    }
                    Node::ExprAssignMinus(assign) if is_variable_named(assign.var.as_ref(), name) => {
                        (assign.position, assign.expr.as_ref().map(Write::Arithmetic))
                    }
                    Node::ExprAssignMul(assign) if is_variable_named(assign.var.as_ref(), name) => {
                        (assign.position, assign.expr.as_ref().map(Write::Arithmetic))
                    }
                    _ => return true,
                };
                if let (Some(position), Some(write)) = (position, write) {
                    writes.push((position.start_pos, write));
                }
                true
            });
        }
        let write_count: usize = self
            .statements
            .iter()
            .map(|statement| methodreturn::body_write_count(statement, name))
            .sum();
        if writes.len() != write_count {
            return None;
        }

        let (start, value) = last_assignment(self.statements, name, target)?;
        // `.=` always yields a string
        let type_name = match value {
            Some(value) => match self.classify(value) {
                Some(type_name) => type_name,
                // a nullable value an early exit on null leaves non-null
                None => {
                    let nullable = self.this_call_type(value)?;
                    let non_null = nullable.strip_prefix('?')?;
                    let guarded = self.statements.iter().any(|statement| {
                        statement
                            .position()
                            .is_some_and(|position| position.start_pos > start && position.end_pos < target.start_pos)
                            && exits_on_null(statement, name)
                    });
                    let written_after = writes.iter().any(|(position, _)| *position > start);
                    return (guarded && !written_after).then(|| non_null.to_string());
                }
            },
            None => "string".to_string(),
        };
        for (position, write) in writes {
            if position <= start {
                continue;
            }
            let written = match write {
                // a value reading the variable itself would recurse
                Write::Value(value) | Write::Arithmetic(value) if mentions_variable(value, name) => return None,
                Write::Value(value) => self.classify(value)?,
                Write::Concat => "string".to_string(),
                Write::Arithmetic(value) => self.compound_type(&type_name, value)?,
            };
            if written != type_name {
                return None;
            }
        }
        Some(type_name)
    }

    /// Types `$this->name()` inside a known class by the native return type
    /// the class, a parent or a trait it uses declares: one type, `?`
    /// prefixed when nullable.
    fn this_call_type(&self, expr: &Node<'_>) -> Option<String> {
        let Node::ExprMethodCall(call) = expr else {
            return None;
        };
        if !is_variable_named(call.var.as_ref(), "$this")
            || is_first_class_callable(call.args.as_deref().unwrap_or_default())
        {
            return None;
        }
        let method = known_method(expr, self.collector, self.this_class.as_deref())?;
        if method.returns_self || ["static", "mixed"].contains(&method.return_type.text.to_lowercase().as_str()) {
            return None;
        }
        let members = declared_members(&method.return_type.source)?;
        let mut values = members.iter().filter(|member| *member != "null");
        let (Some(value), None) = (values.next(), values.next()) else {
            return None;
        };
        Some(if members.contains("null") {
            format!("?{value}")
        } else {
            value.clone()
        })
    }

    /// Whether a call takes the variable as an argument where it could be bound
    /// by reference, as [`passes_by_reference`] judges it.
    fn passed_as_argument(&self, name: &str) -> bool {
        self.statements
            .iter()
            .any(|statement| passes_by_reference(statement, name, self.collector, self.this_class.as_deref()))
    }

    fn is_written(&self, name: &str) -> bool {
        self.statements
            .iter()
            .any(|statement| methodreturn::is_written(statement, name))
    }

    /// Types a `$this->name` read of a property the class declares with a
    /// native type.
    fn this_property_type(&self, fetch: &ExprPropertyFetch<'_>) -> Option<String> {
        if variable_name(fetch.var.as_ref()) != Some("this") {
            return None;
        }
        let name = identifier_name(fetch.prop.as_ref())?;
        self.this_properties.get(name)?.clone()
    }

    /// Types a call to a native function by the return type PHPStan knows for
    /// it; a union needs PHP 8.0+.
    fn function_call_type(&self, expr: &Node<'_>) -> Option<String> {
        // PHPStan narrows these by their arguments
        if funccall::named(expr, "version_compare", 3).is_some() {
            return Some("bool".to_string());
        }
        if let Some(call) = funccall::named(expr, "var_export", 2)
            && let Some(Node::Argument(argument)) = call.args.as_deref().unwrap_or_default().get(1)
            && argument.expr.as_ref().is_some_and(boolexpr::is_true)
        {
            return Some("string".to_string());
        }
        let members = function_call_type(expr)?;
        if members.len() != 1 {
            return None;
        }
        let member = members.iter().next()?.clone();
        // PHPStan types json_decode() of a constant string by its value
        if member == "mixed" || (member.contains('|') && !self.static_allowed) {
            return None;
        }
        Some(member)
    }

    /// Types `-1` or `+1.5` as the number it negates or keeps.
    fn number_type(&self, expr: &Node<'_>) -> Option<String> {
        self.classify(expr)
            .filter(|type_name| type_name == "int" || type_name == "float")
    }

    /// What an arithmetic operand is to PHPStan: mixed, a constant or other
    /// integer, a float, an `int|float` in either order, or a number of
    /// unknown kind.
    fn operand(&self, expr: &Node<'_>) -> Option<Operand> {
        if self.is_mixed(expr) {
            return Some(Operand::Mixed);
        }
        match expr {
            Node::ExprBrackets(node) => return self.operand(node.expr.as_ref()?),
            Node::ScalarLnumber(_) => return Some(Operand::ConstInt),
            Node::ExprUnaryMinus(node) if matches!(node.expr, Some(Node::ScalarLnumber(_))) => {
                return Some(Operand::ConstInt);
            }
            Node::ExprUnaryPlus(node) if matches!(node.expr, Some(Node::ScalarLnumber(_))) => {
                return Some(Operand::ConstInt);
            }
            Node::ExprClassConstFetch(fetch) => return self.class_constant_operand(fetch),
            Node::ExprVariable(variable) => {
                let name = identifier_name(variable.name.as_ref())?;
                if self.is_written(name) {
                    if self.is_numeric_parameter(name) {
                        return Some(Operand::Numeric);
                    }
                } else if self
                    .parameter_types
                    .get(name)
                    .is_some_and(|type_name| type_name == "int")
                {
                    return Some(Operand::Int);
                }
            }
            _ => {}
        }
        match self.classify(expr)?.as_str() {
            "int" => Some(Operand::OtherInt),
            "float" => Some(Operand::Float),
            "int|float" => Some(Operand::IntFloat),
            "float|int" => Some(Operand::FloatInt),
            _ => None,
        }
    }

    /// A class constant holding an integer literal, read on a named class.
    fn class_constant_operand(&self, fetch: &ExprClassConstFetch<'_>) -> Option<Operand> {
        let class = fetch.class.as_ref()?;
        if !matches!(class, Node::Name(_) | Node::NameFullyQualified(_)) {
            return None;
        }
        let constant = self
            .collector?
            .class_constant(&class_name(class)?, identifier_name(fetch.r#const.as_ref())?)?;
        let value = constant
            .value_source
            .strip_prefix('-')
            .unwrap_or(&constant.value_source);
        let integer = value.starts_with(|first: char| first.is_ascii_digit())
            && (value.starts_with("0x") || value.starts_with("0X") || !value.contains(['.', 'e', 'E']));
        integer.then_some(Operand::ConstInt)
    }

    /// A by-value `int` or `float` parameter the body writes only by `+=`,
    /// `-=`, `*=` or `/=`, which keep it a number.
    fn is_numeric_parameter(&self, name: &str) -> bool {
        if self.hidden_access || self.references.contains(name) || self.passed_as_argument(name) {
            return false;
        }
        if !self
            .parameter_types
            .get(name)
            .is_some_and(|type_name| type_name == "int" || type_name == "float")
        {
            return false;
        }
        let mut arithmetic = 0;
        for statement in self.statements {
            inspect(statement, &mut |node| {
                let target = match node {
                    Node::ExprAssignPlus(assign) => assign.var.as_ref(),
                    Node::ExprAssignMinus(assign) => assign.var.as_ref(),
                    Node::ExprAssignMul(assign) => assign.var.as_ref(),
                    Node::ExprAssignDiv(assign) => assign.var.as_ref(),
                    _ => None,
                };
                if is_variable_named(target, name) {
                    arithmetic += 1;
                }
                true
            });
        }
        let writes: usize = self
            .statements
            .iter()
            .map(|statement| methodreturn::body_write_count(statement, name))
            .sum();
        writes == arithmetic
    }

    /// Types `+`, `-` or `*` as PHPStan does, keeping the order it joins
    /// `int` and `float` in: a float on either side gives a float, two
    /// integers an integer, and a mixed side `int|float`, except mixed with a
    /// non-constant integer on its right, or an `int|float` with an integer,
    /// which give `float|int`.
    fn arithmetic_type(&self, left: Operand, right: Operand) -> Option<String> {
        use Operand::{ConstInt, Float, FloatInt, Int, IntFloat, Mixed, OtherInt};
        let is_int = |operand: Operand| matches!(operand, ConstInt | Int | OtherInt);
        let is_union = |operand: Operand| matches!(operand, IntFloat | FloatInt);
        let type_name = match (left, right) {
            (Float, _) | (_, Float) => "float",
            (left, right) if is_int(left) && is_int(right) => "int",
            (Mixed, Mixed) | (Mixed, ConstInt) | (ConstInt | Int | OtherInt, Mixed) => "int|float",
            (Mixed, Int) => "float|int",
            (left, right) if (is_union(left) && is_int(right)) || (is_int(left) && is_union(right)) => "float|int",
            // a number of unknown kind, or an untested mix
            _ => return None,
        };
        (type_name == "float" || type_name == "int" || self.static_allowed).then(|| type_name.to_string())
    }

    /// The type a `+=`, `-=` or `*=` leaves in a variable of the type.
    fn compound_type(&self, current: &str, value: &Node<'_>) -> Option<String> {
        let current = match current {
            "int" => Operand::OtherInt,
            "float" => Operand::Float,
            "int|float" => Operand::IntFloat,
            "float|int" => Operand::FloatInt,
            _ => return None,
        };
        self.arithmetic_type(current, self.operand(value)?)
    }

    /// Types a call to a method of a known native class on a local the body
    /// assigns a `new` of that class once, at its top level, and otherwise only
    /// calls methods on.
    fn native_method_call_type(&self, call: &ExprMethodCall<'_>) -> Option<String> {
        let Some(Node::ExprVariable(variable)) = &call.var else {
            return None;
        };
        let name = identifier_name(variable.name.as_ref())?;
        let method_name = identifier_name(call.method.as_ref())?;
        if self.parameter_types.contains_key(name) {
            return None;
        }
        let created = single_new_local(self.statements, name, call.position?)?;
        let class = created.class.as_ref()?;
        if !matches!(class, Node::Name(_) | Node::NameFullyQualified(_)) {
            return None;
        }
        nativefunction::method_return_type(resolved_name(class)?, method_name).map(str::to_string)
    }

    /// Reads the return type a project static method declares, for a call
    /// naming its class outright: a scalar or array, a single class, or `self`
    /// and `static`, which name the called class when it declares the method.
    fn static_call_type(&self, call: &ExprStaticCall<'_>) -> Option<String> {
        let collector = self.collector?;
        let class = call.class.as_ref()?;
        if !matches!(class, Node::Name(_) | Node::NameFullyQualified(_)) {
            return None;
        }
        let class_name = format!("\\{}", resolved_name(class)?.trim_start_matches('\\'));
        let method_name = identifier_name(call.call.as_ref())?;
        if ["\\self", "\\static", "\\parent"].contains(&class_name.to_lowercase().as_str()) {
            return None;
        }
        let method = collector.declared_method(&class_name, method_name)?;
        if !method.is_static {
            return None;
        }
        let return_type = &method.return_type;
        if method.returns_self || return_type.text.eq_ignore_ascii_case("static") {
            if collector
                .parent_method(&class_name, method_name)
                .is_some_and(|inherited| std::ptr::eq(inherited, method))
            {
                return None;
            }
            return Some(class_name);
        }
        let lowered = return_type.source.to_lowercase();
        if ["int", "float", "string", "bool", "array"].contains(&lowered.as_str()) {
            return Some(lowered);
        }
        if return_type.source.starts_with('\\') && !return_type.source.contains(['|', '&', '?', '(', ')']) {
            return Some(return_type.source.clone());
        }
        None
    }

    /// Resolves `new Foo()` to the class fully qualified, as Rector prints it,
    /// and `new self`, `new parent` or `new static` to that keyword.
    fn new_class(&self, node: &ExprNew<'_>) -> Option<String> {
        let class = node.class.as_ref()?;
        if !matches!(class, Node::Name(_) | Node::NameFullyQualified(_)) {
            return self.class_relative_new(node);
        }
        class_name(class).or_else(|| self.class_relative_new(node))
    }

    /// Resolves `new self`/`new parent`, and `new static` where the version
    /// allows the type, to that keyword. Outside a class-like the keywords
    /// name no class.
    fn class_relative_new(&self, node: &ExprNew<'_>) -> Option<String> {
        if !self.relative_allowed {
            return None;
        }
        match node.class.as_ref()? {
            // `new static` parses as an identifier
            Node::Identifier(class) => {
                (self.static_allowed && text(class.value).eq_ignore_ascii_case("static")).then(|| "static".to_string())
            }
            class @ Node::Name(_) => {
                let lowered = methodreturn::type_text(class)?.to_lowercase();
                ["self", "parent"].contains(&lowered.as_str()).then_some(lowered)
            }
            _ => None,
        }
    }
}

/// The start and assigned value, none for `.=`, of the last assignment
/// statement before target in a statement list enclosing it.
fn last_assignment<'t, 'a>(body: &'t [Node<'a>], name: &str, target: Position) -> Option<(i32, Option<&'t Node<'a>>)> {
    let mut found: Option<(i32, Option<&'t Node<'a>>)> = None;
    let mut scan = |statements: &'t [Node<'a>]| {
        let encloses = statements.iter().any(|statement| {
            statement
                .position()
                .is_some_and(|position| position.start_pos <= target.start_pos && target.end_pos <= position.end_pos)
        });
        if !encloses {
            return;
        }
        for statement in statements {
            let Some(position) = statement.position() else {
                continue;
            };
            if position.end_pos > target.start_pos {
                break;
            }
            let Node::StmtExpression(expression) = statement else {
                continue;
            };
            let assigned = match &expression.expr {
                Some(Node::ExprAssign(assign)) if is_variable_named(assign.var.as_ref(), name) => {
                    assign.expr.as_ref().map(Some)
                }
                Some(Node::ExprAssignConcat(assign)) if is_variable_named(assign.var.as_ref(), name) => Some(None),
                _ => None,
            };
            if let Some(value) = assigned
                && found.is_none_or(|(start, _)| start < position.start_pos)
            {
                found = Some((position.start_pos, value));
            }
        }
    };
    scan(body);
    for statement in body {
        inspect(statement, &mut |node| {
            let statements = match node {
                Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => {
                    return false;
                }
                Node::StmtStmtList(node) => node.stmts.as_deref(),
                Node::StmtCase(node) => node.stmts.as_deref(),
                Node::StmtDefault(node) => node.stmts.as_deref(),
                Node::StmtCatch(node) => node.stmts.as_deref(),
                Node::StmtFinally(node) => node.stmts.as_deref(),
                Node::StmtTry(node) => node.stmts.as_deref(),
                _ => return true,
            };
            scan(statements.unwrap_or_default());
            true
        });
    }
    found
}

/// The parameters and uses a closure binds by reference, named with their `$`.
fn reference_names(closure: &ExprClosure<'_>) -> HashSet<String> {
    let mut names = HashSet::new();
    for parameter in closure.params.iter().flatten() {
        if let Node::Parameter(parameter) = parameter
            && parameter.ampersand_tkn.is_some()
            && let Some(name) = variable_name(parameter.var.as_ref())
        {
            names.insert(format!("${name}"));
        }
    }
    for closure_use in closure.uses.iter().flatten() {
        if let Node::ExprClosureUse(closure_use) = closure_use
            && closure_use.ampersand_tkn.is_some()
            && let Some(name) = variable_name(closure_use.var.as_ref())
        {
            names.insert(format!("${name}"));
        }
    }
    names
}

fn contains_goto(statement: &Node<'_>) -> bool {
    let mut found = false;
    inspect(statement, &mut |node| {
        found |= matches!(node, Node::StmtGoto(_));
        !found
    });
    found
}

/// The `new` a local is assigned once, at the top level of the body and
/// before the position; elsewhere the body only calls methods on the local or
/// returns it, as anything else could rebind it by reference.
fn single_new_local<'t, 'a>(statements: &'t [Node<'a>], name: &str, before: Position) -> Option<&'t ExprNew<'a>> {
    let writes: usize = statements
        .iter()
        .map(|statement| methodreturn::body_write_count(statement, name))
        .sum();
    if writes != 1 {
        return None;
    }

    let mut created: Option<&ExprNew<'_>> = None;
    let mut assignment: Option<usize> = None;
    for statement in statements {
        let Node::StmtExpression(expression) = statement else {
            continue;
        };
        let Some(Node::ExprAssign(assign)) = &expression.expr else {
            continue;
        };
        if !is_variable_named(assign.var.as_ref(), name) {
            continue;
        }
        created = match &assign.expr {
            Some(Node::ExprNew(new_expr)) => Some(new_expr),
            _ => None,
        };
        assignment = Some(std::ptr::from_ref(&**assign) as usize);
    }
    let created = created?;
    if created.position?.end_pos > before.start_pos {
        return None;
    }

    let mut only_called = true;
    let mentions = |node: &Node<'_>, only_called: &mut bool| {
        inspect(node, &mut |inner| {
            *only_called = *only_called && !is_variable_named(Some(inner), name);
            *only_called
        });
    };
    for statement in statements {
        inspect(statement, &mut |node| {
            match node {
                Node::ExprAssign(assign) if Some(std::ptr::from_ref(&**assign) as usize) == assignment => {
                    if let Some(expr) = &assign.expr {
                        mentions(expr, &mut only_called);
                    }
                    return false;
                }
                Node::ExprMethodCall(method_call) if is_variable_named(method_call.var.as_ref(), name) => {
                    for argument in method_call.args.iter().flatten() {
                        mentions(argument, &mut only_called);
                    }
                    return false;
                }
                Node::StmtReturn(return_node) if is_variable_named(return_node.expr.as_ref(), name) => return false,
                Node::ExprVariable(_) => only_called = only_called && !is_variable_named(Some(node), name),
                _ => {}
            }
            only_called
        });
    }
    only_called.then_some(created)
}

/// The resolver typing a closure's expressions the way the arrow function
/// rule does: typed parameters, locals assigned a `new` once, and calls by
/// the return types their methods declare.
fn closure_resolver<'c>(
    closure: &ExprClosure<'_>,
    returns: &[&StmtReturn<'_>],
    scope: &Scope,
    relative_allowed: bool,
    php: Php,
    collector: Option<&'c Collector>,
) -> TypeResolver<'c> {
    let statements = closure.stmts.as_deref().unwrap_or_default();
    let written = |name: &str| {
        statements
            .iter()
            .any(|statement| methodreturn::is_written(statement, name))
    };
    let params = closure.params.as_deref().unwrap_or_default();
    let mut object_parameters = object_parameter_types(params, &written);
    for (name, class) in new_locals(closure, returns) {
        object_parameters.entry(name).or_insert(class);
    }
    TypeResolver {
        parameter_types: parameter_types(params, &written),
        untyped_parameters: untyped_parameters(params, &written),
        object_parameters,
        relative_allowed,
        static_allowed: php.php80,
        class: scope.class.clone(),
        this_class: (scope.this_bound && closure.static_tkn.is_none())
            .then(|| scope.class.clone())
            .flatten(),
        interface_properties: php.php82,
        collector,
    }
}

/// Types the returns the way the arrow function rule types its expression:
/// typed parameters, calls by the return types their methods declare, a
/// ternary over typed branches or `null`, joined into one declaration.
fn resolved_type(returns: &[&StmtReturn<'_>], resolver: &TypeResolver<'_>, php: Php) -> Option<String> {
    joined_type(returns, php, &|expr| return_members(expr, resolver))
}

/// [`resolved_type`], a return the resolver cannot type taking the type the flow pass proves, as the arrow function
/// rule does, or only its one scalar or array type unless wide. Not where it reads a variable of var_tagged, which
/// PHPStan types by the tag.
fn proven_type(
    returns: &[&StmtReturn<'_>],
    resolver: &TypeResolver<'_>,
    flow: &TypeMap,
    var_tagged: &VarTagged,
    php: Php,
    wide: bool,
) -> Option<String> {
    let known = Proven {
        resolver,
        flow,
        var_tagged,
        php,
        wide,
    };
    joined_type(returns, php, &|expr| known.members(expr))
}

/// What [`proven_type`] reads a return by.
struct Proven<'p, 'c> {
    resolver: &'p TypeResolver<'c>,
    flow: &'p TypeMap,
    var_tagged: &'p VarTagged,
    php: Php,
    wide: bool,
}

impl Proven<'_, '_> {
    /// The members of a returned expression, else the type the flow pass proves for it, or for each branch of a
    /// ternary.
    fn members(&self, expr: &Node<'_>) -> Option<Members> {
        if let Some(members) = return_members(expr, self.resolver) {
            return Some(members);
        }
        match expr {
            Node::ExprBrackets(node) => self.members(node.expr.as_ref()?),
            Node::ExprTernary(node) if node.if_true.is_some() && !is_json_encode_throwing_branch(node) => {
                let mut members = self.members(node.if_true.as_ref()?)?;
                members.extend(self.members(node.if_false.as_ref()?)?);
                Some(members)
            }
            _ if !self.wide => Some(Members::from([
                proven_scalar(expr, self.flow, self.var_tagged)?.to_string()
            ])),
            _ if reads_var_tagged(expr, self.var_tagged) => None,
            _ => flow_members(expr, self.flow, self.php)
                .filter(|members| self.resolver.relative_allowed || !members.contains("static")),
        }
    }
}

/// The one scalar or array type the flow pass proves for an expression reading no variable of var_tagged.
pub(crate) fn proven_scalar(expr: &Node<'_>, flow: &TypeMap, var_tagged: &VarTagged) -> Option<&'static str> {
    let known = flow.get_defined(expr)?.base().members();
    let [member] = &known[..] else {
        return None;
    };
    let member = ["string", "int", "float", "bool", "array"]
        .into_iter()
        .find(|scalar| scalar == member)?;
    (!reads_var_tagged(expr, var_tagged)).then_some(member)
}

/// Whether the type of the expression rests on a variable of var_tagged. The arguments of a method call are left out,
/// as they do not change its declared return type.
pub(crate) fn reads_var_tagged(expr: &Node<'_>, var_tagged: &VarTagged) -> bool {
    let mut tagged = false;
    inspect(expr, &mut |node| {
        let receiver = match node {
            Node::ExprMethodCall(call) => call.var.as_ref(),
            Node::ExprNullsafeMethodCall(call) => call.var.as_ref(),
            Node::ExprStaticCall(call) => call.class.as_ref(),
            _ => None,
        };
        if let Some(receiver) = receiver {
            tagged |= reads_var_tagged(receiver, var_tagged);
            return false;
        }
        tagged |= var_tagged.contains(node);
        !tagged
    });
    tagged
}

/// Whether a statement is a call the flow pass proves to return never, as `$this->fail()` of a test.
fn never_completes(statement: &Node<'_>, flow: &TypeMap) -> bool {
    let Node::StmtExpression(statement) = statement else {
        return false;
    };
    matches!(
        statement.expr,
        Some(Node::ExprMethodCall(_) | Node::ExprStaticCall(_) | Node::ExprFunctionCall(_))
    ) && statement
        .expr
        .as_ref()
        .and_then(|call| flow.get(call))
        .is_some_and(Type::is_never)
}

/// The variables an inline `@var` tag may type, each with the span of the function it is one of.
#[derive(Default)]
pub(crate) struct VarTagged {
    variables: HashMap<String, Vec<(i32, i32)>>,
}

impl VarTagged {
    /// Whether the variable node is one of them.
    fn contains(&self, variable: &Node<'_>) -> bool {
        let Some(scopes) = variable_name(Some(variable)).and_then(|name| self.variables.get(name)) else {
            return false;
        };
        let position = variable.position().map(|position| position.start_pos);
        position.is_none_or(|position| scopes.iter().any(|(start, end)| (*start..=*end).contains(&position)))
    }
}

/// A function, method, closure or arrow function: its span and, for the last two, the parameters it does not share
/// with the function around it.
struct FunctionSpan {
    start: i32,
    end: i32,
    own_variables: Option<Vec<String>>,
}

/// The variables of the statements under an inline `@var` tag, and the ones such a tag names. A tag inside a closure
/// the statement passes on belongs to the statement it is over, but not to the closures around the parameters of the
/// same name.
pub(crate) fn var_tagged_variables(root: &Node<'_>) -> VarTagged {
    let mut functions = Vec::new();
    inspect(root, &mut |node| {
        let parameters = match node {
            Node::ExprClosure(closure) => Some(closure.params.as_deref()),
            Node::ExprArrowFunction(function) => Some(function.params.as_deref()),
            Node::StmtFunction(_) | Node::StmtClassMethod(_) => None,
            _ => return true,
        };
        if let Some(position) = node.position() {
            let own_variables = parameters.map(|parameters| {
                let parameters = parameters.unwrap_or_default().iter();
                parameters
                    .filter_map(|parameter| match parameter {
                        Node::Parameter(parameter) => variable_name(parameter.var.as_ref()).map(str::to_string),
                        _ => None,
                    })
                    .collect()
            });
            functions.push(FunctionSpan {
                start: position.start_pos,
                end: position.end_pos,
                own_variables,
            });
        }
        true
    });
    // functions nest, so the last one around a position is the innermost
    let scope_of = |name: &str, position: Option<i32>| {
        let around = |function: &&FunctionSpan| {
            position.is_some_and(|position| (function.start..=function.end).contains(&position))
                && function
                    .own_variables
                    .as_ref()
                    .is_none_or(|own| own.iter().any(|variable| variable == name))
        };
        let scope = functions.iter().rev().find(around);
        scope.map_or((0, i32::MAX), |function| (function.start, function.end))
    };
    let mut tagged = VarTagged::default();
    inspect(root, &mut |node| {
        if !matches!(node, Node::StmtExpression(_)) {
            return true;
        }
        let comments = token_comments(leading_token(node));
        if !comments.contains("@var") {
            return true;
        }
        let mut add = |name: &str, node: &Node<'_>| {
            let scope = scope_of(name, node.position().map(|position| position.start_pos));
            tagged.variables.entry(name.to_string()).or_default().push(scope);
        };
        let is_name = |character: char| character.is_alphanumeric() || character == '_' || character == '$';
        for name in comments
            .split(|character| !is_name(character))
            .filter_map(|word| word.strip_prefix('$'))
        {
            add(name, node);
        }
        inspect(node, &mut |inner| {
            if let Some(name) = variable_name(Some(inner)) {
                add(name, inner);
            }
            true
        });
        true
    });
    tagged
}

fn joined_type(
    returns: &[&StmtReturn<'_>],
    php: Php,
    members_of: &dyn Fn(&Node<'_>) -> Option<Members>,
) -> Option<String> {
    // PHPStan joins the returned types in the order they appear, as Rector prints them
    let mut members = Members::default();
    for return_node in returns {
        members.extend(members_of(return_node.expr.as_ref()?)?);
    }
    // an inferred mixed is never declared, and Rector names the interface of an anonymous class
    if members.contains("mixed") || members.contains("object") {
        return None;
    }
    if !php.php80 && members.iter().any(|member| member.contains('|')) {
        return None;
    }
    render(&members, php)
}

/// The types a returned expression may evaluate to: a ternary yields its
/// branches in order, its `$name instanceof Foo` condition narrowing the
/// variable, a `false` literal stays `false`, and `new` of a named class is
/// printed fully qualified, as Rector does.
fn return_members(expr: &Node<'_>, resolver: &TypeResolver<'_>) -> Option<Members> {
    match expr {
        Node::ExprBrackets(node) => return return_members(node.expr.as_ref()?, resolver),
        // Rector keeps a returned `false` beside other types
        Node::ExprConstFetch(_) if boolexpr::is_false(expr) || boolexpr::is_true(expr) => {
            return Some(Members::from([
                if boolexpr::is_false(expr) { "false" } else { "true" }.to_string()
            ]));
        }
        // the branches in their order; the short `?:` yields its unknown condition
        Node::ExprTernary(node) => {
            if is_json_encode_throwing_branch(node) {
                return None;
            }
            let if_true = node.if_true.as_ref()?;
            let mut members = match node.cond.as_ref().and_then(|cond| instanceof_narrowing(cond, if_true)) {
                Some((name, class)) => return_members(if_true, &narrowed(resolver, name, class))?,
                None => return_members(if_true, resolver)?,
            };
            members.extend(return_members(node.if_false.as_ref()?, resolver)?);
            return Some(members);
        }
        _ => {}
    }
    if let Node::ExprNew(node) = expr
        && let Some(class) = node.class.as_ref().and_then(class_name)
    {
        return Some(Members::from([class]));
    }
    resolver.resolve(expr)
}

/// The variable and class of a `$name instanceof Foo` condition, when the
/// branch it guards never writes the variable.
fn instanceof_narrowing(condition: &Node<'_>, branch: &Node<'_>) -> Option<(String, String)> {
    let Node::ExprInstanceOf(instance_of) = condition else {
        return None;
    };
    let Some(Node::ExprVariable(variable)) = &instance_of.expr else {
        return None;
    };
    let name = identifier_name(variable.name.as_ref())?;
    if name == "$this" || methodreturn::is_written(branch, name) {
        return None;
    }
    Some((name.to_string(), class_name(instance_of.class.as_ref()?)?))
}

/// A copy of the resolver that knows the variable is an instance of the class.
fn narrowed<'c>(resolver: &TypeResolver<'c>, name: String, class: String) -> TypeResolver<'c> {
    let mut object_parameters = resolver.object_parameters.clone();
    object_parameters.insert(name.clone(), class);
    let mut parameter_types = resolver.parameter_types.clone();
    parameter_types.remove(&name);
    let mut untyped_parameters = resolver.untyped_parameters.clone();
    untyped_parameters.remove(&name);
    TypeResolver {
        parameter_types,
        untyped_parameters,
        object_parameters,
        relative_allowed: resolver.relative_allowed,
        static_allowed: resolver.static_allowed,
        class: resolver.class.clone(),
        this_class: resolver.this_class.clone(),
        interface_properties: resolver.interface_properties,
        collector: resolver.collector,
    }
}

/// Each local a return yields that the body assigns once a `new` of a named
/// class, to that class fully qualified. Parameters and `use` variables are
/// left out.
fn new_locals(closure: &ExprClosure<'_>, returns: &[&StmtReturn<'_>]) -> HashMap<String, String> {
    let statements = closure.stmts.as_deref().unwrap_or_default();
    let mut bound = HashSet::new();
    for node in closure.params.iter().flatten().chain(closure.uses.iter().flatten()) {
        inspect(node, &mut |inner| {
            if let Node::ExprVariable(variable) = inner
                && let Some(name) = identifier_name(variable.name.as_ref())
            {
                bound.insert(name.to_string());
            }
            true
        });
    }
    let mut locals = HashMap::new();
    for return_node in returns {
        let Some(Node::ExprVariable(variable)) = &return_node.expr else {
            continue;
        };
        let Some(name) = identifier_name(variable.name.as_ref()) else {
            continue;
        };
        if bound.contains(name) || name == "$this" {
            continue;
        }
        let Some(position) = return_node.position else {
            continue;
        };
        let Some(class) = single_new_local(statements, name, position)
            .and_then(|created| created.class.as_ref())
            .and_then(class_name)
        else {
            continue;
        };
        locals.insert(name.to_string(), class);
    }
    locals
}

/// A variable's name without its `$`.
fn variable_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::ExprVariable(variable)) = node else {
        return None;
    };
    identifier_name(variable.name.as_ref())?.strip_prefix('$')
}

fn is_variable_named(node: Option<&Node<'_>>, name: &str) -> bool {
    matches!(node, Some(Node::ExprVariable(variable)) if identifier_name(variable.name.as_ref()) == Some(name))
}

/// Collects the closures declared in a class-like, the property types those
/// bound to a class instance read, and the closures of PHPUnit test cases.
fn closure_scopes(root: &Node<'_>, test_classes: &TestClasses) -> ClosureScopes {
    let mut scopes = ClosureScopes::default();
    inspect(root, &mut |node| {
        let statements = match node {
            Node::StmtClass(class) => class.stmts.as_deref(),
            Node::StmtTrait(declaration) => declaration.stmts.as_deref(),
            Node::StmtEnum(declaration) => declaration.stmts.as_deref(),
            _ => return true,
        };
        let in_trait = matches!(node, Node::StmtTrait(_));
        collect_mixin_methods(statements.unwrap_or_default(), &mut scopes.mixin_methods);
        for statement in statements.unwrap_or_default() {
            inspect(statement, &mut |inner| {
                if let Node::ExprClosure(closure) = inner {
                    scopes.in_class_like.insert(closure_address(closure));
                    if in_trait {
                        scopes.in_trait.insert(closure_address(closure));
                    }
                }
                // a class declared in the trait binds `$this` itself
                !(in_trait && matches!(inner, Node::StmtClass(_)))
            });
        }
        if let Node::StmtClass(class) = node {
            collect_this_properties(class, &mut scopes.this_properties);
            if test_classes.is_test_case(class) {
                inspect(node, &mut |inner| {
                    if let Node::ExprClosure(closure) = inner {
                        scopes.in_test_case.insert(closure_address(closure));
                    }
                    true
                });
            }
        }
        true
    });
    scopes
}

/// Maps each closure inside a method returning only closures, e.g. a mixin
/// for Builder::mixin() of Laravel, to the names of such methods of the class-like.
fn collect_mixin_methods(statements: &[Node<'_>], mixin_methods: &mut HashMap<usize, Rc<HashSet<String>>>) {
    let methods: Vec<_> = statements
        .iter()
        .filter_map(|statement| match statement {
            Node::StmtClassMethod(method) if returns_only_closures(method.stmt.as_ref()) => Some(method),
            _ => None,
        })
        .collect();
    if methods.is_empty() {
        return;
    }
    let names: Rc<HashSet<String>> = Rc::new(
        methods
            .iter()
            .filter_map(|method| identifier_name(method.name.as_ref()))
            .map(str::to_lowercase)
            .collect(),
    );
    for method in methods {
        if let Some(statement) = &method.stmt {
            inspect(statement, &mut |inner| {
                if let Node::ExprClosure(closure) = inner {
                    mixin_methods.insert(closure_address(closure), Rc::clone(&names));
                }
                !matches!(inner, Node::StmtClass(_))
            });
        }
    }
}

/// Whether every return of the body, at least one, hands back a closure or an arrow function.
fn returns_only_closures(body: Option<&Node<'_>>) -> bool {
    let returns: Vec<_> = body.into_iter().flat_map(methodreturn::collect_returns).collect();
    !returns.is_empty()
        && returns
            .iter()
            .all(|node| matches!(node.expr, Some(Node::ExprClosure(_) | Node::ExprArrowFunction(_))))
}

/// Whether a return hands back `$this->method()` of a mixin method.
fn calls_mixin_method(returns: &[&StmtReturn<'_>], methods: &HashSet<String>) -> bool {
    returns.iter().any(|node| {
        matches!(&node.expr, Some(Node::ExprMethodCall(call))
            if is_variable_named(call.var.as_ref(), "$this")
                && identifier_name(call.method.as_ref())
                    .is_some_and(|name| methods.contains(&name.to_lowercase())))
    })
}

/// Maps each closure bound to an instance of the class, one declared
/// non-static in a non-static method, to the class's property types.
fn collect_this_properties(
    class: &php_parser::ast::StmtClass<'_>,
    this_properties: &mut HashMap<usize, Rc<PropertyTypes>>,
) {
    let property_types = declared_property_types(class);
    if property_types.is_empty() {
        return;
    }
    let property_types = Rc::new(property_types);
    for statement in class.stmts.iter().flatten() {
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        let Some(body) = &method.stmt else {
            continue;
        };
        if has_modifier(method, "static") {
            continue;
        }
        inspect(body, &mut |inner| match inner {
            Node::StmtClass(_) | Node::StmtFunction(_) => false,
            Node::ExprClosure(closure) => {
                if closure.static_tkn.is_some() {
                    return false;
                }
                this_properties.insert(closure_address(closure), Rc::clone(&property_types));
                true
            }
            _ => true,
        });
    }
}

/// Each property of the class declared with a native type, promoted ones
/// included, to that type rendered qualified.
fn declared_property_types(class: &php_parser::ast::StmtClass<'_>) -> PropertyTypes {
    let mut types = PropertyTypes::new();
    for statement in class.stmts.iter().flatten() {
        match statement {
            Node::StmtPropertyList(declaration) => {
                let Some(type_node) = &declaration.r#type else {
                    continue;
                };
                for property in declaration.props.iter().flatten() {
                    if let Node::StmtProperty(property) = property
                        && let Some(name) = variable_name(property.var.as_ref())
                    {
                        types.insert(name.to_string(), qualified_type_text(type_node));
                    }
                }
            }
            Node::StmtClassMethod(declaration) => {
                if !identifier_name(declaration.name.as_ref())
                    .is_some_and(|name| name.eq_ignore_ascii_case("__construct"))
                {
                    continue;
                }
                for parameter in declaration.params.iter().flatten() {
                    let Node::Parameter(parameter) = parameter else {
                        continue;
                    };
                    let Some(type_node) = &parameter.r#type else {
                        continue;
                    };
                    if parameter
                        .modifiers
                        .as_ref()
                        .is_none_or(|modifiers| modifiers.is_empty())
                    {
                        continue;
                    }
                    if let Some(name) = variable_name(parameter.var.as_ref()) {
                        types.insert(name.to_string(), qualified_type_text(type_node));
                    }
                }
            }
            _ => {}
        }
    }
    types
}

/// Renders a declared type with every class name fully qualified, as Rector
/// prints it; `self`, `static` and `parent` give nothing.
fn qualified_type_text(type_node: &Node<'_>) -> Option<String> {
    match type_node {
        Node::Identifier(node) => {
            let lowered = text(node.value).to_lowercase();
            (!["self", "static", "parent"].contains(&lowered.as_str())).then_some(lowered)
        }
        Node::Name(_) | Node::NameFullyQualified(_) => {
            let lowered = methodreturn::type_text(type_node)?.to_lowercase();
            if ["self", "static", "parent"].contains(&lowered.as_str()) {
                return None;
            }
            if [
                "int", "float", "string", "bool", "false", "true", "array", "null", "callable", "iterable", "object",
                "mixed",
            ]
            .contains(&lowered.as_str())
            {
                return Some(lowered);
            }
            Some(format!("\\{}", resolved_name(type_node)?.trim_start_matches('\\')))
        }
        Node::Nullable(node) => Some(format!("?{}", qualified_type_text(node.expr.as_ref()?)?)),
        Node::Union(node) => join_qualified_types(node.types.as_deref(), "|", "", ""),
        Node::Intersection(node) if node.open_parenthesis_tkn.is_some() => {
            join_qualified_types(node.types.as_deref(), "&", "(", ")")
        }
        Node::Intersection(node) => join_qualified_types(node.types.as_deref(), "&", "", ""),
        _ => None,
    }
}

fn join_qualified_types(types: Option<&[Node<'_>]>, separator: &str, prefix: &str, suffix: &str) -> Option<String> {
    let parts = types
        .unwrap_or_default()
        .iter()
        .map(qualified_type_text)
        .collect::<Option<Vec<_>>>()?;
    (!parts.is_empty()).then(|| format!("{prefix}{}{suffix}", parts.join(separator)))
}

/// The class a closure returns when every return yields one variable that a
/// top-level statement narrows first - `assert($value instanceof Foo)`, an
/// `if (!$value instanceof Foo)` that throws, or in a PHPUnit test case
/// `assertInstanceOf(Foo::class, $value)` - and nothing rebinds it afterwards.
/// A type the variable is known to have before must be Foo or an ancestor of
/// it, as PHPStan intersects the two. `$this` is narrowed only in a trait.
/// Some(None) when the variable is narrowed but not to a type to declare.
fn narrowed_instance_type(
    closure: &ExprClosure<'_>,
    returns: &[&StmtReturn<'_>],
    in_test_case: bool,
    in_trait: bool,
    resolver: &TypeResolver<'_>,
) -> Option<Option<String>> {
    let mut name: Option<&str> = None;
    for return_node in returns {
        let Some(Node::ExprVariable(variable)) = &return_node.expr else {
            return None;
        };
        let variable_name = identifier_name(variable.name.as_ref())?;
        if name.is_some_and(|name| name != variable_name) {
            return None;
        }
        name = Some(variable_name);
    }
    let name = name?;
    if name == "$this" && (!in_trait || closure.static_tkn.is_some()) {
        return None;
    }
    let statements = closure.stmts.as_deref().unwrap_or_default();
    if statements
        .iter()
        .any(|statement| has_hidden_access(statement) || binds_by_reference(statement, name))
        || uses_by_reference(closure, name)
    {
        return None;
    }
    for (index, statement) in statements.iter().enumerate() {
        let narrowed = if in_test_case {
            asserted_class(statement, name)
        } else {
            None
        };
        let narrowed = narrowed.or_else(|| {
            let class = narrowing_class(statement, name)?;
            Some((class.clone(), class))
        });
        if let Some((printed, class)) = narrowed {
            let after = &statements[index + 1..];
            if after
                .iter()
                .any(|statement| methodreturn::is_written(statement, name) || passes_as_argument(statement, name))
            {
                return Some(None);
            }
            return Some(prior_allows(closure, &statements[..index], name, &class, resolver).then_some(printed));
        }
        // a return ahead of the narrowing would skip it
        if !methodreturn::collect_returns(statement).is_empty() {
            return None;
        }
    }
    None
}

/// The class, fully qualified, a `assert($name instanceof Foo);` statement or
/// an `if (!$name instanceof Foo) { ... throw ...; }` without other branches
/// narrows the variable to.
fn narrowing_class(statement: &Node<'_>, name: &str) -> Option<String> {
    let instance_of = match statement {
        Node::StmtExpression(expression) => {
            let call = funccall::named(expression.expr.as_ref()?, "assert", 1)?;
            match call.args.as_deref()?.first()? {
                Node::Argument(argument) => argument.expr.as_ref()?,
                _ => return None,
            }
        }
        Node::StmtIf(node) => {
            if node.else_if.as_ref().is_some_and(|branches| !branches.is_empty()) || node.r#else.is_some() {
                return None;
            }
            let body = node.stmt.as_ref()?;
            let last = match body {
                Node::StmtStmtList(list) => list.stmts.as_deref().unwrap_or_default().last()?,
                other => other,
            };
            let throws = match last {
                Node::StmtThrow(_) => true,
                Node::StmtExpression(expression) => matches!(expression.expr, Some(Node::ExprThrow(_))),
                _ => false,
            };
            if !throws || !methodreturn::collect_returns(body).is_empty() {
                return None;
            }
            let Some(Node::ExprBooleanNot(not)) = &node.cond else {
                return None;
            };
            unbracketed(not.expr.as_ref()?)
        }
        _ => return None,
    };
    let Node::ExprInstanceOf(instance_of) = unbracketed(instance_of) else {
        return None;
    };
    if !is_variable_named(instance_of.expr.as_ref(), name) {
        return None;
    }
    class_name(instance_of.class.as_ref()?)
}

fn unbracketed<'t, 'a>(node: &'t Node<'a>) -> &'t Node<'a> {
    match node {
        Node::ExprBrackets(brackets) => brackets.expr.as_ref().map_or(node, unbracketed),
        _ => node,
    }
}

/// Whether the type the variable holds before the narrowing statements is
/// unknown, or known as the class or an ancestor of it, possibly null: an
/// untyped or class typed parameter, or the value of its one assignment.
fn prior_allows(
    closure: &ExprClosure<'_>,
    before: &[Node<'_>],
    name: &str,
    class: &str,
    resolver: &TypeResolver<'_>,
) -> bool {
    if name == "$this" {
        return true;
    }
    let writes: usize = before
        .iter()
        .map(|statement| methodreturn::write_count_in(statement, name))
        .sum();
    let members = match writes {
        0 => match parameter_named(closure, name) {
            Some(parameter) => match &parameter.r#type {
                None => return true,
                Some(type_node) => {
                    let (inner, nullable) = match type_node {
                        Node::Nullable(nullable) => (nullable.expr.as_ref(), true),
                        other => (Some(other), false),
                    };
                    if inner.and_then(methodreturn::type_text).is_some_and(|type_name| {
                        type_name.eq_ignore_ascii_case("object") || type_name.eq_ignore_ascii_case("mixed")
                    }) {
                        return true;
                    }
                    let Some(declared) = inner.and_then(class_name) else {
                        return false;
                    };
                    let mut members = Members::from([declared]);
                    if nullable {
                        members.insert("null".to_string());
                    }
                    members
                }
            },
            None => return true,
        },
        1 => {
            let assigned = before.iter().find_map(|statement| match statement {
                Node::StmtExpression(expression) => match &expression.expr {
                    Some(Node::ExprAssign(assign)) if is_variable_named(assign.var.as_ref(), name) => {
                        assign.expr.as_ref()
                    }
                    _ => None,
                },
                _ => None,
            });
            match assigned.and_then(|value| resolver.resolve(value)) {
                Some(members) => members,
                None => return true,
            }
        }
        _ => return true,
    };
    members.iter().all(|member| {
        member == "null"
            || member == "mixed"
            || (member.starts_with('\\')
                && (member.eq_ignore_ascii_case(class)
                    || resolver
                        .collector
                        .is_some_and(|collector| collector.is_subtype_of(class, member))))
    })
}

fn parameter_named<'t, 'a>(closure: &'t ExprClosure<'a>, name: &str) -> Option<&'t php_parser::ast::Parameter<'a>> {
    closure.params.iter().flatten().find_map(|parameter| match parameter {
        Node::Parameter(parameter) if is_variable_named(parameter.var.as_ref(), name) => Some(&**parameter),
        _ => None,
    })
}

/// Whether the variable is bound by reference: `$a = &$name`, `&$name` in an
/// array or foreach, or a closure `use (&$name)`.
fn binds_by_reference(statement: &Node<'_>, name: &str) -> bool {
    let mut found = false;
    inspect(statement, &mut |node| {
        found |= match node {
            Node::ExprAssignReference(assign) => {
                is_variable_named(assign.var.as_ref(), name) || is_variable_named(assign.expr.as_ref(), name)
            }
            Node::ExprArrayItem(item) => item.ampersand_tkn.is_some() && is_variable_named(item.val.as_ref(), name),
            Node::ExprClosureUse(closure_use) => {
                closure_use.ampersand_tkn.is_some() && is_variable_named(closure_use.var.as_ref(), name)
            }
            Node::StmtForeach(foreach) => {
                foreach.ampersand_tkn.is_some() && is_variable_named(foreach.var.as_ref(), name)
            }
            _ => false,
        };
        !found
    });
    found
}

/// Whether a call takes the variable as an argument, which could rebind it
/// by reference.
fn passes_as_argument(statement: &Node<'_>, name: &str) -> bool {
    let mut passed = false;
    inspect(statement, &mut |node| {
        if let Node::Argument(argument) = node {
            passed |= is_variable_named(argument.expr.as_ref(), name);
        }
        !passed
    });
    passed
}

/// Whether a statement of the body is an `assertInstanceOf()` of a returned variable.
fn asserts_returned_instance(statements: &[Node<'_>], returns: &[&StmtReturn<'_>]) -> bool {
    returns.iter().any(|node| match &node.expr {
        Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()).is_some_and(|name| {
            statements
                .iter()
                .any(|statement| asserted_class(statement, name).is_some())
        }),
        _ => false,
    })
}

/// The class of a `$this->assertInstanceOf(Foo::class, $name)` statement, or
/// its `self::`/`static::` form, as written and fully qualified.
fn asserted_class(statement: &Node<'_>, name: &str) -> Option<(String, String)> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let (method_name, arguments) = match expression.expr.as_ref()? {
        Node::ExprMethodCall(call) if is_variable_named(call.var.as_ref(), "$this") => {
            (call.method.as_ref(), call.args.as_deref())
        }
        Node::ExprStaticCall(call) if is_self_or_static(call.class.as_ref()) => {
            (call.call.as_ref(), call.args.as_deref())
        }
        _ => return None,
    };
    let arguments = arguments.unwrap_or_default();
    if !identifier_name(method_name).is_some_and(|method| method.eq_ignore_ascii_case("assertInstanceOf"))
        || arguments.len() < 2
    {
        return None;
    }
    let class_argument = positional_argument(&arguments[0])?;
    let value_argument = positional_argument(&arguments[1]).flatten();
    if !is_variable_named(value_argument, name) {
        return None;
    }
    let Some(Node::ExprClassConstFetch(class_fetch)) = class_argument else {
        return None;
    };
    if !identifier_name(class_fetch.r#const.as_ref()).is_some_and(|constant| constant.eq_ignore_ascii_case("class")) {
        return None;
    }
    let class = class_fetch.class.as_ref()?;
    match class {
        Node::Name(_) if is_self_or_static(Some(class)) || is_named(class, "parent") => None,
        Node::Name(_) | Node::NameFullyQualified(_) => Some((methodreturn::type_text(class)?, class_name(class)?)),
        _ => None,
    }
}

fn positional_argument<'t, 'a>(argument: &'t Node<'a>) -> Option<Option<&'t Node<'a>>> {
    match argument {
        Node::Argument(argument) if argument.name.is_none() && argument.variadic_tkn.is_none() => {
            Some(argument.expr.as_ref())
        }
        _ => None,
    }
}

fn uses_by_reference(closure: &ExprClosure<'_>, name: &str) -> bool {
    closure.uses.iter().flatten().any(|closure_use| {
        matches!(closure_use, Node::ExprClosureUse(closure_use)
            if closure_use.ampersand_tkn.is_some() && is_variable_named(closure_use.var.as_ref(), name))
    })
}

fn is_self_or_static(node: Option<&Node<'_>>) -> bool {
    node.is_some_and(|node| is_named(node, "self") || is_named(node, "static"))
}

fn is_named(node: &Node<'_>, expected: &str) -> bool {
    let Node::Name(name) = node else {
        return false;
    };
    matches!(name.parts.as_deref(), Some([Node::NamePart(part)]) if text(part.value).eq_ignore_ascii_case(expected))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{assert_rule, with_root};

    const FACTORY: &str = r#"<?php
class Factory
{
    public static function create(): self { return new self(); }
    public static function count(): int { return 1; }
    public function instance(): self { return $this; }
}
class Child extends Factory {}
"#;

    fn closure(return_type: &str, body: &str) -> String {
        format!("<?php\n$callback = function ($item){return_type} {{\n    {body}\n}};")
    }

    fn test_closure(parent: &str, return_type: &str, body: &str) -> String {
        format!(
            "<?php\nfinal class SomeTest extends {parent}\n{{\n    public function test()\n    {{\n        $callback = function (object $object){return_type} {{\n            {body}\n        }};\n    }}\n}}"
        )
    }

    fn check_on(php_version: Option<Version>, source: &str, expected: &str) {
        let mut collector = Collector::new();
        with_root(source, |_, root| collector.collect(root));
        assert_rule(
            &AddClosureReturnType::with_collector(php_version, Some(Arc::new(collector))),
            source,
            expected,
        );
    }

    fn check(source: &str, expected: &str) {
        check_on(None, source, expected);
    }

    #[test]
    fn types_arrays_of_any_kind_as_array() {
        let bodies = [
            "$items = $value->tagged();\n    return is_array($items) ? $items : iterator_to_array($items);",
            "if (is_array($value) && isset($value['name'])) {\n        return $value;\n    }\n    return ['name' => $value];",
        ];
        for body in bodies {
            check(
                &format!("<?php\n$callback = function ($value) {{\n    {body}\n}};"),
                &format!("<?php\n$callback = function ($value): array {{\n    {body}\n}};"),
            );
        }
        let source = "<?php\n$callback = function ($value) {\n    if ($value) {\n        return $value;\n    }\n    return [];\n};";
        check(source, source);
    }

    #[test]
    fn types_get_class_of_an_untyped_parameter() {
        check(
            &closure("", "return get_class($item);"),
            &closure(": string|false", "return get_class($item);"),
        );
        check(
            &closure("", "return \\zstd_compress($item, 3);"),
            &closure(": string|false", "return \\zstd_compress($item, 3);"),
        );
    }

    #[test]
    fn leaves_a_string_joined_to_a_call_that_may_return_an_array() {
        let source = "<?php\n$a = function ($value) { return 'a' . str_replace('a', 'b', $value); };";
        check(source, source);
        check(
            "<?php\n$a = function ($value) { return 'a' . $value; };",
            "<?php\n$a = function ($value): string { return 'a' . $value; };",
        );
    }

    #[test]
    fn types_a_static_call_by_the_declared_return_type() {
        check(
            &format!(
                "{FACTORY}{}",
                "$a = function () { return Factory::create(); };\n$b = function () { return Factory::count(); };"
            ),
            &format!(
                "{FACTORY}{}",
                "$a = function (): \\Factory { return Factory::create(); };\n$b = function (): int { return Factory::count(); };"
            ),
        );
    }

    #[test]
    fn keeps_an_inherited_self_return_and_types_an_instance_method() {
        check(
            &format!(
                "{FACTORY}{}",
                "$a = function () { return Child::create(); };\n$b = function () { return Factory::instance(); };"
            ),
            &format!(
                "{FACTORY}{}",
                "$a = function () { return Child::create(); };\n$b = function (): \\Factory { return Factory::instance(); };"
            ),
        );
    }

    #[test]
    fn types_a_native_function_call_by_its_return_type() {
        check(
            "<?php\n$row = array_map(function ($cell) {\n    return preg_quote($cell, '/');\n}, $cells);\n$keys = array_map(function ($key) {\n    return explode(';', (string) $key);\n}, $keys);",
            "<?php\n$row = array_map(function ($cell): string {\n    return preg_quote($cell, '/');\n}, $cells);\n$keys = array_map(function ($key): array {\n    return explode(';', (string) $key);\n}, $keys);",
        );
    }

    #[test]
    fn types_arithmetic_over_native_int_calls() {
        check(
            "<?php\nusort($paths, function (string $a, string $b) {\n    return strlen($a) - strlen($b);\n});\n$negate = function () {\n    return -1;\n};",
            "<?php\nusort($paths, function (string $a, string $b): int {\n    return strlen($a) - strlen($b);\n});\n$negate = function (): int {\n    return -1;\n};",
        );
    }

    #[test]
    fn types_json_decode_of_a_constant_object_and_keeps_a_union_before_php_80() {
        check(
            "<?php\n$mock = function () {\n    return json_decode('{\"mock\":true}');\n};",
            "<?php\n$mock = function (): \\stdClass {\n    return json_decode('{\"mock\":true}');\n};",
        );
        check(
            "<?php\n$decode = function ($json) {\n    return json_decode($json);\n};",
            "<?php\n$decode = function ($json) {\n    return json_decode($json);\n};",
        );
        check_on(
            Some(Version::new(7, 4)),
            "<?php\n$read = function ($file) {\n    return file_get_contents($file);\n};",
            "<?php\n$read = function ($file) {\n    return file_get_contents($file);\n};",
        );
    }

    const TREE: &str = r#"<?php
namespace App;

interface EntityInterface {}

class Tree
{
    protected function groupResult(array $row): EntityInterface|array { return $row; }
    protected function saveLinks(): bool { return true; }
    protected function event(): mixed { return null; }
    protected function replace(): string|array { return ''; }

"#;

    #[test]
    fn types_native_calls_php_narrows_by_an_argument() {
        check(
            "<?php\n$clean = function ($val) {\n    return str_replace([\"\\r\", \"\\n\"], '', $val);\n};\n$sum = function (...$args) {\n    return array_sum($args);\n};\n$keys = array_map(function (int|string $field) {\n    return preg_replace('/(\\.\\d+)+$/', '', (string)$field);\n}, $fields);\n$import = function (\\DOMNode $node) {\n    return simplexml_import_dom($node);\n};",
            "<?php\n$clean = function ($val): array|string {\n    return str_replace([\"\\r\", \"\\n\"], '', $val);\n};\n$sum = function (...$args): int|float {\n    return array_sum($args);\n};\n$keys = array_map(function (int|string $field): ?string {\n    return preg_replace('/(\\.\\d+)+$/', '', (string)$field);\n}, $fields);\n$import = function (\\DOMNode $node): ?\\SimpleXMLElement {\n    return simplexml_import_dom($node);\n};",
        );
        check_on(
            Some(Version::new(7, 4)),
            "<?php\n$sum = function (...$args) {\n    return array_sum($args);\n};",
            "<?php\n$sum = function (...$args) {\n    return array_sum($args);\n};",
        );
    }

    #[test]
    fn types_the_union_of_two_arrays() {
        check(
            "<?php\n$select = function (array $columns) {\n    return array_combine($columns, $columns) + [\n        'row_num' => 1,\n    ];\n};",
            "<?php\n$select = function (array $columns): array {\n    return array_combine($columns, $columns) + [\n        'row_num' => 1,\n    ];\n};",
        );
    }

    fn tree(body: &str) -> String {
        format!("{TREE}    public function run($rows)\n    {{\n{body}\n    }}\n}}\n")
    }

    #[test]
    fn types_a_class_typed_parameter_and_a_method_call_on_this() {
        check(
            &tree(
                "        $a = function (EntityInterface $entity) {\n            return $entity;\n        };\n        $b = function () {\n            return $this->saveLinks();\n        };",
            ),
            &tree(
                "        $a = function (EntityInterface $entity): \\App\\EntityInterface {\n            return $entity;\n        };\n        $b = function (): bool {\n            return $this->saveLinks();\n        };",
            ),
        );
    }

    #[test]
    fn prints_a_declared_union_in_its_order() {
        check(
            &tree(
                "        return array_map(function ($row) {\n            return $this->groupResult($row);\n        }, $rows);",
            ),
            &tree(
                "        return array_map(function ($row): \\App\\EntityInterface|array {\n            return $this->groupResult($row);\n        }, $rows);",
            ),
        );
    }

    #[test]
    fn keeps_mixed_and_an_anonymous_class() {
        let source = tree(
            "        $a = function () {\n            return $this->event();\n        };\n        $b = function () {\n            return new class {};\n        };",
        );
        check(&source, &source);
    }

    #[test]
    fn types_null_on_php_82() {
        check_on(
            Some(Version::new(8, 2)),
            "<?php\n$none = function () {\n    return null;\n};",
            "<?php\n$none = function (): null {\n    return null;\n};",
        );
        check_on(
            Some(Version::new(8, 1)),
            "<?php\n$none = function () {\n    return null;\n};",
            "<?php\n$none = function () {\n    return null;\n};",
        );
    }

    #[test]
    fn types_only_true_as_true_on_php_82() {
        let source =
            "<?php\n$callback = function ($a) {\n    if ($a) {\n        return true;\n    }\n    return true;\n};";
        check_on(
            Some(Version::new(8, 2)),
            source,
            "<?php\n$callback = function ($a): true {\n    if ($a) {\n        return true;\n    }\n    return true;\n};",
        );
        check_on(
            Some(Version::new(8, 1)),
            source,
            "<?php\n$callback = function ($a): bool {\n    if ($a) {\n        return true;\n    }\n    return true;\n};",
        );
    }

    #[test]
    fn types_a_returned_local_assigned_a_new_once() {
        check(
            "<?php\nnamespace App;\n\nI18n::setTranslator('default', function () use ($messages) {\n    $package = new Package('default');\n    $package->setMessages($messages);\n\n    return $package;\n});",
            "<?php\nnamespace App;\n\nI18n::setTranslator('default', function () use ($messages): \\App\\Package {\n    $package = new Package('default');\n    $package->setMessages($messages);\n\n    return $package;\n});",
        );
    }

    #[test]
    fn types_a_returned_local_passed_to_a_method_taking_it_by_value() {
        check(
            "<?php\nnamespace App;\n\n$a = function () use ($app) {\n    $package = new Package();\n    $app->refresh('package', $package);\n\n    return $package;\n};",
            "<?php\nnamespace App;\n\n$a = function () use ($app): \\App\\Package {\n    $package = new Package();\n    $app->refresh('package', $package);\n\n    return $package;\n};",
        );
    }

    #[test]
    fn keeps_a_returned_local_passed_on_or_assigned_again() {
        let source = "<?php\n$a = function () {\n    $package = new Package();\n    configure($package);\n\n    return $package;\n};\n$b = function ($other) {\n    $package = new Package();\n    if ($other) {\n        $package = $other;\n    }\n\n    return $package;\n};\n$c = function () use (&$package) {\n    $package = new Package();\n\n    return $package;\n};";
        check(source, source);
    }

    #[test]
    fn types_array_map_callbacks_by_their_items() {
        // the items of `$codes` are known to PHPStan, `array|string` would be too wide
        check(
            "<?php\n$codes = ['first', 'second'];\n$a = array_map(function ($name) {\n    return str_replace('a', 'b', $name);\n}, ['first', 'second']);\n$b = array_map(function ($code) {\n    return str_replace('a', 'b', $code);\n}, $codes);\n$c = array_map(function ($name) {\n    return str_replace('a', 'b', $name);\n}, $names);",
            "<?php\n$codes = ['first', 'second'];\n$a = array_map(function ($name): string {\n    return str_replace('a', 'b', $name);\n}, ['first', 'second']);\n$b = array_map(function ($code) {\n    return str_replace('a', 'b', $code);\n}, $codes);\n$c = array_map(function ($name) {\n    return str_replace('a', 'b', $name);\n}, $names);",
        );
    }

    #[test]
    fn types_arithmetic_over_untyped_parameters() {
        check(
            "<?php\n$a = function ($e) {\n    return $e['a']['b'] * -1;\n};\n$b = function ($reduction, $value) {\n    return $value + $reduction;\n};\n$c = function ($e) {\n    return $e % 2;\n};",
            "<?php\n$a = function ($e): int|float {\n    return $e['a']['b'] * -1;\n};\n$b = function ($reduction, $value): float|int|array {\n    return $value + $reduction;\n};\n$c = function ($e): int {\n    return $e % 2;\n};",
        );
    }

    #[test]
    fn keeps_arithmetic_over_a_written_parameter_or_before_php_80() {
        let written = "<?php\n$a = function ($e) {\n    $e = trim($e);\n    return $e * 2;\n};\n$b = function ($e) {\n    return $e * '2';\n};";
        check(written, written);
        let source = "<?php\n$a = function ($e) {\n    return $e * 2;\n};";
        check_on(Some(Version::new(7, 4)), source, source);
    }

    #[test]
    fn types_version_compare_and_var_export_returning() {
        check(
            "<?php\n$a = function () use ($version) {\n    return version_compare($version, '8.0', '>=');\n};\n$b = function ($key) {\n    return var_export($key, true);\n};\n$c = function () use ($version) {\n    return version_compare($version, '8.0');\n};",
            "<?php\n$a = function () use ($version): bool {\n    return version_compare($version, '8.0', '>=');\n};\n$b = function ($key): string {\n    return var_export($key, true);\n};\n$c = function () use ($version): int {\n    return version_compare($version, '8.0');\n};",
        );
    }

    #[test]
    fn types_a_returned_closure() {
        check(
            "<?php\n$conditions = function (string $field) {\n    return function ($query) use ($field) {\n        $query->where($field);\n    };\n};\n$short = function () {\n    return fn() => 1;\n};",
            "<?php\n$conditions = function (string $field): \\Closure {\n    return function ($query) use ($field) {\n        $query->where($field);\n    };\n};\n$short = function (): \\Closure {\n    return fn() => 1;\n};",
        );
    }

    #[test]
    fn joins_returned_types_in_the_order_they_appear() {
        check(
            "<?php\n$callback = function () {\n    if (rand(0, 1)) {\n        return true;\n    }\n    return rand(0, 1) ? [] : 0;\n};\n$reversed = function ($item) {\n    if ($item) {\n        return 'one';\n    }\n    return 1;\n};",
            "<?php\n$callback = function (): true|array|int {\n    if (rand(0, 1)) {\n        return true;\n    }\n    return rand(0, 1) ? [] : 0;\n};\n$reversed = function ($item): string|int {\n    if ($item) {\n        return 'one';\n    }\n    return 1;\n};",
        );
    }

    #[test]
    fn keeps_a_declared_union_in_its_order_with_null_last() {
        check(
            &tree(
                "        $a = function () {\n            return $this->replace();\n        };\n        $b = function ($input) {\n            if ($input) {\n                return null;\n            }\n            if ($input === 'xml') {\n                return new \\SimpleXMLElement($input);\n            }\n            return new \\DOMDocument();\n        };",
            ),
            &tree(
                "        $a = function (): string|array {\n            return $this->replace();\n        };\n        $b = function ($input): \\SimpleXMLElement|\\DOMDocument|null {\n            if ($input) {\n                return null;\n            }\n            if ($input === 'xml') {\n                return new \\SimpleXMLElement($input);\n            }\n            return new \\DOMDocument();\n        };",
            ),
        );
    }

    #[test]
    fn types_bool_from_a_native_bool_call() {
        check(
            &closure("", "return is_string($item);"),
            &closure(": bool", "return is_string($item);"),
        );
    }

    #[test]
    fn types_string_from_a_cast() {
        check(
            &closure("", "return (string) $item;"),
            &closure(": string", "return (string) $item;"),
        );
    }

    #[test]
    fn types_an_array_literal_cast_to_object_as_std_class() {
        check(
            &closure("", "return (object) ['item' => $item];"),
            &closure(": \\stdClass", "return (object) ['item' => $item];"),
        );
    }

    #[test]
    fn types_a_json_encode_throwing_on_error_as_string() {
        check(
            &closure("", "return json_encode($item, JSON_THROW_ON_ERROR);"),
            &closure(": string", "return json_encode($item, JSON_THROW_ON_ERROR);"),
        );
        // by its native string|false in a ternary, too wide for what it returns
        let body = "return $item ? json_encode($item, JSON_THROW_ON_ERROR) : null;";
        check(&closure("", body), &closure("", body));
    }

    #[test]
    fn types_array_from_an_array_literal() {
        check(
            &closure("", "return [1, 2, 3];"),
            &closure(": array", "return [1, 2, 3];"),
        );
    }

    #[test]
    fn types_a_plainly_named_class_from_new() {
        check(
            &closure("", "return new DateTime();"),
            &closure(": \\DateTime", "return new DateTime();"),
        );
    }

    #[test]
    fn types_an_imported_class_from_new_fully_qualified() {
        // craftcms/cms src/services/OAuth.php
        check(
            "<?php\nnamespace App;\nuse craft\\oauth\\Scope;\n$callback = function () {\n    return new Scope();\n};",
            "<?php\nnamespace App;\nuse craft\\oauth\\Scope;\n$callback = function (): \\craft\\oauth\\Scope {\n    return new Scope();\n};",
        );
    }

    #[test]
    fn types_a_nullable_new_fully_qualified() {
        // craftcms/cms src/services/PersonalAccessTokens.php
        let body = "if (!$item) {\n        return null;\n    }\n    return new ScopeGroup(handle: 'mcp');";
        check(
            &format!(
                "<?php\nnamespace App;\nuse craft\\oauth\\ScopeGroup;\n$callback = function ($item) {{\n    {body}\n}};"
            ),
            &format!(
                "<?php\nnamespace App;\nuse craft\\oauth\\ScopeGroup;\n$callback = function ($item): ?\\craft\\oauth\\ScopeGroup {{\n    {body}\n}};"
            ),
        );
    }

    #[test]
    fn joins_false_and_a_string_in_order_of_appearance() {
        // craftcms/cms src/base/Element.php
        let body = "if (!$item) {\n        return false;\n    }\n    return $item . 'label';";
        check(&closure("", body), &closure(": false|string", body));
        // craftcms/cms src/elements/Asset.php
        let body = "return $item ? 'chip' . $item : false;";
        check(&closure("", body), &closure(": string|false", body));
    }

    #[test]
    fn folds_false_beside_null_into_bool_before_php_82() {
        let body = "return $item ? false : null;";
        check_on(Some(Version::new(8, 1)), &closure("", body), &closure(": ?bool", body));
        check_on(Some(Version::new(8, 2)), &closure("", body), &closure(": ?false", body));
    }

    #[test]
    fn folds_true_and_false_beside_bool_into_bool() {
        let body = "if ($item) {\n        return true;\n    }\n    return 'one';";
        check(&closure("", body), &closure(": true|string", body));
        check_on(
            Some(Version::new(8, 1)),
            &closure("", body),
            &closure(": bool|string", body),
        );
        let body = "if ($item) {\n        return is_string($item);\n    }\n    return $item ? false : 'one';";
        check(&closure("", body), &closure(": bool|string", body));
    }

    #[test]
    fn types_a_local_variable_by_its_last_assignment() {
        // craftcms/cms src/web/View.php
        let body =
            "$token = 'tok_' . StringHelper::randomString(10);\n    $tokens[$token] = $matches[0];\n    return $token;";
        check(
            &format!("<?php\n$callback = function (array $matches) use (&$tokens) {{\n    {body}\n}};"),
            &format!("<?php\n$callback = function (array $matches) use (&$tokens): string {{\n    {body}\n}};"),
        );
        // craftcms/cms src/services/Entries.php
        let body = "$section = new Section($result);\n    $remove($settings, $section->id);\n    return $section;";
        check(
            &format!("<?php\nuse craft\\models\\Section;\n$callback = function (array $result) {{\n    {body}\n}};"),
            &format!(
                "<?php\nuse craft\\models\\Section;\n$callback = function (array $result): \\craft\\models\\Section {{\n    {body}\n}};"
            ),
        );
    }

    #[test]
    fn types_a_local_variable_appended_to_before_the_return() {
        // craftcms/cms src/base/conditions/BaseCondition.php
        let body = "$html = Html::beginTag('li');\n    if ($item) {\n        $html .= Html::tag('span', $item);\n    }\n    $html .= Html::endTag('li');\n    return $html;";
        check(&closure("", body), &closure(": string", body));
        let body = "$html = 'x' . Html::beginTag('div');\n    if ($item) {\n        $html .= Html::tag('span', $item);\n    }\n    return $html;";
        check(&closure("", body), &closure(": string", body));
    }

    #[test]
    fn types_a_local_variable_assigned_in_the_enclosing_block() {
        // craftcms/cms src/services/ProjectConfig.php
        let body = "foreach ($item as $i => $segment) {\n        $result = $segment <=> $i;\n        if ($result !== 0) {\n            return $result;\n        }\n    }\n    return 0;";
        check(&closure("", body), &closure(": int", body));
        // craftcms/cms src/controllers/ElementSelectorModalsController.php
        let body = "$inValues = in_array($item, [1, 2]);\n    return $item ? $inValues : !$inValues;";
        check(&closure("", body), &closure(": bool", body));
    }

    #[test]
    fn leaves_a_local_variable_that_may_be_unassigned_or_changed_untouched() {
        for body in [
            // assigned on one path only
            "if ($item) {\n        $html = 'a';\n    }\n    return $html;",
            // assigned after the read
            "foreach ($item as $value) {\n        if ($value) {\n            return $html;\n        }\n        $html = 'a';\n    }\n    return 'b';",
            // unknown value
            "$html = Html::beginTag('li');\n    return $html;",
            // passed to a call that may take it by reference
            "$html = 'a';\n    change($html);\n    return $html;",
            // bound by reference
            "$html = 'a';\n    $other = &$html;\n    $other = 1;\n    return $html;",
            "$html = 'a';\n    foreach ($item as $html) {\n    }\n    return $html;",
            // rebound unseen
            "$html = 'a';\n    extract($item);\n    return $html;",
            "$html = 'a';\n    goto end;\n    end:\n    return $html;",
            // craftcms/cms tests/unit/helpers/ComponentHelperTest.php: PHPStan reads the tag
            "/** @var Item $html */\n    $html = 'a';\n    return $html;",
        ] {
            check(&closure("", body), &closure("", body));
        }
        // a later write of another type
        let body = "$html = 'a';\n    while ($item) {\n        if ($item > 1) {\n            return $html;\n        }\n        $html = 1;\n    }\n    return 'b';";
        check(&closure("", body), &closure(": int|string", body));
        let source =
            "<?php\n$callback = function () use (&$html) {\n    $html = 'a';\n    run();\n    return $html;\n};";
        check(source, source);
    }

    #[test]
    fn types_a_property_of_a_variable_narrowed_by_instanceof() {
        // craftcms/cms src/elements/db/AssetQuery.php
        let volume = "<?php\nnamespace craft\\models;\n\nclass Volume\n{\n    public ?int $id = null;\n}\n";
        let body = "if (is_string($item)) {\n        $item = find($item);\n    }\n    return $item instanceof Volume ? $item->id : null;";
        check(
            &format!("{volume}$callback = function ($item) {{\n    {body}\n}};"),
            &format!("{volume}$callback = function ($item): ?int {{\n    {body}\n}};"),
        );
        // the flow pass types the assignment by its value
        let body = "return $item instanceof Volume ? ($item = $item->id) : null;";
        check(
            &format!("{volume}$callback = function ($item) {{\n    {body}\n}};"),
            &format!("{volume}$callback = function ($item): ?int {{\n    {body}\n}};"),
        );
        // not narrowed outside the ternary
        for body in [
            "return $item->id;",
            "return !$item instanceof Volume ? $item->id : null;",
        ] {
            let source = format!("{volume}$callback = function ($item) {{\n    {body}\n}};");
            check(&source, &source);
        }
    }

    #[test]
    fn types_int_when_every_branch_returns_an_int() {
        check(
            &closure("", "if ($item) {\n        return 1;\n    }\n    return $item <=> 2;"),
            &closure(
                ": int",
                "if ($item) {\n        return 1;\n    }\n    return $item <=> 2;",
            ),
        );
    }

    #[test]
    fn types_a_fully_qualified_class_from_new() {
        check(
            &closure("", "return new \\DateTime();"),
            &closure(": \\DateTime", "return new \\DateTime();"),
        );
    }

    #[test]
    fn types_array_from_a_variable_holding_an_array_literal() {
        check(
            &closure("", "$items = [4, 5, 6];\n    return $items;"),
            &closure(": array", "$items = [4, 5, 6];\n    return $items;"),
        );
    }

    #[test]
    fn leaves_a_closure_that_can_fall_through_untouched() {
        check(
            &closure("", "if ($item) {\n        return 1;\n    }"),
            &closure("", "if ($item) {\n        return 1;\n    }"),
        );
    }

    #[test]
    fn types_a_union_of_returned_literals_in_their_order() {
        check(
            &closure("", "if ($item) {\n        return 1;\n    }\n    return 'one';"),
            &closure(
                ": int|string",
                "if ($item) {\n        return 1;\n    }\n    return 'one';",
            ),
        );
        check_on(
            Some(Version::new(7, 4)),
            &closure("", "if ($item) {\n        return 1;\n    }\n    return 'one';"),
            &closure("", "if ($item) {\n        return 1;\n    }\n    return 'one';"),
        );
    }

    #[test]
    fn leaves_an_unknown_value_untouched() {
        check(&closure("", "return $item;"), &closure("", "return $item;"));
    }

    #[test]
    fn leaves_a_closure_without_return_to_the_void_rule() {
        check(&closure("", "echo $item;"), &closure("", "echo $item;"));
    }

    #[test]
    fn leaves_a_generator_untouched() {
        check(
            &closure("", "yield 1;\n    return 1;"),
            &closure("", "yield 1;\n    return 1;"),
        );
    }

    #[test]
    fn only_reads_the_closure_s_own_returns() {
        check(
            &closure("", "$inner = function () {\n        return 'x';\n    };\n    return 1;"),
            &closure(
                ": int",
                "$inner = function (): string {\n        return 'x';\n    };\n    return 1;",
            ),
        );
    }

    #[test]
    fn types_a_returned_scalar_parameter() {
        check(
            r#"<?php
$callback = function (int $number) {
    return $number;
};"#,
            r#"<?php
$callback = function (int $number): int {
    return $number;
};"#,
        );
    }

    #[test]
    fn types_arithmetic_over_int_parameters() {
        check(
            r#"<?php
$callback = function (int $first, int $second) {
    return $first - $second;
};"#,
            r#"<?php
$callback = function (int $first, int $second): int {
    return $first - $second;
};"#,
        );
    }

    #[test]
    fn types_arithmetic_with_a_float_operand_as_float() {
        check(
            r#"<?php
$callback = function (int $first) {
    return $first * 1.5;
};"#,
            r#"<?php
$callback = function (int $first): float {
    return $first * 1.5;
};"#,
        );
    }

    #[test]
    fn types_a_native_method_of_a_local_new_object() {
        check(
            r#"<?php
$callback = function () {
    $date = new \DateTime('now');
    return $date->format('Y');
};"#,
            r#"<?php
$callback = function (): string {
    $date = new \DateTime('now');
    return $date->format('Y');
};"#,
        );
    }

    #[test]
    fn types_a_method_call_on_a_property_typed_as_an_intersection() {
        let source = |types: [&str; 3]| {
            format!(
                r#"<?php
class Job {{ public function getId(): string {{ return ''; }} }}
interface Publisher {{ public function put(string $data): Job; }}
interface Subscriber {{ public function reserve(): ?Job; }}
final class Connection
{{
    public function __construct(private Publisher&Subscriber $client) {{}}
    public function send(string $message)
    {{
        return $this->run(function () use ($message){} {{
            $job = $this->client->put($message);
            return $job->getId();
        }});
    }}
    public function get()
    {{
        return $this->run(function (){} {{
            return $this->client->reserve();
        }});
    }}
    public function client()
    {{
        return $this->run(function (){} {{
            return $this->client;
        }});
    }}
    private function run(callable $command): mixed {{ return $command(); }}
}}"#,
                types[0], types[1], types[2]
            )
        };
        check(
            &source(["", "", ""]),
            &source([": string", ": ?\\Job", ": \\Publisher&\\Subscriber"]),
        );
    }

    #[test]
    fn types_str_replace_on_a_subject_that_may_be_a_string_and_no_array() {
        let source = |subject: &str, return_type: &str| {
            format!(
                "<?php\nfunction run({subject} $text)\n{{\n    return function () use ($text){return_type} {{\n        return str_replace('-', '_', $text);\n    }};\n}}"
            )
        };
        check(&source("?string", ""), &source("?string", ": string"));
        check(&source("int|string", ""), &source("int|string", ": string"));
        check(&source("string|array", ""), &source("string|array", ""));
    }

    #[test]
    fn types_a_method_call_on_a_union_of_classes_declaring_it_alike() {
        // symfony/symfony src/Symfony/Component/Serializer/DependencyInjection/AttributeMetadataPass.php
        let source = |return_type: &str| {
            format!(
                "<?php\nfunction has(\\ReflectionProperty|\\ReflectionMethod $member): bool\n{{\n    return (bool) array_filter(['a'], function (string $attribute) use ($member){return_type} {{\n        return $member->getAttributes($attribute);\n    }});\n}}"
            )
        };
        check(&source(""), &source(": array"));
    }

    #[test]
    fn types_the_whole_match_and_its_offset_with_preg_offset_capture() {
        // symfony/symfony src/Symfony/Component/AssetMapper/Compiler/CssAssetUrlCompiler.php
        let source = |body: &str, flags: &str, return_type: &str| {
            format!(
                "<?php\n$text = preg_replace_callback('/(a)(b)?/', function ($matches){return_type} {{\n    {body}\n}}, $content, -1, $count, {flags});"
            )
        };
        let cases = [
            (
                "if ($matches[0][1] > 5) {\n        return $matches[0][0];\n    }\n    return $matches[1][0] . 'x';",
                "\\PREG_OFFSET_CAPTURE",
                ": string",
            ),
            ("return $matches[0][1];", "PREG_OFFSET_CAPTURE", ": int"),
            // PHPStan reads the groups by the pattern
            ("return $matches[2][0] ?? '';", "PREG_OFFSET_CAPTURE", ""),
        ];
        for (body, flags, return_type) in cases {
            check(&source(body, flags, ""), &source(body, flags, return_type));
        }
    }

    #[test]
    fn leaves_a_native_method_of_an_object_passed_on_untouched() {
        check(
            r#"<?php
$callback = function () {
    $date = new \DateTime('now');
    change($date);
    return $date->format('Y');
};"#,
            r#"<?php
$callback = function () {
    $date = new \DateTime('now');
    change($date);
    return $date->format('Y');
};"#,
        );
    }

    #[test]
    fn types_a_written_parameter_by_what_the_flow_pass_proves() {
        check(
            r#"<?php
$callback = function (int $number) {
    if ($number > 1) {
        $number = 'one';
    }
    return $number;
};"#,
            r#"<?php
$callback = function (int $number): int|string {
    if ($number > 1) {
        $number = 'one';
    }
    return $number;
};"#,
        );
    }

    #[test]
    fn types_a_local_substr_or_null_as_nullable_string() {
        let body = "$r = substr(self::$buffer, 0, $length);\n        self::$buffer = substr(self::$buffer, $length);\n        if (strlen($r)) {\n            return $r;\n        }\n        return null;";
        let source = |return_type: &str| {
            format!(
                "<?php\nclass Buffer\n{{\n    public static $buffer = '';\n\n    public function read()\n    {{\n        $closure = function ($length){return_type} {{\n        {body}\n        }};\n    }}\n}}"
            )
        };
        check(&source(""), &source(": ?string"));
    }

    #[test]
    fn types_a_nullable_parameter() {
        check(
            r#"<?php
$callback = function (?int $number) {
    return $number;
};"#,
            r#"<?php
$callback = function (?int $number): ?int {
    return $number;
};"#,
        );
    }

    #[test]
    fn types_an_implicitly_nullable_parameter() {
        check(
            r#"<?php
$callback = function (int $number = null) {
    return $number;
};"#,
            r#"<?php
$callback = function (int $number = null): ?int {
    return $number;
};"#,
        );
    }

    #[test]
    fn leaves_a_by_reference_parameter_untouched() {
        check(
            r#"<?php
$callback = function (int &$number) {
    return $number;
};"#,
            r#"<?php
$callback = function (int &$number) {
    return $number;
};"#,
        );
    }

    #[test]
    fn types_new_parent_in_a_trait() {
        check(
            r#"<?php
trait Lazy { function make() { return static function () { return new parent(); }; } }"#,
            r#"<?php
trait Lazy { function make() { return static function (): parent { return new parent(); }; } }"#,
        );
    }

    #[test]
    fn types_new_self_in_a_class() {
        check(
            r#"<?php
class Item { function make() { return function () { return new self(); }; } }"#,
            r#"<?php
class Item { function make() { return function (): self { return new self(); }; } }"#,
        );
    }

    #[test]
    fn types_new_static_in_a_class() {
        check(
            r#"<?php
class Item { function make() { return function () { return new static(); }; } }"#,
            r#"<?php
class Item { function make() { return function (): static { return new static(); }; } }"#,
        );
    }

    #[test]
    fn leaves_new_self_outside_a_class_untouched() {
        check(
            r#"<?php
$callback = function () { return new self(); };"#,
            r#"<?php
$callback = function () { return new self(); };"#,
        );
    }

    #[test]
    fn leaves_new_static_outside_a_class_untouched() {
        check(
            r#"<?php
$callback = function () { return new static(); };"#,
            r#"<?php
$callback = function () { return new static(); };"#,
        );
    }

    #[test]
    fn types_the_class_a_test_asserts_before_returning() {
        check(
            &test_closure(
                "TestCase",
                "",
                "$this->assertInstanceOf(\\DateTime::class, $object);\n            return $object;",
            ),
            &test_closure(
                "TestCase",
                ": \\DateTime",
                "$this->assertInstanceOf(\\DateTime::class, $object);\n            return $object;",
            ),
        );
    }

    #[test]
    fn types_the_class_a_static_assertion_checks() {
        check(
            &test_closure(
                "TestCase",
                "",
                "self::assertInstanceOf(DateTime::class, $object, 'message');\n            return $object;",
            ),
            &test_closure(
                "TestCase",
                ": DateTime",
                "self::assertInstanceOf(DateTime::class, $object, 'message');\n            return $object;",
            ),
        );
    }

    #[test]
    fn leaves_a_closure_outside_a_test_case_untouched() {
        check(
            &test_closure(
                "Base",
                "",
                "$this->assertInstanceOf(DateTime::class, $object);\n            return $object;",
            ),
            &test_closure(
                "Base",
                "",
                "$this->assertInstanceOf(DateTime::class, $object);\n            return $object;",
            ),
        );
    }

    #[test]
    fn leaves_a_variable_rebound_after_the_assertion_untouched() {
        check(
            &test_closure(
                "TestCase",
                "",
                "$this->assertInstanceOf(DateTime::class, $object);\n            $object = null;\n            return $object;",
            ),
            &test_closure(
                "TestCase",
                "",
                "$this->assertInstanceOf(DateTime::class, $object);\n            $object = null;\n            return $object;",
            ),
        );
    }

    #[test]
    fn leaves_a_return_ahead_of_the_assertion_untouched() {
        check(
            &test_closure(
                "TestCase",
                "",
                "if ($object === null) {\n                return $object;\n            }\n            $this->assertInstanceOf(DateTime::class, $object);\n            return $object;",
            ),
            &test_closure(
                "TestCase",
                "",
                "if ($object === null) {\n                return $object;\n            }\n            $this->assertInstanceOf(DateTime::class, $object);\n            return $object;",
            ),
        );
    }

    #[test]
    fn leaves_an_assertion_on_another_variable_untouched() {
        check(
            &test_closure(
                "TestCase",
                "",
                "$this->assertInstanceOf(DateTime::class, $other);\n            return $object;",
            ),
            &test_closure(
                "TestCase",
                "",
                "$this->assertInstanceOf(DateTime::class, $other);\n            return $object;",
            ),
        );
    }

    #[test]
    fn leaves_a_string_class_name_untouched() {
        check(
            &test_closure(
                "TestCase",
                "",
                "$this->assertInstanceOf('DateTime', $object);\n            return $object;",
            ),
            &test_closure(
                "TestCase",
                "",
                "$this->assertInstanceOf('DateTime', $object);\n            return $object;",
            ),
        );
    }

    #[test]
    fn types_this_a_trait_closure_asserts() {
        let source = r#"<?php
namespace craft\base;

use Illuminate\Support\Collection;

trait ApplicationTrait
{
    public function init(): void
    {
        Collection::macro('set', function(mixed $values) {
            assert($this instanceof Collection);
            $this->put($values, $values);
            return $this;
        });
    }
}

class Application
{
    public function init(): void
    {
        Collection::macro('set', function(mixed $values) {
            assert($this instanceof Collection);
            return $this;
        });
    }
}"#;
        let expected = source.replace(
            "function(mixed $values) {",
            "function(mixed $values): \\Illuminate\\Support\\Collection {",
        );
        check(source, &expected);
    }

    #[test]
    fn types_a_variable_a_throwing_guard_narrows() {
        let source = r#"<?php
use craft\base\MergeableFieldInterface;

$fields = array_map(function(string $handle) use ($fieldsService) {
    $field = $fieldsService->getFieldByHandle($handle);
    if (!$field instanceof MergeableFieldInterface) {
        $message = $field ? sprintf("%s fields don't support merging.\n", $field::displayName()) : null;
        throw new InvalidFieldException($handle, $message);
    }
    return $field;
}, $handles);"#;
        let expected = source.replace(
            "use ($fieldsService) {",
            "use ($fieldsService): \\craft\\base\\MergeableFieldInterface {",
        );
        check(source, &expected);
    }

    #[test]
    fn types_a_parameter_narrowed_to_a_descendant() {
        let source = r#"<?php
interface Shape {}
interface Round extends Shape {}
interface Boxed {}
$a = function (?Shape $shape) {
    assert($shape instanceof Round);
    return $shape;
};
$b = function (Shape $shape) {
    assert($shape instanceof Boxed);
    return $shape;
};
$c = function (int $shape) {
    assert($shape instanceof Round);
    return $shape;
};"#;
        let expected = source.replacen("function (?Shape $shape) {", "function (?Shape $shape): \\Round {", 1);
        check(source, &expected);
    }

    #[test]
    fn leaves_a_narrowed_variable_rebound_afterwards_untouched() {
        let source = r#"<?php
$a = function ($field) {
    if (!$field instanceof Field) {
        throw new Exception();
    }
    $field = load();
    return $field;
};
$b = function ($field) {
    $alias = &$field;
    assert($field instanceof Field);
    $alias = null;
    return $field;
};
$c = function ($field) {
    assert($field instanceof Field);
    reload($field);
    return $field;
};
$d = function ($field) {
    if (!$field instanceof Field) {
        throw new Exception();
    } else {
        log($field);
    }
    return $field;
};
$e = function ($field) {
    if (!$field instanceof Field) {
        log($field);
    }
    return $field;
};
$f = function () {
    assert($this instanceof Field);
    return $this;
};"#;
        // the guard throws on the one path that leaves it no Field
        let expected = source.replace("$d = function ($field) {", "$d = function ($field): \\Field {");
        check(source, &expected);
    }

    #[test]
    fn types_without_the_null_an_earlier_check_rules_out() {
        let cases = [
            (
                "?Item $item",
                "if (null === $item) { throw new \\Exception(); } return $item;",
                "\\App\\Item",
            ),
            (
                "?int $count",
                "if (null === $count) { return 5; } return $count;",
                "int",
            ),
            // checked on one path only
            (
                "?int $count, bool $set",
                "if ($set && null === $count) { return 5; } return $count;",
                "?int",
            ),
        ];
        for (params, body, return_type) in cases {
            assert_rule(
                &AddClosureReturnType::with_collector(None, None),
                &format!("<?php\nnamespace App;\n$run = function ({params}) {{ {body} }};"),
                &format!("<?php\nnamespace App;\n$run = function ({params}): {return_type} {{ {body} }};"),
            );
        }
    }

    #[test]
    fn types_a_variable_captured_from_the_method() {
        let source = r#"<?php
namespace App;

class User
{
    public function name(): string { return ''; }
}

trait EditUserTrait
{
    protected function editedUser(?int $userId): User { return new User(); }
    protected function asEditUserScreen(User $user): object { return $user; }
}

class UsersController
{
    use EditUserTrait;

    public function actionAddresses(?int $userId, int $limit): void
    {
        $user = $this->editedUser($userId);
        $response = $this->asEditUserScreen($user);
        $response->contentHtml(function() use ($user) {
            if ($user->name() === '') {
                return $user->name();
            }
            return 'Addresses: ' . $user->name();
        });
        $response->limit(function() use ($limit) {
            return $limit;
        });
    }
}"#;
        let expected = source
            .replace("function() use ($user) {", "function() use ($user): string {")
            .replace("function() use ($limit) {", "function() use ($limit): int {");
        check(source, &expected);
    }

    #[test]
    fn types_an_interface_property_its_required_class_declares() {
        let source = r#"<?php
namespace craft\elements\db;

trait SavableComponentTrait
{
    public int|string|null $id = null;
}

class SavableComponent
{
    use SavableComponentTrait;
}

class Field extends SavableComponent
{
}

/**
 * @phpstan-require-extends Field
 */
interface FieldInterface
{
}

/**
 * @mixin SavableComponentTrait
 */
interface ElementContainerFieldInterface extends FieldInterface
{
}

trait NestedElementQueryTrait
{
    public function field(mixed $value): static
    {
        if (Db::normalizeParam($value, function($item) {
            if (is_string($item)) {
                $item = Craft::$app->getFields()->getFieldByHandle($item);
            }
            return $item instanceof ElementContainerFieldInterface ? $item->id : null;
        })) {
            $this->fieldId = $value;
        }
        return $this;
    }
}"#;
        let expected = source.replace("function($item) {", "function($item): int|string|null {");
        check(source, &expected);
        // before PHP 8.2 PHPStan reads the mixins and `@property` tags of the interface first
        check_on(Some(Version::new(8, 1)), source, source);
        // the interface naming the class itself may allow dynamic properties
        let own = source.replace("ElementContainerFieldInterface ?", "FieldInterface ?");
        check(&own, &own);
    }

    #[test]
    fn types_a_return_only_the_flow_pass_proves() {
        let body = "preg_match('/(a)/', $item, $matches);\n    return $matches[1] ?? '?';";
        check(&closure("", body), &closure(": string", body));
        let body =
            "if (preg_match('/(a)/', $item, $matches)) {\n        return $matches[1];\n    }\n    return 'a' . $item;";
        check(&closure("", body), &closure(": string", body));
        // PHPStan reads the tag over the statement instead
        let body = "/** @var Item $matches */\n    preg_match('/(a)/', $item, $matches);\n    return $matches[1];";
        check(&closure("", body), &closure("", body));
    }

    #[test]
    fn types_the_sign_of_a_call_of_a_callable_as_a_number() {
        // symfony/symfony src/Symfony/Component/Finder/Iterator/SortableIterator.php
        let source = |return_type: &str| {
            format!(
                "<?php\nfunction sorter(int|callable $sort): ?\\Closure\n{{\n    if (\\is_callable($sort)) {{\n        return static function ($a, $b) use ($sort){return_type} {{\n            return -$sort($a, $b);\n        }};\n    }}\n\n    return null;\n}}"
            )
        };
        check(&source(""), &source(": float|int"));
    }

    #[test]
    fn types_a_call_of_a_captured_closure_by_what_it_returns() {
        // symfony/symfony src/Symfony/Component/Security/Csrf/CsrfTokenManager.php
        let source = |return_type: &str| {
            format!(
                "<?php\n$fallback = static fn () => !empty($_SERVER['HTTPS']) ? 'https-' : '';\n$namespace = static function () use ($request, $fallback){return_type} {{\n    if ($request) {{\n        return $request->isSecure() ? 'https-' : '';\n    }}\n\n    return $fallback();\n}};"
            )
        };
        check(&source(""), &source(": string"));
    }

    #[test]
    fn types_a_union_a_method_declares() {
        let source = |return_type: &str| {
            format!(
                r#"<?php
namespace App;

class Request
{{
    public function format(): ?string {{ return null; }}
    /** @return string */
    public function documentedFormat(): ?string {{ return ''; }}
}}

class RequestStack
{{
    public function current(): ?Request {{ return null; }}
}}

final class Renderer
{{
    public static function format(RequestStack $requestStack): \Closure
    {{
        return static function () use ($requestStack){return_type} {{
            if (!$request = $requestStack->current()) {{
                throw new \RuntimeException();
            }}

            return $request->format();
        }};
    }}

    public static function documentedFormat(RequestStack $requestStack): \Closure
    {{
        return static function () use ($requestStack){return_type} {{
            if (!$request = $requestStack->current()) {{
                throw new \RuntimeException();
            }}

            return $request->documentedFormat();
        }};
    }}
}}"#
            )
        };
        check(&source(""), &source(": ?string"));
    }

    #[test]
    fn types_new_of_the_class_names_a_local_holds() {
        // laravel/framework src/Illuminate/Testing/Concerns/RunsInParallel.php
        let source = |return_type: &str| {
            format!(
                r#"<?php
namespace App;

final class Runner
{{
    public function resolver(): \Closure
    {{
        return function ($options){return_type} {{
            $class = class_exists(\ParaTest\WrapperRunner\WrapperRunner::class)
                ? \ParaTest\WrapperRunner\WrapperRunner::class
                : \ParaTest\Runners\PHPUnit\WrapperRunner::class;

            return new $class($options);
        }};
    }}
}}"#
            )
        };
        check(
            &source(""),
            &source(": \\ParaTest\\WrapperRunner\\WrapperRunner|\\ParaTest\\Runners\\PHPUnit\\WrapperRunner"),
        );
    }

    #[test]
    fn types_an_item_a_check_narrows() {
        // symfony/symfony src/Symfony/Component/Cache/CacheBundle.php
        let source = |return_type: &str| {
            format!(
                "<?php\n$normalize = static function ($values){return_type} {{\n    if ([0] === array_keys($values) && \\is_array($values[0])) {{\n        return $values[0];\n    }}\n\n    return [];\n}};"
            )
        };
        check(&source(""), &source(": array"));
        // a write in between makes the item unknown
        let written = "<?php\n$normalize = static function ($values) {\n    if (\\is_array($values[0])) {\n        $values = load();\n\n        return $values[0];\n    }\n\n    return [];\n};";
        check(written, written);
    }

    #[test]
    fn types_a_call_of_a_method_an_extended_interface_declares() {
        let source = |return_type: &str| {
            format!(
                r#"<?php
namespace App;

interface Pool
{{
    public function commit(): bool;
}}

interface Adapter extends Pool
{{
}}

final class Tags
{{
    public static function save(): \Closure
    {{
        return static function (Adapter $adapter, array $tags){return_type} {{
            ksort($tags);

            return $adapter->commit();
        }};
    }}
}}"#
            )
        };
        check(&source(""), &source(": bool"));
    }

    #[test]
    fn leaves_a_captured_variable_of_unsure_type_untouched() {
        let source = r#"<?php
namespace App;

class User
{
    public function name(): string { return ''; }
}

class UsersController
{
    private function user(): User { return new User(); }

    public function action(int $limit, bool $flag): void
    {
        $twice = $this->user();
        $twice = $this->user();
        $a = function() use ($twice) { return $twice->name(); };

        if ($flag) {
            $nested = $this->user();
        }
        $b = function() use ($nested) { return $nested->name(); };

        $passed = $this->user();
        modify($passed);
        $c = function() use ($passed) { return $passed->name(); };

        /** @var User $tagged */
        $tagged = $this->user();
        $d = function() use ($tagged) { return $tagged->name(); };

        $bound = $this->user();
        $alias = &$bound;
        $e = function() use ($bound) { return $bound->name(); };

        $later = function() use ($early) { return $early->name(); };
        $early = $this->user();

        $f = function() use ($limit) { $limit = null; return $limit; };
        $limit = 'text';
        $g = function() use ($limit) { return $limit; };
    }
}"#;
        // the flow pass proves what a call on a known object and a variable assigned once ahead return
        let expected = source
            .replace("use ($twice) {", "use ($twice): string {")
            .replace("use ($nested) {", "use ($nested): string {")
            .replace("($limit) { $limit = null;", "($limit): null { $limit = null;")
            .replace(
                "$g = function() use ($limit) {",
                "$g = function() use ($limit): string {",
            );
        check(source, &expected);
    }

    #[test]
    fn reads_a_var_tag_only_over_its_own_statement() {
        let source = r#"<?php
class View { public function render(array $data = []): string { return ''; } }
class Views { public static function create(): View { return new View(); } }
$app->get('/login', function () use ($container) {
    $view = Views::create();
    /** @var Manager $manager */
    $manager = $container->get(Manager::class);
    return $view->render(['allowed' => $manager->isAllowed()]);
});
$app->get('/tagged', function () {
    /** @var Other $tagged */
    $tagged = Views::create();
    return $tagged->render();
});"#;
        let expected = source.replace("use ($container) {", "use ($container): string {");
        check(source, &expected);
    }

    #[test]
    fn types_a_local_passed_to_a_static_method_by_value() {
        let source = r#"<?php
class Html
{
    public static function a(string $text, ?string $url = null): string { return $text; }
    public static function fill(string &$text): void {}
}
$a = function (?string $url) {
    $labelHtml = '<span>';
    $labelHtml .= '</span>';
    return $url ? Html::a($labelHtml, $url) : $labelHtml;
};
$b = function (?string $url) {
    $labelHtml = '<span>';
    Html::fill($labelHtml);
    return $labelHtml;
};
$c = function (?string $url) {
    $labelHtml = '<span>';
    fill($labelHtml);
    return $labelHtml;
};
$d = function (?string $url) {
    $labelHtml = '<span>';
    $url->fill($labelHtml);
    return $labelHtml;
};"#;
        // a string parameter taken by reference leaves a string behind
        let expected = source.replacen("function (?string $url) {", "function (?string $url): string {", 2);
        check(source, &expected);
    }

    #[test]
    fn types_arithmetic_in_the_order_phpstan_joins_it() {
        let source = r#"<?php
namespace craft\services;

class Gql
{
    public const GRAPHQL_COMPLEXITY_SIMPLE_FIELD = 1;
    public const GRAPHQL_COMPLEXITY_QUERY = 10;
    public const GRAPHQL_COMPLEXITY_CPU_HEAVY = 200;
}

class Asset
{
    public function fields(): array
    {
        return [
            'complexity' => function($childrenComplexity, $args) {
                if (empty($args)) {
                    return $childrenComplexity + Gql::GRAPHQL_COMPLEXITY_SIMPLE_FIELD;
                }
                return $childrenComplexity + Gql::GRAPHQL_COMPLEXITY_CPU_HEAVY;
            },
        ];
    }

    public static function relatedArgumentComplexity(int $baseComplexity = Gql::GRAPHQL_COMPLEXITY_QUERY): callable
    {
        return static function($childComplexity, $args) use ($baseComplexity) {
            $complexityScore = $childComplexity + $baseComplexity;
            foreach (['relatedToAssets', 'relatedToEntries'] as $argumentName) {
                if (!empty($args[$argumentName])) {
                    $complexityScore += Gql::GRAPHQL_COMPLEXITY_QUERY * count((array)$args[$argumentName]);
                }
            }
            if (!empty($args['relatedTo'])) {
                $complexityScore += Gql::GRAPHQL_COMPLEXITY_QUERY;
            }
            return $complexityScore;
        };
    }

    private function linearRgb(): array
    {
        return array_map(function(int $channel) {
            $channel /= 255;
            return $channel <= 0.04045 ? $channel / 12.92 : (($channel + 0.055) / 1.055) ** 2.4;
        }, [1, 2, 3]);
    }

    private function more(): void
    {
        $a = function($value, int $count) { return $value * $count; };
        $b = function($value, int $count) { return $count * $value; };
        $c = function($value) { return $value - 1.5; };
        $d = function($value) { $total = $value * 2; $total += 1; return $total; };
        $e = function($value, int $count) { $total = $value * $count; $total -= 1; return $total; };
        $f = function(int $count) { $count = $count / 2; return $count / 1.5; };
    }
}"#;
        let expected = source
            .replace(
                "function($childrenComplexity, $args) {",
                "function($childrenComplexity, $args): int|float {",
            )
            .replace("use ($baseComplexity) {", "use ($baseComplexity): float|int {")
            .replace("function(int $channel) {", "function(int $channel): float {")
            .replace(
                "$a = function($value, int $count) {",
                "$a = function($value, int $count): float|int {",
            )
            .replace(
                "$b = function($value, int $count) {",
                "$b = function($value, int $count): int|float {",
            )
            .replace("$c = function($value) {", "$c = function($value): float {")
            .replace(
                "$e = function($value, int $count) {",
                "$e = function($value, int $count): float|int {",
            )
            .replace("$f = function(int $count) {", "$f = function(int $count): float {");
        check(source, &expected);
    }

    #[test]
    fn types_the_matches_of_a_replace_callback() {
        let source = r#"<?php
class Elements
{
    private function elementType(string $handle): ?string { return null; }

    public function parseRefs(string $str, ?int $defaultSiteId = null): string
    {
        $allRefTagTokens = [];
        $str = preg_replace_callback(
            '/\{(?<elementType>\w+):(?<ref>[^:}]+)(?:\|\|(?<fallback>[^}]+))?\}/',
            function(array $matches) use ($defaultSiteId, &$allRefTagTokens) {
                $fullMatch = $matches[0];
                $fallback = $matches['fallback'] ?? $fullMatch;
                if ($this->elementType($matches['elementType']) === null) {
                    return $fallback;
                }
                $token = '{' . $matches['ref'] . '}';
                $allRefTagTokens[$defaultSiteId][] = [$token, $fallback, $fullMatch];
                return $token;
            },
            $str,
            -1,
            $count
        );
        return preg_replace_callback('/\[\[(\w+)]]/', function($match) {
            return $match[0];
        }, $str);
    }
}"#;
        let expected = source
            .replace(
                "use ($defaultSiteId, &$allRefTagTokens) {",
                "use ($defaultSiteId, &$allRefTagTokens): string {",
            )
            .replace("function($match) {", "function($match): string {");
        check(source, &expected);
    }

    #[test]
    fn leaves_matches_that_may_not_be_strings_untouched() {
        let source = r#"<?php
$a = preg_replace_callback('/(a)/', function (array $match) {
    return $match[0];
}, $subject, -1, $count, PREG_OFFSET_CAPTURE);
$b = preg_replace_callback('/(a)/', function (array $match) {
    $match[0] = 1;
    return $match[0];
}, $subject);
$d = preg_replace_callback('/(a)/', function (array $match) {
    rewrite($match);
    return $match[0];
}, $subject);
$e = preg_replace_callback('/(a)/', function (array $match) {
    preg_match('/b/', 'b', $match[0]);
    return $match[0];
}, $subject);
$f = preg_replace_callback('/(a)/', function (string $match) {
    return $match[0];
}, $subject);
$g = preg_replace_callback(pattern: '/(a)/', callback: function (array $match) {
    return $match[0];
}, subject: $subject);
$h = preg_replace_callback('/(a)/', function (array $match) {
    return $match['x'] ?? null;
}, $subject);"#;
        check(source, source);
        // a group's match is a string too
        check(
            "<?php\n$c = preg_replace_callback('/(a)/', function (array $match) {\n    return $match[1];\n}, $subject);",
            "<?php\n$c = preg_replace_callback('/(a)/', function (array $match): string {\n    return $match[1];\n}, $subject);",
        );
    }

    #[test]
    fn types_a_nullable_local_an_early_return_on_null_narrows() {
        let source = r#"<?php
class ElementQuery
{
    private function columnMappingSql(string $str): ?string { return null; }

    private function placeholders(string $str): string
    {
        return preg_replace_callback('/\[\[(\w+)]]/', function(array $match) {
            $mapping = $this->columnMappingSql($match[1]);
            if ($mapping === null) {
                return $match[0];
            }
            if (preg_match('/^\w+$/', $mapping)) {
                return "[[$mapping]]";
            }
            return $mapping;
        }, $str);
    }

    private function others(): void
    {
        $a = function() {
            $mapping = $this->columnMappingSql('a');
            if ($mapping === null) {
                log($mapping);
            }
            return $mapping;
        };
        $b = function() {
            $mapping = $this->columnMappingSql('a');
            if (null === $mapping) {
                return '';
            }
            $mapping = $this->columnMappingSql('b');
            return $mapping;
        };
        $c = function() {
            $mapping = $this->columnMappingSql('a');
            return $mapping;
        };
    }
}"#;
        let expected = source
            .replace("function(array $match) {", "function(array $match): string {")
            .replace("function() {", "function(): ?string {");
        check(source, &expected);
    }

    #[test]
    fn skips_static_below_php80() {
        let source = "<?php\nclass Item { function make() { return function () { return new static(); }; } }";
        check_on(Some(Version::new(7, 4)), source, source);
    }

    #[test]
    fn types_an_object_cast_of_no_object_as_std_class() {
        check_on(
            Some(Version::new(7, 1)),
            &closure("", "return (object) $item;"),
            &closure(": \\stdClass", "return (object) $item;"),
        );
        let source = "<?php\n$callback = function (?Item $item) {\n    return (object) $item;\n};";
        check(source, source);
    }

    #[test]
    fn types_this_property() {
        let source = r#"<?php
namespace App;

class Holder
{
    private ?Item $item = null;

    public function callback(): \Closure
    {
        return function () {
            return $this->item;
        };
    }

    public static function staticCallback(): \Closure
    {
        return function () {
            return $this->item;
        };
    }
}"#;
        let expected = r#"<?php
namespace App;

class Holder
{
    private ?Item $item = null;

    public function callback(): \Closure
    {
        return function (): ?\App\Item {
            return $this->item;
        };
    }

    public static function staticCallback(): \Closure
    {
        return function () {
            return $this->item;
        };
    }
}"#;
        check(source, expected);
    }

    #[test]
    fn keeps_a_returned_by_reference_variable() {
        for body in ["return $value;", "return (string) $value;"] {
            let source = format!(
                "<?php\nfunction run()\n{{\n    $value = '43s';\n    $callback = function () use (&$value) {{\n        {body}\n    }};\n    $value = null;\n\n    return $callback();\n}}"
            );
            check(&source, &source);
        }
    }

    #[test]
    fn types_a_new_of_a_used_class_name_and_a_negated_call() {
        let source = |new: &str, negated: &str| {
            format!(
                "<?php\nfinal class Factory\n{{\n    public function make(bool $is, callable $sort)\n    {{\n        $class = $is ? \\ArrayObject::class : \\ArrayIterator::class;\n        $make = function (array $items) use ($class){new} {{\n            return new $class($items);\n        }};\n        return function ($first) use ($sort){negated} {{\n            return -$sort($first);\n        }};\n    }}\n}}"
            )
        };
        check(
            &source("", ""),
            &source(": \\ArrayObject|\\ArrayIterator", ": float|int"),
        );
    }

    #[test]
    fn keeps_a_variable_assigned_by_reference() {
        let source = "<?php\n$make = function () {\n    $item = new \\ArrayObject();\n    $other = &$item;\n    return $item;\n};";
        check(source, source);
    }

    #[test]
    fn keeps_a_variable_passed_to_a_call_by_a_dynamic_name() {
        let source = r#"<?php
final class Provider
{
    public function register($app): void
    {
        $app->singleton('a', function () {
            $resolver = new \ArrayObject();
            foreach (['file'] as $engine) {
                $this->{'register'.$engine}($resolver);
            }
            return $resolver;
        });
        $app->singleton('b', function ($stack) {
            return function ($passable) use ($stack) {
                return $stack($passable);
            };
        });
        $app->singleton('c', function () {
            $resolver = new \ArrayObject();
            $class = 'X';
            new $class($resolver['key']);
            return $resolver;
        });
        $app->singleton('d', function () {
            $resolver = new \ArrayObject();
            $this->register($resolver);
            return $resolver;
        });
        $app->singleton('e', function () {
            $resolver = new \ArrayObject();
            $f = fn () => $this->$resolver($resolver);
            return $resolver;
        });
    }
}"#;
        let expected = r#"<?php
final class Provider
{
    public function register($app): void
    {
        $app->singleton('a', function () {
            $resolver = new \ArrayObject();
            foreach (['file'] as $engine) {
                $this->{'register'.$engine}($resolver);
            }
            return $resolver;
        });
        $app->singleton('b', function ($stack): \Closure {
            return function ($passable) use ($stack) {
                return $stack($passable);
            };
        });
        $app->singleton('c', function () {
            $resolver = new \ArrayObject();
            $class = 'X';
            new $class($resolver['key']);
            return $resolver;
        });
        $app->singleton('d', function (): \ArrayObject {
            $resolver = new \ArrayObject();
            $this->register($resolver);
            return $resolver;
        });
        $app->singleton('e', function (): \ArrayObject {
            $resolver = new \ArrayObject();
            $f = fn () => $this->$resolver($resolver);
            return $resolver;
        });
    }
}"#;
        check(source, expected);
    }

    #[test]
    fn adds_bool_to_isset_of_a_by_reference_variable() {
        let source = r#"<?php
final class CRLTest
{
    public function test(): void
    {
        X509::setCRLLookupCallback(function (string $url, BigInteger $serial) use (&$CRLCache, &$cacheHits, &$cacheMisses) {
            $this->assertSame('...', $url);
            if (isset($CRLCache[$url])) {
                $cacheHits++;
            } else {
                $CRLCache[$url] = [];
                $cacheMisses++;
            }
            return isset($CRLCache[$url][$serial->toHex()]);
        });
    }
}"#;
        let expected = r#"<?php
final class CRLTest
{
    public function test(): void
    {
        X509::setCRLLookupCallback(function (string $url, BigInteger $serial) use (&$CRLCache, &$cacheHits, &$cacheMisses): bool {
            $this->assertSame('...', $url);
            if (isset($CRLCache[$url])) {
                $cacheHits++;
            } else {
                $CRLCache[$url] = [];
                $cacheMisses++;
            }
            return isset($CRLCache[$url][$serial->toHex()]);
        });
    }
}"#;
        check(source, expected);
    }

    #[test]
    fn skips_a_mixin_closure_returning_another_mixin_method() {
        let source = r#"<?php
final class QueryMixin
{
    public function leftJoin(): \Closure
    {
        return function (string $table) {
            return $this->join($table, 'left');
        };
    }

    public function join(): \Closure
    {
        return function (string $table, string $type = 'inner'): object {
            return $this;
        };
    }
}"#;
        check(source, source);

        // a method returning more than closures is no mixin
        let plain = r#"<?php
final class QueryMixin
{
    public function leftJoin()
    {
        if (rand()) {
            return null;
        }

        return function (string $table) {
            return $this->join($table, 'left');
        };
    }

    public function join(): \Closure
    {
        return function (string $table, string $type = 'inner'): object {
            return $this;
        };
    }
}"#;
        let expected = plain.replace("function (string $table) {", "function (string $table): \\Closure {");
        check(plain, &expected);

        // without a `$this->method()` call the closure is typed
        let without_this = r#"<?php
final class QueryMixin
{
    public function newClause(): \Closure
    {
        return function (string $table) {
            return new \ArrayObject([$table]);
        };
    }
}"#;
        let expected = without_this.replace(
            "function (string $table) {",
            "function (string $table): \\ArrayObject {",
        );
        check(without_this, &expected);
    }

    #[test]
    fn types_each_branch_of_a_returned_ternary_by_the_flow_pass() {
        check(
            "<?php\n$f = function ($item) {\n    $item = implode('.', ['a']);\n    return ! empty($item) ? $item : null;\n};\n$g = function (string $item) {\n    return $item ? $item : null;\n};",
            "<?php\n$f = function ($item): ?string {\n    $item = implode('.', ['a']);\n    return ! empty($item) ? $item : null;\n};\n$g = function (string $item): ?string {\n    return $item ? $item : null;\n};",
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
        $a = function ($field) {
            return str_replace('a', 'b', $field);
        };
        $b = array_map(function ($field) {
            return str_replace('a', 'b', $field);
        }, $parameters);
    }

    /**
     * @param string[] $parameters
     */
    public function documented(array $parameters)
    {
        $c = array_map(function ($field) {
            return str_replace('a', 'b', $field);
        }, $parameters);
    }

    public function exploded(array $parameters)
    {
        $parameters = explode(',', 'a,b');
        $d = array_map(function ($field) {
            return str_replace('a', 'b', $field);
        }, $parameters);
    }
}"#;
        let expected = r#"<?php
final class Validator
{
    public function replace(array $parameters)
    {
        $a = function ($field): array|string {
            return str_replace('a', 'b', $field);
        };
        $b = array_map(function ($field): array|string {
            return str_replace('a', 'b', $field);
        }, $parameters);
    }

    /**
     * @param string[] $parameters
     */
    public function documented(array $parameters)
    {
        $c = array_map(function ($field) {
            return str_replace('a', 'b', $field);
        }, $parameters);
    }

    public function exploded(array $parameters)
    {
        $parameters = explode(',', 'a,b');
        $d = array_map(function ($field) {
            return str_replace('a', 'b', $field);
        }, $parameters);
    }
}"#;
        check(source, expected);
    }

    #[test]
    fn types_a_returned_short_ternary_by_the_flow_pass() {
        let source = r#"<?php
final class Connection
{
    public function get(array $arr, string $s)
    {
        $a = function () {
            return $this->pending(1) ?: null;
        };
        $b = function () use ($arr) {
            return $arr ?: null;
        };
        $c = function () use ($s) {
            return $s ?: 'x';
        };
    }

    private function pending(int $fetchSize): array
    {
        return [];
    }
}"#;
        let expected = source
            .replace("$a = function () {", "$a = function (): ?array {")
            .replace("use ($arr) {", "use ($arr): ?array {")
            .replace("use ($s) {", "use ($s): string {");
        check(source, &expected);
    }

    #[test]
    fn types_a_closure_beside_one_under_a_var_tag_with_a_parameter_of_the_same_name() {
        let source = r#"<?php
final class Project
{
    public function getId(): ?int {}
    public function getParent(): Project {}
}
final class Loader
{
    public function run(array $results): array
    {
        /** @var array<int> $ids */
        $ids = array_map(function (Project $project): ?int {
            return $project->getId();
        }, $results);

        /** @var Project $tagged */
        $tagged = $this->find();
        $run = function () use ($tagged) {
            return $tagged->getParent()->getId();
        };

        return array_map(function (Project $project) {
            return $project->getParent()->getId();
        }, $results);
    }
}"#;
        let expected = source.replace("(Project $project) {", "(Project $project): ?int {");
        check(source, &expected);
    }

    #[test]
    fn types_an_item_of_a_captured_array_and_a_call_of_a_captured_closure() {
        let source = r#"<?php
final class SomeForm
{
    private function fail(): never {}

    public function run()
    {
        $expected = [['a' => 1], ['count' => 0]];
        $replacer = function ($value): ?string {
            return $value;
        };
        $search = function ($name) use ($expected) {
            if ($name === 'a') {
                return $expected[0];
            } elseif ($name === 'b') {
                return $expected[1];
            }
            $this->fail();
        };

        return function ($value) use ($replacer) {
            return $replacer($value);
        };
    }
}"#;
        let expected = source
            .replace("use ($expected) {", "use ($expected): array {")
            .replace("use ($replacer) {", "use ($replacer): ?string {");
        check(source, &expected);
    }

    #[test]
    fn types_a_replacement_in_a_string_subject() {
        // symfony/symfony src/Symfony/Component/AssetMapper/ImportMap/Resolver/JsDelivrEsmResolver.php
        // and laravel/framework src/Illuminate/Support/MessageBag.php
        let source = r#"<?php
final class A
{
    /**
     * @param  string  $format
     * @param  string  $messageKey
     * @param  int  $count
     */
    protected function transform($content, $format, $messageKey, $count)
    {
        $dependencies = [];
        $a = preg_replace_callback('/x/', static function ($matches) use (&$dependencies) {
            $dependencies[] = $matches[2];
            return str_replace($matches[1], 'y', $matches[0]);
        }, $content);
        $b = preg_replace_callback('/(x)/', static function ($m) {
            return str_ireplace(['a'], ['b'], $m[1]);
        }, $content);
        $c = function (string $s) {
            return str_replace('a', 'b', $s);
        };
        $d = function ($message) use ($format, $messageKey) {
            return str_replace([':message', ':key'], [$message, $messageKey], $format);
        };
        $e = function ($message) use ($count) {
            return str_replace('a', 'b', $count);
        };
    }

    /**
     * @param  string  $format
     */
    protected function written($format)
    {
        $f = function () use ($format) {
            $format = 5;
            return str_replace('a', 'b', $format);
        };
    }
}"#;
        let expected = source
            .replace("use (&$dependencies) {", "use (&$dependencies): string {")
            .replace(
                "function ($m) {\n            return str_ireplace",
                "function ($m): string {\n            return str_ireplace",
            )
            .replace("function (string $s) {", "function (string $s): string {")
            .replace("use ($format, $messageKey) {", "use ($format, $messageKey): string {");
        check(source, &expected);
    }
}
