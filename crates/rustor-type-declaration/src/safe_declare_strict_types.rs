//! Adds `declare(strict_types=1);` to a file whose behaviour provably stays the
//! same in strict mode. Without reflection this port keeps to what the file and
//! the scanned declarations prove: calls, attributes, returns, `exit()` and
//! property writes must pass only values their declared types take as they
//! are. Any other file is left alone.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{
    Argument, Attribute, ExprFunctionCall, ExprMethodCall, ExprNew, ExprStaticCall, Node, Root, StmtFunction,
};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classsignature::{self, Collector};
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::boolexpr::{is_false, is_true};
use rustor_base::rule::internal::flow::{Atom, Kind, TypeMap};
use rustor_base::rule::internal::funccall::{is_constant, single_name_part};
use rustor_base::rule::internal::methodreturn::{collect_returns, is_written};
use rustor_base::rule::internal::nativeclass;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{inspect, token_text};
use rustor_base::rule::internal::strictdeclare;
use rustor_base::rule::internal::types::Types;

/// Built-in types a declaration may name.
const BUILTIN_TYPES: [&str; 12] = [
    "int", "float", "string", "bool", "true", "false", "null", "array", "iterable", "mixed", "void", "never",
];

/// Type keywords that name no class and are not proved here.
const RESERVED_TYPES: [&str; 5] = ["callable", "object", "self", "static", "parent"];

/// Native functions with a first parameter no scalar is coerced for: `mixed`, an array or an object.
const NOT_COERCING_FUNCTIONS: [&str; 34] = [
    "array_filter",
    "array_flip",
    "array_key_first",
    "array_key_last",
    "array_keys",
    "array_pop",
    "array_reverse",
    "array_shift",
    "array_sum",
    "array_unique",
    "array_values",
    "boolval",
    "count",
    "end",
    "get_debug_type",
    "get_object_vars",
    "gettype",
    "intval",
    "is_array",
    "is_bool",
    "is_callable",
    "is_countable",
    "is_float",
    "is_int",
    "is_iterable",
    "is_null",
    "is_numeric",
    "is_object",
    "is_resource",
    "is_scalar",
    "is_string",
    "reset",
    "spl_object_id",
    "strval",
];

/// Adds the strict types declaration to provably type-safe files.
#[derive(Default)]
pub struct SafeDeclareStrictTypes {
    php_version: Option<Version>,
    collector: Option<Arc<Collector>>,
}

impl SafeDeclareStrictTypes {
    pub fn new(php_version: Option<Version>) -> Self {
        SafeDeclareStrictTypes {
            php_version,
            collector: None,
        }
    }

    /// Also proves calls to the functions and classes of other scanned files
    /// from collector.
    pub fn with_collector(php_version: Option<Version>, collector: Arc<Collector>) -> Self {
        SafeDeclareStrictTypes {
            php_version,
            collector: Some(collector),
        }
    }
}

impl Rule for SafeDeclareStrictTypes {
    fn name(&self) -> &'static str {
        "safe-declare-strict-types"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        let safe = {
            let tree: &Node<'a> = root;
            let Node::Root(file) = tree else {
                return false;
            };
            if file.stmts.as_ref().is_none_or(|statements| statements.is_empty()) {
                return false;
            }
            let (namespace, one_namespace) = file_namespace(file);
            let types = context.types(tree, self.collector.as_deref());
            let mut checker = Checker {
                types: &types,
                resolver: context.file_object_types(tree),
                functions: local_functions(file),
                collector: self.collector.as_deref(),
                namespace,
                one_namespace,
                typed_variables: HashMap::new(),
                own_calls: HashMap::new(),
            };
            checker.typed_variables = checker.collect_typed_variables(tree);
            checker.collect_own_class_reads(tree);
            checker.is_strict_type_safe(tree)
        };
        if safe && let Node::Root(file) = root {
            return strictdeclare::add(context.arena, file, false);
        }
        false
    }
}

/// Proves a file's calls and returns against the declarations it knows.
struct Checker<'t, 'a, 'c> {
    types: &'t TypeMap,
    resolver: Types<'t>,
    functions: HashMap<String, &'t StmtFunction<'a>>,
    collector: Option<&'c Collector>,
    /// The file's one namespace, empty for none.
    namespace: String,
    one_namespace: bool,
    /// Each read of a parameter declared with one class, and never written, by
    /// address, with that class's lowercased fully qualified name. `$this` is one too.
    typed_variables: HashMap<usize, String>,
    /// Each `self::`, `static::` and `parent::` call, by address, with the class it starts from.
    own_calls: HashMap<usize, String>,
}

/// What a call argument binds to: its name, whether it collects the rest, and
/// the types it accepts, none for an untyped one.
struct BoundParameter {
    name: String,
    variadic: bool,
    accepted: Option<AcceptedTypes>,
}

/// A declared type read as the lowercased built-in types and fully qualified
/// class names it is made of; known is false for any other declaration.
#[derive(Default)]
struct AcceptedTypes {
    builtins: HashSet<String>,
    classes: HashSet<String>,
    known: bool,
}

impl AcceptedTypes {
    fn builtin(&self, name: &str) -> bool {
        self.builtins.contains(name)
    }
}

fn address<T>(node: &T) -> usize {
    std::ptr::from_ref(node) as *const () as usize
}

