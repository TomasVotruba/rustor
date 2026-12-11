//! Adds a return type to an arrow function whose expression has a syntactically
//! certain type: a literal, a cast, a comparison or boolean operator, a
//! concatenation, `new` of a plainly or fully qualified named class, of an
//! anonymous class (`object`) or, inside a class-like, of
//! `self`/`parent`/`static`, or a scalar, array or class typed parameter the body
//! never writes. A ternary types as the union of its branches, and `$param ?? $fallback`
//! as the parameter's type, joined with the fallback's when the parameter is
//! nullable. A key fetch `$item['key']` on the parameter of an array_map()
//! callback types from the shape a `@param` tag gives the mapped items. Calls type
//! from the native return type they declare, as Rector reads it: a native function,
//! a method of a native class, or a project method called on a typed parameter,
//! `$this`, `new Foo()` or the class result of another call, and a static method
//! of a named class. `throw` types as `never` on PHP 8.1+, `null` alone on 8.2+.
//! A union of several non-null types needs PHP 8.0+, as do `static` and `mixed`.
//! Requires PHP 7.4+.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{
    ExprArrayDimFetch, ExprArrowFunction, ExprClosure, ExprConstFetch, ExprFunctionCall, ExprMethodCall, ExprNew,
    ExprPropertyFetch, ExprStaticCall, Node,
};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::attributes_resolved_name;

use rustor_base::classsignature::{Collector, Method};
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::arraydoc::class_name;
use rustor_base::rule::internal::boolexpr;
use rustor_base::rule::internal::callarg::is_first_class_callable;
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::methodreturn::{
    collect_returns, expression_type, is_written, type_identifier, type_text, write_count_in,
};
use rustor_base::rule::internal::nativefunction;
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier_name, text};
use rustor_base::rule::internal::nodewalk::{comment_text, inspect, inspect_mut};
use rustor_base::rule::internal::variablescope::has_hidden_access;

