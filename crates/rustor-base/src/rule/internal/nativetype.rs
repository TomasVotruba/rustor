//! Resolves the native type of an expression when its syntax alone proves it:
//! a literal, a cast, a comparison, a call to a native function with a fixed
//! return type, arithmetic over such operands, a concatenation, a `new`, a
//! typed parameter (a class type counts as an object), or a local first
//! assigned by a top-level statement that every write keeps at its type. A
//! local reassigned to another type keeps the type of its last assignment
//! statement until the next write, in the body or in a block inside it.
//!
//! A variable counts only when nothing can retype it behind the parser's back:
//! no by-reference passing, list or foreach target, unset, global/static,
//! variable-variable, compact/extract, eval or include.

use std::cell::OnceCell;
use std::collections::HashMap;
use std::ops::Deref;
use std::rc::Rc;

use php_parser::ast::{ExprClassConstFetch, ExprFunctionCall, ExprVariable, Node, Parameter, StmtClass};
use php_parser::visitor::nsresolver::resolved_name;

use super::boolexpr;
use super::callarg;
use super::funccall;
use super::methodreturn;
use super::nativeclass;
use super::nativefunction;
use super::nodeutil::{identifier_name, text};
use super::nodewalk::inspect;
use super::phpstring;
use crate::rector::FileContext;

mod narrowing;
mod scope;

pub use narrowing::Narrowings;

/// A native type the resolver can prove.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Unknown,
    Bool,
    Int,
    Float,
    Array,
    String,
    Object,
}

impl Options {
    /// What PHPStan reads for Rector's strict return rules: the PHP 8
    /// signatures of native functions, typed properties, `self::NAME`
    /// constants and locals written in branches.
    pub const STRICT_RETURNS: Options = Options {
        native_functions: true,
        before_php80: false,
        typed_properties: true,
        full_types: false,
        class_constants: true,
        merged_writes: true,
    };
}

impl Kind {
    /// Whether the kind is int or float.
    pub fn is_number(self) -> bool {
        self == Kind::Int || self == Kind::Float
    }
}

/// What a resolver reads beyond the syntax, for the rules that mirror the
/// native types PHPStan gives Rector.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Options {
    /// Types the calls of native functions by their PHP 8.0+ return types,
    /// also the call of a local every write assigns a native function name.
    pub native_functions: bool,
    /// With [`Options::native_functions`], leaves untyped the calls of native functions whose return type
    /// PHP 8.0 changed, e.g. `substr()` that returned false before.
    pub before_php80: bool,
    /// Types a `$this->name` read in a method by the native type the class
    /// declares for the property.
    pub typed_properties: bool,
    /// Types what PHPStan gives beyond the native types, with the docblocks
    /// read: `max()` and `min()` of values of one kind, or of an array a native
    /// function maps.
    pub full_types: bool,
    /// Types a `self::NAME` read in a method by the scalar literal the class
    /// assigns that constant.
    pub class_constants: bool,
    /// Types a local read after its first write when every write, in any
    /// branch, assigns it one kind.
    pub merged_writes: bool,
}

/// Native functions, lowercased, that always return int.
const INT_FUNCTIONS: &[&str] = &["count", "sizeof", "strlen", "intval", "ord"];

/// Native functions, lowercased, that take every argument by value, so passing
/// a variable to one cannot retype it.
const BY_VALUE_FUNCTIONS: &[&str] = &[
    "count",
    "sizeof",
    "strlen",
    "intval",
    "ord",
    "abs",
    "max",
    "min",
    "round",
    "floor",
    "ceil",
    "sprintf",
    "printf",
    "var_dump",
    "implode",
    "explode",
    "in_array",
    "array_key_exists",
    "array_keys",
    "array_values",
    "array_merge",
    "json_encode",
    "number_format",
    "str_repeat",
    "is_array",
    "is_bool",
    "is_int",
    "is_float",
    "is_string",
    "is_numeric",
    "is_null",
    "is_object",
    "is_scalar",
    "setcookie",
    "setrawcookie",
    "method_exists",
    "property_exists",
    "filter_var",
    "json_decode",
    "array_filter",
    "mb_strrpos",
];

/// Answers the kind of expressions inside one tree. Nodes are matched by
/// identity, so the tree must not change while the resolver is in use.
#[derive(Default)]
pub struct Resolver<'t, 'a> {
    options: Options,
    facts: Rc<Facts>,
    /// The values of the locals, built again from the tree for facts read from the cache
    values: OnceCell<Values<'t, 'a>>,
    rebuild: Option<(&'t Node<'a>, ByValue)>,
    /// What the checks before a read prove about the local
    narrowed: Rc<narrowing::Narrowings>,
}

/// What a resolver proves about a tree, by node address, so the rules share it until one changes the tree.
#[derive(Clone, Default)]
pub struct Facts {
    scopes: Vec<Scope>,
    /// The scope index of each variable inside an analysed body
    variable_scopes: HashMap<usize, usize>,
    method_calls: HashMap<usize, Kind>,
    /// The `$this->name` reads of a natively typed property, by address
    property_fetches: HashMap<usize, Kind>,
    /// The `self::NAME` reads of a constant the class assigns a scalar literal, by address
    constant_fetches: HashMap<usize, Kind>,
    /// The `$this->name()` calls declaring `?T`
    nullable_method_calls: HashMap<usize, Kind>,
    /// The kind of a read that follows an assignment statement
    flow_kinds: HashMap<usize, Kind>,
}

/// The values of the locals, borrowed from the tree.
#[derive(Default)]
struct Values<'t, 'a> {
    /// The seed value of each local written only by its seed, by scope index
    seeds: HashMap<usize, HashMap<String, &'t Node<'a>>>,
    /// The value of a read that follows an assignment statement
    flow: HashMap<usize, &'t Node<'a>>,
}

/// Which method and static calls a cached resolver reads a variable passed to as not written by the call.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ByValue {
    #[default]
    None,
    All,
}

/// What the facts of a tree are cached by: the root address, the options and the calls read by value.
pub type FactsKey = (usize, Options, ByValue);

/// A [`Resolver`] built on first use, for a rule that may find nothing to ask about.
pub struct LazyResolver<'t, 'a> {
    root: &'t Node<'a>,
    context: Option<&'t FileContext<'a>>,
    resolver: OnceCell<Resolver<'t, 'a>>,
}

impl<'t, 'a> LazyResolver<'t, 'a> {
    pub fn new(root: &'t Node<'a>) -> Self {
        LazyResolver {
            root,
            context: None,
            resolver: OnceCell::new(),
        }
    }

    /// Like [`LazyResolver::new`], sharing the facts through [`Resolver::cached`].
    pub fn cached(root: &'t Node<'a>, context: &'t FileContext<'a>) -> Self {
        LazyResolver {
            context: Some(context),
            ..LazyResolver::new(root)
        }
    }
}

impl<'t, 'a> Deref for LazyResolver<'t, 'a> {
    type Target = Resolver<'t, 'a>;

    fn deref(&self) -> &Self::Target {
        self.resolver.get_or_init(|| match self.context {
            Some(context) => Resolver::cached(self.root, context),
            None => Resolver::new(self.root),
        })
    }
}