impl<'t, 'a, 'c> Checker<'t, 'a, 'c> {
    /// Whether strict mode provably changes nothing the file does.
    fn is_strict_type_safe(&self, file: &'t Node<'a>) -> bool {
        let mut safe = true;
        inspect(file, &mut |node| {
            if !safe {
                return false;
            }
            safe = match node {
                Node::StmtInlineHtml(_) | Node::StmtHaltCompiler(_) | Node::StmtDeclare(_) => false,
                Node::ExprFunctionCall(call) => {
                    passes_no_argument(call.args.as_deref()) || self.are_function_arguments_safe(call)
                }
                Node::ExprMethodCall(call) => {
                    passes_no_argument(call.args.as_deref()) || self.are_method_call_arguments_safe(call)
                }
                Node::ExprNullsafeMethodCall(call) => passes_no_argument(call.args.as_deref()),
                Node::ExprStaticCall(call) => {
                    passes_no_argument(call.args.as_deref()) || self.are_static_call_arguments_safe(call)
                }
                Node::ExprNew(new) => {
                    passes_no_argument(new.args.as_deref()) || self.are_constructor_arguments_safe(new)
                }
                Node::Attribute(attribute) => {
                    attribute.args.as_ref().is_none_or(|args| args.is_empty())
                        || self.are_attribute_arguments_safe(attribute)
                }
                Node::ExprExit(exit) => exit.expr.as_ref().is_none_or(is_scalar_literal),
                Node::StmtFunction(function) => {
                    self.are_returns_safe(function.return_type.as_ref(), function.stmts.as_deref().or(Some(&[])))
                }
                Node::StmtClassMethod(method) => self.are_returns_safe(
                    method.return_type.as_ref(),
                    method.stmt.as_ref().map(std::slice::from_ref),
                ),
                Node::ExprClosure(closure) => {
                    self.are_returns_safe(closure.return_type.as_ref(), closure.stmts.as_deref().or(Some(&[])))
                }
                Node::ExprArrowFunction(function) => match function.return_type.as_ref() {
                    None => true,
                    Some(return_type) => function
                        .expr
                        .as_ref()
                        .is_some_and(|expr| self.is_value_accepted(&self.declared_types(return_type), expr)),
                },
                Node::StmtForeach(foreach) => {
                    !touches_property(foreach.key.as_ref()) && !touches_property(foreach.var.as_ref())
                }
                Node::ExprAssignReference(assign) => {
                    !touches_property(assign.var.as_ref()) && !touches_property(assign.expr.as_ref())
                }
                Node::ExprAssign(assign) => self.is_write_safe(assign.var.as_ref(), assign.expr.as_ref()),
                Node::ExprAssignCoalesce(assign) => self.is_write_safe(assign.var.as_ref(), assign.expr.as_ref()),
                _ => match assign_target(node) {
                    Some(target) => self.is_write_safe(target, None),
                    None => true,
                },
            };
            safe
        });
        safe
    }

    /// Whether a call reaches a function declared in the file or a scanned one,
    /// passing only arguments its parameters take without coercion.
    fn are_function_arguments_safe(&self, call: &ExprFunctionCall<'_>) -> bool {
        if let Some(Node::Name(name)) = call.function.as_ref()
            && let Some([Node::NamePart(part)]) = name.parts.as_deref()
            && let Some(function) = self.functions.get(&text(part.value).to_lowercase())
        {
            return self
                .local_parameters(function.params.as_deref().unwrap_or_default())
                .is_some_and(|parameters| self.are_arguments_safe(call.args.as_deref(), &parameters));
        }
        let Some(collector) = self.collector else {
            return false;
        };
        let Some(function_name) = call.function.as_ref() else {
            return false;
        };
        if let Some(part) = single_name_part(Some(function_name))
            && NOT_COERCING_FUNCTIONS.contains(&text(part.value).to_lowercase().as_str())
            && let [Node::Argument(argument)] = call.args.as_deref().unwrap_or_default()
        {
            return argument.variadic_tkn.is_none()
                && resolved_name(function_name).is_none_or(|name| collector.function(name).is_none());
        }
        if !self.is_definitive_function_name(function_name) {
            return false;
        }
        resolved_name(function_name)
            .and_then(|name| collector.function(name))
            .is_some_and(|function| {
                self.are_arguments_safe(call.args.as_deref(), &collected_parameters(&function.params))
            })
    }

    /// Whether a called name reaches the function it resolves to: fully
    /// qualified, imported, or in a file without a namespace. An unimported
    /// name inside a namespace falls back to a global function when the
    /// namespaced one is not loaded.
    fn is_definitive_function_name(&self, name_node: &Node<'_>) -> bool {
        let Some(resolved) = resolved_name(name_node) else {
            return false;
        };
        match name_node {
            Node::NameFullyQualified(_) => true,
            Node::Name(name) => {
                let parts = name.parts.as_deref().unwrap_or_default();
                if parts.len() != 1 {
                    return true;
                }
                if !self.one_namespace {
                    return false;
                }
                let [Node::NamePart(part)] = parts else {
                    return false;
                };
                if self.namespace.is_empty() {
                    return true;
                }
                !resolved
                    .strip_prefix('\\')
                    .unwrap_or(resolved)
                    .eq_ignore_ascii_case(&format!("{}\\{}", self.namespace, text(part.value)))
            }
            _ => false,
        }
    }

    /// Whether a static call on a named class reaches a scanned static method
    /// taking its arguments without coercion. A `parent::` call and alike may
    /// reach an instance method.
    fn are_static_call_arguments_safe(&self, call: &ExprStaticCall<'_>) -> bool {
        if let Some(class_name) = self.own_calls.get(&address(call))
            && let Some(Node::Identifier(method_name)) = call.call.as_ref()
        {
            return self
                .collector
                .and_then(|collector| collector.declared_method(class_name, text(method_name.value)))
                .is_some_and(|method| {
                    self.are_arguments_safe(call.args.as_deref(), &collected_parameters(&method.params))
                });
        }
        let Some((collector, class_name)) = self.named_class(call.class.as_ref()) else {
            return false;
        };
        let Some(Node::Identifier(method_name)) = call.call.as_ref() else {
            return false;
        };
        collector
            .declared_method(&class_name, text(method_name.value))
            .is_some_and(|method| {
                method.is_static && self.are_arguments_safe(call.args.as_deref(), &collected_parameters(&method.params))
            })
    }