/// The shape value types a key fetch is typed with.
const SHAPE_SCALARS: [&str; 4] = ["int", "float", "string", "bool"];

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
    pub(crate) php81: bool,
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
            php81: self.allows(8, 1),
            php82: self.allows(8, 2),
        };
        let in_class_like = class_like_arrow_functions(root);
        let scopes = arrow_function_scopes(root);
        let shapes = callback_shapes(root);
        let captured = merge_captured(
            captured_variables(root),
            flow_captured(root, php, self.collector.as_deref()),
        );
        let no_scope = Scope::default();

        let mut types = HashMap::new();
        inspect(root, &mut |node| {
            if let Node::ExprArrowFunction(arrow_function) = node {
                let address = std::ptr::from_ref::<ExprArrowFunction<'_>>(arrow_function) as usize;
                if let Some(type_name) = arrow_function_type(
                    arrow_function,
                    in_class_like.contains(&address),
                    php,
                    shapes.get(&address),
                    scopes.get(&address).unwrap_or(&no_scope),
                    captured.get(&address),
                    self.collector.as_deref(),
                ) {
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

fn arrow_function_type(
    arrow_function: &ExprArrowFunction<'_>,
    relative_allowed: bool,
    php: Php,
    shape: Option<&HashMap<String, String>>,
    scope: &Scope,
    captured: Option<&Captured>,
    collector: Option<&Collector>,
) -> Option<String> {
    if arrow_function.return_type.is_some() || arrow_function.ampersand_tkn.is_some() {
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
        php81: php.php81,
        shape_parameter: String::new(),
        shape: HashMap::new(),
        class: scope.class.clone(),
        this_class: (scope.this_bound && arrow_function.static_tkn.is_none())
            .then(|| scope.class.clone())
            .flatten(),
        collector,
    };
    if let Some(captured) = captured {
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
    if let Some(shape) = shape {
        resolver.shape_parameter = first_untyped_parameter(arrow_function);
        resolver.shape = shape.clone();
    }
    let members = resolver.resolve_returned(expr)?;
    render(&members, php)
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
    /// PHP 8.1+, where native classes declare their properties' types.
    pub(crate) php81: bool,
    /// Named with its `$`, receives an array of the shape; empty when none.
    pub(crate) shape_parameter: String,
    pub(crate) shape: HashMap<String, String>,
    /// The named class or enum the arrow function is declared in.
    pub(crate) class: Option<String>,
    /// The class `$this` is an instance of, when bound.
    pub(crate) this_class: Option<String>,
    pub(crate) collector: Option<&'c Collector>,
}

impl TypeResolver<'_> {
    /// Types a returned expression: an anonymous class extending or implementing
    /// one type is that type, as Rector reads `new class` directly returned;
    /// nested deeper it is `object`.
    pub(crate) fn resolve_returned(&self, expr: &Node<'_>) -> Option<Members> {
        if let Node::ExprNew(node) = expr
            && let Some(Node::StmtClass(class)) = &node.class
        {
            let parents: Vec<_> = class.extends.iter().chain(class.implements.iter().flatten()).collect();
            return match parents[..] {
                [] => Some(Members::from(["object".to_string()])),
                [parent] => Some(Members::from([class_name(parent)?])),
                _ => None,
            };
        }
        self.resolve(expr)
    }

    pub(crate) fn resolve(&self, expr: &Node<'_>) -> Option<Members> {
        match expr {
            Node::ExprBrackets(node) => return self.resolve(node.expr.as_ref()?),
            Node::ExprArrowFunction(_) | Node::ExprClosure(_) => return Some(Members::from(["\\Closure".to_string()])),
            Node::ExprTernary(node) => {
                let if_true = node.if_true.as_ref()?;
                let mut members = self.resolve(if_true)?;
                members.extend(self.resolve(node.if_false.as_ref()?)?);
                return Some(members);
            }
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
            Node::ExprArrayDimFetch(node) => {
                if let Some(type_name) = self.shape_key_type(node) {
                    return Some(Members::from([type_name.to_string()]));
                }
            }
            Node::ExprNew(node) => return Some(Members::from([self.classify_new(expr, node)?])),
            Node::ExprThrow(_) => return Some(Members::from(["never".to_string()])),
            // PHPStan casts what is not an object to stdClass, and Rector prints the class
            Node::ExprCastObject(cast) => {
                let operand = cast.expr.as_ref()?;
                let not_object = cast_to_std_class(operand)
                    || self.resolve(operand).is_some_and(|members| {
                        members
                            .iter()
                            .all(|member| NOT_OBJECTS.contains(&member.to_lowercase().as_str()))
                    });
                return not_object.then(|| Members::from(["\\stdClass".to_string()]));
            }
            Node::ExprMethodCall(call) => return self.method_call_type(call),
            Node::ExprPropertyFetch(fetch) => return self.property_fetch_type(fetch),
            Node::ExprStaticCall(call) => return self.static_call_type(call),
            // an assignment evaluates to the assigned value
            Node::ExprAssign(node) => return self.resolve(node.expr.as_ref()?),
            Node::ExprUnaryMinus(node) => return self.numeric(node.expr.as_ref()?),
            Node::ExprUnaryPlus(node) => return self.numeric(node.expr.as_ref()?),
            Node::ExprBinaryMul(node) => return self.arithmetic(node.left.as_ref()?, node.right.as_ref()?, true),
            Node::ExprBinaryMinus(node) => return self.arithmetic(node.left.as_ref()?, node.right.as_ref()?, true),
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
                return self.arithmetic(left, right, false);
            }
            Node::ExprFunctionCall(call) => {
                // `$object()` calls the object's `__invoke()`
                if let Some(Node::ExprVariable(_)) = &call.function {
                    let class = self.object_class(call.function.as_ref()?)?;
                    let method = self.collector?.declared_method(&class, "__invoke")?;
                    return self.declared_return_type(method, &class, "__invoke");
                }
                if self.replaces_in_string(call) {
                    return Some(Members::from(["string".to_string()]));
                }
                if let Some(members) = self.native_call_type(call) {
                    return Some(members);
                }
                return function_call_type(expr);
            }
            _ => {}
        }
        Some(Members::from([expression_type(expr)?.to_string()]))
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
                    .filter(|type_name| type_name.starts_with('\\'))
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
        let collector = self.collector?;
        let method = match collector.declared_method(&class, method_name) {
            Some(method) => method,
            None => {
                // a method a trait brings in, as PHP copies it into the class using the trait
                let (method, own) = collector.method_through_traits(&class, method_name)?;
                if !own && (method.returns_self || method.return_type.text.eq_ignore_ascii_case("static")) {
                    return None;
                }
                method
            }
        };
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
        if let Some(type_name) = self
            .php81
            .then(|| nativefunction::property_type(&class, property_name))
            .flatten()
        {
            return Some(Members::from([type_name.to_string()]));
        }
        let declared_type = self.collector?.property_type(&class, property_name, false)?;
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
        self.declared_return_type(method, &class, method_name)
    }

    /// The members of a method's native return type; `self` and `static` name
    /// the called class when that class declares the method itself.
    fn declared_return_type(&self, method: &Method, class: &str, method_name: &str) -> Option<Members> {
        let collector = self.collector?;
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
        let members = self.resolve(expr)?;
        members
            .iter()
            .all(|member| member == "int" || member == "float")
            .then_some(members)
    }

    /// Types `+`, `-` and `*` over numbers: `int` over two integers, `float`
    /// when a side is a float, else `int|float`. An untyped parameter, which
    /// PHPStan reads as mixed, beside a number gives `int|float` too, except
    /// with `+`, which also adds arrays.
    fn arithmetic(&self, left: &Node<'_>, right: &Node<'_>, mixed_allowed: bool) -> Option<Members> {
        let (left, right) = match (self.numeric(left), self.numeric(right)) {
            (Some(left), Some(right)) => (left, right),
            (Some(_), None) if mixed_allowed && self.is_untyped_parameter(right) => {
                return Some(Members::from(["int".to_string(), "float".to_string()]));
            }
            (None, Some(_)) if mixed_allowed && self.is_untyped_parameter(left) => {
                return Some(Members::from(["int".to_string(), "float".to_string()]));
            }
            _ => return None,
        };
        let only = |members: &Members, type_name: &str| members.len() == 1 && members.contains(type_name);
        let members = if only(&left, "int") && only(&right, "int") {
            Members::from(["int".to_string()])
        } else if only(&left, "float") || only(&right, "float") {
            Members::from(["float".to_string()])
        } else {
            Members::from(["int".to_string(), "float".to_string()])
        };
        Some(members)
    }

    fn is_untyped_parameter(&self, expr: &Node<'_>) -> bool {
        let Node::ExprVariable(variable) = expr else {
            return false;
        };
        identifier_name(variable.name.as_ref()).is_some_and(|name| self.untyped_parameters.contains(name))
    }

    /// Types the native calls whose PHP 8.0+ signature PHPStan reads, or
    /// narrows by an argument: `array_sum()`, `simplexml_import_dom()`,
    /// `str_replace()` on a mixed subject and `preg_replace()` on a string one.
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
            "simplexml_import_dom" => members(&["\\SimpleXMLElement", "null"]),
            "str_replace" | "str_ireplace" if self.is_untyped_parameter(subject(call, 2)?) => {
                members(&["array", "string"])
            }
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
    fn classify_new(&self, expr: &Node<'_>, node: &ExprNew<'_>) -> Option<String> {
        match node.class.as_ref()? {
            Node::StmtClass(_) => Some("object".to_string()),
            class @ Node::NameFullyQualified(_) => type_text(class),
            // `new $object` of a variable holding an anonymous class
            Node::ExprVariable(variable) => {
                let name = identifier_name(variable.name.as_ref())?;
                (self.object_parameters.get(name)? == "object").then(|| "object".to_string())
            }
            // `new static` parses as an identifier
            Node::Identifier(class) => {
                (self.relative_allowed && self.static_allowed && text(class.value).eq_ignore_ascii_case("static"))
                    .then(|| "static".to_string())
            }
            class @ Node::Name(_) => {
                if let Some(type_name) = expression_type(expr) {
                    return Some(type_name.to_string());
                }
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

    /// Types `$item['key']` on the arrow function's first parameter when it
    /// receives a known shape holding a scalar under that key.
    fn shape_key_type(&self, fetch: &ExprArrayDimFetch<'_>) -> Option<&str> {
        if self.shape_parameter.is_empty() {
            return None;
        }
        let Some(Node::ExprVariable(variable)) = &fetch.var else {
            return None;
        };
        if identifier_name(variable.name.as_ref())? != self.shape_parameter {
            return None;
        }
        let key = funccall::plain_string(fetch.dim.as_ref()?)?;
        self.shape.get(key).map(String::as_str)
    }
}

/// Types the returns of a body as its top-level statements run in order: a
/// local takes the type of the value a top-level `$name = value;` assigns it,
/// `assert($name instanceof Foo)` - and in a test case
/// `$this->assertInstanceOf(Foo::class, $name)` - narrow it to `Foo`, and any
/// other write, or passing it to a call that may take it by reference, forgets
/// it. A return nested in a statement does not see a nullable local or one an
/// `instanceof` checks there, which PHPStan may narrow. The returned types are
/// joined in the order they appear; none when one cannot be typed.
pub(crate) fn flow_returns(
    base: &TypeResolver<'_>,
    statements: &[Node<'_>],
    bound_by_reference: &HashSet<String>,
    in_test_case: bool,
) -> Option<Members> {
    let mut members = Some(Members::default());
    let walked = flow_walk(
        base,
        statements,
        bound_by_reference,
        in_test_case,
        &mut |statement, resolver| {
            for return_node in collect_returns(statement) {
                let returned = return_node
                    .expr
                    .as_ref()
                    .and_then(|expr| resolver.resolve_returned(expr));
                match (&mut members, returned) {
                    (Some(known), Some(returned)) => known.extend(returned),
                    _ => members = None,
                }
            }
        },
    );
    if !walked {
        return None;
    }
    members
}

/// Walks a body's top-level statements as [`flow_returns`] describes, handing
/// each statement the resolver of what its nested code sees; false when the
/// body may touch a local without naming it.
fn flow_walk<'t, 'a, 'c>(
    base: &TypeResolver<'c>,
    statements: &'t [Node<'a>],
    bound_by_reference: &HashSet<String>,
    in_test_case: bool,
    visit: &mut dyn FnMut(&'t Node<'a>, &TypeResolver<'c>),
) -> bool {
    if statements.iter().any(has_hidden_access) {
        return false;
    }
    let mut referenced = referenced_variables(statements);
    referenced.extend(bound_by_reference.iter().cloned());
    let mut env = base.clone();
    for name in &referenced {
        env.forget(name);
    }
    for statement in statements {
        let written = written_variables(statement);
        let mut current = env.clone();
        for name in &written {
            // a write to an item keeps an array an array, as its native type
            if current
                .parameter_types
                .get(name)
                .is_some_and(|type_name| type_name == "array")
                && writes_only_items(statement, name)
            {
                continue;
            }
            current.forget(name);
        }
        let narrowable = narrowable_variables(statement, &current);
        let mut nested = current.clone();
        if !matches!(statement, Node::StmtReturn(_)) {
            for name in &narrowable {
                nested.forget(name);
            }
        }
        visit(statement, &nested);

        let mut next = current;
        for name in &narrowable {
            next.forget(name);
        }
        if let Some((name, value)) = top_level_assignment(statement)
            && !referenced.contains(name)
        {
            let mut before = env.clone();
            for other in written.iter().filter(|other| other.as_str() != name) {
                before.forget(other);
            }
            // a local holding `new Foo()` is an object of the class, fully qualified
            let created = match value {
                Node::ExprNew(new) => new
                    .class
                    .as_ref()
                    .and_then(class_name)
                    .map(|class| Members::from([class])),
                _ => None,
            };
            if let Some(members) = created.or_else(|| before.resolve(value)) {
                next.remember(name, &members);
            }
        }
        if let Some((name, class)) = narrowed_class(statement, in_test_case)
            && !referenced.contains(name)
        {
            next.forget(name);
            next.object_parameters.insert(name.to_string(), class);
        }
        env = next;
    }
    true
}

/// The variables each arrow function and closure, by address, declared
/// directly in a function, method or closure body captures, typed as
/// [`flow_walk`] knows them where it is declared. A closure captures only the
/// variables it binds by value with `use`.
pub(crate) fn flow_captured(root: &Node<'_>, php: Php, collector: Option<&Collector>) -> HashMap<usize, Captured> {
    let mut captured = HashMap::new();
    inspect(root, &mut |node| {
        let (params, statements, bound_by_reference) = match node {
            Node::StmtFunction(function) => (function.params.as_deref(), function.stmts.as_deref(), HashSet::new()),
            Node::StmtClassMethod(method) => match &method.stmt {
                Some(Node::StmtStmtList(body)) => (method.params.as_deref(), body.stmts.as_deref(), HashSet::new()),
                _ => return true,
            },
            Node::ExprClosure(closure) => {
                let mut bound = HashSet::new();
                for node in closure.uses.iter().flatten() {
                    if let Node::ExprClosureUse(used) = node
                        && used.ampersand_tkn.is_some()
                        && let Some(Node::ExprVariable(variable)) = &used.var
                        && let Some(name) = identifier_name(variable.name.as_ref())
                    {
                        bound.insert(name.to_string());
                    }
                }
                (closure.params.as_deref(), closure.stmts.as_deref(), bound)
            }
            _ => return true,
        };
        let (params, statements) = (params.unwrap_or_default(), statements.unwrap_or_default());
        let never = |_: &str| false;
        let base = TypeResolver {
            parameter_types: parameter_types(params, &never),
            untyped_parameters: HashSet::new(),
            object_parameters: object_parameter_types(params, &never),
            relative_allowed: false,
            static_allowed: php.php80,
            php81: php.php81,
            shape_parameter: String::new(),
            shape: HashMap::new(),
            class: None,
            this_class: None,
            collector,
        };
        flow_walk(
            &base,
            statements,
            &bound_by_reference,
            false,
            &mut |statement, resolver| {
                let known = Captured {
                    scalars: resolver.parameter_types.clone(),
                    objects: resolver.object_parameters.clone(),
                };
                inspect(statement, &mut |child| match child {
                    Node::StmtFunction(_) | Node::StmtClass(_) => false,
                    Node::ExprClosure(closure) => {
                        let used = by_value_uses(closure);
                        let mut own = known.clone();
                        own.scalars.retain(|name, _| used.contains(name.as_str()));
                        own.objects.retain(|name, _| used.contains(name.as_str()));
                        captured.insert(std::ptr::from_ref::<ExprClosure<'_>>(closure) as usize, own);
                        false
                    }
                    Node::ExprArrowFunction(arrow_function) => {
                        captured.insert(
                            std::ptr::from_ref::<ExprArrowFunction<'_>>(arrow_function) as usize,
                            known.clone(),
                        );
                        false
                    }
                    _ => true,
                });
            },
        );
        true
    });
    captured
}

/// Adds to what the first map knows of each function's captured variables the
/// variables only the flow knows, and drops the nullable ones the flow forgot,
/// which the statement declaring the function may narrow.
pub(crate) fn merge_captured(
    mut captured: HashMap<usize, Captured>,
    more: HashMap<usize, Captured>,
) -> HashMap<usize, Captured> {
    for (address, variables) in more {
        let known = captured.entry(address).or_default();
        known
            .scalars
            .retain(|name, type_name| !type_name.starts_with('?') || variables.scalars.contains_key(name));
        known
            .objects
            .retain(|name, type_name| !type_name.starts_with('?') || variables.objects.contains_key(name));
        for (name, type_name) in variables.scalars {
            if !known.objects.contains_key(&name) {
                known.scalars.entry(name).or_insert(type_name);
            }
        }
        for (name, type_name) in variables.objects {
            if !known.scalars.contains_key(&name) {
                known.objects.entry(name).or_insert(type_name);
            }
        }
    }
    captured
}

impl TypeResolver<'_> {
    /// Drops what the resolver knows of a variable.
    fn forget(&mut self, name: &str) {
        self.parameter_types.remove(name);
        self.object_parameters.remove(name);
        self.untyped_parameters.remove(name);
    }

    /// Records a variable holding a value of one type, or of one type or null.
    fn remember(&mut self, name: &str, members: &Members) {
        let non_null: Vec<_> = members.iter().filter(|member| *member != "null").collect();
        let [member] = non_null[..] else {
            return;
        };
        let prefix = if members.contains("null") { "?" } else { "" };
        if member.starts_with('\\') {
            self.object_parameters
                .insert(name.to_string(), format!("{prefix}{member}"));
        } else if matches!(member.as_str(), "int" | "float" | "string" | "bool" | "array") {
            self.parameter_types
                .insert(name.to_string(), format!("{prefix}{member}"));
        }
    }
}

/// The local and the value of a top-level `$name = value;` statement.
fn top_level_assignment<'t, 'a>(statement: &'t Node<'a>) -> Option<(&'a str, &'t Node<'a>)> {
    // PHPStan reads a `@var` tag over the assignment instead
    if comment_text(statement).contains("@var") {
        return None;
    }
    let Node::StmtExpression(statement) = statement else {
        return None;
    };
    let Some(Node::ExprAssign(assign)) = &statement.expr else {
        return None;
    };
    let Some(Node::ExprVariable(variable)) = &assign.var else {
        return None;
    };
    Some((identifier_name(variable.name.as_ref())?, assign.expr.as_ref()?))
}

/// The local and the class, fully qualified, a top-level
/// `assert($name instanceof Foo);` narrows it to, or in a test case
/// `$this->assertInstanceOf(Foo::class, $name);`.
fn narrowed_class<'a>(statement: &Node<'a>, in_test_case: bool) -> Option<(&'a str, String)> {
    let Node::StmtExpression(statement) = statement else {
        return None;
    };
    let expr = statement.expr.as_ref()?;
    if let Some(call) = funccall::named(expr, "assert", 1) {
        let Node::ExprInstanceOf(check) = subject(call, 0)? else {
            return None;
        };
        let Some(Node::ExprVariable(variable)) = &check.expr else {
            return None;
        };
        return Some((
            identifier_name(variable.name.as_ref())?,
            class_name(check.class.as_ref()?)?,
        ));
    }
    if !in_test_case {
        return None;
    }
    let (method, arguments) =
        match expr {
            Node::ExprMethodCall(call) if call.var.as_ref().is_some_and(is_this) => (call.method.as_ref(), &call.args),
            Node::ExprStaticCall(call)
                if call.class.as_ref().and_then(type_text).is_some_and(|class| {
                    class.eq_ignore_ascii_case("self") || class.eq_ignore_ascii_case("static")
                }) =>
            {
                (call.call.as_ref(), &call.args)
            }
            _ => return None,
        };
    if !identifier_name(method).is_some_and(|method| method.eq_ignore_ascii_case("assertInstanceOf")) {
        return None;
    }
    let arguments = arguments.as_deref().unwrap_or_default();
    let (Some(Node::Argument(class)), Some(Node::Argument(value))) = (arguments.first(), arguments.get(1)) else {
        return None;
    };
    if [class, value]
        .iter()
        .any(|argument| argument.name.is_some() || argument.variadic_tkn.is_some())
    {
        return None;
    }
    let Some(Node::ExprClassConstFetch(fetch)) = &class.expr else {
        return None;
    };
    if !identifier_name(fetch.r#const.as_ref()).is_some_and(|constant| constant.eq_ignore_ascii_case("class")) {
        return None;
    }
    let Some(Node::ExprVariable(variable)) = &value.expr else {
        return None;
    };
    Some((
        identifier_name(variable.name.as_ref())?,
        class_name(fetch.class.as_ref()?)?,
    ))
}

/// Whether the statement writes the variable only through its items, `$name[...] = ...` and the like, never the
/// variable itself, nor unsets it, nor passes it to a call.
fn writes_only_items(statement: &Node<'_>, name: &str) -> bool {
    if write_count_in(statement, name) > 0 {
        return false;
    }
    let mut only_items = true;
    inspect(statement, &mut |node| {
        match node {
            Node::StmtUnset(_) => {
                inspect(node, &mut |inner| {
                    only_items &= variable_or_item_of(inner) != Some(name);
                    only_items
                });
            }
            Node::Argument(argument) => {
                only_items &= argument.expr.as_ref().and_then(variable_or_item_of) != Some(name);
            }
            _ => {}
        }
        only_items
    });
    only_items
}

/// The locals a statement may write: assigned, incremented, unset, bound as a
/// loop or catch variable, or passed to a call other than by value to a native
/// function. A variable-variable write marks every local the statement names.
fn written_variables(statement: &Node<'_>) -> HashSet<String> {
    let mut names = HashSet::new();
    inspect(statement, &mut |node| {
        if let Node::ExprVariable(variable) = node
            && let Some(name) = identifier_name(variable.name.as_ref())
        {
            names.insert(name.to_string());
        }
        true
    });
    let mut written: HashSet<String> = names
        .iter()
        .filter(|name| write_count_in(statement, name) > 0)
        .cloned()
        .collect();
    // a write to an item, `$items[$key] = ...`, changes the array PHPStan tracks
    inspect(statement, &mut |node| {
        let target = match node {
            Node::ExprAssign(assign) => assign.var.as_ref(),
            Node::ExprAssignCoalesce(assign) => assign.var.as_ref(),
            Node::ExprAssignConcat(assign) => assign.var.as_ref(),
            Node::ExprAssignPlus(assign) => assign.var.as_ref(),
            Node::ExprAssignMinus(assign) => assign.var.as_ref(),
            Node::ExprAssignMul(assign) => assign.var.as_ref(),
            Node::ExprAssignReference(assign) => assign.var.as_ref(),
            Node::ExprPreInc(node) => node.var.as_ref(),
            Node::ExprPostInc(node) => node.var.as_ref(),
            Node::ExprPreDec(node) => node.var.as_ref(),
            Node::ExprPostDec(node) => node.var.as_ref(),
            Node::StmtUnset(node) => {
                for var in node.vars.iter().flatten() {
                    if let Some(name) = dim_root(var) {
                        written.insert(name.to_string());
                    }
                }
                return true;
            }
            _ => return true,
        };
        if let Some(name) = target.and_then(dim_root) {
            written.insert(name.to_string());
        }
        true
    });
    inspect(statement, &mut |node| {
        let (arguments, native) = match node {
            Node::ExprFunctionCall(call) => (
                call.args.as_deref(),
                funccall::single_name_part(call.function.as_ref())
                    .and_then(|part| nativefunction::parameters(text(part.value))),
            ),
            Node::ExprMethodCall(call) => (call.args.as_deref(), None),
            Node::ExprNullsafeMethodCall(call) => (call.args.as_deref(), None),
            Node::ExprStaticCall(call) => (call.args.as_deref(), None),
            Node::ExprNew(new) => (new.args.as_deref(), None),
            _ => return true,
        };
        for (position, argument) in arguments.unwrap_or_default().iter().enumerate() {
            let Node::Argument(argument) = argument else {
                continue;
            };
            let Some(Node::ExprVariable(variable)) = &argument.expr else {
                continue;
            };
            let by_value = argument.name.is_none()
                && native.as_ref().is_some_and(|parameters| {
                    parameters
                        .get(position)
                        .or_else(|| parameters.last().filter(|parameter| parameter.variadic))
                        .is_some_and(|parameter| !parameter.by_reference)
                });
            if !by_value && let Some(name) = identifier_name(variable.name.as_ref()) {
                written.insert(name.to_string());
            }
        }
        true
    });
    written
}

/// The local an item write `$items[$key]...` lands in.
/// The name of a variable, or of the variable whose item the node reads.
fn variable_or_item_of<'a>(node: &Node<'a>) -> Option<&'a str> {
    match node {
        Node::ExprVariable(variable) => identifier_name(variable.name.as_ref()),
        _ => dim_root(node),
    }
}

fn dim_root<'a>(target: &Node<'a>) -> Option<&'a str> {
    let Node::ExprArrayDimFetch(fetch) = target else {
        return None;
    };
    match fetch.var.as_ref()? {
        Node::ExprVariable(variable) => identifier_name(variable.name.as_ref()),
        inner => dim_root(inner),
    }
}

/// The locals a body binds by reference anywhere, whose value any write
/// through the reference may change.
fn referenced_variables(statements: &[Node<'_>]) -> HashSet<String> {
    let mut names = HashSet::new();
    let mark = |target: Option<&Node<'_>>, names: &mut HashSet<String>| {
        if let Some(Node::ExprVariable(variable)) = target
            && let Some(name) = identifier_name(variable.name.as_ref())
        {
            names.insert(name.to_string());
        }
    };
    for statement in statements {
        inspect(statement, &mut |node| {
            match node {
                Node::ExprAssignReference(assign) => {
                    mark(assign.var.as_ref(), &mut names);
                    mark(assign.expr.as_ref(), &mut names);
                }
                Node::StmtForeach(foreach) if foreach.ampersand_tkn.is_some() => mark(foreach.var.as_ref(), &mut names),
                Node::ExprClosureUse(used) if used.ampersand_tkn.is_some() => mark(used.var.as_ref(), &mut names),
                Node::ExprArrayItem(item) if item.ampersand_tkn.is_some() => mark(item.val.as_ref(), &mut names),
                Node::StmtGlobal(global) => global.vars.iter().flatten().for_each(|var| mark(Some(var), &mut names)),
                Node::StmtStaticVar(var) => mark(var.var.as_ref(), &mut names),
                _ => {}
            }
            true
        });
    }
    names
}

/// The locals a statement may narrow for the code after it, or for a return
/// it nests: nullable ones it names, and ones an `instanceof` checks.
fn narrowable_variables(statement: &Node<'_>, resolver: &TypeResolver<'_>) -> Vec<String> {
    let mut names = Vec::new();
    inspect(statement, &mut |node| {
        match node {
            Node::ExprVariable(variable) => {
                if let Some(name) = identifier_name(variable.name.as_ref()) {
                    let nullable = resolver
                        .parameter_types
                        .get(name)
                        .or_else(|| resolver.object_parameters.get(name))
                        .is_some_and(|type_name| type_name.starts_with('?'));
                    if nullable {
                        names.push(name.to_string());
                    }
                }
            }
            Node::ExprInstanceOf(check) => {
                if let Some(Node::ExprVariable(variable)) = &check.expr
                    && let Some(name) = identifier_name(variable.name.as_ref())
                {
                    names.push(name.to_string());
                }
            }
            // a nested function's code narrows nothing outside it
            Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => {
                return false;
            }
            _ => {}
        }
        true
    });
    names
}

/// The types PHPStan never reads as an object, so an `(object)` cast of them gives stdClass.
const NOT_OBJECTS: [&str; 9] = [
    "int", "float", "string", "bool", "true", "false", "array", "null", "iterable",
];

/// Whether the syntax alone makes `(object)` of the expression a stdClass: a literal, an array or a cast to a
/// scalar or array.
pub(crate) fn cast_to_std_class(operand: &Node<'_>) -> bool {
    match operand {
        Node::ExprBrackets(node) => node.expr.as_ref().is_some_and(cast_to_std_class),
        Node::ExprCastObject(_) | Node::ExprNew(_) => false,
        _ => expression_type(operand).is_some(),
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
/// class name is a redundant union PHP rejects. `mixed` (8.0+), `never` (8.1+),
/// and `null`, `false` or `true` (8.2+) stand only on their own.
pub(crate) fn render(members: &Members, php: Php) -> Option<String> {
    if members.contains("mixed") || members.contains("never") || members.contains("void") {
        let [member] = members.iter().collect::<Vec<_>>()[..] else {
            return None;
        };
        return match member.as_str() {
            "mixed" if php.php80 => Some(member.clone()),
            "never" if php.php81 => Some(member.clone()),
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

    match names.len() {
        0 => return None,
        1 if !nullable => return names.pop(),
        1 if names[0] == "false" || names[0] == "true" => {}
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

/// Splits a declared return type, written with class names fully qualified,
/// into its members; none for an intersection, `void`, a class-relative name or
/// an empty source.
fn declared_members(source: &str) -> Option<Members> {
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
fn subject<'t, 'a>(call: &'t ExprFunctionCall<'a>, position: usize) -> Option<&'t Node<'a>> {
    let Some(Node::Argument(argument)) = call.args.as_deref().unwrap_or_default().get(position) else {
        return None;
    };
    if argument.name.is_some() || argument.variadic_tkn.is_some() || argument.placeholder_tkn.is_some() {
        return None;
    }
    argument.expr.as_ref()
}

/// A class type, `?` prefixed when nullable, as members.
fn nullable_members(type_name: &str) -> Members {
    match type_name.strip_prefix('?') {
        Some(class) => Members::from([class.to_string(), "null".to_string()]),
        None => Members::from([type_name.to_string()]),
    }
}

/// Types a call to a native function by the return type PHPStan knows for it.
pub(crate) fn function_call_type(expr: &Node<'_>) -> Option<Members> {
    if boolexpr::is_bool(expr) {
        return Some(Members::from(["bool".to_string()]));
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

/// The name of an arrow function's first parameter when it is untyped, by
/// value, not variadic and never written, else empty.
fn first_untyped_parameter(arrow_function: &ExprArrowFunction<'_>) -> String {
    let Some(Node::Parameter(parameter)) = arrow_function.params.as_deref().unwrap_or_default().first() else {
        return String::new();
    };
    if parameter.r#type.is_some() || parameter.ampersand_tkn.is_some() || parameter.variadic_tkn.is_some() {
        return String::new();
    }
    let Some(Node::ExprVariable(variable)) = &parameter.var else {
        return String::new();
    };
    let Some(name) = identifier_name(variable.name.as_ref()) else {
        return String::new();
    };
    if arrow_function.expr.as_ref().is_some_and(|expr| is_written(expr, name)) {
        return String::new();
    }
    name.to_string()
}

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
/// assigned `new` of a named class once, in an earlier statement of the body.
#[derive(Default, Clone)]
pub(crate) struct Captured {
    pub(crate) scalars: HashMap<String, String>,
    pub(crate) objects: HashMap<String, String>,
}

/// The variables each arrow function and closure, by address, declared directly
/// in a function, method or closure body captures; nested ones are left out. A
/// closure captures only the variables it binds by value with `use`.
pub(crate) fn captured_variables(root: &Node<'_>) -> HashMap<usize, Captured> {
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
        let mut assigned_at = HashMap::new();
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
            if let Some((name, class)) = assigned_value(statement)
                && !params.iter().any(|parameter| {
                    matches!(parameter, Node::Parameter(parameter)
                    if matches!(&parameter.var, Some(Node::ExprVariable(variable))
                        if identifier_name(variable.name.as_ref()) == Some(name)))
                })
                && statements
                    .iter()
                    .map(|statement| write_count_in(statement, name))
                    .sum::<usize>()
                    == 1
            {
                assigned_at.insert(name.to_string(), (index, class));
            }
        }
        for (index, statement) in statements.iter().enumerate() {
            let own = || {
                let mut own = variables.clone();
                for (name, (assigned, value)) in &assigned_at {
                    if *assigned < index {
                        match value {
                            Assigned::Object(class) => own.objects.insert(name.clone(), class.clone()),
                            Assigned::Scalar(type_name) => own.scalars.insert(name.clone(), type_name.clone()),
                        };
                    }
                }
                own
            };
            inspect(statement, &mut |child| match child {
                Node::StmtFunction(_) | Node::StmtClass(_) => false,
                Node::ExprClosure(closure) => {
                    let used = by_value_uses(closure);
                    let mut own = own();
                    own.scalars.retain(|name, _| used.contains(name.as_str()));
                    own.objects.retain(|name, _| used.contains(name.as_str()));
                    captured.insert(std::ptr::from_ref::<ExprClosure<'_>>(closure) as usize, own);
                    false
                }
                Node::ExprArrowFunction(arrow_function) => {
                    captured.insert(
                        std::ptr::from_ref::<ExprArrowFunction<'_>>(arrow_function) as usize,
                        own(),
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

/// The value a captured local holds: an object of a class, fully qualified, or
/// `object` for an anonymous class, or a scalar or array.
enum Assigned {
    Object(String),
    Scalar(String),
}

/// The variable and the value of a `$name = new Foo(...);` statement, of an
/// anonymous class, or of a string, number or array literal.
fn assigned_value<'a>(statement: &Node<'a>) -> Option<(&'a str, Assigned)> {
    let Node::StmtExpression(statement) = statement else {
        return None;
    };
    let Some(Node::ExprAssign(assign)) = &statement.expr else {
        return None;
    };
    let Some(Node::ExprVariable(variable)) = &assign.var else {
        return None;
    };
    let value = match assign.expr.as_ref()? {
        Node::ExprNew(new) => match new.class.as_ref()? {
            // PHPStan reads a variable holding an anonymous class as an object
            Node::StmtClass(_) => Assigned::Object("object".to_string()),
            class => Assigned::Object(class_name(class)?),
        },
        literal @ (Node::ScalarString(_) | Node::ScalarLnumber(_) | Node::ScalarDnumber(_) | Node::ExprArray(_)) => {
            Assigned::Scalar(expression_type(literal)?.to_string())
        }
        _ => return None,
    };
    Some((identifier_name(variable.name.as_ref())?, value))
}

/// The variables, named with their `$`, a closure binds by value with `use`.
fn by_value_uses<'c>(closure: &'c ExprClosure<'_>) -> HashSet<&'c str> {
    let mut names = HashSet::new();
    for node in closure.uses.iter().flatten() {
        if let Node::ExprClosureUse(used) = node
            && used.ampersand_tkn.is_none()
            && let Some(Node::ExprVariable(variable)) = &used.var
            && let Some(name) = identifier_name(variable.name.as_ref())
        {
            names.insert(name);
        }
    }
    names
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

/// Each arrow function, by address, passed to `array_map(fn, $items)`, with the
/// array shape its first parameter receives: the items of an `$items` parameter
/// documented as an array of one shape. Only the scalar-valued, required keys
/// of the shape are kept.
fn callback_shapes(root: &Node<'_>) -> HashMap<usize, HashMap<String, String>> {
    let mut shapes = HashMap::new();
    inspect(root, &mut |node| {
        let (params, body, comment) = match node {
            Node::StmtClassMethod(function) => (
                function.params.as_deref(),
                function.stmt.as_ref().map(std::slice::from_ref),
                docblock::doc_comment(docblock::method_leading_token(function)),
            ),
            Node::StmtFunction(function) => (
                function.params.as_deref(),
                Some(function.stmts.as_deref().unwrap_or_default()),
                docblock::doc_comment(docblock::function_leading_token(function)),
            ),
            _ => return true,
        };
        let (Some(body), Some((_, comment))) = (body, comment) else {
            return true;
        };
        if comment.is_empty() {
            return true;
        }
        let params = params.unwrap_or_default();
        for statement in body {
            inspect(statement, &mut |child| match child {
                Node::ExprClosure(_) | Node::StmtFunction(_) | Node::StmtClass(_) => false,
                Node::ExprFunctionCall(_) => {
                    if let Some((callback, shape)) = array_map_shape(child, params, body, comment) {
                        shapes.insert(callback, shape);
                    }
                    true
                }
                _ => true,
            });
        }
        true
    });
    shapes
}

/// Reads `array_map(fn ($item) => ..., $items)` over a parameter the function
/// never writes.
fn array_map_shape(
    call: &Node<'_>,
    params: &[Node<'_>],
    body: &[Node<'_>],
    comment: &str,
) -> Option<(usize, HashMap<String, String>)> {
    let call = funccall::named(call, "array_map", 2)?;
    let argument_expr = |index: usize| match call.args.as_deref()?.get(index)? {
        Node::Argument(argument) => argument.expr.as_ref(),
        _ => None,
    };
    let Some(Node::ExprArrowFunction(callback)) = argument_expr(0) else {
        return None;
    };
    let Some(Node::ExprVariable(items)) = argument_expr(1) else {
        return None;
    };
    let name = identifier_name(items.name.as_ref())?;
    if !is_plain_parameter(params, name) || body.iter().any(|statement| is_written(statement, name)) {
        return None;
    }
    let shape = item_shape(param_tag_type(comment, name)?)?;
    Some((std::ptr::from_ref::<ExprArrowFunction<'_>>(callback) as usize, shape))
}

/// Whether a parameter of that name exists, by value, not variadic, and
/// native-typed `array` or untyped.
fn is_plain_parameter(params: &[Node<'_>], name: &str) -> bool {
    for parameter in params {
        let Node::Parameter(parameter) = parameter else {
            continue;
        };
        let Some(Node::ExprVariable(variable)) = &parameter.var else {
            continue;
        };
        if identifier_name(variable.name.as_ref()) != Some(name) {
            continue;
        }
        if parameter.ampersand_tkn.is_some() || parameter.variadic_tkn.is_some() {
            return false;
        }
        let Some(type_node) = &parameter.r#type else {
            return true;
        };
        return identifier_name(Some(type_node)).is_some_and(|type_name| type_name.eq_ignore_ascii_case("array"));
    }
    false
}

/// The whole type of the `@param` tag naming the variable, spaces inside a
/// generic or shape included.
fn param_tag_type<'c>(comment: &'c str, name: &str) -> Option<&'c str> {
    for line in comment.split('\n') {
        let Some((_, rest)) = line.split_once("@param ") else {
            continue;
        };
        let Some((type_text, after)) = rest.split_once(name) else {
            continue;
        };
        if !after.is_empty() && !after.starts_with(' ') {
            continue;
        }
        return Some(type_text.trim());
    }
    None
}

/// Reads the shape of the items of `array<K, array{...}>`, `array<array{...}>`,
/// `list<array{...}>` or `array{...}[]`.
fn item_shape(type_text: &str) -> Option<HashMap<String, String>> {
    let inner = if type_text.ends_with("}[]") && type_text.starts_with("array{") {
        type_text.strip_suffix("[]")?
    } else if type_text.starts_with("array<") || type_text.starts_with("list<") {
        let open = type_text.find('<')?;
        let arguments = type_text[open + 1..].strip_suffix('>')?;
        let parts = split_top_level(arguments, ',');
        if parts.is_empty() || parts.len() > 2 || (parts.len() == 2 && type_text.starts_with("list<")) {
            return None;
        }
        parts[parts.len() - 1].trim()
    } else {
        return None;
    };

    let body = inner.strip_prefix("array{")?.strip_suffix('}')?;
    let mut shape = HashMap::new();
    for entry in split_top_level(body, ',') {
        let Some((key, value)) = entry.split_once(':') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() || key.ends_with('?') || key.contains(['{', '}', '<', '>', '|', '\'', '"']) {
            continue;
        }
        let value = value.trim();
        if SHAPE_SCALARS.contains(&value) {
            shape.insert(key.to_string(), value.to_string());
        }
    }
    (!shape.is_empty()).then_some(shape)
}

/// Splits text on a separator outside any `<>`, `{}` or `()`.
fn split_top_level(text: &str, separator: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut depth, mut start) = (0, 0);
    for (index, character) in text.char_indices() {
        match character {
            '<' | '{' | '(' => depth += 1,
            '>' | '}' | ')' => depth -= 1,
            _ if character == separator && depth == 0 => {
                parts.push(&text[start..index]);
                start = index + character.len_utf8();
            }
            _ => {}
        }
    }
    if !text[start..].trim().is_empty() {
        parts.push(&text[start..]);
    }
    parts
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
            // static method
            ("fn () => Item::count()", "fn (): int => Item::count()"),
            ("fn () => Item::create()", "fn (): \\App\\Item => Item::create()"),
            // native mixed
            (
                "fn (Item $item) => $item->anything()",
                "fn (Item $item): mixed => $item->anything()",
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
                "fn (Item $item) => $item->name(...)",
            ),
            // nullable parameter
            ("fn (?Item $item) => $item->name()", "fn (?Item $item) => $item->name()"),
            // written parameter
            (
                "fn (Item $item) => ($item = new Item())->name()",
                "fn (Item $item) => ($item = new Item())->name()",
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
                "fn ($value) => json_decode($value)",
                "fn ($value): mixed => json_decode($value)",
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
                "fn (array $columns, $more) => $columns + $more",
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
            (
                "fn ($json) => json_decode($json)",
                "fn ($json): mixed => json_decode($json)",
            ),
            (
                "fn (array $parts) => str_replace('/', '%2f', $parts)",
                "fn (array $parts) => str_replace('/', '%2f', $parts)",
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
            // a local assigned a new object in an earlier statement
            (
                "$cte = new Item();\n$f = fn($query) => $cte;",
                "$cte = new Item();\n$f = fn($query): \\App\\Item => $cte;",
            ),
            // a local assigned a literal, or an anonymous class PHPStan reads as an object
            (
                "$uuid = 'custom-uuid';\n$f = fn() => $uuid;",
                "$uuid = 'custom-uuid';\n$f = fn(): string => $uuid;",
            ),
            (
                "$loader = new class {};\n$f = fn($domain) => new $loader($domain);",
                "$loader = new class {};\n$f = fn($domain): object => new $loader($domain);",
            ),
            // assigned in the same statement
            (
                "$f = [$cte = new Item(), fn() => $cte];",
                "$f = [$cte = new Item(), fn() => $cte];",
            ),
            // assigned later
            (
                "$f = fn() => $cte;\n$cte = new Item();",
                "$f = fn() => $cte;\n$cte = new Item();",
            ),
            // assigned again later, which the captured value does not see
            (
                "$cte = new Item();\n$f = fn() => $cte;\n$cte = null;",
                "$cte = new Item();\n$f = fn(): \\App\\Item => $cte;\n$cte = null;",
            ),
            // narrowed by assert() before
            (
                "$cte = $item;\nassert($cte instanceof Item);\n$f = fn() => $cte;",
                "$cte = $item;\nassert($cte instanceof Item);\n$f = fn(): \\App\\Item => $cte;",
            ),
            // a nullable local checked in the same statement
            (
                "$f = $item !== null ? fn() => $item : null;",
                "$f = $item !== null ? fn() => $item : null;",
            ),
            // a written parameter
            ("$count++;\n$f = fn() => $count;", "$count++;\n$f = fn() => $count;"),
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
            ("fn ($value) => -$value", "fn ($value) => -$value"),
            // arithmetic
            ("fn (int $n) => $n * 2", "fn (int $n): int => $n * 2"),
            ("fn (int $n) => $n - 1.5", "fn (int $n): float => $n - 1.5"),
            (
                "fn (int $n, float $m) => $n + $m",
                "fn (int $n, float $m): float => $n + $m",
            ),
            ("fn ($v) => $v * 2", "fn ($v): int|float => $v * 2"),
            ("fn ($v) => $v - 1", "fn ($v): int|float => $v - 1"),
            ("fn ($v) => $v + 1", "fn ($v) => $v + 1"),
            ("fn ($v, $w) => $v * $w", "fn ($v, $w) => $v * $w"),
            ("fn (string $v) => $v * 2", "fn (string $v) => $v * 2"),
            ("fn (int $n) => $n / 2", "fn (int $n) => $n / 2"),
            // boolean constant
            ("fn () => TRUE", "fn (): bool => TRUE"),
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
            // an object cast of what is not an object gives stdClass, as PHPStan types it
            (
                "fn (array $value) => (object) $value",
                "fn (array $value): \\stdClass => (object) $value",
            ),
            (
                "fn () => (object) ['a' => 1]",
                "fn (): \\stdClass => (object) ['a' => 1]",
            ),
            // the cast of a mixed or an object value may give another object
            ("fn ($value) => (object) $value", "fn ($value) => (object) $value"),
            (
                "fn (\\DateTime $value) => (object) $value",
                "fn (\\DateTime $value) => (object) $value",
            ),
            // new of a plain class
            (
                "static fn ($id) => new Item($id)",
                "static fn ($id): Item => new Item($id)",
            ),
            // integer literal overflowing to float
            ("fn () => 9223372036854775808", "fn (): float => 9223372036854775808"),
            // hex literal overflowing to float
            ("fn () => 0xFFFFFFFFFFFFFFFFF", "fn (): float => 0xFFFFFFFFFFFFFFFFF"),
            // leaves arithmetic
            ("fn ($value) => $value + 1", "fn ($value) => $value + 1"),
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
                "fn ($value) => $value ? true : ($value ? [] : 0)",
                "fn ($value): bool|array|int => $value ? true : ($value ? [] : 0)",
            ),
            // ternary union with null last
            (
                "fn ($value) => $value ? 'one' : ($value ? 1 : null)",
                "fn ($value): string|int|null => $value ? 'one' : ($value ? 1 : null)",
            ),
            // anonymous class
            ("fn () => new class {}", "fn (): object => new class {}"),
            // an anonymous class of one parent is that parent, of more `object`
            (
                "fn () => new class implements \\Countable { public function count(): int { return 0; } }",
                "fn (): \\Countable => new class implements \\Countable { public function count(): int { return 0; } }",
            ),
            (
                "fn () => new class extends Item {}",
                "fn (): \\Item => new class extends Item {}",
            ),
            (
                "fn () => new class extends Item implements \\Countable { public function count(): int { return 0; } }",
                "fn () => new class extends Item implements \\Countable { public function count(): int { return 0; } }",
            ),
            (
                "fn ($value) => $value ? new class extends Item {} : true",
                "fn ($value): object|bool => $value ? new class extends Item {} : true",
            ),
            // a property a native class declares
            (
                "fn (\\ReflectionMethod $method) => $method->name",
                "fn (\\ReflectionMethod $method): string => $method->name",
            ),
            // ternary branches in their order
            (
                "fn ($value) => $value ? new class {} : true",
                "fn ($value): object|bool => $value ? new class {} : true",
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
            // leaves a ternary with an unknown branch
            (
                "fn ($value) => $value ? 1 : $value",
                "fn ($value) => $value ? 1 : $value",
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
                "fn (int $value) => $value++ ? 0 : $value",
            ),
            // leaves a by-reference parameter
            ("fn (int &$value) => $value", "fn (int &$value) => $value"),
            // leaves a variadic parameter
            ("fn (int ...$values) => $values", "fn (int ...$values) => $values"),
            // leaves an implicitly nullable parameter
            ("fn (int $value = null) => $value", "fn (int $value = null) => $value"),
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
            // leaves a by-reference arrow function
            ("fn &() => []", "fn &() => []"),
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
            // types a shape key fetch
            (
                "array<int, array{bar: int}>",
                "fn ($value) => $value['bar']",
                "fn ($value): int => $value['bar']",
            ),
            // types a key of a list of shapes
            (
                "list<array{bar: string}>",
                "fn ($value) => $value['bar']",
                "fn ($value): string => $value['bar']",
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
}