#[derive(Clone, Default)]
struct Scope {
    kinds: HashMap<String, Kind>,
    /// Per local, the offset its seed assignment ends at
    defined_from: HashMap<String, i32>,
    /// The variables that are either null or of a kind: a nullable parameter
    /// never written, or a local written only by its seed
    nullable: HashMap<String, Kind>,
    /// The lowercased native function names of each local every write
    /// assigns a plain function name
    callees: HashMap<String, std::vec::Vec<String>>,
    /// The kind of each local every write assigns that kind, with the offset of its first write
    merged: HashMap<String, (Kind, i32)>,
}

impl<'t, 'a> Resolver<'t, 'a> {
    /// Analyses every function, method, closure and arrow function of the tree.
    pub fn new(root: &'t Node<'a>) -> Self {
        Self::build(root, None, Options::default())
    }

    /// Like [`Resolver::new`], reading a variable passed to a method or static
    /// call that by_value_call approves as not written by that call. The call
    /// node is handed over as it sits in the tree.
    pub fn with_by_value_calls(root: &'t Node<'a>, by_value_call: &dyn Fn(&Node<'a>) -> bool) -> Self {
        Self::build(root, Some(by_value_call), Options::default())
    }

    /// Like [`Resolver::with_by_value_calls`], reading what the options allow.
    pub fn with_options(root: &'t Node<'a>, by_value_call: &dyn Fn(&Node<'a>) -> bool, options: Options) -> Self {
        Self::build(root, Some(by_value_call), options)
    }

    /// Like [`Resolver::new`], with the facts the rules share until one changes the tree. Ask before the rule's
    /// own changes, with the root of the file.
    pub fn cached(root: &'t Node<'a>, context: &FileContext<'a>) -> Self {
        Self::cached_with(root, context, ByValue::None, Options::default())
    }

    /// Like [`Resolver::cached`], reading what by_value and the options allow.
    pub fn cached_with(root: &'t Node<'a>, context: &FileContext<'a>, by_value: ByValue, options: Options) -> Self {
        let key = (std::ptr::from_ref(root).addr(), options, by_value);
        let mut values = None;
        let facts = context.native_facts(key, || {
            let resolver = Self::build_by(root, by_value, options);
            values = Some(resolver.values);
            resolver.facts
        });
        Resolver {
            options,
            facts,
            values: values.unwrap_or_default(),
            rebuild: Some((root, by_value)),
            narrowed: Rc::default(),
        }
    }

    /// Also types a local read where the `is_*()` checks and `null` comparisons before it narrow it to one
    /// type, as PHPStan does.
    pub fn with_narrowing(mut self, root: &Node<'_>) -> Self {
        self.narrowed = Rc::new(narrowing::narrowings(root));
        self
    }

    /// Like [`Resolver::with_narrowing`], with the narrowings the rules share until one changes the tree.
    pub fn with_cached_narrowing(mut self, root: &Node<'_>, context: &FileContext<'_>) -> Self {
        self.narrowed = context.native_narrowings(std::ptr::from_ref(root).addr(), || narrowing::narrowings(root));
        self
    }

    /// Whether an `if` condition proves the read of an `int` parameter truthy, which PHPStan types
    /// `int<min, -1>|int<1, max>`, no longer a plain `int`. Needs [`Resolver::with_narrowing`].
    pub fn is_truthy_int(&self, expr: &Node<'_>) -> bool {
        matches!(expr, Node::ExprVariable(variable) if self.narrowed.truthy_ints.contains(&address(&**variable)))
    }

    fn build_by(root: &'t Node<'a>, by_value: ByValue, options: Options) -> Self {
        let all = |_: &Node<'a>| true;
        let approve: Option<&dyn Fn(&Node<'a>) -> bool> = match by_value {
            ByValue::None => None,
            ByValue::All => Some(&all),
        };
        Self::build(root, approve, options)
    }

    fn build(root: &'t Node<'a>, by_value_call: Option<&dyn Fn(&Node<'a>) -> bool>, options: Options) -> Self {
        let mut resolver = Resolver {
            options,
            values: OnceCell::from(Values::default()),
            ..Resolver::default()
        };
        inspect(root, &mut |node| {
            match node {
                Node::StmtClass(class) => resolver.analyse_class(class),
                Node::StmtFunction(function) => {
                    resolver.analyse(slice(&function.params), slice(&function.stmts), by_value_call)
                }
                Node::StmtClassMethod(method) => {
                    if let Some(Node::StmtStmtList(body)) = &method.stmt {
                        resolver.analyse(slice(&method.params), slice(&body.stmts), by_value_call);
                    }
                }
                Node::ExprClosure(closure) => {
                    resolver.analyse(slice(&closure.params), slice(&closure.stmts), by_value_call)
                }
                Node::ExprArrowFunction(function) => {
                    let body = function.expr.as_slice();
                    resolver.analyse(slice(&function.params), body, by_value_call);
                }
                _ => {}
            }
            true
        });
        resolver
    }

    /// The native type an expression provably has, or [`Kind::Unknown`].
    pub fn kind(&self, expr: &Node<'_>) -> Kind {
        match expr {
            Node::ExprBrackets(brackets) => return self.kind_of(brackets.expr.as_ref()),
            Node::ScalarLnumber(number) => {
                return if parses_as_int(text(number.value)) {
                    Kind::Int
                } else {
                    Kind::Unknown
                };
            }
            Node::ScalarDnumber(_) | Node::ExprCastDouble(_) => return Kind::Float,
            Node::ExprCastInt(_) => return Kind::Int,
            Node::ExprCastArray(_) | Node::ExprArray(_) => return Kind::Array,
            Node::ScalarString(_)
            | Node::ScalarEncapsed(_)
            | Node::ScalarHeredoc(_)
            | Node::ExprCastString(_)
            | Node::ExprBinaryConcat(_) => return Kind::String,
            Node::ExprNew(_) | Node::ExprClone(_) | Node::ExprCastObject(_) => return Kind::Object,
            Node::ExprVariable(variable) => {
                let variable: &ExprVariable<'_> = variable;
                if let Some(&kind) = self.facts.flow_kinds.get(&address(variable)) {
                    return kind;
                }
                let narrowed = self.narrowed.kinds.get(&address(variable)).copied().unwrap_or_default();
                let Some(&index) = self.facts.variable_scopes.get(&address(variable)) else {
                    return narrowed;
                };
                let scope = &self.facts.scopes[index];
                let name = variable_name(variable);
                if read_before_seed(scope, name, variable) {
                    return narrowed;
                }
                if let Some(&(kind, from)) = scope.merged.get(name)
                    && variable.position.is_some_and(|position| position.start_pos > from)
                {
                    return kind;
                }
                return scope.kinds.get(name).copied().unwrap_or(narrowed);
            }
            Node::ExprUnaryMinus(minus) => return number_only(self.kind_of(minus.expr.as_ref())),
            Node::ExprUnaryPlus(plus) => return number_only(self.kind_of(plus.expr.as_ref())),
            Node::ExprBinaryPlus(binary) => {
                return arithmetic(self.kind_of(binary.left.as_ref()), self.kind_of(binary.right.as_ref()));
            }
            Node::ExprBinaryMinus(binary) => {
                return arithmetic(self.kind_of(binary.left.as_ref()), self.kind_of(binary.right.as_ref()));
            }
            Node::ExprBinaryMul(binary) => {
                return arithmetic(self.kind_of(binary.left.as_ref()), self.kind_of(binary.right.as_ref()));
            }
            Node::ExprBinaryDiv(binary) => {
                let right = binary.right.as_ref();
                return division(self.kind_of(binary.left.as_ref()), self.kind_of(right), right);
            }
            Node::ExprBinaryMod(binary) => {
                let numbers =
                    self.kind_of(binary.left.as_ref()).is_number() && self.kind_of(binary.right.as_ref()).is_number();
                return if numbers { Kind::Int } else { Kind::Unknown };
            }
            Node::ExprBinaryShiftLeft(binary) => {
                return shift(self.kind_of(binary.left.as_ref()), self.kind_of(binary.right.as_ref()));
            }
            Node::ExprBinaryShiftRight(binary) => {
                return shift(self.kind_of(binary.left.as_ref()), self.kind_of(binary.right.as_ref()));
            }
            Node::ExprTernary(ternary) => {
                // either branch is the value; a short ternary hands back its condition
                let if_true = ternary.if_true.as_ref().or(ternary.cond.as_ref());
                let kind = self.kind_of(if_true);
                if kind != Kind::Unknown && kind == self.kind_of(ternary.if_false.as_ref()) {
                    return kind;
                }
            }
            Node::ExprMethodCall(call) => {
                if let Some(&kind) = self.facts.method_calls.get(&address(&**call)) {
                    return kind;
                }
            }
            Node::ExprPropertyFetch(fetch) => {
                if let Some(&kind) = self.facts.property_fetches.get(&address(&**fetch)) {
                    return kind;
                }
            }
            Node::ExprFunctionCall(call) if is_function_call(call, INT_FUNCTIONS) => return Kind::Int,
            // `$object::class` is left to the flow pass, which knows the object
            Node::ExprClassConstFetch(fetch)
                if identifier_name(fetch.r#const.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("class"))
                    && matches!(
                        fetch.class,
                        Some(Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_) | Node::Identifier(_))
                    ) =>
            {
                return Kind::String;
            }
            Node::ExprClassConstFetch(fetch) => {
                if let Some(&kind) = self.facts.constant_fetches.get(&address(&**fetch)) {
                    return kind;
                }
                let kind = native_constant_kind(fetch);
                if kind != Kind::Unknown {
                    return kind;
                }
            }
            Node::ExprFunctionCall(call)
                if self.options.native_functions
                    && !(self.options.before_php80 && nativefunction::call_return_changed_in_php80(expr)) =>
            {
                if let Some(type_name) = nativefunction::return_type(expr) {
                    return named_kind(type_name);
                }
                let mut kind = self.callee_kind(call);
                if kind == Kind::Unknown && self.options.full_types {
                    kind = self.min_max_kind(call);
                }
                if kind != Kind::Unknown {
                    return kind;
                }
            }
            _ => {}
        }
        if boolexpr::is_bool(expr) {
            Kind::Bool
        } else {
            Kind::Unknown
        }
    }

    /// The kind a variable holds whenever it is not null, for a parameter
    /// declared nullable and never written, or a local written only by a seed
    /// calling a `$this` method that declares a nullable return; else Unknown.
    pub fn nullable_kind(&self, expr: &Node<'_>) -> Kind {
        self.read_scope(expr)
            .and_then(|(_, scope, name)| scope.nullable.get(name).copied())
            .unwrap_or_default()
    }

    /// Like [`Resolver::value`], also reading a local whose last write before
    /// this read is an assignment statement of the same statement list.
    pub fn last_value(&self, mut expr: &Node<'_>) -> Option<&'t Node<'a>> {
        while let Node::ExprBrackets(brackets) = expr {
            expr = brackets.expr.as_ref()?;
        }
        if let Node::ExprVariable(variable) = expr
            && let Some(&value) = self.values().flow.get(&address(&**variable))
        {
            return Some(value);
        }
        self.value(expr)
    }

    /// The value a local holds when the only write to it is its seed, a
    /// top-level assignment that ran before this read.
    pub fn value(&self, expr: &Node<'_>) -> Option<&'t Node<'a>> {
        self.read_scope(expr)
            .and_then(|(index, _, name)| self.values().seeds.get(&index)?.get(name).copied())
    }

    /// The kind a call of a local returns when every write assigns it the name
    /// of a native function returning that kind.
    fn callee_kind(&self, call: &ExprFunctionCall<'_>) -> Kind {
        let arguments = slice(&call.args);
        let closure = arguments.iter().any(|argument| {
            matches!(argument, Node::Argument(argument)
                if argument.placeholder_tkn.is_some() || (argument.variadic_tkn.is_some() && argument.expr.is_none()))
        });
        let Some(function @ Node::ExprVariable(_)) = call.function.as_ref() else {
            return Kind::Unknown;
        };
        if closure {
            return Kind::Unknown;
        }
        let Some(names) = self
            .read_scope(function)
            .and_then(|(_, scope, name)| scope.callees.get(name))
        else {
            return Kind::Unknown;
        };
        let mut kinds = names.iter().map(|name| {
            if self.options.before_php80 && nativefunction::return_changed_in_php80(name) {
                return Kind::Unknown;
            }
            nativefunction::named_return_type(name).map_or(Kind::Unknown, named_kind)
        });
        let first = kinds.next().unwrap_or_default();
        if kinds.all(|kind| kind == first) {
            first
        } else {
            Kind::Unknown
        }
    }

    /// The kind `max()` or `min()` returns, as PHPStan types it: the kind all
    /// its arguments share, or the item kind of the one array it gets. PHP 8
    /// throws on an empty array rather than returning false.
    fn min_max_kind(&self, call: &ExprFunctionCall<'_>) -> Kind {
        if !is_function_call(call, &["max", "min"]) {
            return Kind::Unknown;
        }
        let Some(arguments) = callarg::positional_arguments(slice(&call.args)) else {
            return Kind::Unknown;
        };
        let kinds = arguments.iter().map(|argument| self.kind_of(argument.expr.as_ref()));
        match arguments.as_slice() {
            [] => Kind::Unknown,
            [array] => array
                .expr
                .as_ref()
                .map_or(Kind::Unknown, |array| self.mapped_item_kind(array)),
            _ => {
                let kinds: std::vec::Vec<Kind> = kinds.collect();
                let first = kinds[0];
                let comparable = matches!(first, Kind::Int | Kind::Float | Kind::String);
                if comparable && kinds.iter().all(|&kind| kind == first) {
                    first
                } else {
                    Kind::Unknown
                }
            }
        }
    }

    /// The item kind of an array `array_map()` builds with a native function,
    /// named by a first-class callable or a string, from the PHP 8.0+ return
    /// type of that function.
    fn mapped_item_kind(&self, array: &Node<'_>) -> Kind {
        match array {
            Node::ExprVariable(_) | Node::ExprBrackets(_) => self.last_value(array).map_or(Kind::Unknown, mapped_kind),
            _ => mapped_kind(array),
        }
    }
}

/// Like [`Resolver::mapped_item_kind`], for the `array_map()` call itself.
fn mapped_kind(array: &Node<'_>) -> Kind {
    let Node::ExprFunctionCall(call) = array else {
        return Kind::Unknown;
    };
    if !is_function_call(call, &["array_map"]) {
        return Kind::Unknown;
    }
    let Some(arguments) = callarg::positional_arguments(slice(&call.args)) else {
        return Kind::Unknown;
    };
    if arguments.len() < 2 {
        return Kind::Unknown;
    }
    let function_name = match arguments[0].expr.as_ref() {
        Some(Node::ExprFunctionCall(callback)) if is_first_class_callable(slice(&callback.args)) => {
            funccall::single_name_part(callback.function.as_ref()).map(|part| text(part.value).to_string())
        }
        Some(Node::ScalarString(string)) => {
            phpstring::decode(string.value.unwrap_or_default()).and_then(|(value, _)| String::from_utf8(value).ok())
        }
        _ => None,
    };
    function_name
        .and_then(|name| nativefunction::named_return_type(&name))
        .map_or(Kind::Unknown, named_kind)
}

impl<'t, 'a> Resolver<'t, 'a> {
    fn kind_of(&self, expr: Option<&Node<'_>>) -> Kind {
        expr.map(|expr| self.kind(expr)).unwrap_or_default()
    }

    /// The facts to fill while the resolver is built, the only owner then.
    fn facts_mut(&mut self) -> &mut Facts {
        Rc::make_mut(&mut self.facts)
    }

    /// The values of the locals, built again from the tree for facts read from the cache.
    fn values(&self) -> &Values<'t, 'a> {
        self.values.get_or_init(|| match self.rebuild {
            Some((root, by_value)) => Self::build_by(root, by_value, self.options)
                .values
                .into_inner()
                .unwrap_or_default(),
            None => Values::default(),
        })
    }

    /// The scope of a variable read, unless it reads a local before its seed
    /// assignment ran.
    fn read_scope<'s, 'e>(&'s self, mut expr: &'e Node<'_>) -> Option<(usize, &'s Scope, &'e str)> {
        while let Node::ExprBrackets(brackets) = expr {
            expr = brackets.expr.as_ref()?;
        }
        let Node::ExprVariable(variable) = expr else {
            return None;
        };
        let variable: &'e ExprVariable<'_> = variable;
        let index = *self.facts.variable_scopes.get(&address(variable))?;
        let scope = &self.facts.scopes[index];
        let name = variable_name(variable);
        if read_before_seed(scope, name, variable) {
            return None;
        }
        Some((index, scope, name))
    }
}

fn read_before_seed(scope: &Scope, name: &str, variable: &ExprVariable<'_>) -> bool {
    scope
        .defined_from
        .get(name)
        .is_some_and(|&end| variable.position.is_none_or(|position| position.start_pos < end))
}

/// Whether an expression is the given int literal, written plainly in decimal.
pub fn is_int_literal(expr: &Node<'_>, value: &str) -> bool {
    matches!(expr, Node::ScalarLnumber(number) if text(number.value) == value)
}

/// Whether an int literal fits a 64-bit int, as Go's `strconv.ParseInt` with
/// base 0 reads it once the digit separators are gone.
fn parses_as_int(literal: &str) -> bool {
    let literal = literal.replace('_', "");
    let lower = literal.to_ascii_lowercase();
    let (digits, radix) = if let Some(rest) = lower.strip_prefix("0x") {
        (rest, 16)
    } else if let Some(rest) = lower.strip_prefix("0b") {
        (rest, 2)
    } else if let Some(rest) = lower.strip_prefix("0o") {
        (rest, 8)
    } else if lower.len() > 1
        && let Some(rest) = lower.strip_prefix('0')
    {
        (rest, 8)
    } else {
        (lower.as_str(), 10)
    };
    !digits.is_empty()
        && digits.bytes().all(|byte| byte.is_ascii_alphanumeric())
        && i64::from_str_radix(digits, radix).is_ok()
}

/// The kind every item of a non-empty array holds, read from a docblock type:
/// an `array{...}` or `list{...}` shape with a required key, a
/// `non-empty-list<T>` or a `non-empty-array<K, T>`. As PHPStan's `end()`,
/// `reset()` and `current()` on such an array return an item, not false.
pub fn non_empty_item_kind(doc_type: &str) -> Kind {
    let doc_type = doc_type.trim();
    let lower = doc_type.to_ascii_lowercase();
    for generic in ["non-empty-list<", "non-empty-array<"] {
        if lower.starts_with(generic) && lower.ends_with('>') {
            let inner = &doc_type[generic.len()..doc_type.len() - 1];
            return split_top_level(inner, ',')
                .last()
                .map_or(Kind::Unknown, |item| doc_kind(item));
        }
    }
    let Some(inner) = ["array{", "list{"]
        .iter()
        .find(|shape| lower.starts_with(*shape) && lower.ends_with('}'))
        .map(|shape| &doc_type[shape.len()..doc_type.len() - 1])
    else {
        return Kind::Unknown;
    };
    // an unsealed shape may hold other items, a quoted key may hide a colon,
    // and `array{...}|array{...}` is a union rather than one shape
    if inner.contains("...") || inner.contains(['\'', '"']) || !is_balanced(inner) {
        return Kind::Unknown;
    }
    let mut required = false;
    let mut kind = None;
    for item in split_top_level(inner, ',') {
        let item = item.trim();
        if item.is_empty() {
            continue;
        }
        let value = match split_top_level(item, ':').as_slice() {
            [value] => {
                required = true;
                *value
            }
            [key, value] => {
                required |= !key.trim_end().ends_with('?');
                *value
            }
            _ => return Kind::Unknown,
        };
        let item_kind = doc_kind(value);
        if item_kind == Kind::Unknown || kind.is_some_and(|kind| kind != item_kind) {
            return Kind::Unknown;
        }
        kind = Some(item_kind);
    }
    if required {
        kind.unwrap_or_default()
    } else {
        Kind::Unknown
    }
}

/// Whether every bracket of a docblock type closes after it opens.
fn is_balanced(text: &str) -> bool {
    let mut depth = 0;
    for character in text.chars() {
        match character {
            '<' | '(' | '{' | '[' => depth += 1,
            '>' | ')' | '}' | ']' => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            _ => {}
        }
    }
    depth == 0
}

/// Splits a docblock type on a separator outside brackets.
fn split_top_level(text: &str, separator: char) -> std::vec::Vec<&str> {
    let mut parts = std::vec::Vec::new();
    let mut depth = 0;
    let mut start = 0;
    for (index, character) in text.char_indices() {
        match character {
            '<' | '(' | '{' | '[' => depth += 1,
            '>' | ')' | '}' | ']' => depth -= 1,
            _ if character == separator && depth == 0 => {
                parts.push(&text[start..index]);
                start = index + character.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(&text[start..]);
    parts
}

/// The kind a docblock type of a scalar or an array guarantees, or unknown.
fn doc_kind(doc_type: &str) -> Kind {
    let doc_type = doc_type.trim().to_ascii_lowercase();
    let base = doc_type.split(['<', '{']).next().unwrap_or_default();
    match base {
        "string"
        | "non-empty-string"
        | "non-falsy-string"
        | "truthy-string"
        | "numeric-string"
        | "literal-string"
        | "lowercase-string"
        | "non-empty-lowercase-string"
        | "uppercase-string"
        | "class-string" => Kind::String,
        "int" | "integer" | "positive-int" | "negative-int" | "non-negative-int" | "non-positive-int"
        | "non-zero-int" => Kind::Int,
        "float" | "double" => Kind::Float,
        "bool" | "boolean" | "true" | "false" => Kind::Bool,
        "array" | "list" | "non-empty-array" | "non-empty-list" => Kind::Array,
        _ => Kind::Unknown,
    }
}

/// The kind a native return type names, or unknown.
fn named_kind(type_name: &str) -> Kind {
    match type_name {
        "int" => Kind::Int,
        "float" => Kind::Float,
        "string" => Kind::String,
        "array" => Kind::Array,
        _ => Kind::Unknown,
    }
}

fn number_only(kind: Kind) -> Kind {
    if kind.is_number() { kind } else { Kind::Unknown }
}

/// Types `+`, `-` and `*`. An int overflow turns into a huge float, never a
/// signed zero, so treating it as int changes no rewrite these rules make.
fn arithmetic(left: Kind, right: Kind) -> Kind {
    if !left.is_number() || !right.is_number() {
        return Kind::Unknown;
    }
    if left == Kind::Int && right == Kind::Int {
        Kind::Int
    } else {
        Kind::Float
    }
}

/// Types `/`: a float operand makes a float, an int divided by literal one
/// stays an int, any other int division may yield either.
fn division(left: Kind, right: Kind, divisor: Option<&Node<'_>>) -> Kind {
    if !left.is_number() || !right.is_number() {
        return Kind::Unknown;
    }
    if left == Kind::Float || right == Kind::Float {
        return Kind::Float;
    }
    if divisor.is_some_and(|divisor| is_int_literal(divisor, "1")) {
        return Kind::Int;
    }
    Kind::Unknown
}

fn is_function_call(call: &ExprFunctionCall<'_>, names: &[&str]) -> bool {
    let Some(part) = funccall::single_name_part(call.function.as_ref()) else {
        return false;
    };
    let name = text(part.value).to_ascii_lowercase();
    names.contains(&name.as_str()) && !is_first_class_callable(slice(&call.args))
}

fn is_first_class_callable(arguments: &[Node<'_>]) -> bool {
    arguments.iter().any(|argument| {
        matches!(argument, Node::Argument(argument) if argument.variadic_tkn.is_some() && argument.expr.is_none())
    })
}

fn variable_name<'a>(variable: &ExprVariable<'a>) -> &'a str {
    identifier_name(variable.name.as_ref()).unwrap_or_default()
}

fn address<T>(node: &T) -> usize {
    node as *const T as usize
}

fn slice<'t, 'a>(nodes: &'t Option<php_parser::ast::Vec<'a, Node<'a>>>) -> &'t [Node<'a>] {
    nodes.as_deref().unwrap_or_default()
}

/// The variable a chain of array dims and property fetches starts from.
fn root_variable<'t, 'a>(mut expr: &'t Node<'a>) -> Option<&'t ExprVariable<'a>> {
    loop {
        expr = match expr {
            Node::ExprVariable(variable) => return (!variable_name(variable).is_empty()).then_some(&**variable),
            Node::ExprArrayDimFetch(fetch) => fetch.var.as_ref()?,
            Node::ExprPropertyFetch(fetch) => fetch.var.as_ref()?,
            Node::ExprNullsafePropertyFetch(fetch) => fetch.var.as_ref()?,
            _ => return None,
        };
    }
}

fn is_null_default(parameter: &Parameter<'_>) -> bool {
    parameter
        .default_value
        .as_ref()
        .is_some_and(|value| funccall::is_constant(value, "null"))
}

fn parameter_variable<'a>(parameter: &Parameter<'a>) -> Option<&'a str> {
    if parameter.ampersand_tkn.is_some() || parameter.variadic_tkn.is_some() {
        return None;
    }
    match &parameter.var {
        Some(Node::ExprVariable(variable)) => Some(variable_name(variable)),
        _ => None,
    }
}

/// The kind a parameter's declared type guarantees.
fn parameter_kind<'a>(parameter: &Parameter<'a>) -> Option<(&'a str, Kind)> {
    // a null default makes the type implicitly nullable
    if is_null_default(parameter) {
        return None;
    }
    let name = parameter_variable(parameter)?;
    let kind = type_kind(parameter.r#type.as_ref());
    (kind != Kind::Unknown).then_some((name, kind))
}

/// The kind a parameter declared nullable holds whenever it is not null:
/// `?T`, `T|null` or `T $name = null`.
fn nullable_parameter_kind<'a>(parameter: &Parameter<'a>) -> Option<(&'a str, Kind)> {
    let name = parameter_variable(parameter)?;
    let mut kind = nullable_type_kind(parameter.r#type.as_ref());
    if kind == Kind::Unknown && is_null_default(parameter) {
        kind = type_kind(parameter.r#type.as_ref());
    }
    (kind != Kind::Unknown).then_some((name, kind))
}

/// Maps a `?T` or `T|null` type to the kind of T.
fn nullable_type_kind(type_node: Option<&Node<'_>>) -> Kind {
    match type_node {
        Some(Node::Nullable(nullable)) => type_kind(nullable.expr.as_ref()),
        Some(Node::Union(union)) => match slice(&union.types) {
            [first, second] if is_null_type(first) => type_kind(Some(second)),
            [first, second] if is_null_type(second) => type_kind(Some(first)),
            _ => Kind::Unknown,
        },
        _ => Kind::Unknown,
    }
}

fn is_null_type(type_node: &Node<'_>) -> bool {
    match type_node {
        Node::Identifier(identifier) => text(identifier.value).eq_ignore_ascii_case("null"),
        Node::Name(name) => {
            matches!(slice(&name.parts), [Node::NamePart(part)] if text(part.value).eq_ignore_ascii_case("null"))
        }
        _ => false,
    }
}

/// Maps a declared type to its kind; a class name, `self` or `static` is an
/// object.
fn type_kind(type_node: Option<&Node<'_>>) -> Kind {
    let type_name = match type_node {
        Some(Node::Identifier(identifier)) => text(identifier.value),
        Some(Node::Name(name)) => match slice(&name.parts) {
            [Node::NamePart(part)] => text(part.value),
            [_] => "",
            _ => return Kind::Object,
        },
        Some(Node::NameFullyQualified(_) | Node::NameRelative(_)) => return Kind::Object,
        _ => "",
    };
    if type_name.is_empty() {
        return Kind::Unknown;
    }
    match type_name.to_ascii_lowercase().as_str() {
        "bool" | "true" | "false" => Kind::Bool,
        "int" => Kind::Int,
        "float" => Kind::Float,
        "array" => Kind::Array,
        "string" => Kind::String,
        "object" => Kind::Object,
        // pseudo-types, and scalar names PHP reads as a class one may mean otherwise
        "iterable" | "callable" | "mixed" | "null" | "void" | "never" | "boolean" | "integer" | "double"
        | "resource" => Kind::Unknown,
        _ => Kind::Object,
    }
}

impl<'t, 'a> Resolver<'t, 'a> {
    /// Types the `$this->name()` calls of a class's methods that reach one of
    /// its own methods declaring a bool, int, float, array, string or object
    /// return. An override must return a subtype, so the kind holds whichever
    /// class runs it. Closures are skipped: they may be rebound to another
    /// `$this`.
    fn analyse_class(&mut self, class: &'t StmtClass<'a>) {
        let mut kinds = HashMap::new();
        let mut nullable_kinds = HashMap::new();
        let property_kinds = if self.options.typed_properties {
            property_kinds(class)
        } else {
            HashMap::new()
        };
        for statement in slice(&class.stmts) {
            if let Node::StmtClassMethod(method) = statement
                && let Some(name) = identifier_name(method.name.as_ref())
            {
                let return_type = methodreturn::declared_return_type(method.return_type.as_ref());
                let kind = type_kind(return_type);
                if kind != Kind::Unknown {
                    kinds.insert(name.to_ascii_lowercase(), kind);
                }
                let kind = nullable_type_kind(return_type);
                if kind != Kind::Unknown {
                    nullable_kinds.insert(name.to_ascii_lowercase(), kind);
                }
            }
        }
        let constant_kinds = if self.options.class_constants {
            constant_kinds(class)
        } else {
            HashMap::new()
        };
        if kinds.is_empty() && nullable_kinds.is_empty() && property_kinds.is_empty() && constant_kinds.is_empty() {
            return;
        }

        for statement in slice(&class.stmts) {
            let Node::StmtClassMethod(method) = statement else {
                continue;
            };
            let Some(body) = &method.stmt else {
                continue;
            };
            inspect(body, &mut |node| match node {
                Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtClass(_) | Node::StmtFunction(_) => false,
                Node::ExprMethodCall(call) => {
                    if let Some(kind) = this_call_kind(call, &kinds) {
                        self.facts_mut().method_calls.insert(address(&**call), kind);
                    }
                    if let Some(kind) = this_call_kind(call, &nullable_kinds) {
                        self.facts_mut().nullable_method_calls.insert(address(&**call), kind);
                    }
                    true
                }
                Node::ExprPropertyFetch(fetch) => {
                    if let Some(Node::ExprVariable(variable)) = &fetch.var
                        && variable_name(variable) == "$this"
                        && let Some(name) = identifier_name(fetch.prop.as_ref())
                        && let Some(&kind) = property_kinds.get(name)
                    {
                        self.facts_mut().property_fetches.insert(address(&**fetch), kind);
                    }
                    true
                }
                Node::ExprClassConstFetch(fetch) => {
                    // a subclass may redeclare a `static::NAME` with another type
                    if let Some(Node::Name(class_name)) = &fetch.class
                        && let Some([Node::NamePart(part)]) = class_name.parts.as_deref()
                        && text(part.value).eq_ignore_ascii_case("self")
                        && let Some(name) = identifier_name(fetch.r#const.as_ref())
                        && let Some(&kind) = constant_kinds.get(name)
                    {
                        self.facts_mut().constant_fetches.insert(address(&**fetch), kind);
                    }
                    true
                }
                _ => true,
            });
        }
    }
}

/// The kind of each class constant whose value is a scalar literal or a
/// concatenation, by name. Untyped constants hold their value's type.
fn constant_kinds<'a>(class: &StmtClass<'a>) -> HashMap<&'a str, Kind> {
    let mut kinds = HashMap::new();
    for statement in slice(&class.stmts) {
        let Node::StmtClassConstList(list) = statement else {
            continue;
        };
        for constant in slice(&list.consts) {
            let Node::StmtConstant(constant) = constant else {
                continue;
            };
            let kind = match &constant.expr {
                Some(Node::ScalarString(_) | Node::ScalarHeredoc(_) | Node::ExprBinaryConcat(_)) => Kind::String,
                Some(Node::ScalarLnumber(number)) if parses_as_int(text(number.value)) => Kind::Int,
                Some(Node::ScalarDnumber(_)) => Kind::Float,
                _ => continue,
            };
            if let Some(name) = identifier_name(constant.name.as_ref()) {
                kinds.insert(name, kind);
            }
        }
    }
    kinds
}

/// The kind of each non-static property a class declares with a native type,
/// promoted ones included, by name without the `$`. A typed property can only
/// hold its type, and a subclass may not change it.
fn property_kinds<'a>(class: &StmtClass<'a>) -> HashMap<&'a str, Kind> {
    let mut kinds = HashMap::new();
    for statement in slice(&class.stmts) {
        match statement {
            Node::StmtPropertyList(list) => {
                let is_static = slice(&list.modifiers).iter().any(|modifier| {
                    identifier_name(Some(modifier)).is_some_and(|name| name.eq_ignore_ascii_case("static"))
                });
                let kind = type_kind(list.r#type.as_ref());
                if is_static || kind == Kind::Unknown {
                    continue;
                }
                for property in slice(&list.props) {
                    if let Node::StmtProperty(property) = property
                        && let Some(Node::ExprVariable(variable)) = &property.var
                    {
                        kinds.insert(variable_name(variable).trim_start_matches('$'), kind);
                    }
                }
            }
            Node::StmtClassMethod(method)
                if identifier_name(method.name.as_ref())
                    .is_some_and(|name| name.eq_ignore_ascii_case("__construct")) =>
            {
                for parameter in slice(&method.params) {
                    if let Node::Parameter(parameter) = parameter
                        && !slice(&parameter.modifiers).is_empty()
                        && let Some((name, kind)) = parameter_kind(parameter)
                    {
                        kinds.insert(name.trim_start_matches('$'), kind);
                    }
                }
            }
            _ => {}
        }
    }
    kinds
}

fn this_call_kind(call: &php_parser::ast::ExprMethodCall<'_>, kinds: &HashMap<String, Kind>) -> Option<Kind> {
    let Some(Node::ExprVariable(variable)) = &call.var else {
        return None;
    };
    if variable_name(variable) != "$this" {
        return None;
    }
    let name = identifier_name(call.method.as_ref())?;
    // a first-class callable `$this->name(...)` yields a Closure
    if is_first_class_callable(slice(&call.args)) {
        return None;
    }
    kinds.get(&name.to_ascii_lowercase()).copied()
}

/// Types a shift: two numbers make an int.
fn shift(left: Kind, right: Kind) -> Kind {
    if left.is_number() && right.is_number() {
        Kind::Int
    } else {
        Kind::Unknown
    }
}

/// The kind of a constant of a native class, e.g. `Memcached::HAVE_JSON`.
fn native_constant_kind(fetch: &ExprClassConstFetch<'_>) -> Kind {
    let Some(class_name) = fetch.class.as_ref().and_then(resolved_name) else {
        return Kind::Unknown;
    };
    let Some(constant_name) = identifier_name(fetch.r#const.as_ref()) else {
        return Kind::Unknown;
    };
    match nativeclass::constant_type(class_name, constant_name) {
        Some("bool") => Kind::Bool,
        Some("int") => Kind::Int,
        Some("float") => Kind::Float,
        Some("string") => Kind::String,
        _ => Kind::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use php_parser::ast::Node;

    use super::{ByValue, Kind, Options, Resolver};
    use crate::rector::FileContext;
    use crate::rule::internal::nodewalk::inspect;
    use crate::testing::with_root;

    fn returned_kind(source: &str, by_value: bool) -> Kind {
        with_root(source, |_, root| {
            let root: &Node<'_> = root;
            let mut returned = None;
            inspect(root, &mut |node| {
                if let Node::StmtReturn(statement) = node {
                    returned = statement.expr.as_ref();
                }
                true
            });
            let returned = returned.expect("return expression");
            if by_value {
                Resolver::with_by_value_calls(root, &|_| true).kind(returned)
            } else {
                Resolver::new(root).kind(returned)
            }
        })
    }

    #[test]
    fn new_resolver_with_by_value_calls() {
        let source = "<?php\nfunction run() {\n    $count = 1;\n    $checker->check($count);\n    return $count;\n}\n";
        assert_eq!(
            returned_kind(source, false),
            Kind::Unknown,
            "a call that may take a reference"
        );
        assert_eq!(returned_kind(source, true), Kind::Int, "a by-value call");
    }

    #[test]
    fn array_literal_argument_keeps_kind() {
        let cases = [
            (
                "<?php\nfunction run() {\n    $count = 1;\n    $checker->check([1, $count]);\n    return $count;\n}\n",
                Kind::Int,
            ),
            (
                "<?php\nfunction run() {\n    $count = 1;\n    $checker->check([1, &$count]);\n    return $count;\n}\n",
                Kind::Unknown,
            ),
        ];
        for (source, expected) in cases {
            assert_eq!(returned_kind(source, false), expected, "{source}");
        }
    }

    #[test]
    fn element_write_keeps_an_array() {
        let cases = [
            ("$item['content'] ??= '';", Kind::Array),
            ("$item['content'] .= 'x';", Kind::Array),
            ("$item['count'] += 1;", Kind::Array),
            ("fetch($item['uri']);", Kind::Array),
            ("$item->content = 'x';", Kind::Unknown),
            ("$item ??= [];", Kind::Unknown),
        ];
        for (statement, expected) in cases {
            let source = format!("<?php\nfunction run(array $item) {{\n    {statement}\n    return $item;\n}}\n");
            assert_eq!(returned_kind(&source, false), expected, "{statement}");
        }
    }

    #[test]
    fn resolves_kinds_of_native_class_constants() {
        let cases = [
            ("Memcached::HAVE_JSON", Kind::Bool),
            ("\\PDO::PARAM_INT", Kind::Int),
            ("PDO::UNKNOWN", Kind::Unknown),
            ("Foo::HAVE_JSON", Kind::Unknown),
        ];
        for (fetch, expected) in cases {
            let source = format!("<?php\nfunction run() {{\n    return {fetch};\n}}\n");
            assert_eq!(returned_kind(&source, false), expected, "{fetch}");
        }
        let namespaced =
            "<?php\nnamespace App;\nuse Memcached;\nfunction run() {\n    return Memcached::HAVE_JSON;\n}\n";
        assert_eq!(returned_kind(namespaced, false), Kind::Bool);
        let unimported = "<?php\nnamespace App;\nfunction run() {\n    return Memcached::HAVE_JSON;\n}\n";
        assert_eq!(returned_kind(unimported, false), Kind::Unknown);
    }

    #[test]
    fn native_function_by_value_argument_keeps_kind() {
        let cases = [
            ("str_replace('a', 'b', $text)", Kind::String),
            ("STR_REPLACE('a', 'b', $text, $count)", Kind::String),
            ("str_replace('a', 'b', 'c', $text)", Kind::Unknown),
            ("str_replace(subject: $text, search: 'a', replace: 'b')", Kind::Unknown),
            ("preg_match('/a/', 'b', $text)", Kind::Unknown),
            // declared only in PHPStan's stubs, e.g. in Text::insert() of cakephp
            ("preg_replace('/a/', 'b', $text)", Kind::String),
            ("preg_filter('/a/', 'b', $text)", Kind::String),
            ("preg_replace('/a/', 'b', 'c', -1, $text)", Kind::Unknown),
            ("unknown_function($text)", Kind::Unknown),
        ];
        for (call, expected) in cases {
            let source = format!("<?php\nfunction run(string $text) {{\n    {call};\n    return $text;\n}}\n");
            assert_eq!(returned_kind(&source, false), expected, "{call}");
        }
    }

    #[test]
    fn types_a_local_assigned_inside_a_block() {
        let cases = [
            (
                "<?php\nfunction run($items) {\n    if ($items) {\n        $count = 1;\n        return $count;\n    }\n}\n",
                Kind::Int,
            ),
            (
                "<?php\nfunction run($items) {\n    foreach ($items as $item) {\n        $length = strlen($item);\n        return $length;\n    }\n}\n",
                Kind::Int,
            ),
            (
                "<?php\nfunction run($items) {\n    try {\n        $name = 'a';\n    } catch (Exception $e) {\n        $name = 'b';\n        return $name;\n    }\n}\n",
                Kind::String,
            ),
            (
                "<?php\nfunction run($items) {\n    foreach ($items as $item) {\n        return $count;\n        $count = 1;\n    }\n}\n",
                Kind::Unknown,
            ),
            (
                "<?php\nfunction run($items) {\n    if ($items) {\n        $count = 1;\n        if ($items) {\n            $count = 'a';\n        }\n        return $count;\n    }\n}\n",
                Kind::Unknown,
            ),
            (
                "<?php\nfunction run($items) {\n    if ($items) {\n        $count = 1;\n        foo($count);\n        return $count;\n    }\n}\n",
                Kind::Unknown,
            ),
            (
                "<?php\nfunction run($items) {\n    if ($items) {\n        $count = 1;\n        a:\n        return $count;\n    }\n    goto a;\n}\n",
                Kind::Unknown,
            ),
        ];
        for (source, expected) in cases {
            assert_eq!(returned_kind(source, false), expected, "{source}");
        }
    }

    fn returned_kind_with(source: &str, options: Options) -> Kind {
        with_root(source, |_, root| {
            let root: &Node<'_> = root;
            let mut returned = None;
            inspect(root, &mut |node| {
                if let Node::StmtReturn(statement) = node {
                    returned = statement.expr.as_ref();
                }
                true
            });
            Resolver::with_options(root, &|_| false, options).kind(returned.expect("return expression"))
        })
    }

    #[test]
    fn options_type_native_calls_typed_properties_and_min_max() {
        let native = Options {
            native_functions: true,
            ..Options::default()
        };
        let properties = Options {
            typed_properties: true,
            ..native
        };
        let full = Options {
            full_types: true,
            ..properties
        };
        let cases = [
            (
                "function run(string $a) {\n    return mb_strlen($a);\n}",
                native,
                Kind::Int,
            ),
            (
                "function run(string $a) {\n    return mb_strlen($a);\n}",
                Options::default(),
                Kind::Unknown,
            ),
            ("function run() {\n    return max(1, 2);\n}", native, Kind::Unknown),
            ("function run() {\n    return max(1, 2);\n}", full, Kind::Int),
            ("function run() {\n    return min(1.5, 2.5);\n}", full, Kind::Float),
            ("function run() {\n    return max(1, 2.5);\n}", full, Kind::Unknown),
            ("function run() {\n    return max(true, false);\n}", full, Kind::Unknown),
            (
                "function run(array $items) {\n    $lengths = array_map('strlen', $items);\n    return max($lengths);\n}",
                full,
                Kind::Int,
            ),
            (
                "function run(array $items) {\n    return max(array_map(fn($item) => 1, $items));\n}",
                full,
                Kind::Unknown,
            ),
            (
                "class A {\n    private int $a = 1;\n    function run() {\n        return $this->a;\n    }\n}",
                properties,
                Kind::Int,
            ),
            (
                "class A {\n    private int $a = 1;\n    function run() {\n        return $this->a;\n    }\n}",
                native,
                Kind::Unknown,
            ),
            (
                "class A {\n    function __construct(private string $a) {}\n    function run() {\n        return $this->a;\n    }\n}",
                properties,
                Kind::String,
            ),
            (
                "class A {\n    private ?int $a = 1;\n    function run() {\n        return $this->a;\n    }\n}",
                properties,
                Kind::Unknown,
            ),
            (
                "class A {\n    private static int $a = 1;\n    function run() {\n        return $this->a;\n    }\n}",
                properties,
                Kind::Unknown,
            ),
            (
                "class A {\n    private int $a = 1;\n    function run() {\n        return function () {\n            return $this->a;\n        };\n    }\n}",
                properties,
                Kind::Unknown,
            ),
        ];
        for (body, options, expected) in cases {
            let source = format!("<?php\n{body}\n");
            assert_eq!(returned_kind_with(&source, options), expected, "{body} {options:?}");
        }
    }

    #[test]
    fn reads_the_item_kind_of_a_non_empty_array_doc_type() {
        let cases = [
            ("array{0: string, 1: string}", Kind::String),
            ("array{string, non-empty-string}", Kind::String),
            ("list{int<0, max>, positive-int}", Kind::Int),
            ("array{a?: int, b: int}", Kind::Int),
            ("non-empty-list<string>", Kind::String),
            ("non-empty-array<string, array<int>>", Kind::Array),
            ("array{a?: int}", Kind::Unknown),
            ("array{}", Kind::Unknown),
            ("array{0: string, 1: int}", Kind::Unknown),
            ("array{0: string, ...}", Kind::Unknown),
            ("array{'a:b': string}", Kind::Unknown),
            ("array{0: string|int}", Kind::Unknown),
            ("array{0: callable(): string}", Kind::Unknown),
            ("list<string>", Kind::Unknown),
            ("array<string>", Kind::Unknown),
            ("array{0: string}|null", Kind::Unknown),
            ("array{0: string}|array{1: string}", Kind::Unknown),
        ];
        for (doc_type, expected) in cases {
            assert_eq!(super::non_empty_item_kind(doc_type), expected, "{doc_type}");
        }
    }

    #[test]
    fn pointer_function_argument_keeps_kind() {
        let cases = [
            ("end($items)", Kind::Array),
            ("reset($items)", Kind::Array),
            ("sort($items)", Kind::Unknown),
        ];
        for (call, expected) in cases {
            let source =
                format!("<?php\nfunction run() {{\n    $items = [1, 2];\n    {call};\n    return $items;\n}}\n");
            assert_eq!(returned_kind(&source, false), expected, "{call}");
        }
    }

    #[test]
    fn resolves_kinds_of_returned_expressions() {
        let cases = [
            ("<?php\nfunction run(int $a) {\n    return $a;\n}\n", Kind::Int),
            (
                "<?php\nfunction run(int $a = null) {\n    return $a;\n}\n",
                Kind::Unknown,
            ),
            ("<?php\nfunction run(Foo $a) {\n    return $a;\n}\n", Kind::Object),
            (
                "<?php\nfunction run(int $a) {\n    $a = 'x';\n    return $a;\n}\n",
                Kind::String,
            ),
            (
                "<?php\nfunction run() {\n    $a = 1;\n    $a += 1.5;\n    return $a;\n}\n",
                Kind::Unknown,
            ),
            (
                "<?php\nfunction run() {\n    $a = 1;\n    $a = 'x';\n    return $a;\n}\n",
                Kind::String,
            ),
            (
                "<?php\nfunction run() {\n    $a = 1;\n    foo($a);\n    return $a;\n}\n",
                Kind::Unknown,
            ),
            (
                "<?php\nfunction run() {\n    $a = 1;\n    count($a);\n    return $a / 1;\n}\n",
                Kind::Int,
            ),
            (
                "<?php\nfunction run() {\n    return 0x7FFFFFFFFFFFFFFF;\n}\n",
                Kind::Int,
            ),
            (
                "<?php\nfunction run() {\n    return 9223372036854775808;\n}\n",
                Kind::Float,
            ),
            ("<?php\nfunction run() {\n    return 0b1_01;\n}\n", Kind::Int),
            (
                "<?php\nclass A {\n    function run() {\n        $a = static::class;\n        $a .= 'x';\n        return $a;\n    }\n}\n",
                Kind::String,
            ),
            (
                "<?php\nclass A {\n    function a(): array {}\n    function b() {\n        return $this->a();\n    }\n}\n",
                Kind::Array,
            ),
        ];
        for (source, expected) in cases {
            assert_eq!(returned_kind(source, false), expected, "{source}");
        }
    }

    #[test]
    fn cached_resolvers_share_facts_and_read_values() {
        let source = "<?php\nfunction run() {\n    $count = 1;\n    $checker->check($count);\n    return $count;\n}\n";
        with_root(source, |arena, root| {
            let context = FileContext::new(arena, root);
            let root: &Node<'_> = root;
            let mut returned = None;
            inspect(root, &mut |node| {
                if let Node::StmtReturn(statement) = node {
                    returned = statement.expr.as_ref();
                }
                true
            });
            let returned = returned.expect("return expression");
            let first = Resolver::cached(root, &context);
            let second = Resolver::cached(root, &context);
            assert!(Rc::ptr_eq(&first.facts, &second.facts));
            assert_eq!(second.kind(returned), Kind::Unknown, "a call that may take a reference");
            assert!(second.value(returned).is_none());

            let by_value = Resolver::cached_with(root, &context, ByValue::All, Options::default());
            assert!(!Rc::ptr_eq(&first.facts, &by_value.facts));
            let by_value = Resolver::cached_with(root, &context, ByValue::All, Options::default());
            assert_eq!(by_value.kind(returned), Kind::Int, "a by-value call");
            assert!(
                matches!(by_value.value(returned), Some(Node::ScalarLnumber(_))),
                "rebuilt values"
            );
        });
    }
}