    /// Whether a method call on a parameter typed with one class reaches a
    /// scanned instance method taking its arguments without coercion. An
    /// override may only widen what its parameters accept, so it takes them
    /// alike.
    fn are_method_call_arguments_safe(&self, call: &ExprMethodCall<'_>) -> bool {
        let Some(Node::ExprVariable(variable)) = call.var.as_ref() else {
            return false;
        };
        let Some(collector) = self.collector else {
            return false;
        };
        let Some(class_name) = self.typed_variables.get(&address(&**variable)) else {
            return false;
        };
        let Some(Node::Identifier(method_name)) = call.method.as_ref() else {
            return false;
        };
        collector
            .declared_method(class_name, text(method_name.value))
            .is_some_and(|method| {
                !method.is_static
                    && self.are_arguments_safe(call.args.as_deref(), &collected_parameters(&method.params))
            })
    }

    /// Finds the reads of every parameter declared with a single class, by
    /// value and without a default, that its own body never writes: such a
    /// variable always holds an instance of that class. A nested function,
    /// closure or class has a scope of its own and is read on its own.
    fn collect_typed_variables(&self, file: &'t Node<'a>) -> HashMap<usize, String> {
        let mut typed_variables = HashMap::new();
        inspect(file, &mut |node| {
            let (params, body): (_, &[Node<'_>]) = match node {
                Node::StmtFunction(function) => (&function.params, function.stmts.as_deref().unwrap_or_default()),
                Node::StmtClassMethod(method) => match method.stmt.as_ref() {
                    Some(stmt) => (&method.params, std::slice::from_ref(stmt)),
                    None => return true,
                },
                Node::ExprClosure(closure) => (&closure.params, closure.stmts.as_deref().unwrap_or_default()),
                _ => return true,
            };
            let mut classes = HashMap::new();
            for parameter in params.iter().flatten() {
                let Node::Parameter(parameter) = parameter else {
                    continue;
                };
                if parameter.ampersand_tkn.is_some()
                    || parameter.variadic_tkn.is_some()
                    || parameter.default_value.is_some()
                {
                    continue;
                }
                let name = format!("${}", parameter_name(parameter.var.as_ref()));
                if let Some(class_name) = self.named_class_name(parameter.r#type.as_ref())
                    && !body.iter().any(|statement| is_written(statement, &name))
                {
                    classes.insert(name, class_name);
                }
            }
            if classes.is_empty() {
                return true;
            }
            for statement in body {
                inspect(statement, &mut |inner| match inner {
                    Node::StmtFunction(_) | Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtClass(_) => {
                        false
                    }
                    Node::ExprVariable(variable) => {
                        if let Some(Node::Identifier(name)) = variable.name.as_ref()
                            && let Some(class_name) = classes.get(text(name.value))
                        {
                            typed_variables.insert(address(&**variable), class_name.clone());
                        }
                        true
                    }
                    _ => true,
                });
            }
            true
        });
        typed_variables
    }

    /// Adds each `$this`, `self::`, `static::` and `parent::` call inside a named class.
    fn collect_own_class_reads(&mut self, file: &'t Node<'a>) {
        inspect(file, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            let lowercased = |name: &str| name.strip_prefix('\\').unwrap_or(name).to_lowercase();
            let Some(class_name) = resolved_name(node).map(lowercased) else {
                return true;
            };
            let parent_name = class.extends.as_ref().and_then(resolved_name).map(lowercased);
            for statement in class.stmts.iter().flatten() {
                inspect(statement, &mut |inner| {
                    match inner {
                        Node::StmtClass(_) => return false,
                        Node::ExprVariable(variable) if identifier_name(variable.name.as_ref()) == Some("$this") => {
                            self.typed_variables.insert(address(&**variable), class_name.clone());
                        }
                        Node::ExprStaticCall(call) => {
                            let called = call.class.as_ref().map(token_text).unwrap_or_default().to_lowercase();
                            let target = match called.trim() {
                                "self" | "static" => Some(&class_name),
                                "parent" => parent_name.as_ref(),
                                _ => None,
                            };
                            if let Some(target) = target {
                                self.own_calls.insert(address(&**call), target.clone());
                            }
                        }
                        _ => {}
                    }
                    true
                });
            }
            true
        });
    }

    /// Whether an attribute reaches a scanned constructor taking its arguments without coercion, or is
    /// `#[Attribute]` with its flags.
    fn are_attribute_arguments_safe(&self, attribute: &Attribute<'_>) -> bool {
        let Some(class_name) = self.named_class_name(attribute.name.as_ref()) else {
            return false;
        };
        if class_name == "attribute" {
            return attribute.args.iter().flatten().all(
                |argument| matches!(argument, Node::Argument(argument) if argument.expr.as_ref().is_some_and(is_flag)),
            );
        }
        self.collector
            .and_then(|collector| collector.method(&class_name, "__construct"))
            .is_some_and(|constructor| {
                self.are_arguments_safe(attribute.args.as_deref(), &collected_parameters(&constructor.params))
            })
    }

    /// Whether a write goes to no property, to an item of one, to one without a type, or stores a value its
    /// declared type takes as it is. Without a value, what is stored is not known. A subclass cannot change a
    /// property's type, so the declared one holds.
    fn is_write_safe(&self, target: Option<&Node<'_>>, value: Option<&Node<'_>>) -> bool {
        if matches!(target, Some(Node::ExprArrayDimFetch(_))) || !touches_property(target) {
            return true;
        }
        self.written_property_type(target).is_some_and(|declared| {
            declared.text.is_empty()
                || value.is_some_and(|value| self.is_value_accepted(&types_from_text(declared), value))
        })
    }

    /// The type of a scanned property - of `$this` or a parameter typed with one class, or a static one of a
    /// named class - empty for none declared.
    fn written_property_type(&self, target: Option<&Node<'_>>) -> Option<&'c classsignature::Type> {
        let collector = self.collector?;
        match target? {
            Node::ExprPropertyFetch(fetch) => {
                let Some(Node::ExprVariable(variable)) = fetch.var.as_ref() else {
                    return None;
                };
                let class_name = self.typed_variables.get(&address(&**variable))?;
                let Some(Node::Identifier(name)) = fetch.prop.as_ref() else {
                    return None;
                };
                collector.property_type(class_name, text(name.value), false)
            }
            Node::ExprStaticPropertyFetch(fetch) => {
                let class_name = self.named_class_name(fetch.class.as_ref())?;
                let Some(Node::ExprVariable(variable)) = fetch.prop.as_ref() else {
                    return None;
                };
                let name = identifier_name(variable.name.as_ref())?;
                collector.property_type(&class_name, name.strip_prefix('$').unwrap_or(name), true)
            }
            _ => None,
        }
    }

    /// Whether a `new` of a named class reaches a scanned constructor taking its
    /// arguments without coercion.
    fn are_constructor_arguments_safe(&self, new: &ExprNew<'_>) -> bool {
        let Some((collector, class_name)) = self.named_class(new.class.as_ref()) else {
            return false;
        };
        if let Some(constructor) = collector.method(&class_name, "__construct") {
            return self.are_arguments_safe(new.args.as_deref(), &collected_parameters(&constructor.params));
        }
        // a native class, as Rector reads its constructor by reflection
        !collector.declares(&class_name)
            && nativeclass::lookup_method(&class_name, "__construct").is_some_and(|constructor| {
                self.are_arguments_safe(new.args.as_deref(), &native_parameters(constructor.params))
            })
    }

    /// A class written by name, when a collector can tell its methods.
    fn named_class(&self, class: Option<&Node<'_>>) -> Option<(&'c Collector, String)> {
        let collector = self.collector?;
        Some((collector, self.named_class_name(class)?))
    }

    fn local_parameters(&self, params: &[Node<'_>]) -> Option<Vec<BoundParameter>> {
        params
            .iter()
            .map(|parameter| {
                let Node::Parameter(parameter) = parameter else {
                    return None;
                };
                Some(BoundParameter {
                    name: parameter_name(parameter.var.as_ref()).to_string(),
                    variadic: parameter.variadic_tkn.is_some(),
                    accepted: parameter
                        .r#type
                        .as_ref()
                        .map(|type_node| self.declared_types(type_node)),
                })
            })
            .collect()
    }

    /// Whether every argument binds to a parameter that takes it as it is.
    fn are_arguments_safe(&self, args: Option<&[Node<'_>]>, parameters: &[BoundParameter]) -> bool {
        args.unwrap_or_default().iter().enumerate().all(|(position, argument)| {
            let Node::Argument(argument) = argument else {
                return false;
            };
            let Some(expr) = argument.expr.as_ref() else {
                return false;
            };
            if argument.variadic_tkn.is_some() {
                return false;
            }
            let Some(parameter) = argument_parameter(parameters, position, argument) else {
                return false;
            };
            // an extra positional argument binds to no parameter
            parameter
                .and_then(|parameter| parameter.accepted.as_ref())
                .is_none_or(|accepted| self.is_value_accepted(accepted, expr))
        })
    }

    /// Checks every value a function body returns against its declared return
    /// type.
    fn are_returns_safe(&self, return_type: Option<&Node<'_>>, body: Option<&[Node<'_>]>) -> bool {
        let (Some(return_type), Some(body)) = (return_type, body) else {
            return true;
        };
        let accepted = self.declared_types(return_type);
        body.iter()
            .flat_map(|statement| collect_returns(statement))
            .all(|statement| {
                statement
                    .expr
                    .as_ref()
                    .is_none_or(|expr| self.is_value_accepted(&accepted, expr))
            })
    }

    /// Whether strict mode accepts a returned or passed value exactly as weak
    /// mode does: the declared type takes it without coercion.
    fn is_value_accepted(&self, accepted: &AcceptedTypes, expr: &Node<'_>) -> bool {
        if !accepted.known {
            return false;
        }
        if accepted.builtin("mixed") || accepted.builtin("void") || accepted.builtin("never") {
            return true;
        }
        if is_constant(expr, "null") {
            return accepted.builtin("null");
        }
        if is_true(expr) {
            return accepted.builtin("bool") || accepted.builtin("true");
        }
        if is_false(expr) {
            return accepted.builtin("bool") || accepted.builtin("false");
        }
        // an object is never coerced, so a new of a declared class passes alike,
        // as does a parameter holding one
        if let Node::ExprNew(new) = expr {
            return self
                .named_class_name(new.class.as_ref())
                .is_some_and(|class_name| self.is_class_accepted(accepted, &class_name));
        }
        if let Node::ExprVariable(variable) = expr
            && let Some(class_name) = self.typed_variables.get(&address(&**variable))
        {
            let is_this = identifier_name(variable.name.as_ref()) == Some("$this");
            return (is_this && accepted.builtin("static")) || self.is_class_accepted(accepted, class_name);
        }
        match self.resolver.kind(expr) {
            // strict mode still widens an int to float
            Kind::Int => accepted.builtin("int") || accepted.builtin("float"),
            Kind::Float => accepted.builtin("float"),
            Kind::String => accepted.builtin("string"),
            Kind::Bool => accepted.builtin("bool"),
            Kind::Array => accepted.builtin("array") || accepted.builtin("iterable"),
            _ => self.types.get_defined(expr).is_some_and(|known| {
                !known.is_never() && known.atoms().iter().all(|atom| self.is_atom_accepted(accepted, atom))
            }),
        }
    }

    fn is_atom_accepted(&self, accepted: &AcceptedTypes, atom: &Atom) -> bool {
        match atom {
            Atom::Null => accepted.builtin("null"),
            Atom::True => accepted.builtin("bool") || accepted.builtin("true"),
            Atom::False => accepted.builtin("bool") || accepted.builtin("false"),
            Atom::Int | Atom::IntRange(..) => accepted.builtin("int") || accepted.builtin("float"),
            Atom::Float => accepted.builtin("float"),
            Atom::String | Atom::ClassString(_) => accepted.builtin("string"),
            Atom::Array(_) => accepted.builtin("array") || accepted.builtin("iterable"),
            Atom::Iterable(_) => accepted.builtin("iterable"),
            Atom::Class(name) => self.is_class_accepted(accepted, &name.to_lowercase()),
            Atom::Intersection(names) => names
                .iter()
                .any(|name| self.is_class_accepted(accepted, &name.to_lowercase())),
            Atom::Static => accepted.builtin("static"),
            Atom::Callable | Atom::Object | Atom::Resource => false,
        }
    }

    /// Whether the declared type names the class or one above it.
    fn is_class_accepted(&self, accepted: &AcceptedTypes, class_name: &str) -> bool {
        accepted.builtin("object")
            || accepted.classes.contains(class_name)
            || self.collector.is_some_and(|collector| {
                accepted
                    .classes
                    .iter()
                    .any(|above| collector.is_subtype_of(class_name, above))
            })
    }

    /// The lowercased fully qualified name of a class written by name, not
    /// self, static or parent.
    fn named_class_name(&self, class: Option<&Node<'_>>) -> Option<String> {
        let class = class?;
        if !matches!(class, Node::Name(_) | Node::NameFullyQualified(_)) {
            return None;
        }
        let class_name = resolved_name(class)?;
        let class_name = class_name.strip_prefix('\\').unwrap_or(class_name).to_lowercase();
        let is_keyword = |names: &[&str]| names.contains(&class_name.as_str());
        (!is_keyword(&RESERVED_TYPES) && !is_keyword(&BUILTIN_TYPES)).then_some(class_name)
    }

    /// Reads a type declaration - single, nullable or a union - of built-in
    /// types and class names.
    fn declared_types(&self, type_node: &Node<'_>) -> AcceptedTypes {
        let mut accepted = AcceptedTypes::default();
        let members: Vec<&Node<'_>> = match type_node {
            Node::Nullable(nullable) => {
                accepted.builtins.insert("null".to_string());
                nullable.expr.iter().collect()
            }
            Node::Union(union) => union.types.iter().flatten().collect(),
            _ => vec![type_node],
        };
        for member in members {
            match member {
                Node::Identifier(identifier) => {
                    let type_name = text(identifier.value).to_lowercase();
                    if type_name != "static" && !BUILTIN_TYPES.contains(&type_name.as_str()) {
                        return AcceptedTypes::default();
                    }
                    accepted.builtins.insert(type_name);
                }
                Node::Name(_) => {
                    if let Some(part) = single_name_part(Some(member)) {
                        let type_name = text(part.value).to_lowercase();
                        if type_name == "static" || BUILTIN_TYPES.contains(&type_name.as_str()) {
                            accepted.builtins.insert(type_name);
                            continue;
                        }
                    }
                    let Some(class_name) = self.named_class_name(Some(member)) else {
                        return AcceptedTypes::default();
                    };
                    accepted.classes.insert(class_name);
                }
                Node::NameFullyQualified(_) => {
                    let Some(class_name) = self.named_class_name(Some(member)) else {
                        return AcceptedTypes::default();
                    };
                    accepted.classes.insert(class_name);
                }
                _ => return AcceptedTypes::default(),
            }
        }
        accepted.known = true;
        accepted
    }
}

/// Indexes the functions declared at the top level of a file with at most one
/// namespace by lowercased name, the function an unqualified call there
/// resolves to first.
fn local_functions<'t, 'a>(file: &'t Root<'a>) -> HashMap<String, &'t StmtFunction<'a>> {
    let mut functions = HashMap::new();
    let mut statements: Vec<&'t Node<'a>> = Vec::new();
    let mut namespace_count = 0;
    for statement in file.stmts.iter().flatten() {
        match statement {
            Node::StmtNamespace(namespace) => {
                namespace_count += 1;
                statements.extend(namespace.stmts.iter().flatten());
            }
            _ => statements.push(statement),
        }
    }
    if namespace_count > 1 {
        return functions;
    }
    for statement in statements {
        if let Node::StmtFunction(function) = statement
            && let Some(Node::Identifier(name)) = function.name.as_ref()
        {
            functions.insert(text(name.value).to_lowercase(), &**function);
        }
    }
    functions
}

fn collected_parameters(params: &[classsignature::Parameter]) -> Vec<BoundParameter> {
    params
        .iter()
        .map(|parameter| BoundParameter {
            name: parameter.name.clone(),
            variadic: parameter.variadic,
            accepted: (!parameter.r#type.text.is_empty()).then(|| types_from_text(&parameter.r#type)),
        })
        .collect()
}

/// The parameters of a native method, `object` read as any object, as no value is coerced to one.
fn native_parameters(params: &[nativeclass::Parameter]) -> Vec<BoundParameter> {
    params
        .iter()
        .map(|parameter| BoundParameter {
            name: parameter.name.to_string(),
            variadic: parameter.variadic,
            accepted: (!parameter.r#type.is_empty()).then(|| {
                let without_object = parameter.r#type.split('|').filter(|member| *member != "object");
                let mut accepted = types_from_text_of(&without_object.collect::<Vec<_>>().join("|"));
                if parameter.r#type.split('|').any(|member| member == "object") {
                    accepted.builtins.insert("object".to_string());
                }
                accepted.classes = accepted.classes.iter().map(|class| class.to_lowercase()).collect();
                accepted
            }),
        })
        .collect()
}

/// The parameter an argument binds to: a named argument by name, a positional
/// one by position or else the trailing variadic. Some(None) means a positional
/// argument beyond every parameter.
fn argument_parameter<'p>(
    parameters: &'p [BoundParameter],
    position: usize,
    argument: &Argument<'_>,
) -> Option<Option<&'p BoundParameter>> {
    if let Some(name) = argument.name.as_ref() {
        let Node::Identifier(argument_name) = name else {
            return None;
        };
        return parameters
            .iter()
            .find(|parameter| !parameter.variadic && parameter.name == text(argument_name.value))
            .map(Some);
    }
    if let Some(parameter) = parameters.get(position)
        && !parameter.variadic
    {
        return Some(Some(parameter));
    }
    Some(parameters.last().filter(|parameter| parameter.variadic))
}

fn parameter_name<'a>(var: Option<&Node<'a>>) -> &'a str {
    let Some(Node::ExprVariable(variable)) = var else {
        return "";
    };
    let name = identifier_name(variable.name.as_ref()).unwrap_or_default();
    name.strip_prefix('$').unwrap_or(name)
}

/// Whether a call passes nothing to coerce: no argument, or the `...` of a
/// first-class callable.
fn passes_no_argument(args: Option<&[Node<'_>]>) -> bool {
    match args.unwrap_or_default() {
        [] => true,
        [Node::Argument(argument)] => {
            argument.variadic_tkn.is_some() && argument.expr.is_none() && argument.name.is_none()
        }
        _ => false,
    }
}

/// Whether an expression joins constants of the `Attribute` class, all ints.
fn is_flag(expr: &Node<'_>) -> bool {
    match expr {
        Node::ExprBinaryBitwiseOr(binary) => [&binary.left, &binary.right]
            .into_iter()
            .all(|side| side.as_ref().is_some_and(is_flag)),
        Node::ExprClassConstFetch(fetch) => fetch
            .class
            .as_ref()
            .and_then(resolved_name)
            .is_some_and(|name| name.trim_start_matches('\\').eq_ignore_ascii_case("attribute")),
        _ => false,
    }
}

fn is_scalar_literal(expr: &Node<'_>) -> bool {
    matches!(expr, Node::ScalarLnumber(_) | Node::ScalarString(_))
}

/// The written side of an assignment, a compound assignment or an increment.
fn assign_target<'t, 'a>(node: &'t Node<'a>) -> Option<Option<&'t Node<'a>>> {
    Some(match node {
        Node::ExprAssign(assign) => assign.var.as_ref(),
        Node::ExprAssignBitwiseAnd(assign) => assign.var.as_ref(),
        Node::ExprAssignBitwiseOr(assign) => assign.var.as_ref(),
        Node::ExprAssignBitwiseXor(assign) => assign.var.as_ref(),
        Node::ExprAssignCoalesce(assign) => assign.var.as_ref(),
        Node::ExprAssignConcat(assign) => assign.var.as_ref(),
        Node::ExprAssignDiv(assign) => assign.var.as_ref(),
        Node::ExprAssignMinus(assign) => assign.var.as_ref(),
        Node::ExprAssignMod(assign) => assign.var.as_ref(),
        Node::ExprAssignMul(assign) => assign.var.as_ref(),
        Node::ExprAssignPlus(assign) => assign.var.as_ref(),
        Node::ExprAssignPow(assign) => assign.var.as_ref(),
        Node::ExprAssignShiftLeft(assign) => assign.var.as_ref(),
        Node::ExprAssignShiftRight(assign) => assign.var.as_ref(),
        Node::ExprPreInc(increment) => increment.var.as_ref(),
        Node::ExprPostInc(increment) => increment.var.as_ref(),
        Node::ExprPreDec(decrement) => decrement.var.as_ref(),
        Node::ExprPostDec(decrement) => decrement.var.as_ref(),
        _ => return None,
    })
}

/// Whether a subtree fetches a property, whose declared type would check a
/// value written through it.
fn touches_property(node: Option<&Node<'_>>) -> bool {
    let Some(node) = node else {
        return false;
    };
    let mut found = false;
    inspect(node, &mut |current| {
        found |= matches!(
            current,
            Node::ExprPropertyFetch(_) | Node::ExprNullsafePropertyFetch(_) | Node::ExprStaticPropertyFetch(_)
        );
        !found
    });
    found
}

/// Reads a scanned declaration's normalised type text, like `?string` or
/// `app\item|int`, the same way.
fn types_from_text(declared: &classsignature::Type) -> AcceptedTypes {
    if !declared.comparable {
        return AcceptedTypes::default();
    }
    types_from_text_of(&declared.text)
}

/// Reads a declared type written as text, such as `?\Throwable` or `array|object`.
fn types_from_text_of(mut text: &str) -> AcceptedTypes {
    let mut accepted = AcceptedTypes::default();
    if text.contains(['&', '(', ')']) {
        return AcceptedTypes::default();
    }
    if let Some(rest) = text.strip_prefix('?') {
        accepted.builtins.insert("null".to_string());
        text = rest;
    }
    for member in text.split('|') {
        let member = member.strip_prefix('\\').unwrap_or(member);
        if member.is_empty() || RESERVED_TYPES.contains(&member) {
            return AcceptedTypes::default();
        }
        if BUILTIN_TYPES.contains(&member) {
            accepted.builtins.insert(member.to_string());
        } else {
            accepted.classes.insert(member.to_string());
        }
    }
    accepted.known = true;
    accepted
}

/// The name of the file's namespace, empty for none, and whether the file has
/// at most one.
fn file_namespace(file: &Root<'_>) -> (String, bool) {
    let mut namespace = String::new();
    let mut count = 0;
    for statement in file.stmts.iter().flatten() {
        let Node::StmtNamespace(declared) = statement else {
            continue;
        };
        count += 1;
        if let Some(Node::Name(name)) = declared.name.as_ref() {
            let mut parts = Vec::new();
            for part in name.parts.iter().flatten() {
                let Node::NamePart(part) = part else {
                    return (String::new(), false);
                };
                parts.push(text(part.value));
            }
            namespace = parts.join("\\");
        }
    }
    (namespace, count <= 1)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::version::Version;

    use super::SafeDeclareStrictTypes;
    use rustor_base::classsignature::Collector;
    use rustor_base::testing::{apply_and_print, assert_rule, with_root};

    #[test]
    fn applies() {
        let cases = [
            // declares a file without calls
            (
                "<?php

function run(int $x): int
{
    return $x + 1;
}
",
                "<?php

declare(strict_types=1);

function run(int $x): int
{
    return $x + 1;
}
",
            ),
            // keeps a file comment below the declaration
            (
                "<?php
/** license */
namespace App;

$fn = strlen(...);
?>
",
                "<?php

declare(strict_types=1);

/** license */
namespace App;

$fn = strlen(...);
",
            ),
            // declares a file whose calls pass no argument
            (
                "<?php
$now = time();
$object = new Foo();
",
                "<?php

declare(strict_types=1);

$now = time();
$object = new Foo();
",
            ),
            // widens an int return to float
            (
                "<?php
function run(): ?float { return 1; }
",
                "<?php

declare(strict_types=1);

function run(): ?float { return 1; }
",
            ),
            // declares a file whose call passes a local function exactly the types it declares
            (
                "<?php
namespace App;
function greet(string $name, float $age, $any, int ...$rest): void {}
greet('John', 25, $x, 1, 2);
greet(age: 2.5, name: 'Jane', any: null);
",
                "<?php

declare(strict_types=1);

namespace App;
function greet(string $name, float $age, $any, int ...$rest): void {}
greet('John', 25, $x, 1, 2);
greet(age: 2.5, name: 'Jane', any: null);
",
            ),
            // keeps a call a local function would coerce
            (
                "<?php
function run(int $count): void {}
run('123');
",
                "<?php
function run(int $count): void {}
run('123');
",
            ),
            // keeps a call a local variadic would coerce
            (
                "<?php
function run(int ...$counts): void {}
run(1, '2');
",
                "<?php
function run(int ...$counts): void {}
run(1, '2');
",
            ),
            // keeps a call unpacking its arguments
            (
                "<?php
function run(int $count): void {}
run(...[1]);
",
                "<?php
function run(int $count): void {}
run(...[1]);
",
            ),
            // keeps a call naming an unknown parameter
            (
                "<?php
function run(int $count): void {}
run(total: 1);
",
                "<?php
function run(int $count): void {}
run(total: 1);
",
            ),
            // keeps a call to a class typed parameter
            (
                "<?php
function run(Item $item): void {}
run($item);
",
                "<?php
function run(Item $item): void {}
run($item);
",
            ),
            // keeps a call when several namespaces could declare the function
            (
                "<?php
namespace A { function run(int $count): void {} }
namespace B { run(1); }
",
                "<?php
namespace A { function run(int $count): void {} }
namespace B { run(1); }
",
            ),
            // keeps a call to a conditionally declared function
            (
                "<?php
if ($debug) { function run(int $count): void {} }
run(1);
",
                "<?php
if ($debug) { function run(int $count): void {} }
run(1);
",
            ),
            // keeps a call with an argument
            (
                "<?php
echo strlen('abc');
",
                "<?php
echo strlen('abc');
",
            ),
            // keeps an attribute with an argument
            (
                "<?php
#[Route('/home')]
class Home {}
",
                "<?php
#[Route('/home')]
class Home {}
",
            ),
            // keeps a return the declared type would coerce
            (
                "<?php
function run(): string { return 123; }
",
                "<?php
function run(): string { return 123; }
",
            ),
            // keeps a return of an unknown type
            (
                "<?php
function run(): int { return $this->count; }
",
                "<?php
function run(): int { return $this->count; }
",
            ),
            // keeps a property write
            (
                "<?php
class Counter { public function reset(): void { $this->count = 0; } }
",
                "<?php
class Counter { public function reset(): void { $this->count = 0; } }
",
            ),
            // keeps a property increment
            (
                "<?php
class Counter { public function add(): void { $this->count++; } }
",
                "<?php
class Counter { public function add(): void { $this->count++; } }
",
            ),
            // keeps an exit with a variable
            (
                "<?php
exit($code);
",
                "<?php
exit($code);
",
            ),
            // keeps an existing declaration
            (
                "<?php
declare(strict_types=0);
function run() {}
",
                "<?php
declare(strict_types=0);
function run() {}
",
            ),
            // keeps a file with inline HTML
            (
                "<html><?php function run() {}
",
                "<html><?php function run() {}
",
            ),
        ];
        for (source, expected) in cases {
            assert_rule(&SafeDeclareStrictTypes::new(Some(Version::new(8, 0))), source, expected);
        }
    }

    #[test]
    fn applies_with_collector() {
        let declarations = "<?php\nnamespace Lib;\nfunction acceptsInt(int $value): void {}\nfinal class Item {\n    public int $count = 0;\n    public static int $total = 0;\n    public function __construct(string $name) {}\n    public static function format(string $input): string { return $input; }\n    public function add(int $a): int { return $a; }\n}\n";
        let cases = [
            // declares a call to an imported scanned function
            (
                r#"<?php
namespace App;
use function Lib\acceptsInt;
acceptsInt(1);
"#,
                r#"<?php

declare(strict_types=1);

namespace App;
use function Lib\acceptsInt;
acceptsInt(1);
"#,
            ),
            // declares a new, a static call and a returned new of scanned classes
            (
                r#"<?php
use Lib\Item;
function make(): Item {
    Item::format('x');
    return new Item('name');
}
"#,
                r#"<?php

declare(strict_types=1);

use Lib\Item;
function make(): Item {
    Item::format('x');
    return new Item('name');
}
"#,
            ),
            // keeps a call passing an int to a string parameter
            (
                r#"<?php
use Lib\Item;
new Item(1);
"#,
                r#"<?php
use Lib\Item;
new Item(1);
"#,
            ),
            // keeps an unimported call that may fall back to a global function
            (
                "<?php
namespace Lib;
acceptsInt(1);
",
                "<?php
namespace Lib;
acceptsInt(1);
",
            ),
            // keeps a call to an unknown function
            (
                r#"<?php
\Lib\missing(1);
"#,
                r#"<?php
\Lib\missing(1);
"#,
            ),
            // declares a method call on a typed parameter and passing it on
            (
                r#"<?php
function take(\Lib\Item $item): void {}
function run(\Lib\Item $item) {
    $item->add(1);
    take($item);
}
"#,
                r#"<?php

declare(strict_types=1);

function take(\Lib\Item $item): void {}
function run(\Lib\Item $item) {
    $item->add(1);
    take($item);
}
"#,
            ),
            // declares writes of values typed properties take
            (
                r#"<?php
function run(\Lib\Item $item) {
    $item->count = 1;
    \Lib\Item::$total = 2;
}
"#,
                r#"<?php

declare(strict_types=1);

function run(\Lib\Item $item) {
    $item->count = 1;
    \Lib\Item::$total = 2;
}
"#,
            ),
            // keeps a write a typed property would coerce
            (
                r#"<?php
function run(\Lib\Item $item) {
    $item->count = '1';
}
"#,
                r#"<?php
function run(\Lib\Item $item) {
    $item->count = '1';
}
"#,
            ),
            // keeps a compound write of a typed property
            (
                r#"<?php
function run(\Lib\Item $item) {
    $item->count += 1;
}
"#,
                r#"<?php
function run(\Lib\Item $item) {
    $item->count += 1;
}
"#,
            ),
            // keeps a method call the method would coerce
            (
                r#"<?php
function run(\Lib\Item $item) {
    $item->add('1');
}
"#,
                r#"<?php
function run(\Lib\Item $item) {
    $item->add('1');
}
"#,
            ),
            // keeps a method call on a reassigned parameter
            (
                r#"<?php
function run(\Lib\Item $item) {
    $item = make();
    $item->add(1);
}
"#,
                r#"<?php
function run(\Lib\Item $item) {
    $item = make();
    $item->add(1);
}
"#,
            ),
            // keeps a typed parameter passed to a string parameter
            (
                r#"<?php
function take(string $name): void {}
function run(\Lib\Item $item) {
    take($item);
}
"#,
                r#"<?php
function take(string $name): void {}
function run(\Lib\Item $item) {
    take($item);
}
"#,
            ),
        ];
        for (source, expected) in cases {
            let mut collector = Collector::new();
            with_root(declarations, |_, root| collector.collect(root));
            let rule = SafeDeclareStrictTypes::with_collector(Some(Version::new(8, 0)), Arc::new(collector));
            assert_rule(&rule, source, expected);
        }
    }

    /// Whether the rule declares strict types in a file also collected, next to a parent class.
    fn declares(body: &str) -> bool {
        let parent =
            "<?php class Base { public $any; public int $count = 0; public function __construct(string $name) {} }";
        let source = format!("<?php\n\n{body}\n");
        let mut collector = Collector::new();
        for code in [parent, &source] {
            with_root(code, |_, root| collector.collect(root));
        }
        let rule = SafeDeclareStrictTypes::with_collector(Some(Version::new(8, 0)), Arc::new(collector));
        apply_and_print(&rule, &source).contains("strict_types")
    }

    #[test]
    fn declares_next_to_own_class_writes_and_calls() {
        let cases = [
            // a native constructor, read as Rector reads it by reflection
            ("function fail(): void { throw new \\LogicException('x'); }", true),
            ("function fail(): void { throw new \\LogicException(1); }", false),
            // an iterable that is an object is a Traversable
            (
                "function wrap(iterable $items): \\Iterator { if ($items instanceof \\Iterator) { return $items; } return new \\ArrayIterator([]); }",
                true,
            ),
            (
                "function wrap(iterable $items): \\Countable { if ($items instanceof \\Countable) { return $items; } return new \\ArrayIterator([]); }",
                false,
            ),
            (
                "class Item { public $name; function set($name) { $this->name = $name; } }",
                true,
            ),
            (
                "class Item { public string $name; function set($name) { $this->name = $name; } }",
                false,
            ),
            (
                "class Item { public string $name; function set(string $name) { $this->name = $name; } }",
                true,
            ),
            ("class Item { function set($name) { $this->name = $name; } }", false),
            (
                "class Item { public array $names = []; function add($name) { $this->names[] = $name; } }",
                true,
            ),
            (
                "class Item { public int $count = 0; function add() { $this->count .= 1; } }",
                false,
            ),
            (
                "class Item { public $count = 0; function add() { $this->count++; } }",
                true,
            ),
            (
                "class Item extends Base { function set($any) { $this->any = $any; } }",
                true,
            ),
            (
                "class Item extends Base { function set($count) { $this->count = $count; } }",
                false,
            ),
            (
                "class Item extends Base { function __construct(string $name) { parent::__construct($name); } }",
                true,
            ),
            (
                "class Item extends Base { function __construct($name) { parent::__construct($name); } }",
                false,
            ),
            (
                "class Item { function run() { $this->take('1'); } function take(int $value) {} }",
                false,
            ),
            (
                "class Item extends Base { function same(): static { return $this; } function base(): Base { return $this; } }",
                true,
            ),
            (
                "function names($value) { return is_array($value) ? array_values($value) : []; }",
                true,
            ),
            ("function length($value) { return strlen($value); }", false),
            (
                "#[Attribute(Attribute::TARGET_CLASS | Attribute::TARGET_METHOD)] class Mark {}",
                true,
            ),
            ("#[Base('one')] class Mark {}", true),
            ("#[Base(1)] class Mark {}", false),
        ];
        for (body, expected) in cases {
            assert_eq!(declares(body), expected, "{body}");
        }
    }
}
