//! Types the value parameter of a closure or arrow function passed to
//! array_map(), array_filter(), array_walk(), usort(), array_reduce(),
//! array_any() or array_all() - from PHP 8.4 - from the array's item type. The array is a
//! literal whose items share one type, a local assigned such a literal once, a
//! `self::` constant of a class or trait holding such a literal, a range() of
//! ints, an `array` or untyped parameter typed by a `@param` docblock, a
//! variable typed by a `@var` docblock, or array_keys() or array_values() of
//! one. A `Foo::class` item is a string; the keys of a constant literal are
//! read as PHP casts them.
//! Else the items are inferred from how the function builds the array, or from
//! the `@return` tag of the method it comes from.
//! The carry of an array_reduce() closure - no arrow function - is typed as the
//! union of the initial literal's type and the closure's return type; without
//! an initial value, a carry only appended to and returned is `?array`.
//! Requires PHP 7.0+, and 8.0+ for a union.
//!
//! [`AddArrayCallbackClosureParamType::narrow_nullable`] narrows a nullable
//! `?T $item` of an array_any(), array_all(), array_find() or array_find_key()
//! callback to `T` when the items are all `T`; requires PHP 8.4+.
//! [`AddArrayCallbackClosureParamType::dim_fetch`] types a callback parameter
//! `array` when the callback reads an offset of it, unless the items are known
//! to be something other than arrays, or the array is maybe not one, e.g. an
//! `iterable` or `list<string>|string` parameter.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use php_parser::ast::{
    Arena, ExprArray, ExprClassConstFetch, ExprClosure, ExprFunctionCall, ExprVariable, Node, Parameter, StmtExpression,
};
use php_parser::token::Token;
use php_parser::version::Version;
use php_parser::visitor::nsresolver::attributes_resolved_name;

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::arraydoc::{self, Kind};
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::docclass::{self, Imports};
use rustor_base::rule::internal::flow::{self, Atom, Type, TypeMap};
use rustor_base::rule::internal::funccall::single_name_part;
use rustor_base::rule::internal::infer::type_text as type_text_of;
use rustor_base::rule::internal::inferreditem;
use rustor_base::rule::internal::methodparam;
use rustor_base::rule::internal::methodreturn::{
    body_write_count, collect_returns, expression_type, is_written, merge_types, type_text,
};
use rustor_base::rule::internal::nativefunction::method_array_item_type;
use rustor_base::rule::internal::nodeutil::{identifier_name, is_boolean_constant, name_text, node_id, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, leading_token, set_leading_trivia};
use rustor_base::rule::internal::nullargument;
use rustor_base::rule::internal::phpstring;
use rustor_base::rule::internal::variablescope::has_hidden_access;

/// Which change the rule makes to an item parameter.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Fill,
    NarrowNullable,
    DimFetch,
}

/// Locates the array and the callback of a native function, and which callback
/// parameter receives each item; parameter_names are the native names named
/// arguments bind to.
struct CallbackFunction {
    array_index: usize,
    callback_index: usize,
    value_parameter: usize,
    argument_counts: &'static [usize],
    parameter_names: &'static [&'static str],
    /// Every callback parameter receiving an item, when more than the value
    /// parameter does, as both usort() operands do.
    item_parameters: &'static [usize],
}

const fn function(
    array_index: usize,
    callback_index: usize,
    value_parameter: usize,
    argument_counts: &'static [usize],
    parameter_names: &'static [&'static str],
) -> CallbackFunction {
    CallbackFunction {
        array_index,
        callback_index,
        value_parameter,
        argument_counts,
        parameter_names,
        item_parameters: &[],
    }
}

const MAP: CallbackFunction = function(1, 0, 0, &[2], &["callback", "array"]);
const FILTER: CallbackFunction = function(0, 1, 0, &[2], &["array", "callback", "mode"]);
const REDUCE: CallbackFunction = function(0, 1, 1, &[2, 3], &["array", "callback", "initial"]);
const PREDICATE: CallbackFunction = function(0, 1, 0, &[2], &["array", "callback"]);
const WALK: CallbackFunction = function(0, 1, 0, &[2], &["array", "callback", "arg"]);
const USORT_BOTH: CallbackFunction = CallbackFunction {
    item_parameters: &[0, 1],
    ..function(0, 1, 0, &[2], &["array", "callback"])
};

fn callback_function(mode: Mode, name: &str) -> Option<&'static CallbackFunction> {
    Some(match (mode, name) {
        (Mode::Fill | Mode::DimFetch, "array_map") => &MAP,
        (Mode::Fill | Mode::DimFetch, "array_filter") => &FILTER,
        (Mode::Fill | Mode::DimFetch, "array_walk") => &WALK,
        (Mode::Fill, "array_reduce") => &REDUCE,
        (Mode::Fill | Mode::NarrowNullable, "array_any" | "array_all") => &PREDICATE,
        (Mode::NarrowNullable, "array_find" | "array_find_key") => &PREDICATE,
        (Mode::Fill, "usort") => &PREDICATE,
        (Mode::DimFetch, "usort") => &USORT_BOTH,
        _ => return None,
    })
}

/// Functions that leave the items of an array variable passed to them as they are.
const READING_FUNCTIONS: &[&str] = &[
    "array_map",
    "array_filter",
    "array_reduce",
    "array_any",
    "array_all",
    "array_find",
    "array_find_key",
    "usort",
    "count",
    "sizeof",
    "in_array",
    "implode",
    "array_keys",
    "array_values",
    "array_merge",
    "array_sum",
    "array_unique",
    "is_array",
    "json_encode",
];

/// Native functions returning a list of strings.
const STRING_LIST_FUNCTIONS: &[&str] = &["explode", "str_split", "mb_str_split", "preg_split"];

/// Native functions returning a list of strings that may be empty, which keeps its item type to Rector.
const MAYBE_EMPTY_STRING_LIST_FUNCTIONS: &[&str] = &["str_split", "mb_str_split"];

/// Types array callback parameters from the array's items.
pub struct AddArrayCallbackClosureParamType {
    php_version: Option<Version>,
    mode: Mode,
    collector: Option<Arc<Collector>>,
}

impl AddArrayCallbackClosureParamType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddArrayCallbackClosureParamType {
            php_version,
            mode: Mode::Fill,
            collector: None,
        }
    }

    /// Reads the types `$this` properties and methods declare.
    pub fn with_collector(php_version: Option<Version>, collector: Arc<Collector>) -> Self {
        AddArrayCallbackClosureParamType {
            php_version,
            mode: Mode::Fill,
            collector: Some(collector),
        }
    }

    /// Narrows a nullable callback parameter to the item type.
    pub fn narrow_nullable(php_version: Option<Version>) -> Self {
        AddArrayCallbackClosureParamType {
            php_version,
            mode: Mode::NarrowNullable,
            collector: None,
        }
    }

    /// Types an offset-read callback parameter `array`.
    pub fn dim_fetch(php_version: Option<Version>) -> Self {
        AddArrayCallbackClosureParamType {
            php_version,
            mode: Mode::DimFetch,
            collector: None,
        }
    }

    /// Like [`Self::dim_fetch`], reading the types methods declare.
    pub fn dim_fetch_with_collector(php_version: Option<Version>, collector: Arc<Collector>) -> Self {
        AddArrayCallbackClosureParamType {
            php_version,
            mode: Mode::DimFetch,
            collector: Some(collector),
        }
    }
}

impl Rule for AddArrayCallbackClosureParamType {
    fn name(&self) -> &'static str {
        match self.mode {
            Mode::Fill => "add-array-callback-closure-param-type",
            Mode::NarrowNullable => "narrow-array-callback-nullable-param-type",
            Mode::DimFetch => "add-array-callback-dim-fetch-param-type",
        }
    }

    fn needles(&self) -> &'static [&'static str] {
        match self.mode {
            Mode::Fill => &[
                "array_map",
                "array_filter",
                "array_walk",
                "array_reduce",
                "array_any",
                "array_all",
                "usort",
            ],
            Mode::NarrowNullable => &["array_any", "array_all", "array_find"],
            Mode::DimFetch => &["array_map", "array_filter", "array_walk", "usort"],
        }
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let minimum = match self.mode {
            Mode::NarrowNullable => Version::new(8, 4),
            _ => Version::new(7, 0),
        };
        if self.php_version.is_some_and(|version| version.less(&minimum)) {
            return false;
        }
        // a callback typed here may be the function-like whose parameter types a
        // nested call reads, so repeat until nothing changes, as typing in walk
        // order does
        let mut changed = false;
        let types = context.types(root, self.collector.as_deref());
        loop {
            let typer = ClosureTyper {
                declared_functions: declared_functions(root),
                constant_items: constant_items(root),
                property_types: property_types(root),
                mode: self.mode,
                php_version: self.php_version,
                imports: docclass::collect(root),
                method_classes: method_classes(root),
                collector: self.collector.clone(),
                explode_calls: explode_calls(root),
                late_array_closures: late_array_closures(root),
                types: Rc::clone(&types),
            };
            let mut decisions = Decisions::new();
            typer.walk_scope(std::slice::from_ref(root), true, None, false, None, &mut decisions);
            if self
                .php_version
                .is_some_and(|version| version.less(&Version::new(8, 0)))
            {
                decisions.retain(|_, change| !matches!(change, Change::Type(type_name) if type_name.contains('|')));
            }
            if decisions.is_empty() {
                return changed;
            }
            changed = true;
            apply_changes(context.arena, root, &decisions);
        }
    }
}

/// The item and key types of the array literal a class constant holds, None where they differ or are unknown.
#[derive(Default)]
struct ConstantArray {
    items: Option<String>,
    keys: Option<String>,
}

/// What happens to a parameter.
enum Change {
    Type(String),
    DropNullable,
}

/// Parameter address -> its change.
type Decisions = HashMap<usize, Change>;

fn address(parameter: &Parameter<'_>) -> usize {
    std::ptr::from_ref(parameter) as usize
}

/// How much is known about the items of an array.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Resolution {
    /// The array's type is not read at all.
    Unknown,
    /// The array has a type, but not one modelled here.
    Opaque,
    /// An array of anything.
    Mixed,
    /// An array whose items have the type text given.
    Typed,
}

type Items = (String, Resolution);

fn unresolved(resolution: Resolution) -> Items {
    (String::new(), resolution)
}

/// The function-like whose body a call sits in.
struct Scope<'t, 'a, 's> {
    body: &'t [Node<'a>],
    function_like: Option<&'t Node<'a>>,
    parameter_names: HashSet<&'t str>,
    resolves_variables: bool,
    /// The class whose method the body sits in
    class_fqn: Option<&'s str>,
}

struct ClosureTyper {
    /// The functions the file declares itself, which may shadow a native one.
    declared_functions: HashSet<String>,
    /// The item and key types of each class constant holding an array literal, by name, for names only one
    /// class-like of the file declares.
    constant_items: HashMap<String, ConstantArray>,
    /// The `@var` type of each documented property, by name, for names
    /// declared once in the file.
    property_types: HashMap<String, Option<String>>,
    mode: Mode,
    php_version: Option<Version>,
    imports: Imports,
    /// The class of each method, by its address.
    method_classes: HashMap<usize, String>,
    collector: Option<Arc<Collector>>,
    /// The ids of the explode() calls returning a non-empty list.
    explode_calls: HashSet<usize>,
    /// The ids of the closures PHPStan types in an array literal without reading the callable they are passed as.
    late_array_closures: HashSet<usize>,
    types: Rc<TypeMap>,
}

impl ClosureTyper {
    /// Types the callbacks of every call in one variable scope, handing each
    /// nested function-like to its own walk. A lone body node is not itself
    /// matched, only what it holds. A variable array resolves only in a
    /// function, method or closure body.
    fn walk_scope<'t, 'a>(
        &self,
        body: &'t [Node<'a>],
        skip_top: bool,
        function_like: Option<&'t Node<'a>>,
        resolves_variables: bool,
        class_fqn: Option<&str>,
        decisions: &mut Decisions,
    ) {
        let parameter_names = match function_like {
            Some(Node::StmtFunction(function)) => scope_names(function.params.as_deref(), None),
            Some(Node::StmtClassMethod(method)) => scope_names(method.params.as_deref(), None),
            Some(Node::ExprClosure(closure)) => scope_names(closure.params.as_deref(), closure.uses.as_deref()),
            _ => HashSet::new(),
        };
        let current = Scope {
            body,
            function_like,
            parameter_names,
            resolves_variables,
            class_fqn,
        };
        for top in body {
            inspect(top, &mut |node| {
                if skip_top && std::ptr::eq(node, top) {
                    return true;
                }
                match node {
                    Node::StmtFunction(function) => {
                        let statements = function.stmts.as_deref().unwrap_or_default();
                        self.walk_scope(statements, false, Some(node), true, class_fqn, decisions);
                        false
                    }
                    Node::StmtClassMethod(method) => {
                        let class_fqn = self
                            .method_classes
                            .get(&(std::ptr::from_ref(&**method) as usize))
                            .map(String::as_str);
                        match &method.stmt {
                            Some(Node::StmtStmtList(list)) => {
                                let statements = list.stmts.as_deref().unwrap_or_default();
                                self.walk_scope(statements, false, Some(node), true, class_fqn, decisions);
                            }
                            Some(other) => {
                                self.walk_scope(
                                    std::slice::from_ref(other),
                                    true,
                                    Some(node),
                                    true,
                                    class_fqn,
                                    decisions,
                                );
                            }
                            None => {}
                        }
                        false
                    }
                    Node::ExprClosure(closure) => {
                        let statements = closure.stmts.as_deref().unwrap_or_default();
                        self.walk_scope(statements, false, Some(node), true, class_fqn, decisions);
                        false
                    }
                    Node::ExprArrowFunction(arrow) => {
                        if let Some(expr) = &arrow.expr {
                            self.walk_scope(std::slice::from_ref(expr), true, None, false, class_fqn, decisions);
                        }
                        false
                    }
                    Node::ExprFunctionCall(call) => {
                        self.type_callback(call, &current, decisions);
                        true
                    }
                    _ => true,
                }
            });
        }
    }

    fn type_callback<'t, 'a>(
        &self,
        call: &'t ExprFunctionCall<'a>,
        current: &Scope<'t, 'a, '_>,
        decisions: &mut Decisions,
    ) {
        let Some(part) = single_name_part(call.function.as_ref()) else {
            return;
        };
        let function_name = text(part.value).to_lowercase();
        let Some(definition) = callback_function(self.mode, &function_name) else {
            return;
        };
        if self.declared_functions.contains(&function_name) {
            return;
        }
        // Rector fills array_any() and array_all() callbacks from PHP 8.4
        if matches!(function_name.as_str(), "array_any" | "array_all")
            && self
                .php_version
                .is_some_and(|version| version.less(&Version::new(8, 4)))
        {
            return;
        }
        let arguments = call.args.as_deref().unwrap_or_default();
        if self.mode == Mode::Fill && function_name == "array_map" && arguments.len() > 2 {
            self.type_multi_array_map(arguments, current, decisions);
            return;
        }
        let Some(arguments) = arguments_by_parameter(arguments, definition) else {
            return;
        };

        let callback = arguments[definition.callback_index];
        let Some(parameters) = callback_parameters(callback) else {
            return;
        };
        if self.mode == Mode::Fill && function_name == "array_reduce" {
            let items = self.resolve_items(arguments[definition.array_index], current);
            let item_type = (items.1 == Resolution::Typed).then_some(items.0.as_str());
            self.type_carry(callback, parameters, arguments.get(2).copied(), item_type, decisions);
        }
        // Rector types the callback of array_filter(), usort() or array_walk()
        // only when it takes one parameter, an arrow function of array_map()
        // too, and an array_reduce() one never
        let is_arrow = matches!(callback, Node::ExprArrowFunction(_));
        if self.mode == Mode::Fill
            && (matches!(function_name.as_str(), "array_filter" | "usort" | "array_walk")
                || (is_arrow && function_name == "array_map"))
            && parameters.len() != 1
        {
            return;
        }
        if self.mode == Mode::Fill && is_arrow && function_name == "array_reduce" {
            return;
        }
        let value_parameter = [definition.value_parameter];
        let item_parameters = if definition.item_parameters.is_empty() {
            &value_parameter[..]
        } else {
            definition.item_parameters
        };
        let eligible: Vec<&Parameter<'_>> = item_parameters
            .iter()
            .filter_map(|index| match parameters.get(*index) {
                Some(Node::Parameter(parameter)) if self.is_eligible(parameter, callback) => Some(&**parameter),
                _ => None,
            })
            .collect();
        if eligible.is_empty() {
            return;
        }

        let (mut type_name, mut state) = self.resolve_items(arguments[definition.array_index], current);
        if self.mode == Mode::Fill
            && state != Resolution::Typed
            && !self.is_non_empty_list(arguments[definition.array_index])
            && let Some(inferred) = self.inferred_items(arguments[definition.array_index], current)
        {
            (type_name, state) = (inferred, Resolution::Typed);
        }
        for parameter in eligible {
            match self.mode {
                Mode::NarrowNullable => {
                    if state == Resolution::Typed && narrows(parameter, &type_name) {
                        decisions.insert(address(parameter), Change::DropNullable);
                    }
                }
                // Rector trusts the offset read unless the items are known to be
                // something other than arrays
                Mode::DimFetch => {
                    if self.holds_documented_objects(arguments[definition.array_index])
                        || self.may_hold_non_arrays(arguments[definition.array_index], current)
                        || self.flow_holds_non_arrays(arguments[definition.array_index])
                    {
                        continue;
                    }
                    // a null item read null safe works, so only arrays the flow pass proves are typed then
                    let null_safe = parameter_name(parameter)
                        .and_then(|name| offset_read(callback_body(callback), name))
                        .unwrap_or_default();
                    if null_safe && !self.flow_holds_arrays(arguments[definition.array_index]) {
                        continue;
                    }
                    if matches!(state, Resolution::Unknown | Resolution::Mixed)
                        || (state == Resolution::Typed && type_name == "array")
                    {
                        decisions.insert(address(parameter), Change::Type("array".to_string()));
                    }
                }
                Mode::Fill => {
                    // `(object) $row` or `(bool) $enabled` on a bool says the items may be
                    // something else, whatever the docblock claims
                    if state == Resolution::Typed && !is_cast_against(callback, parameter, &type_name) {
                        decisions.insert(address(parameter), Change::Type(type_name.clone()));
                    }
                }
            }
        }
    }

    /// Whether an expression is an array literal, or one the flow pass proves an array.
    fn is_array(&self, expr: &Node<'_>) -> bool {
        matches!(expr, Node::ExprArray(_))
            || self
                .types
                .documented(expr)
                .is_some_and(|found| found.kind() == flow::Kind::Array)
    }

    /// Whether the array is an explode() call, or a local holding one, that PHPStan proves returns a non-empty list,
    /// or one the flow pass proves non-empty.
    fn is_non_empty_list(&self, array_expr: &Node<'_>) -> bool {
        self.types.is_non_empty_array(array_expr)
            || self.explode_calls.contains(&node_id(array_expr))
            || self
                .types
                .value_id(array_expr)
                .is_some_and(|id| self.explode_calls.contains(&id))
    }

    /// The item type of an array the function builds itself.
    fn inferred_items<'t, 'a>(&self, array_expr: &'t Node<'a>, current: &Scope<'t, 'a, '_>) -> Option<String> {
        inferreditem::Scope {
            body: current.body,
            function_like: current.function_like?,
            class_fqn: current.class_fqn,
            collector: self.collector.as_deref(),
            declared_functions: &self.declared_functions,
            types: &self.types,
        }
        .item_type(array_expr, self.php_version.as_ref())
    }

    /// Types each parameter of an array_map() closure over several arrays from
    /// the array passed at its position.
    fn type_multi_array_map<'t, 'a>(
        &self,
        arguments: &'t [Node<'a>],
        current: &Scope<'t, 'a, '_>,
        decisions: &mut Decisions,
    ) {
        let mut expressions = Vec::new();
        for argument in arguments {
            let Node::Argument(argument) = argument else {
                return;
            };
            if argument.name.is_some() || argument.variadic_tkn.is_some() {
                return;
            }
            let Some(expr) = &argument.expr else {
                return;
            };
            expressions.push(expr);
        }
        let Some(Node::ExprClosure(closure)) = expressions.first() else {
            return;
        };
        let parameters = closure.params.as_deref().unwrap_or_default();
        for (position, array_expr) in expressions[1..].iter().enumerate() {
            let Some(parameter) = parameters.get(position) else {
                break;
            };
            let Node::Parameter(parameter) = parameter else {
                continue;
            };
            if !is_typeable_item(parameter) {
                continue;
            }
            let (mut type_name, mut state) = self.resolve_items(array_expr, current);
            if state != Resolution::Typed
                && let Some(inferred) = self.inferred_items(array_expr, current)
            {
                (type_name, state) = (inferred, Resolution::Typed);
            }
            if state == Resolution::Typed && !is_cast_against(expressions[0], parameter, &type_name) {
                decisions.insert(address(parameter), Change::Type(type_name));
            }
        }
    }

    /// Types the carry of a closure as the union of the initial literal's type
    /// and the builtin return type the callback declares or returns. Without
    /// an initial value, a carry the closure only appends to and returns is
    /// `?array`. Rector reads only closures here, no arrow function.
    fn type_carry(
        &self,
        callback: &Node<'_>,
        parameters: &[Node<'_>],
        initial: Option<&Node<'_>>,
        item_type: Option<&str>,
        decisions: &mut Decisions,
    ) {
        let Node::ExprClosure(closure) = callback else {
            return;
        };
        let Some(Node::Parameter(carry)) = parameters.first() else {
            return;
        };
        if !methodparam::is_typeable(carry) {
            return;
        }
        let nullable = self
            .php_version
            .is_none_or(|version| !version.less(&Version::new(7, 1)));
        // PHPStan reads the carry as the initial value, so a carry written by offset returns an array, unless the
        // closure sits in an array literal where PHPStan reads the carry as mixed
        if closure.return_type.is_none()
            && !self.late_array_closures.contains(&node_id(callback))
            && parameter_name(carry).is_some_and(|name| only_offset_written_and_returned(callback_body(callback), name))
        {
            let type_name = match initial {
                None if nullable => "?array",
                Some(initial) if self.is_array(initial) => "array",
                _ => return,
            };
            decisions.insert(address(carry), Change::Type(type_name.to_string()));
            return;
        }
        // without an initial value, the carry of the first call is null
        let initial_type = match initial {
            None if nullable => "null",
            None => return,
            Some(Node::ScalarLnumber(_)) => "int",
            Some(Node::ScalarDnumber(_)) => "float",
            Some(Node::ScalarString(_)) => "string",
            Some(Node::ExprArray(_)) => "array",
            Some(Node::ExprConstFetch(fetch)) if is_boolean_constant(fetch) => "bool",
            _ => return,
        };
        let return_name = match closure.return_type.as_ref() {
            None => inferred_return_type(callback)
                .or_else(|| carry_passing_return_type(closure, item_type, initial.is_some(), &self.types)),
            Some(return_type) => type_text(return_type),
        };
        let Some(return_name) = return_name else {
            return;
        };
        let builtin = return_name
            .strip_prefix('?')
            .unwrap_or(&return_name)
            .split('|')
            .all(|member| {
                matches!(
                    member.to_lowercase().as_str(),
                    "int" | "float" | "string" | "bool" | "array" | "false" | "null"
                )
            });
        if !builtin {
            return;
        }
        let type_name = if initial.is_none() {
            nullable_type(&return_name, self.php_version.as_ref())
        } else {
            merge_types(&[initial_type.to_string(), return_name], self.php_version.as_ref())
        };
        if let Some(type_name) = type_name {
            decisions.insert(address(carry), Change::Type(type_name));
        }
    }

    /// Whether the array is `$this->items` whose `@var` documents items that
    /// are not arrays, e.g. `ColumnDefinition[]`.
    fn holds_documented_objects(&self, array_expr: &Node<'_>) -> bool {
        let Node::ExprPropertyFetch(fetch) = array_expr else {
            return false;
        };
        if !matches!(&fetch.var, Some(Node::ExprVariable(variable)) if is_named(variable, "$this")) {
            return false;
        }
        let Some(type_text) = identifier_name(fetch.prop.as_ref())
            .and_then(|name| self.property_types.get(name))
            .and_then(Option::as_deref)
        else {
            return false;
        };
        let Some(array_type) = arraydoc::parse_doc(type_text, Some(&self.imports)) else {
            return false;
        };
        if !matches!(array_type.kind, Kind::Array | Kind::List) {
            return false;
        }
        let (item, state) = self.item_text(array_type.item.as_deref());
        state == Resolution::Opaque || (state == Resolution::Typed && item != "array")
    }

    /// Whether the array is maybe not an array of arrays, as Rector reads it once
    /// null and false are removed: a local assigned a list of strings once, e.g.
    /// from preg_split(), or a parameter an `iterable` type or a `@param` union
    /// with a non-array member, e.g. `list<string>|string`, describes.
    fn may_hold_non_arrays<'t, 'a>(&self, array_expr: &'t Node<'a>, current: &Scope<'t, 'a, '_>) -> bool {
        let Node::ExprVariable(variable) = array_expr else {
            return false;
        };
        let (Some(name), Some(function_like)) = (identifier_name(variable.name.as_ref()), current.function_like) else {
            return false;
        };
        if !current.resolves_variables {
            return false;
        }
        if !current.parameter_names.contains(name) {
            if count_writes_in(current.body, name) != 1 {
                return false;
            }
            let Some(Node::StmtExpression(statement)) = assignment_statement(current.body, name) else {
                return false;
            };
            let Some(Node::ExprAssign(assign)) = &statement.expr else {
                return false;
            };
            let Some(Node::ExprFunctionCall(call)) = &assign.expr else {
                return false;
            };
            return single_name_part(call.function.as_ref()).is_some_and(|part| {
                let function_name = text(part.value).to_lowercase();
                STRING_LIST_FUNCTIONS.contains(&function_name.as_str())
                    && !self.declared_functions.contains(&function_name)
            });
        }
        if current.body.iter().any(|statement| is_written(statement, name)) {
            return false;
        }
        let Some(parameter) = parameter_named(function_like, name) else {
            return false;
        };
        if parameter.ampersand_tkn.is_some() || parameter.variadic_tkn.is_some() {
            return false;
        }
        let native = match &parameter.r#type {
            Some(Node::Nullable(nullable)) => nullable.expr.as_ref(),
            native => native.as_ref(),
        };
        let is_iterable = match native {
            None => false,
            Some(type_node @ Node::Name(_)) if name_text(type_node).eq_ignore_ascii_case("iterable") => true,
            // other native types are read as before
            Some(_) => return false,
        };
        match doc_tag(leading_token(function_like), "@param", name, &mut HashSet::new()) {
            Some(type_text) => has_non_array_member(&type_text),
            None => is_iterable,
        }
    }

    /// Whether the flow pass proves the array maybe something else once null and false are left out, or its items
    /// maybe something other than arrays, as Rector's `hasNonArrayItems()` reads them.
    fn flow_holds_non_arrays(&self, array_expr: &Node<'_>) -> bool {
        let Some(known) = self.types.documented(array_expr) else {
            return false;
        };
        known
            .atoms()
            .iter()
            .filter(|atom| !matches!(atom, Atom::Null | Atom::False))
            .any(|atom| match atom {
                Atom::Array(items) => items
                    .as_ref()
                    .and_then(|items| items.value.as_ref())
                    .is_some_and(|value| !value.atoms().iter().all(Atom::is_array)),
                // a `@param` may document an iterable as an array, see may_hold_non_arrays()
                Atom::Iterable(_) => false,
                _ => true,
            })
    }

    /// Whether the flow pass proves the array holds arrays only.
    fn flow_holds_arrays(&self, array_expr: &Node<'_>) -> bool {
        self.types.documented(array_expr).is_some_and(|known| {
            known.atoms().iter().all(|atom| match atom {
                Atom::Array(Some(items)) => items
                    .value
                    .as_ref()
                    .is_some_and(|value| value.atoms().iter().all(Atom::is_array)),
                _ => false,
            })
        })
    }

    /// Whether the rule's mode may change the item parameter.
    fn is_eligible(&self, parameter: &Parameter<'_>, callback: &Node<'_>) -> bool {
        match self.mode {
            Mode::NarrowNullable => {
                matches!(parameter.r#type, Some(Node::Nullable(_)))
                    && parameter.default_value.is_none()
                    && parameter.ampersand_tkn.is_none()
                    && parameter.variadic_tkn.is_none()
            }
            Mode::DimFetch => {
                is_typeable_item(parameter)
                    && parameter_name(parameter)
                        .is_some_and(|name| offset_read(callback_body(callback), name).is_some())
            }
            Mode::Fill => is_typeable_item(parameter),
        }
    }

    /// The item type of an array expression: a literal, a local assigned one
    /// literal, a variable typed by a docblock, array_keys() or array_values()
    /// of such a variable, or a native call returning a list of strings.
    fn resolve_items<'t, 'a>(&self, array_expr: &'t Node<'a>, current: &Scope<'t, 'a, '_>) -> Items {
        // Rector reads a non-empty array as an array of mixed, but the offset read of an item PHPStan natively
        // knows a string
        if self.mode != Mode::DimFetch && self.is_non_empty_list(array_expr) {
            return unresolved(Resolution::Mixed);
        }
        let items = self.read_items(array_expr, current);
        if items.1 == Resolution::Typed {
            return items;
        }
        match self.flow_items(array_expr) {
            flow @ (_, Resolution::Typed) => flow,
            _ => items,
        }
    }

    /// The items of an array whose type the flow pass proves, as PHPStan's `getType` reads it: typed when each item
    /// type can be declared, else still unknown.
    fn flow_items(&self, array_expr: &Node<'_>) -> Items {
        let mut members = Vec::new();
        for atom in self.types.documented(array_expr).map(Type::atoms).unwrap_or_default() {
            match atom {
                // a class-string is declared string, an array of known items array
                Atom::Array(Some(items)) if let Some(value) = &items.value => {
                    for member in value.members() {
                        let member = if member.starts_with("class-string") {
                            "string".to_string()
                        } else if member.starts_with("array") || member.starts_with("non-empty-array") {
                            "array".to_string()
                        } else {
                            member
                        };
                        if !members.contains(&member) {
                            members.push(member);
                        }
                    }
                }
                _ => return unresolved(Resolution::Unknown),
            }
        }
        let declarable = |member: &String| {
            matches!(member.as_str(), "null" | "bool" | "int" | "float" | "string" | "array")
                || (member.starts_with('\\') && !member.contains(['<', '{']))
        };
        match type_text_of(&members).filter(|_| members.iter().all(declarable)) {
            Some(type_text) => (type_text, Resolution::Typed),
            None => unresolved(Resolution::Unknown),
        }
    }

    fn read_items<'t, 'a>(&self, array_expr: &'t Node<'a>, current: &Scope<'t, 'a, '_>) -> Items {
        match array_expr {
            Node::ExprArray(array) => match item_type(array) {
                Some(type_name) => (type_name.to_string(), Resolution::Typed),
                None => unresolved(Resolution::Opaque),
            },
            Node::ExprVariable(variable) => {
                if !current.resolves_variables {
                    return unresolved(Resolution::Unknown);
                }
                if let Some(literal) = self.only_array_literal(current.body, variable, &current.parameter_names) {
                    return match item_type(literal) {
                        Some(type_name) => (type_name.to_string(), Resolution::Typed),
                        None => unresolved(Resolution::Opaque),
                    };
                }
                match self.documented_array(variable, current) {
                    Ok(array_type) => self.item_text(array_type.as_array().item.as_deref()),
                    Err(state) => unresolved(state),
                }
            }
            Node::ExprFunctionCall(call) => self.resolve_call_items(call, current),
            Node::ExprClassConstFetch(fetch) => match self.self_constant(fetch) {
                Some(ConstantArray {
                    items: Some(type_name), ..
                }) => (type_name.clone(), Resolution::Typed),
                _ => unresolved(Resolution::Unknown),
            },
            Node::ExprTernary(ternary) => {
                // `$items ?: []` keeps the truthy value, else an empty array
                if ternary.if_true.is_some() || !is_empty_array_literal(ternary.if_false.as_ref()) {
                    return unresolved(Resolution::Unknown);
                }
                match ternary
                    .cond
                    .as_ref()
                    .and_then(|cond| self.failable_array_item_class(cond, current))
                {
                    Some(item_class) => (format!("\\{item_class}"), Resolution::Typed),
                    None => unresolved(Resolution::Unknown),
                }
            }
            _ => unresolved(Resolution::Unknown),
        }
    }

    /// The array literal a `self::` constant holds.
    fn self_constant(&self, fetch: &ExprClassConstFetch<'_>) -> Option<&ConstantArray> {
        let is_self =
            matches!(&fetch.class, Some(class @ Node::Name(_)) if name_text(class).eq_ignore_ascii_case("self"));
        if !is_self {
            return None;
        }
        self.constant_items.get(identifier_name(fetch.r#const.as_ref())?)
    }

    fn resolve_call_items<'t, 'a>(&self, call: &'t ExprFunctionCall<'a>, current: &Scope<'t, 'a, '_>) -> Items {
        let Some(part) = single_name_part(call.function.as_ref()) else {
            return unresolved(Resolution::Unknown);
        };
        let name = text(part.value).to_lowercase();
        if self.declared_functions.contains(&name) {
            return unresolved(Resolution::Unknown);
        }
        if MAYBE_EMPTY_STRING_LIST_FUNCTIONS.contains(&name.as_str()) || name == "explode" {
            return ("string".to_string(), Resolution::Typed);
        }
        let arguments = call.args.as_deref().unwrap_or_default();
        if name == "range" {
            return if is_int_range(arguments) {
                ("int".to_string(), Resolution::Typed)
            } else {
                unresolved(Resolution::Unknown)
            };
        }
        if (name != "array_keys" && name != "array_values") || arguments.len() != 1 {
            return unresolved(Resolution::Unknown);
        }
        let Node::Argument(argument) = &arguments[0] else {
            return unresolved(Resolution::Unknown);
        };
        if argument.name.is_some() || argument.variadic_tkn.is_some() {
            return unresolved(Resolution::Unknown);
        }
        if let Some(constant @ Node::ExprClassConstFetch(fetch)) = &argument.expr {
            if name == "array_values" {
                return self.read_items(constant, current);
            }
            return match self.self_constant(fetch) {
                Some(ConstantArray { keys: Some(keys), .. })
                    if !keys.contains('|')
                        || !self
                            .php_version
                            .is_some_and(|version| version.less(&Version::new(8, 0))) =>
                {
                    (keys.clone(), Resolution::Typed)
                }
                _ => unresolved(Resolution::Unknown),
            };
        }
        let Some(Node::ExprVariable(variable)) = &argument.expr else {
            return unresolved(Resolution::Unknown);
        };
        if !current.resolves_variables {
            return unresolved(Resolution::Unknown);
        }
        let array_type = match self.documented_array(variable, current) {
            Ok(array_type) => array_type.as_array(),
            Err(state) => return unresolved(state),
        };
        if name == "array_keys" {
            return match array_type.key.as_deref() {
                None => ("int|string".to_string(), Resolution::Typed),
                Some(key) => self.item_text(Some(key)),
            };
        }
        self.item_text(array_type.item.as_deref())
    }

    /// The item class of a native method returning an array or false/null on
    /// failure - `$xml->xpath()` on a typed parameter - called directly or
    /// assigned to a local once.
    fn failable_array_item_class<'t, 'a>(
        &self,
        expr: &'t Node<'a>,
        current: &Scope<'t, 'a, '_>,
    ) -> Option<&'static str> {
        let mut expr = expr;
        if let Node::ExprVariable(variable) = expr {
            let name = identifier_name(variable.name.as_ref())?;
            if !current.resolves_variables
                || current.parameter_names.contains(name)
                || count_writes_in(current.body, name) != 1
            {
                return None;
            }
            let Some(Node::StmtExpression(statement)) = assignment_statement(current.body, name) else {
                return None;
            };
            let Some(Node::ExprAssign(assign)) = &statement.expr else {
                return None;
            };
            expr = assign.expr.as_ref()?;
        }
        let Node::ExprMethodCall(call) = expr else {
            return None;
        };
        let method_name = identifier_name(call.method.as_ref())?;
        let Some(Node::ExprVariable(object)) = &call.var else {
            return None;
        };
        let object_name = identifier_name(object.name.as_ref())?;
        if !current.parameter_names.contains(object_name)
            || current.body.iter().any(|statement| is_written(statement, object_name))
        {
            return None;
        }
        let parameter = parameter_named(current.function_like?, object_name)?;
        let type_node = parameter.r#type.as_ref()?;
        let mut class_name = name_text(type_node);
        if matches!(type_node, Node::NameFullyQualified(_)) {
            class_name = format!("\\{class_name}");
        }
        let resolved = self.imports.resolve(&class_name)?;
        method_array_item_type(&resolved, method_name)
    }

    /// The array type a docblock gives a variable: the `@param` tag of the
    /// enclosing function-like for an `array` or untyped parameter it never writes, or the `@var`
    /// tag above the variable's one assignment. Err tells how much is known.
    fn documented_array(
        &self,
        variable: &ExprVariable<'_>,
        current: &Scope<'_, '_, '_>,
    ) -> Result<arraydoc::Type, Resolution> {
        let name = identifier_name(variable.name.as_ref()).ok_or(Resolution::Unknown)?;
        let function_like = current.function_like.ok_or(Resolution::Unknown)?;

        let mut templates = HashSet::new();
        // an untyped parameter documented anything but an array is read as before
        let mut unknown_unless_array = Resolution::Opaque;
        let found = if current.parameter_names.contains(name) {
            if current.body.iter().any(|statement| is_written(statement, name)) {
                return Err(Resolution::Unknown);
            }
            let parameter = parameter_named(function_like, name).ok_or(Resolution::Unknown)?;
            if parameter.ampersand_tkn.is_some() || parameter.variadic_tkn.is_some() {
                return Err(Resolution::Unknown);
            }
            // PHPStan reads the `@param` of an `array` parameter or an untyped one, which a null default makes nullable
            let is_array = match &parameter.r#type {
                Some(Node::Identifier(native)) => text(native.value).eq_ignore_ascii_case("array"),
                Some(_) => false,
                None => !parameter.default_value.as_ref().is_some_and(nullargument::is_null),
            };
            if !is_array {
                return Err(Resolution::Unknown);
            }
            if parameter.r#type.is_none() {
                unknown_unless_array = Resolution::Unknown;
            }
            doc_tag(leading_token(function_like), "@param", name, &mut templates)
        } else {
            if count_writes_in(current.body, name) != 1 {
                return Err(Resolution::Unknown);
            }
            let statement = assignment_statement(current.body, name).ok_or(Resolution::Unknown)?;
            doc_tag(leading_token(statement), "@var", name, &mut templates)
        };
        let type_text = found.ok_or(Resolution::Unknown)?;

        let array_type = arraydoc::parse_doc(&type_text, Some(&self.imports)).ok_or(unknown_unless_array)?;
        if !matches!(array_type.kind, Kind::Array | Kind::List) || uses_template(Some(&array_type), &templates) {
            return Err(unknown_unless_array);
        }
        Ok(array_type)
    }

    /// Renders an item type as a parameter type, Mixed for an item of any type
    /// and Opaque for one no parameter type spells.
    fn item_text(&self, item: Option<&arraydoc::Type>) -> Items {
        let Some(item) = item.filter(|item| item.kind != Kind::Mixed) else {
            return unresolved(Resolution::Mixed);
        };
        let members = if item.kind == Kind::Union {
            item.members.as_slice()
        } else {
            std::slice::from_ref(item)
        };
        let mut texts = Vec::new();
        let mut nullable = false;
        for member in members {
            match member.kind {
                Kind::Scalar => match member.name.as_str() {
                    "null" => nullable = true,
                    "string" | "int" | "float" | "bool" => texts.push(member.name.clone()),
                    _ => return unresolved(Resolution::Opaque),
                },
                Kind::Object => texts.push(format!("\\{}", member.name)),
                Kind::Array | Kind::List => texts.push("array".to_string()),
                Kind::Mixed => return unresolved(Resolution::Mixed),
                _ => return unresolved(Resolution::Opaque),
            }
        }
        match texts.len() {
            0 => return unresolved(Resolution::Opaque),
            1 if nullable => return (format!("?{}", texts[0]), Resolution::Typed),
            1 => return (texts.remove(0), Resolution::Typed),
            _ => {}
        }
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 0)))
        {
            return unresolved(Resolution::Opaque);
        }
        if nullable {
            texts.push("null".to_string());
        }
        (texts.join("|"), Resolution::Typed)
    }

    /// The array literal a local variable is assigned, when that is its only
    /// write in the scope and every other mention only reads it by value.
    fn only_array_literal<'t, 'a>(
        &self,
        scope_body: &'t [Node<'a>],
        variable: &ExprVariable<'_>,
        parameter_names: &HashSet<&str>,
    ) -> Option<&'t ExprArray<'a>> {
        let name = identifier_name(variable.name.as_ref())?;
        if parameter_names.contains(name) || name == "$this" || scope_body.iter().any(has_hidden_access) {
            return None;
        }

        let mut literal = None;
        let mut assignments = 0;
        let mut safe = HashSet::new();
        let mut mentions = Vec::new();
        let named_address = |expr: Option<&Node<'_>>| match expr {
            Some(Node::ExprVariable(candidate)) if is_named(candidate, name) => {
                Some(std::ptr::from_ref::<ExprVariable<'_>>(candidate) as usize)
            }
            _ => None,
        };

        for statement in scope_body {
            inspect(statement, &mut |node| {
                match node {
                    Node::StmtFunction(_) | Node::StmtClass(_) | Node::ExprArrowFunction(_) => return false,
                    Node::ExprClosure(closure) => {
                        for used in closure.uses.iter().flatten() {
                            let Node::ExprClosureUse(used) = used else {
                                continue;
                            };
                            if let Some(candidate) = named_address(used.var.as_ref()) {
                                mentions.push(candidate);
                                if used.ampersand_tkn.is_none() {
                                    safe.insert(candidate);
                                }
                            }
                        }
                        return false;
                    }
                    Node::ExprAssign(assign) => {
                        if let Some(target) = named_address(assign.var.as_ref())
                            && let Some(Node::ExprArray(array)) = &assign.expr
                        {
                            assignments += 1;
                            literal = Some(&**array);
                            safe.insert(target);
                        }
                    }
                    Node::ExprFunctionCall(call) => {
                        if let Some(part) = single_name_part(call.function.as_ref())
                            && self.is_reading_function(text(part.value))
                        {
                            for argument in call.args.iter().flatten() {
                                if let Node::Argument(argument) = argument
                                    && argument.variadic_tkn.is_none()
                                {
                                    safe.extend(named_address(argument.expr.as_ref()));
                                }
                            }
                        }
                    }
                    Node::StmtForeach(foreach) => {
                        if foreach.ampersand_tkn.is_none() {
                            safe.extend(named_address(foreach.expr.as_ref()));
                        }
                    }
                    Node::StmtReturn(statement) => safe.extend(named_address(statement.expr.as_ref())),
                    Node::ExprVariable(_) => mentions.extend(named_address(Some(node))),
                    _ => {}
                }
                true
            });
        }

        if assignments != 1 || mentions.iter().any(|mention| !safe.contains(mention)) {
            return None;
        }
        literal
    }

    fn is_reading_function(&self, name: &str) -> bool {
        let lowered = name.to_lowercase();
        READING_FUNCTIONS.contains(&lowered.as_str()) && !self.declared_functions.contains(&lowered)
    }
}

/// Whether a docblock type has a member other than an array, null, false or
/// mixed, e.g. `string` in `list<string>|string` or `iterable<string>`.
fn has_non_array_member(type_text: &str) -> bool {
    let mut members = Vec::new();
    let (mut depth, mut start) = (0usize, 0);
    for (index, character) in type_text.char_indices() {
        match character {
            '<' | '{' | '(' => depth += 1,
            '>' | '}' | ')' => depth = depth.saturating_sub(1),
            '|' if depth == 0 => {
                members.push(&type_text[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    members.push(&type_text[start..]);
    let members: Vec<String> = members
        .iter()
        .map(|member| member.trim().trim_start_matches('?').to_lowercase())
        .collect();
    // a union with mixed is mixed, its items are typed as before
    if members.iter().any(|member| member == "mixed") {
        return false;
    }
    members.iter().any(|member| {
        let generic = member.split(['<', '{']).next().unwrap_or_default();
        !(member == "null"
            || member == "false"
            || member.ends_with("[]")
            || matches!(generic, "array" | "list" | "non-empty-array" | "non-empty-list"))
    })
}

/// Whether `?T` narrows to the item type: T is it and has a token to carry the
/// question mark's trivia.
fn narrows(parameter: &Parameter<'_>, type_name: &str) -> bool {
    let Some(Node::Nullable(nullable)) = &parameter.r#type else {
        return false;
    };
    let Some(inner) = &nullable.expr else {
        return false;
    };
    type_text(inner).is_some_and(|inner_name| inner_name.eq_ignore_ascii_case(type_name))
        && leading_token(inner).is_some()
}

fn parameter_name<'a>(parameter: &Parameter<'a>) -> Option<&'a str> {
    let Some(Node::ExprVariable(variable)) = &parameter.var else {
        return None;
    };
    identifier_name(variable.name.as_ref())
}

fn callback_body<'t, 'a>(callback: &'t Node<'a>) -> &'t [Node<'a>] {
    match callback {
        Node::ExprArrowFunction(arrow) => arrow.expr.as_slice(),
        Node::ExprClosure(closure) => closure.stmts.as_deref().unwrap_or_default(),
        _ => &[],
    }
}

/// Whether the callback body reads an offset of the variable, `$item['key']`, and
/// never checks it with is_array() or instanceof, as Rector reads it, nor
/// reassigns it: `Some(true)` when it reads an offset null safe with `??`, `??=`,
/// isset() or empty(), as a null item then works. Nested functions and classes are
/// their own scope.
fn offset_read(body: &[Node<'_>], name: &str) -> Option<bool> {
    let mut reads_offset = false;
    let mut guarded = false;
    let mut null_safe = false;
    let is_variable =
        |expr: Option<&Node<'_>>| matches!(expr, Some(Node::ExprVariable(variable)) if is_named(variable, name));
    for statement in body {
        inspect(statement, &mut |node| {
            match node {
                Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => {
                    return false;
                }
                Node::ExprArrayDimFetch(fetch) if is_variable(fetch.var.as_ref()) => reads_offset = true,
                Node::ExprInstanceOf(instance_of) => guarded |= is_variable(instance_of.expr.as_ref()),
                Node::ExprBinaryCoalesce(coalesce) => null_safe |= reads_offset_of(coalesce.left.as_ref(), name),
                Node::ExprAssignCoalesce(assign) => null_safe |= reads_offset_of(assign.var.as_ref(), name),
                Node::ExprEmpty(empty) => null_safe |= reads_offset_of(empty.expr.as_ref(), name),
                Node::ExprIsset(isset) => {
                    null_safe |= isset
                        .vars
                        .as_deref()
                        .unwrap_or_default()
                        .iter()
                        .any(|var| reads_offset_of(Some(var), name));
                }
                Node::ExprFunctionCall(call) => {
                    let checks_array = single_name_part(call.function.as_ref())
                        .is_some_and(|part| text(part.value).eq_ignore_ascii_case("is_array"));
                    if checks_array
                        && let Some(Node::Argument(argument)) = call.args.as_deref().unwrap_or_default().first()
                    {
                        guarded |= is_variable(argument.expr.as_ref());
                    }
                }
                _ => {}
            }
            true
        });
    }
    let reassigned = body.iter().any(|statement| is_written(statement, name));
    (reads_offset && !guarded && !reassigned).then_some(null_safe)
}

/// Whether the expression reads an offset of the variable, `$item['a']['b']`.
fn reads_offset_of(expr: Option<&Node<'_>>, name: &str) -> bool {
    let mut current = expr;
    let mut is_offset = false;
    while let Some(Node::ExprArrayDimFetch(fetch)) = current {
        is_offset = true;
        current = fetch.var.as_ref();
    }
    is_offset && matches!(current, Some(Node::ExprVariable(variable)) if is_named(variable, name))
}

/// The call's argument expressions in native parameter order, a named argument
/// placed at the parameter it names, when the call passes one of the expected
/// argument counts with no spread and no unknown or repeated name.
fn arguments_by_parameter<'t, 'a>(
    arguments: &'t [Node<'a>],
    definition: &CallbackFunction,
) -> Option<Vec<&'t Node<'a>>> {
    if !definition.argument_counts.contains(&arguments.len()) {
        return None;
    }
    let mut expressions = vec![None; arguments.len()];
    for (position, argument) in arguments.iter().enumerate() {
        let Node::Argument(argument) = argument else {
            return None;
        };
        if argument.variadic_tkn.is_some() {
            return None;
        }
        let expr = argument.expr.as_ref()?;
        let index = match &argument.name {
            Some(name) => {
                let name = identifier_name(Some(name))?;
                definition.parameter_names.iter().position(|each| *each == name)?
            }
            None => position,
        };
        let slot = expressions.get_mut(index)?;
        if slot.is_some() {
            return None;
        }
        *slot = Some(expr);
    }
    expressions.into_iter().collect()
}

fn callback_parameters<'t, 'a>(callback: &'t Node<'a>) -> Option<&'t [Node<'a>]> {
    match callback {
        Node::ExprClosure(closure) => Some(closure.params.as_deref().unwrap_or_default()),
        Node::ExprArrowFunction(arrow) => Some(arrow.params.as_deref().unwrap_or_default()),
        _ => None,
    }
}

/// The item type of each class constant of the file assigned an array
/// literal; a name several classes declare maps to None.
fn constant_items(root: &Node<'_>) -> HashMap<String, ConstantArray> {
    let mut items: HashMap<String, ConstantArray> = HashMap::new();
    let mut declared = HashSet::new();
    inspect(root, &mut |node| {
        let statements = match node {
            Node::StmtClass(class) => &class.stmts,
            Node::StmtTrait(declaration) => &declaration.stmts,
            Node::StmtInterface(declaration) => &declaration.stmts,
            Node::StmtEnum(declaration) => &declaration.stmts,
            _ => return true,
        };
        for statement in statements.iter().flatten() {
            let Node::StmtClassConstList(list) = statement else {
                continue;
            };
            for constant in list.consts.iter().flatten() {
                let Node::StmtConstant(constant) = constant else {
                    continue;
                };
                let Some(name) = identifier_name(constant.name.as_ref()) else {
                    continue;
                };
                let array = match &constant.expr {
                    Some(Node::ExprArray(array)) => ConstantArray {
                        items: item_type(array).map(str::to_string),
                        keys: key_type(array),
                    },
                    _ => ConstantArray::default(),
                };
                if declared.insert(name.to_string()) {
                    items.insert(name.to_string(), array);
                } else {
                    items.insert(name.to_string(), ConstantArray::default());
                }
            }
        }
        true
    });
    items
}

/// The `@var` type of every documented property of the file, None for a name
/// several classes declare.
fn property_types(root: &Node<'_>) -> HashMap<String, Option<String>> {
    let mut types: HashMap<String, Option<String>> = HashMap::new();
    inspect(root, &mut |node| {
        if let Node::StmtPropertyList(list) = node {
            for property in list.props.iter().flatten() {
                let Node::StmtProperty(property) = property else {
                    continue;
                };
                let Some(Node::ExprVariable(variable)) = &property.var else {
                    continue;
                };
                let Some(name) = identifier_name(variable.name.as_ref()) else {
                    continue;
                };
                let documented = doc_tag(leading_token(node), "@var", name, &mut HashSet::new());
                types
                    .entry(name.trim_start_matches('$').to_string())
                    .and_modify(|known| *known = None)
                    .or_insert(documented);
            }
        }
        true
    });
    types
}

/// The fully qualified name of the class declaring each method, by the method's address.
fn method_classes(root: &Node<'_>) -> HashMap<usize, String> {
    let mut classes = HashMap::new();
    inspect(root, &mut |node| {
        if let Node::StmtClass(class) = node
            && let Some(class_fqn) = attributes_resolved_name(&class.attributes)
        {
            for statement in class.stmts.iter().flatten() {
                if let Node::StmtClassMethod(method) = statement {
                    classes.insert(std::ptr::from_ref(&**method) as usize, class_fqn.to_string());
                }
            }
        }
        true
    });
    classes
}

/// Whether the callback casts its parameter to a type holding the one it should
/// already have, e.g. `(bool) $enabled` on a bool, or an object item to an object.
fn is_cast_against(callback: &Node<'_>, parameter: &Parameter<'_>, type_name: &str) -> bool {
    let Some(name) = parameter_name(parameter) else {
        return false;
    };
    let type_name = type_name.strip_prefix('?').unwrap_or(type_name);
    let is_class = type_name.split('|').all(|member| member.starts_with('\\'));
    let mut found = false;
    for statement in callback_body(callback) {
        inspect(statement, &mut |node| {
            let cast_expr = match (type_name, node) {
                (_, Node::ExprCastObject(cast)) if is_class => &cast.expr,
                ("array", Node::ExprCastArray(cast)) => &cast.expr,
                ("bool", Node::ExprCastBool(cast)) => &cast.expr,
                ("int", Node::ExprCastInt(cast)) => &cast.expr,
                ("float", Node::ExprCastDouble(cast)) => &cast.expr,
                ("string", Node::ExprCastString(cast)) => &cast.expr,
                _ => return !found,
            };
            if matches!(cast_expr, Some(Node::ExprVariable(variable)) if is_named(variable, name)) {
                found = true;
            }
            !found
        });
    }
    found
}

/// Whether the parameter has no type and no default, by reference or not, as Rector types either.
fn is_typeable_item(parameter: &Parameter<'_>) -> bool {
    if parameter.ampersand_tkn.is_none() {
        return methodparam::is_typeable(parameter);
    }
    let is_plain_variable = matches!(
        &parameter.var,
        Some(Node::ExprVariable(variable)) if matches!(&variable.name, Some(Node::Identifier(name)) if name.identifier_tkn.is_some())
    );
    is_plain_variable
        && parameter.default_value.is_none()
        && parameter.r#type.is_none()
        && parameter.variadic_tkn.is_none()
}

/// Whether a range() call takes two int bounds - integer literals or
/// count() calls - and no step, so it lists ints.
fn is_int_range(arguments: &[Node<'_>]) -> bool {
    arguments.len() == 2
        && arguments.iter().all(|argument| {
            let Node::Argument(argument) = argument else {
                return false;
            };
            if argument.name.is_some() || argument.variadic_tkn.is_some() {
                return false;
            }
            match &argument.expr {
                Some(Node::ScalarLnumber(number)) => integer_type(text(number.value)).is_some(),
                Some(Node::ExprFunctionCall(call)) => single_name_part(call.function.as_ref())
                    .is_some_and(|part| text(part.value).eq_ignore_ascii_case("count")),
                _ => false,
            }
        })
}

/// The one type every item of a non-empty array literal has.
fn item_type<'a>(array: &ExprArray<'a>) -> Option<&'a str> {
    let mut type_name = None;
    for item in array.items.iter().flatten() {
        let Node::ExprArrayItem(item) = item else {
            return None;
        };
        if item.ellipsis_tkn.is_some() || item.ampersand_tkn.is_some() {
            return None;
        }
        // the slot after a trailing comma
        let Some(value) = &item.val else {
            continue;
        };
        let value_type = literal_type(value)?;
        if type_name.is_some_and(|type_name| type_name != value_type) {
            return None;
        }
        type_name = Some(value_type);
    }
    type_name
}

/// The types of the keys of an array literal in order of appearance, as PHP casts them: a decimal integer string
/// is an int key.
fn key_type(array: &ExprArray<'_>) -> Option<String> {
    let mut types: Vec<&str> = Vec::new();
    for item in array.items.iter().flatten() {
        let Node::ExprArrayItem(item) = item else {
            return None;
        };
        if item.val.is_none() {
            continue;
        }
        if item.ellipsis_tkn.is_some() {
            return None;
        }
        let key_type = match &item.key {
            None | Some(Node::ScalarLnumber(_)) => "int",
            Some(Node::ScalarString(string)) => {
                let (value, _) = phpstring::decode(string.value.unwrap_or_default())?;
                if std::str::from_utf8(&value).is_ok_and(is_integer_key) {
                    "int"
                } else {
                    "string"
                }
            }
            Some(_) => return None,
        };
        if !types.contains(&key_type) {
            types.push(key_type);
        }
    }
    (!types.is_empty()).then(|| types.join("|"))
}

/// Whether PHP reads a string key as an int: a decimal integer without a leading zero or plus sign.
fn is_integer_key(value: &str) -> bool {
    let digits = value.strip_prefix('-').unwrap_or(value);
    !digits.is_empty()
        && digits.bytes().all(|byte| byte.is_ascii_digit())
        && (digits == "0" || !digits.starts_with('0'))
        && value != "-0"
        && value.parse::<i64>().is_ok()
}

/// The type a literal value has whatever runs around it.
fn literal_type<'a>(expr: &Node<'a>) -> Option<&'a str> {
    match expr {
        Node::ScalarLnumber(number) => integer_type(text(number.value)),
        Node::ExprUnaryMinus(minus) => match &minus.expr {
            Some(Node::ScalarLnumber(number)) => integer_type(text(number.value)),
            _ => None,
        },
        Node::ScalarDnumber(_) => Some("float"),
        Node::ScalarString(_) | Node::ScalarEncapsed(_) | Node::ScalarHeredoc(_) => Some("string"),
        Node::ExprArray(_) => Some("array"),
        Node::ExprConstFetch(fetch) => is_boolean_constant(fetch).then_some("bool"),
        Node::ExprNew(_) => expression_type(expr),
        Node::ExprClassConstFetch(fetch) => (matches!(&fetch.class, Some(Node::Name(_) | Node::NameFullyQualified(_)))
            && identifier_name(fetch.r#const.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("class")))
        .then_some("string"),
        _ => None,
    }
}

/// int for an integer literal that fits; a larger one is a float at runtime.
fn integer_type(value: &str) -> Option<&'static str> {
    let lower = value.replace('_', "").to_ascii_lowercase();
    let (radix, digits) = if let Some(rest) = lower.strip_prefix("0x") {
        (16, rest)
    } else if let Some(rest) = lower.strip_prefix("0b") {
        (2, rest)
    } else if let Some(rest) = lower.strip_prefix("0o") {
        (8, rest)
    } else if lower.len() > 1 && lower.starts_with('0') {
        (8, &lower[1..])
    } else {
        (10, lower.as_str())
    };
    (!digits.is_empty()
        && digits.chars().all(|digit| digit.is_digit(radix))
        && i64::from_str_radix(digits, radix).is_ok())
    .then_some("int")
}

fn is_empty_array_literal(expr: Option<&Node<'_>>) -> bool {
    matches!(expr, Some(Node::ExprArray(array)) if array.items.as_deref().unwrap_or_default().is_empty())
}

fn is_named(variable: &ExprVariable<'_>, name: &str) -> bool {
    identifier_name(variable.name.as_ref()) == Some(name)
}

fn count_writes_in(body: &[Node<'_>], name: &str) -> usize {
    body.iter().map(|statement| body_write_count(statement, name)).sum()
}

/// The variables a function-like receives from outside: its parameters and
/// closure uses.
fn scope_names<'t>(parameters: Option<&'t [Node<'_>]>, uses: Option<&'t [Node<'_>]>) -> HashSet<&'t str> {
    let mut names = HashSet::new();
    for parameter in parameters.unwrap_or_default() {
        if let Node::Parameter(parameter) = parameter
            && let Some(name) = parameter_name(parameter)
        {
            names.insert(name);
        }
    }
    for used in uses.unwrap_or_default() {
        if let Node::ExprClosureUse(used) = used
            && let Some(Node::ExprVariable(variable)) = &used.var
            && let Some(name) = identifier_name(variable.name.as_ref())
        {
            names.insert(name);
        }
    }
    names
}

/// The lowercased names of the functions a file declares.
/// The ids of the native explode() calls returning a non-empty list, as PHPStan reads them: without a limit, or
/// with a literal one of 2 or more.
fn explode_calls(root: &Node<'_>) -> HashSet<usize> {
    if declared_functions(root).contains("explode") {
        return HashSet::new();
    }
    let mut calls = HashSet::new();
    inspect(root, &mut |node| {
        if let Node::ExprFunctionCall(call) = node
            && single_name_part(call.function.as_ref())
                .is_some_and(|part| text(part.value).eq_ignore_ascii_case("explode"))
        {
            let arguments = call.args.as_deref().unwrap_or_default();
            let positional = arguments.iter().all(|argument| {
                matches!(argument, Node::Argument(argument) if argument.name.is_none() && argument.variadic_tkn.is_none())
            });
            let non_empty = match arguments {
                [_, _] => true,
                [_, _, Node::Argument(limit)] => matches!(
                    &limit.expr,
                    Some(Node::ScalarLnumber(number)) if text(number.value).parse::<u64>().is_ok_and(|limit| limit >= 2)
                ),
                _ => false,
            };
            if positional && non_empty {
                calls.insert(node_id(node));
            }
        }
        true
    });
    calls
}

fn declared_functions(root: &Node<'_>) -> HashSet<String> {
    let mut names = HashSet::new();
    inspect(root, &mut |node| {
        if let Node::StmtFunction(function) = node
            && let Some(name) = identifier_name(function.name.as_ref())
        {
            names.insert(name.to_lowercase());
        }
        true
    });
    names
}

/// The type every return of a closure without a declared return type gives by
/// its syntax alone. Rector reads no arrow function's carry.
fn inferred_return_type(callback: &Node<'_>) -> Option<String> {
    let Node::ExprClosure(closure) = callback else {
        return None;
    };
    let returns: Vec<_> = closure
        .stmts
        .iter()
        .flatten()
        .flat_map(|statement| collect_returns(statement))
        .collect();
    let mut type_name: Option<&str> = None;
    for statement in returns {
        let returned = expression_type(statement.expr.as_ref()?)?;
        if type_name.is_some_and(|type_name| type_name != returned) {
            return None;
        }
        type_name = Some(returned);
    }
    type_name.map(str::to_string)
}

/// Whether a carry is only written by offset, never otherwise, and every
/// return hands it back: it stays null or an array.
fn only_offset_written_and_returned(body: &[Node<'_>], name: &str) -> bool {
    if body
        .iter()
        .any(|statement| is_written(statement, name) || has_hidden_access(statement))
    {
        return false;
    }
    let returns: Vec<_> = body.iter().flat_map(|statement| collect_returns(statement)).collect();
    let mut appended = false;
    for statement in body {
        inspect(statement, &mut |node| {
            if let Node::ExprAssign(assign) = node
                && is_offset_of(assign.var.as_ref(), name)
            {
                appended = true;
            }
            !matches!(
                node,
                Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_)
            )
        });
    }
    appended
        && !returns.is_empty()
        && returns
            .iter()
            .all(|statement| matches!(&statement.expr, Some(Node::ExprVariable(variable)) if is_named(variable, name)))
        && ends_with_return(body)
}

/// Whether an expression is an offset of the variable, at any depth: `$name[]` or `$name['a'][$b]`.
fn is_offset_of(expr: Option<&Node<'_>>, name: &str) -> bool {
    match expr {
        Some(Node::ExprArrayDimFetch(fetch)) => match &fetch.var {
            Some(Node::ExprVariable(variable)) => is_named(variable, name),
            var => is_offset_of(var.as_ref(), name),
        },
        _ => false,
    }
}

/// The ids of the closures in an array literal item, not nested in another function-like, that PHPStan types
/// without reading the callable they are passed as: an item after the first, or one with a key other than a
/// variable.
fn late_array_closures(root: &Node<'_>) -> HashSet<usize> {
    let mut closures = HashSet::new();
    inspect(root, &mut |node| {
        if let Node::ExprArray(array) = node {
            for (index, item) in array.items.iter().flatten().enumerate() {
                let Node::ExprArrayItem(item) = item else {
                    continue;
                };
                if index == 0 && matches!(item.key, None | Some(Node::ExprVariable(_))) {
                    continue;
                }
                if let Some(value) = &item.val {
                    inspect(value, &mut |inner| match inner {
                        Node::ExprClosure(_) => {
                            closures.insert(node_id(inner));
                            false
                        }
                        Node::ExprArrowFunction(_) | Node::StmtFunction(_) => false,
                        _ => true,
                    });
                }
            }
        }
        true
    });
    closures
}

fn ends_with_return(body: &[Node<'_>]) -> bool {
    matches!(body.last(), Some(Node::StmtReturn(_)))
}

/// The type a closure returns when each return hands back its carry, its
/// value parameter holding items of item_type, or a literal, with neither
/// parameter written. Handing back the carry adds no type of its own, and is
/// allowed only with an initial value.
fn carry_passing_return_type(
    closure: &ExprClosure<'_>,
    item_type: Option<&str>,
    has_initial: bool,
    types: &TypeMap,
) -> Option<String> {
    let parameters = closure.params.as_deref().unwrap_or_default();
    let names: Vec<&str> = parameters
        .iter()
        .take(2)
        .filter_map(|parameter| match parameter {
            Node::Parameter(parameter) => parameter_name(parameter),
            _ => None,
        })
        .collect();
    let [carry, value] = names[..] else {
        return None;
    };
    let body = closure.stmts.as_deref().unwrap_or_default();
    if !ends_with_return(body)
        || body.iter().any(|statement| {
            is_written(statement, carry) || is_written(statement, value) || has_hidden_access(statement)
        })
    {
        return None;
    }
    let mut members: Vec<String> = Vec::new();
    for statement in body.iter().flat_map(|statement| collect_returns(statement)) {
        let names = (carry, value, has_initial);
        returned_types(statement.expr.as_ref()?, names, item_type, types, &mut members)?;
    }
    (!members.is_empty()).then(|| members.join("|"))
}

/// Collects the types an expression returned by a carry passing closure adds,
/// each branch of a ternary on its own; none for the carry itself, given as
/// (carry, value, has_initial).
fn returned_types(
    expr: &Node<'_>,
    names @ (carry, value, has_initial): (&str, &str, bool),
    item_type: Option<&str>,
    types: &TypeMap,
    members: &mut Vec<String>,
) -> Option<()> {
    let returned = match expr {
        Node::ExprVariable(variable) if is_named(variable, carry) => return has_initial.then_some(()),
        Node::ExprVariable(variable) if is_named(variable, value) => item_type?.to_string(),
        Node::ExprTernary(ternary) => {
            returned_types(ternary.if_true.as_ref()?, names, item_type, types, members)?;
            return returned_types(ternary.if_false.as_ref()?, names, item_type, types, members);
        }
        Node::ExprFunctionCall(_) => {
            let [member] = &types.get(expr)?.members()[..] else {
                return None;
            };
            // PHP has no `resource` type to declare
            if member == "resource" {
                return None;
            }
            member.clone()
        }
        expr => expression_type(expr)?.to_string(),
    };
    if !members.contains(&returned) {
        members.push(returned);
    }
    Some(())
}

/// The type with null added: `?T` for a single type, a union with null last from PHP 8.0.
fn nullable_type(type_name: &str, php_version: Option<&Version>) -> Option<String> {
    let members: Vec<&str> = type_name
        .strip_prefix('?')
        .unwrap_or(type_name)
        .split('|')
        .filter(|member| !member.eq_ignore_ascii_case("null"))
        .collect();
    match members[..] {
        [] => None,
        [member] => Some(format!("?{member}")),
        _ => merge_types(&[members.join("|"), "null".to_string()], php_version),
    }
}

/// The type of the tag naming the variable in the doc comment on carrier - a
/// `@var` naming no variable counts too - collecting the `@template` names the
/// comment declares.
fn doc_tag(
    carrier: Option<&Token<'_>>,
    tag_name: &str,
    variable_name: &str,
    templates: &mut HashSet<String>,
) -> Option<String> {
    let (_, comment) = docblock::doc_comment(carrier)?;
    let mut found: Option<String> = None;
    for line in comment.split('\n') {
        let Some(tag) = docblock::parse_tag_line(line) else {
            continue;
        };
        match tag.name.as_str() {
            "@template" | "@phpstan-template" | "@psalm-template" => {
                if let Some(first) = tag.description.split_whitespace().next() {
                    templates.insert(first.to_string());
                }
            }
            name if name == tag_name
                && found.is_none()
                && (tag.variable_name() == variable_name || (tag_name == "@var" && tag.variable.is_empty())) =>
            {
                found = Some(tag.r#type);
            }
            _ => {}
        }
    }
    found.filter(|type_text| !type_text.is_empty())
}

fn uses_template(array_type: Option<&arraydoc::Type>, templates: &HashSet<String>) -> bool {
    let Some(array_type) = array_type else {
        return false;
    };
    if templates.is_empty() {
        return false;
    }
    match array_type.kind {
        Kind::Object => {
            let short = array_type.name.rsplit('\\').next().unwrap_or_default();
            templates.contains(short)
        }
        Kind::Union => array_type
            .members
            .iter()
            .any(|member| uses_template(Some(member), templates)),
        Kind::Array | Kind::List => {
            uses_template(array_type.key.as_deref(), templates) || uses_template(array_type.item.as_deref(), templates)
        }
        _ => false,
    }
}

fn parameter_named<'t, 'a>(function_like: &'t Node<'a>, name: &str) -> Option<&'t Parameter<'a>> {
    let parameters = match function_like {
        Node::StmtFunction(function) => function.params.as_deref(),
        Node::StmtClassMethod(method) => method.params.as_deref(),
        Node::ExprClosure(closure) => closure.params.as_deref(),
        _ => None,
    };
    parameters
        .unwrap_or_default()
        .iter()
        .find_map(|parameter| match parameter {
            Node::Parameter(parameter) if parameter_name(parameter) == Some(name) => Some(&**parameter),
            _ => None,
        })
}

/// The expression statement assigning the variable.
fn assignment_statement<'t, 'a>(body: &'t [Node<'a>], name: &str) -> Option<&'t Node<'a>> {
    let mut found = None;
    for statement in body {
        inspect(statement, &mut |node| {
            if found.is_some() {
                return false;
            }
            match node {
                Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => {
                    return false;
                }
                Node::StmtExpression(StmtExpression {
                    expr: Some(Node::ExprAssign(assign)),
                    ..
                }) => {
                    if matches!(&assign.var, Some(Node::ExprVariable(variable)) if is_named(variable, name)) {
                        found = Some(node);
                    }
                }
                _ => {}
            }
            found.is_none()
        });
    }
    found
}

fn apply_changes<'a>(arena: &'a Arena, root: &mut Node<'a>, decisions: &Decisions) {
    inspect_mut(root, &mut |node| {
        let Node::Parameter(parameter) = node else {
            return true;
        };
        match decisions.get(&address(parameter)) {
            Some(Change::Type(type_name)) => methodparam::add_type(arena, parameter, type_name),
            Some(Change::DropNullable) => drop_nullable(arena, parameter),
            None => {}
        }
        true
    });
}

/// Drops the `?` of a `?T` parameter; the question mark's leading trivia moves
/// onto the type.
fn drop_nullable<'a>(arena: &'a Arena, parameter: &mut Parameter<'a>) {
    let Some(Node::Nullable(nullable)) = &mut parameter.r#type else {
        return;
    };
    let Some(mut inner) = nullable.expr.take() else {
        return;
    };
    let question = nullable
        .question_tkn
        .and_then(|token| token.free_floating)
        .unwrap_or_default();
    let leading = leading_token(&inner)
        .and_then(|token| token.free_floating)
        .unwrap_or_default();
    let trivia: Vec<_> = question.iter().chain(leading).copied().collect();
    set_leading_trivia(arena, &mut inner, Some(arena.alloc_slice_copy(&trivia)));
    parameter.r#type = Some(inner);
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::{AddArrayCallbackClosureParamType, Arc, Collector};
    use rustor_base::testing::assert_rule;

    fn function(body: &str) -> String {
        format!("<?php\nfunction run()\n{{\n    {body}\n}}")
    }

    fn xml_function(body: &str) -> String {
        format!("<?php\nfunction run(\\SimpleXMLElement $xml)\n{{\n    {body}\n}}")
    }

    fn check_all(rule: &AddArrayCallbackClosureParamType, cases: &[(&str, String, String)]) {
        for (name, source, expected) in cases {
            let actual = rustor_base::testing::apply_and_print(rule, source);
            assert_eq!(&actual, expected, "{name}");
        }
    }

    #[test]
    fn leaves_out_unions_before_php80() {
        let method = |types: [&str; 3]| {
            format!(
                r#"<?php
final class SomeMock
{{
    /**
     * @param array<string|array{{cmd: string}}> $expectations
     */
    public function expects(array $expectations): array
    {{
        return array_map(static function ({}$expect): array {{
            return is_string($expect) ? ['cmd' => $expect] : $expect;
        }}, $expectations);
    }}

    public function keys(array $items): array
    {{
        return array_map(static function ({}$key): string {{
            return (string) $key;
        }}, array_keys($items));
    }}

    /**
     * @param string[] $names
     */
    public function names(array $names): array
    {{
        return array_map(static function ({}$name): string {{
            return trim($name);
        }}, $names);
    }}
}}"#,
                types[0], types[1], types[2]
            )
        };
        let source = method(["", "", ""]);
        let rule = |version| {
            let collector = Arc::new(rustor_base::testing::collector(&[&source]));
            AddArrayCallbackClosureParamType::with_collector(Some(version), collector)
        };

        let before = rule(Version::new(7, 2));
        assert_rule(&before, &source, &method(["", "", "string "]));

        let after = rule(Version::new(8, 0));
        assert_rule(&after, &source, &method(["string|array ", "int|string ", "string "]));
    }

    #[test]
    fn fills_item_types() {
        let same = |source: String| (source.clone(), source);
        let mut cases = vec![
            (
                "types an array_filter arrow function from a local int literal",
                function("$items = [1, 2, 3];\n    return array_filter($items, fn ($item) => $item > 1);"),
                function("$items = [1, 2, 3];\n    return array_filter($items, fn (int $item) => $item > 1);"),
            ),
            (
                "types an array_map closure from an inline string literal",
                function("return array_map(function ($name) {\n        return strtoupper($name);\n    }, ['a', \"b\"]);"),
                function("return array_map(function (string $name) {\n        return strtoupper($name);\n    }, ['a', \"b\"]);"),
            ),
            (
                "leaves an array_reduce arrow function untouched",
                function("$items = [1.5, 2.5];\n    return array_reduce($items, fn ($carry, $item) => $carry + $item, 0);"),
                function("$items = [1.5, 2.5];\n    return array_reduce($items, fn ($carry, $item) => $carry + $item, 0);"),
            ),
            (
                "types the carry of array_reduce from the initial value and the declared return",
                function("return array_reduce($items, function ($carry, $item): float|int {\n        return $carry + $item;\n    }, 0);"),
                function("return array_reduce($items, function (int|float $carry, $item): float|int {\n        return $carry + $item;\n    }, 0);"),
            ),
            (
                "types items of a failable native array with an empty array fallback",
                xml_function("$elements = $xml->xpath('//item');\n    return array_filter($elements ?: [], fn ($element) => (string) $element === 'a');"),
                xml_function("$elements = $xml->xpath('//item');\n    return array_filter($elements ?: [], fn (\\SimpleXMLElement $element) => (string) $element === 'a');"),
            ),
            (
                "types array items as array",
                function("$rows = [['name' => 'John']];\n    return array_map(fn ($row) => $row['name'], $rows);"),
                function("$rows = [['name' => 'John']];\n    return array_map(fn (array $row) => $row['name'], $rows);"),
            ),
            (
                "types array_any from negative ints",
                function("$items = [-1, 2];\n    return array_any($items, fn ($item) => $item > 0);"),
                function("$items = [-1, 2];\n    return array_any($items, fn (int $item) => $item > 0);"),
            ),
            (
                "allows reading the array by value elsewhere",
                function("$items = [1, 2];\n    echo count($items);\n    foreach ($items as $item) {\n    }\n    return array_filter($items, fn ($item) => $item > 1);"),
                function("$items = [1, 2];\n    echo count($items);\n    foreach ($items as $item) {\n    }\n    return array_filter($items, fn (int $item) => $item > 1);"),
            ),
            (
                "types an array_filter callback passed by named arguments",
                function("$items = [1, 2];\n    return array_filter(callback: fn ($item) => $item > 1, array: $items);"),
                function("$items = [1, 2];\n    return array_filter(callback: fn (int $item) => $item > 1, array: $items);"),
            ),
            (
                "leaves an array_reduce arrow function with a named initial value untouched",
                function("return array_reduce(['a'], fn ($carry, $item) => $carry . $item, initial: '');"),
                function("return array_reduce(['a'], fn ($carry, $item) => $carry . $item, initial: '');"),
            ),
            (
                "types from a @param docblock of the array",
                "<?php\nclass SomeClass\n{\n    /**\n     * @param list<int> $items\n     */\n    public function run(array $items)\n    {\n        return array_filter($items, fn ($item) => $item > 1);\n    }\n}".to_string(),
                "<?php\nclass SomeClass\n{\n    /**\n     * @param list<int> $items\n     */\n    public function run(array $items)\n    {\n        return array_filter($items, fn (int $item) => $item > 1);\n    }\n}".to_string(),
            ),
            (
                "types from a @var docblock of the array",
                function("/** @var string[] $items */\n    $items = load();\n    return array_any($items, fn ($item): bool => $item !== '');"),
                function("/** @var string[] $items */\n    $items = load();\n    return array_any($items, fn (string $item): bool => $item !== '');"),
            ),
            (
                "types array_map over several documented arrays and array_keys",
                "<?php\nnamespace App;\n\nuse App\\Source\\Foo;\n\n/**\n * @param array<string, Foo> $items\n */\nfunction run(array $items)\n{\n    return array_map(function ($key, $item) {\n        return $key;\n    }, array_keys($items), $items);\n}".to_string(),
                "<?php\nnamespace App;\n\nuse App\\Source\\Foo;\n\n/**\n * @param array<string, Foo> $items\n */\nfunction run(array $items)\n{\n    return array_map(function (string $key, \\App\\Source\\Foo $item) {\n        return $key;\n    }, array_keys($items), $items);\n}".to_string(),
            ),
            (
                "types the array_reduce carry from the initial value and the inferred return",
                "<?php\n/**\n * @param list<string> $items\n */\nfunction run(array $items)\n{\n    return array_reduce($items, function ($carry, $item) {\n        return $carry . $item;\n    }, 100);\n}".to_string(),
                "<?php\n/**\n * @param list<string> $items\n */\nfunction run(array $items)\n{\n    return array_reduce($items, function (int|string $carry, string $item) {\n        return $carry . $item;\n    }, 100);\n}".to_string(),
            ),
            (
                "types items of several literal types",
                function("return array_filter([1, 2.5], fn ($item) => $item > 1);"),
                function("return array_filter([1, 2.5], fn (int|float $item) => $item > 1);"),
            ),
            (
                "types items of a literal appended to",
                function("$items = [1, 2];\n    $items[] = 'three';\n    return array_filter($items, fn ($item) => $item > 1);"),
                function("$items = [1, 2];\n    $items[] = 'three';\n    return array_filter($items, fn (int|string $item) => $item > 1);"),
            ),
            (
                "types keys assigned to a local starting as null",
                function("$columns = null;\n    foreach (rows() as $row) {\n        if ($columns === null) {\n            $columns = array_keys($row);\n        }\n        write(array_map(fn ($column) => $row[$column] ?? null, $columns));\n    }"),
                function("$columns = null;\n    foreach (rows() as $row) {\n        if ($columns === null) {\n            $columns = array_keys($row);\n        }\n        write(array_map(fn (int|string $column) => $row[$column] ?? null, $columns));\n    }"),
            ),
            (
                "types items of a literal passed to a native function by value",
                function("$chars = ['_', '*'];\n    return str_replace($chars, array_map(fn ($char): string => 'x' . $char, $chars), 'text');"),
                function("$chars = ['_', '*'];\n    return str_replace($chars, array_map(fn (string $char): string => 'x' . $char, $chars), 'text');"),
            ),
            (
                "types items of an array_map callback with a declared return",
                function("return array_filter(array_map(fn ($option): string => label($option), $options), fn ($label): bool => $label !== '');"),
                function("return array_filter(array_map(fn ($option): string => label($option), $options), fn (string $label): bool => $label !== '');"),
            ),
            (
                "types items of array_map over a first-class callable",
                function("return array_filter(array_map(trim(...), $lines), fn ($line): bool => $line !== '');"),
                function("return array_filter(array_map(trim(...), $lines), fn (string $line): bool => $line !== '');"),
            ),
            (
                "types items of a local filtered in place",
                function("$labels = array_map(fn ($column): string => label($column), $columns);\n    $labels = array_filter($labels, fn ($label): bool => $label !== '');"),
                function("$labels = array_map(fn ($column): string => label($column), $columns);\n    $labels = array_filter($labels, fn (string $label): bool => $label !== '');"),
            ),
            (
                "types the items of the literal an array is reassigned, where reco left it untouched",
                function("$items = [1, 2];\n    $items = ['a'];\n    return array_filter($items, fn ($item) => $item > 1);"),
                function("$items = [1, 2];\n    $items = ['a'];\n    return array_filter($items, fn (string $item) => $item > 1);"),
            ),
            (
                "types the items of an array passed to an unknown function by value, where reco left it untouched",
                function("$items = [1, 2];\n    modify($items);\n    return array_filter($items, fn ($item) => $item > 1);"),
                function("$items = [1, 2];\n    modify($items);\n    return array_filter($items, fn (int $item) => $item > 1);"),
            ),
            (
                "types the items of a file-scope variable, where reco left it untouched",
                "<?php\n$items = [1, 2];\narray_filter($items, fn ($item) => $item > 1);".to_string(),
                "<?php\n$items = [1, 2];\narray_filter($items, fn (int $item) => $item > 1);".to_string(),
            ),
        ];
        let unchanged = [
            (
                "keeps the carry of array_reduce without a declared return",
                function("return array_reduce($items, fn ($carry, $item) => $carry + $item, 0);"),
            ),
            (
                "keeps items of a failable native array without a fallback",
                xml_function("$elements = $xml->xpath('//item');\n    return array_filter($elements, fn ($element) => (string) $element === 'a');"),
            ),
            (
                "leaves an unknown named argument untouched",
                function("return array_filter(callback: fn ($item) => $item > 1, input: [1, 2]);"),
            ),
            (
                "leaves array_filter with a named mode untouched",
                function("return array_filter([1, 2], fn ($key) => $key > 1, mode: ARRAY_FILTER_USE_KEY);"),
            ),
            (
                "leaves a spread argument untouched",
                function("return array_filter(...[[1, 2], fn ($item) => $item > 1]);"),
            ),
            (
                "leaves an array item passed by reference untouched",
                function("$items = [];\n    $items[] = 1;\n    preg_match('#a#', 'a', $items[0]);\n    return array_filter($items, fn ($item) => $item > 1);"),
            ),
            (
                "leaves items of an unknown type untouched",
                function("$items = [];\n    $items[] = load();\n    return array_filter($items, fn ($item) => $item > 1);"),
            ),
            (
                "leaves an array captured by reference untouched",
                function("$items = [1, 2];\n    $change = function () use (&$items) {\n    };\n    return array_filter($items, fn ($item) => $item > 1);"),
            ),
            (
                "leaves a parameter array untouched",
                "<?php\nfunction run(array $items)\n{\n    return array_filter($items, fn ($item) => $item > 1);\n}".to_string(),
            ),
            (
                "leaves array_filter with a mode untouched",
                function("return array_filter([1, 2], fn ($key) => $key > 1, ARRAY_FILTER_USE_KEY);"),
            ),
            (
                "leaves array_map over several arrays untouched",
                function("return array_map(fn ($first, $second) => $first, [1], [2, 3]);"),
            ),
            (
                "leaves an already typed parameter untouched",
                function("return array_filter([1, 2], fn (int|string $item) => $item > 1);"),
            ),
            (
                "leaves a namespaced function of the same name untouched",
                "<?php\nnamespace App;\nfunction array_filter($items, $callback) {}\nfunction run()\n{\n    return array_filter([1], fn ($item) => $item);\n}".to_string(),
            ),
            (
                "leaves a mixed or template documented array untouched",
                "<?php\n/**\n * @template T\n * @param array<int, T> $items\n * @param mixed[] $others\n */\nfunction run(array $items, array $others)\n{\n    array_filter($others, fn ($item) => $item);\n    return array_filter($items, fn ($item) => $item);\n}".to_string(),
            ),
            (
                "leaves a variable read through compact untouched",
                function("$items = [1, 2];\n    extract([]);\n    return array_filter($items, fn ($item) => $item > 1);"),
            ),
        ];
        for (name, source) in unchanged {
            let (source, expected) = same(source);
            cases.push((name, source, expected));
        }
        check_all(&AddArrayCallbackClosureParamType::new(None), &cases);
    }

    /// symfony/symfony: ImportMapRenderer::createLoaderUrl() and BuiltinType::isIdentifiedBy() map the items of a typed
    /// variadic parameter, which PHPStan reads as declared, also by reference; an untyped one tells nothing.
    #[test]
    fn types_the_items_of_a_variadic_parameter() {
        let source = r#"<?php
namespace App;

final class Loader
{
    public function url(string $loader, string ...$values)
    {
        return array_map(static fn ($value) => addcslashes($value, 'a'), $values);
    }

    public function identified(Identifier|string ...$identifiers): bool
    {
        return array_any($identifiers, fn ($identifier): bool => $identifier === 'a');
    }

    public function untyped(...$values)
    {
        return array_map(static fn ($value) => $value, $values);
    }

    public function referenced(string &...$values)
    {
        return array_map(static fn ($value) => $value, $values);
    }
}"#;
        let expected = source
            .replacen(
                "static fn ($value) => addcslashes",
                "static fn (string $value) => addcslashes",
                1,
            )
            .replace(
                "fn ($value) => $value, $values);\n    }\n}",
                "fn (string $value) => $value, $values);\n    }\n}",
            )
            .replace("fn ($identifier)", "fn (\\App\\Identifier|string $identifier)");
        let mut collector = Collector::new();
        rustor_base::testing::with_root(source, |_, root| collector.collect(root));
        assert_rule(
            &AddArrayCallbackClosureParamType::with_collector(None, Arc::new(collector)),
            source,
            &expected,
        );
    }

    /// symfony/symfony: SignalRegistry maps the frames of debug_backtrace(), CollectionDenormalizer the parameters of
    /// `$reflection->getConstructor()?->getParameters() ?? []`; laravel/framework: Cloud Events the keys of
    /// stream_get_meta_data(), which PHPStan reads as documented.
    #[test]
    fn types_the_documented_items_of_a_native_call_through_nullsafe_and_coalesce() {
        let source = r#"<?php
final class Probe
{
    public function frames(): bool
    {
        return array_any(debug_backtrace(\DEBUG_BACKTRACE_IGNORE_ARGS), fn ($frame) => 'dd' === $frame['function']);
    }

    public function optional(\ReflectionClass $reflection): bool
    {
        return array_all($reflection->getConstructor()?->getParameters() ?? [], fn ($parameter) => $parameter->isOptional());
    }

    public function local(\ReflectionClass $reflection): array
    {
        $parameters = $reflection->getConstructor()?->getParameters();
        return array_map(fn ($local) => $local, $parameters ?? []);
    }

    public function nullable(\ReflectionClass $reflection): array
    {
        return array_map(fn ($maybe) => $maybe, $reflection->getConstructor()?->getParameters());
    }

    public function meta($socket): array
    {
        $meta = stream_get_meta_data($socket);
        return array_map(fn ($value) => $value, $meta) + array_map(fn ($name) => $name, array_keys($meta));
    }
}"#;
        let expected = source
            .replace("fn ($frame)", "fn (array $frame)")
            .replace("fn ($parameter)", "fn (\\ReflectionParameter $parameter)")
            .replace("fn ($local)", "fn (\\ReflectionParameter $local)")
            .replace("fn ($name)", "fn (string $name)");
        let mut collector = Collector::new();
        rustor_base::testing::with_root(source, |_, root| collector.collect(root));
        assert_rule(
            &AddArrayCallbackClosureParamType::with_collector(None, Arc::new(collector)),
            source,
            &expected,
        );
    }

    #[test]
    fn types_items_declared_by_the_class() {
        let source = r#"<?php
abstract class AbstractImporter
{
    protected function sanitize(?string $text): string
    {
        return trim((string) $text);
    }
}

class Importer extends AbstractImporter
{
    public function __construct(private ?int $status, private ?bool $flag)
    {
    }

    public function labels(array $options): array
    {
        $labels = [];
        foreach ($options as $option) {
            $label = $this->sanitize($option);
            $labels[] = $label;
        }
        return array_map(fn ($label): array => ['name' => $label], $labels);
    }

    public function groups(array $steps): array
    {
        $groups = [];
        foreach ($steps as $step) {
            if ($group = $this->group($step)) {
                $groups[] = $group;
            }
        }
        $names = [];
        array_push($names, 'a');
        $count = count(array_filter($groups, fn ($group): bool => $group['count'] <= 1));
        foreach ($groups as $group) {
            $group['seen'] = true;
            $count += $group['count'];
        }
        return array_filter(['title' => 'a', 'names' => $names,], fn ($entry): bool => $entry !== []);
    }

    public function data(): array
    {
        return array_filter(['name' => $this->sanitize('a'), 'status' => $this->status, 'flag' => $this->flag], fn ($value): bool => $value !== null);
    }

    private function group($step): ?array
    {
        return $step ? [$step] : null;
    }
}"#;
        let expected = source
            .replace("fn ($label)", "fn (string $label)")
            .replace("fn ($group)", "fn (array $group)")
            .replace("fn ($entry)", "fn (string|array $entry)")
            .replace("fn ($value)", "fn (string|int|bool|null $value)");
        let mut collector = Collector::new();
        rustor_base::testing::with_root(source, |_, root| collector.collect(root));
        assert_rule(
            &AddArrayCallbackClosureParamType::with_collector(None, Arc::new(collector)),
            source,
            &expected,
        );
    }

    /// symfony/symfony: TypeInfo UnionType reads a `list<T>` property by the bound of T; laravel/framework: Eloquent
    /// Collection reads the inherited `array<TKey, TValue>` items by what its `@extends` gives TValue.
    #[test]
    fn types_the_items_of_a_template_by_its_bound_or_by_the_extends_tag() {
        let source = r#"<?php
namespace App;
abstract class Model {}
/**
 * @template TKey of array-key
 * @template-covariant TValue
 */
class Collection
{
    /** @var array<TKey, TValue> */
    protected $items = [];
    public function values(): array
    {
        return array_map(fn ($item) => $item, $this->items);
    }
    public function keys(): array
    {
        return array_map(fn ($key) => $key, array_keys($this->items));
    }
}
/**
 * @template TKey of array-key
 * @template TModel of Model
 * @extends Collection<TKey, TModel>
 */
class Models extends Collection
{
    public function ids(): array
    {
        return array_map(fn ($model) => $model->id, $this->items);
    }
}
/** @extends Models<int, Model> */
class Users extends Models
{
    public function names(): array
    {
        return array_map(fn ($user) => $user->name, $this->items);
    }
}
class Plain extends Collection
{
    public function all(): array
    {
        return array_map(fn ($any) => $any, $this->items);
    }
}
/** @template T of Model|Collection */
final class Union
{
    /** @var list<T> */
    private array $types;
    /** @var list<?T> */
    private array $nullable;
    public function any(): bool
    {
        return array_any($this->types, fn ($type) => $type->ok()) || array_any($this->nullable, fn ($none) => $none);
    }
}"#;
        let expected = source
            .replace("fn ($key)", "fn (int|string $key)")
            .replace("fn ($model)", "fn (\\App\\Model $model)")
            .replace("fn ($user)", "fn (\\App\\Model $user)")
            .replace("fn ($type)", "fn (\\App\\Model|\\App\\Collection $type)");
        let mut collector = Collector::new();
        rustor_base::testing::with_root(source, |_, root| collector.collect(root));
        assert_rule(
            &AddArrayCallbackClosureParamType::with_collector(None, Arc::new(collector)),
            source,
            &expected,
        );
    }

    /// symfony/symfony: SortFirewallListenersPass maps array_diff() of keys and BeforeAfterSorter keys sorted by
    /// usort(), which PHPStan reads with the items of the array they come from.
    #[test]
    fn types_the_items_of_a_subset_or_a_sorted_array() {
        let source = r#"<?php
final class Sorter
{
    /**
     * @param array<string, int> $map
     */
    public function run(array $map, array $other)
    {
        $keys = array_keys($map);
        $a = array_map(static fn ($diff) => $diff, array_diff($map, $other));
        $b = array_map(static fn ($intersected) => $intersected, array_intersect_key($map, $other));
        usort($keys, static fn ($left, $right) => $map[$left] <=> $map[$right]);
        $c = array_map(static fn ($key) => $key, $keys);
        asort($map);
        $d = array_map(static fn ($value) => $value, $map);
        $e = array_map(static fn ($unknown) => $unknown, array_diff($other, $map));

        return [$a, $b, $c, $d, $e];
    }
}"#;
        let expected = source
            .replace("fn ($diff)", "fn (int $diff)")
            .replace("fn ($intersected)", "fn (int $intersected)")
            .replace("fn ($key)", "fn (string $key)")
            .replace("fn ($value)", "fn (int $value)");
        let mut collector = Collector::new();
        rustor_base::testing::with_root(source, |_, root| collector.collect(root));
        assert_rule(
            &AddArrayCallbackClosureParamType::with_collector(None, Arc::new(collector)),
            source,
            &expected,
        );
    }

    /// laravel/framework: FormatsMessages maps `array_flip(array_keys($values))`, whose items PHPStan reads as the
    /// int keys of the list.
    #[test]
    fn types_the_items_and_keys_of_a_flipped_array() {
        let source = r#"<?php
final class Flipper
{
    /** @param string[] $strings */
    public function run(array $any, array $strings, $untyped): array
    {
        return [
            array_map(fn ($index) => $index, array_flip(array_keys($any))),
            array_map(fn ($key) => $key, array_flip($any)),
            array_map(fn ($string) => $string, array_keys(array_flip($strings))),
            array_map(fn ($all) => $all, array_keys($any)),
            array_map(fn ($unknown) => $unknown, array_flip($untyped)),
        ];
    }
}"#;
        let expected = source
            .replace("fn ($index)", "fn (int $index)")
            .replace("fn ($key)", "fn (int|string $key)")
            .replace("fn ($string)", "fn (string $string)")
            .replace("fn ($all)", "fn (int|string $all)");
        let mut collector = Collector::new();
        rustor_base::testing::with_root(source, |_, root| collector.collect(root));
        assert_rule(
            &AddArrayCallbackClosureParamType::with_collector(None, Arc::new(collector)),
            source,
            &expected,
        );
    }

    #[test]
    fn types_items_and_keys_of_constant_literals() {
        let source = r#"<?php
namespace App;

trait Loader
{
    private const KEYS = ['template', 'redirect_to'];

    public function load(array $config)
    {
        return array_filter(self::KEYS, static fn ($key) => isset($config[$key]));
    }
}

final class Runner
{
    private const KNOWN = [
        Runner::class,
        \DateTime::class,
    ];
    private const FORMATS = ['xlf12' => ['xlf'], 'xlf20' => ['xlf']];
    private const NUMBERED = ['1' => 'a', '2' => 'b'];
    private const MIXED = ['a' => 1, 2 => 2];

    public function run($class, $name)
    {
        $a = array_any([Runner::class, \DateTime::class], fn ($interface) => is_a($class, $interface, true));
        $b = array_any(self::KNOWN, fn ($known) => is_a($name, $known, true));
        $c = array_map(static fn ($format) => $format, array_keys(self::FORMATS));
        $d = array_map(static fn ($number) => $number + 1, array_keys(self::NUMBERED));
        $e = array_map(static fn ($mixed) => $mixed, array_keys(self::MIXED));
        $f = array_map(static fn ($pair) => $pair[0], array_values(self::FORMATS));
        $g = array_map(static fn ($value) => $value, [$class, Runner::class]);
        return [$a, $b, $c, $d, $e, $f, $g];
    }
}"#;
        let expected = source
            .replace("fn ($key)", "fn (string $key)")
            .replace("fn ($interface)", "fn (string $interface)")
            .replace("fn ($known)", "fn (string $known)")
            .replace("fn ($format)", "fn (string $format)")
            .replace("fn ($number)", "fn (int $number)")
            .replace("fn ($mixed)", "fn (string|int $mixed)")
            .replace("fn ($pair)", "fn (array $pair)");
        assert_rule(
            &AddArrayCallbackClosureParamType::new(Some(Version::new(8, 4))),
            source,
            &expected,
        );
    }

    #[test]
    fn types_items_of_a_parameter_documented_by_the_parent_method() {
        let source = r#"<?php
namespace App;

class Processor
{
    /**
     * @param  list<array<string, mixed>>  $results
     */
    public function processColumns($results)
    {
        return $results;
    }
}

class MySqlProcessor extends Processor
{
    /** @inheritDoc */
    public function processColumns($results)
    {
        return array_map(function ($result) {
            return ['name' => $result['name']];
        }, $results);
    }
}"#;
        let expected = source.replace("function ($result)", "function (array $result)");
        let mut collector = Collector::new();
        rustor_base::testing::with_root(source, |_, root| collector.collect(root));
        assert_rule(
            &AddArrayCallbackClosureParamType::with_collector(None, Arc::new(collector)),
            source,
            &expected,
        );
    }

    /// doctrine/orm#12854: callbacks over the result of a method documenting its items.
    /// symfony/symfony: ErrorDumpCommand filters the keys of `Response::$statusTexts`, which PHPStan reads by its
    /// `@var`; a static property the function writes is read by the write, which the pass does not follow.
    #[test]
    fn types_the_items_of_a_documented_static_property() {
        let source = r#"<?php
namespace App;

class Response
{
    /**
     * @var array<int, string>
     */
    public static array $statusTexts = [200 => 'OK'];

    /**
     * @var string[]
     */
    public static $verbs = ['GET'];

    /**
     * @var list<int>
     */
    private static $own = [];

    public function own()
    {
        return array_map(static fn ($own) => $own, self::$own);
    }

    public function written()
    {
        self::$own = ['x'];

        return array_map(static fn ($written) => $written, self::$own);
    }
}

final class Dumper
{
    public function codes()
    {
        $codes = array_filter(array_keys(Response::$statusTexts), static fn ($code) => $code >= 400);

        return array_map(static fn ($verb) => $verb, Response::$verbs);
    }
}"#;
        let expected = source
            .replace("fn ($own)", "fn (int $own)")
            .replace("fn ($code)", "fn (int $code)")
            .replace("fn ($verb)", "fn (string $verb)");
        let mut collector = Collector::new();
        rustor_base::testing::with_root(source, |_, root| collector.collect(root));
        assert_rule(
            &AddArrayCallbackClosureParamType::with_collector(None, Arc::new(collector)),
            source,
            &expected,
        );
    }

    #[test]
    fn types_items_a_called_method_documents() {
        let source = r#"<?php
namespace App;

abstract class Platform
{
    /** @return list<string> */
    public function getAlterSql(): array {}
}

interface Connection
{
    public function fresh(): static;

    public function getPlatform(): Platform;
}

class Item {}

/** @phpstan-type Alias array{name: string} */
class Command
{
    /** @var Connection|null */
    protected $connection;

    public function direct(): array
    {
        return array_filter($this->getNames(), static fn ($direct): bool => $direct !== 'a');
    }

    public function reassigned(): array
    {
        $sql = $this->connection->fresh()->getPlatform()->getAlterSql();
        $sql = array_filter($sql, static fn ($sql): bool => ! str_contains($sql, 'DROP'));

        return $sql;
    }

    public function objects(): array
    {
        return array_map(fn ($item) => $item->name, self::getItems());
    }

    public function unknown(): array
    {
        return array_map(fn ($unknown) => $unknown, $this->getUnknown());
    }

    public function alias(): array
    {
        return array_map(fn ($alias) => $alias['name'], $this->getAliases());
    }

    public function reflected(\ReflectionClass $class): bool
    {
        return array_any($class->getMethods(), fn ($method) => $method->isPublic());
    }

    public function other(self $other): bool
    {
        return array_any($other->getPublicItems(), fn ($public) => $public !== null);
    }

    /** @return Item[] */
    public function getPublicItems(): array {}

    /** @return list<Alias> */
    private function getAliases(): array {}

    /** @return class-string[] */
    private function getNames(): array {}

    /** @return Item[] */
    private static function getItems(): array {}

    private function getUnknown(): array {}
}"#;
        let expected = source
            .replace("fn ($direct)", "fn (string $direct)")
            .replace("fn ($sql)", "fn (string $sql)")
            .replace("fn ($item)", "fn (\\App\\Item $item)")
            .replace("fn ($method)", "fn (\\ReflectionMethod $method)")
            .replace("fn ($public)", "fn (\\App\\Item $public)");
        let mut collector = Collector::new();
        rustor_base::testing::with_root(source, |_, root| collector.collect(root));
        assert_rule(
            &AddArrayCallbackClosureParamType::with_collector(None, Arc::new(collector)),
            source,
            &expected,
        );
    }

    /// symfony/symfony: HandleMessageMiddleware maps `$envelope->all(HandledStamp::class)`, which Envelope documents
    /// `($stampFqcn is null ? array<...> : list<TStamp>)` for a `class-string<TStamp>` parameter.
    #[test]
    fn types_the_items_a_method_documents_by_its_class_string_template() {
        let source = r#"<?php
namespace App;
interface StampInterface {}
final class HandledStamp implements StampInterface { public function name(): string { return ''; } }
final class Envelope
{
    /** @var array<class-string<StampInterface>, list<StampInterface>> */
    private array $stamps = [];
    /**
     * @template TStamp of StampInterface
     *
     * @param class-string<TStamp>|null $stampFqcn
     *
     * @return ($stampFqcn is null ? array<class-string<StampInterface>, list<StampInterface>> : list<TStamp>)
     */
    public function all(?string $stampFqcn = null): array { return []; }
    /**
     * @template T of StampInterface
     * @param class-string<T> $class
     * @return list<T>
     */
    public function plain(string $class): array { return []; }
    /**
     * @template T of StampInterface
     * @param class-string<T> $class
     * @return T[]
     */
    public function brackets(string $class): array { return []; }
}
final class User
{
    public function run(Envelope $envelope): array
    {
        return [
            array_any($envelope->all(HandledStamp::class), fn ($a) => $a->name() === ''),
            array_map(fn ($b) => $b, $envelope->all()),
            array_map(fn ($c) => $c, $envelope->plain(HandledStamp::class)),
            array_map(fn ($d) => $d, $envelope->brackets(HandledStamp::class)),
            array_map(fn ($e) => $e, $envelope->plain($this->klass())),
        ];
    }
    private function klass(): string { return HandledStamp::class; }
}"#;
        let expected = source
            .replace("fn ($a)", "fn (\\App\\HandledStamp $a)")
            .replace("fn ($b)", "fn (array $b)")
            .replace("fn ($c)", "fn (\\App\\HandledStamp $c)")
            .replace("fn ($d)", "fn (\\App\\HandledStamp $d)")
            .replace("fn ($e)", "fn (\\App\\StampInterface $e)");
        let mut collector = Collector::new();
        rustor_base::testing::with_root(source, |_, root| collector.collect(root));
        assert_rule(
            &AddArrayCallbackClosureParamType::with_collector(None, Arc::new(collector)),
            source,
            &expected,
        );
    }

    /// symfony/symfony: MessengerPass maps the keys of BeforeAfterSorter::sortWithPriorities(), documented
    /// `array<string, int>`.
    #[test]
    fn types_keys_a_called_method_documents() {
        let source = r#"<?php
namespace App;

class Sorter
{
    /** @return array<string, int> */
    public static function sort(array $items): array {}

    /** @return list<Sorter> */
    public function all(): array {}

    /** @return array<string> */
    public function any(): array {}
}

class Pass
{
    public function run(Sorter $sorter): array
    {
        $sorted = Sorter::sort([]);
        $a = array_map(static fn ($key) => $key, array_keys($sorted));
        $b = array_map(static fn ($index) => $index, array_keys($sorter->all()));
        return array_map(static fn ($any) => $any, array_keys($sorter->any()));
    }
}"#;
        let expected = source
            .replace("fn ($key)", "fn (string $key)")
            .replace("fn ($index)", "fn (int $index)")
            .replace("fn ($any)", "fn (int|string $any)");
        let mut collector = Collector::new();
        rustor_base::testing::with_root(source, |_, root| collector.collect(root));
        assert_rule(
            &AddArrayCallbackClosureParamType::with_collector(None, Arc::new(collector)),
            source,
            &expected,
        );
    }

    /// laravel/framework: MercureBroadcaster filters a literal of documented parameters; symfony/symfony:
    /// InstagramOptions a local assigned a literal on each branch, then written one more item.
    #[test]
    fn types_the_items_of_literals_joined_from_branches_and_written_items() {
        let source = r#"<?php
namespace App;

final class Options
{
    private ?string $videoUrl = null;
    private ?string $imageUrl = null;
    private ?bool $share = null;

    /**
     * @param string[]|null $channels
     * @param string|null $socket
     */
    public function update($channels, array $payload, $socket): array
    {
        return array_filter(['topic' => $channels, 'payload' => $payload, 'socket' => $socket], fn ($value): bool => $value !== null);
    }

    public function toArray(bool $reels): array
    {
        if ($reels) {
            $options = ['media_type' => 'REELS', 'video_url' => $this->videoUrl];
        } else {
            $options = ['image_url' => $this->imageUrl];
        }
        if (null !== $this->share) {
            $options['share_to_feed'] = $this->share ? 'true' : 'false';
        }
        return array_filter($options, static fn ($option): bool => null !== $option && '' !== $option);
    }

    public function built(array $names): array
    {
        $lengths = [];
        foreach ($names as $name) {
            $lengths[] = strlen($name);
        }
        $keyed = [];
        foreach ($names as $name) {
            $keyed[(string) $name] = 1.5;
        }
        $none = [];
        return [
            array_map(fn ($length) => $length, $lengths),
            array_map(fn ($key) => $key, array_keys($keyed)),
            array_map(fn ($spread) => $spread, [...$lengths, 2]),
            array_map(fn ($any) => $any, $none),
        ];
    }
}"#;
        let expected = source
            .replace("fn ($value)", "fn (string|array|null $value)")
            .replace("fn ($option)", "fn (?string $option)")
            .replace("fn ($length)", "fn (int $length)")
            .replace("fn ($key)", "fn (string $key)");
        let mut collector = Collector::new();
        rustor_base::testing::with_root(source, |_, root| collector.collect(root));
        assert_rule(
            &AddArrayCallbackClosureParamType::with_collector(None, Arc::new(collector)),
            source,
            &expected,
        );
    }

    /// PHPStan reads a parameter by its `@param` until it is written, as a reassignment from its own items.
    #[test]
    fn types_items_of_a_documented_parameter_written_later() {
        let source = r#"<?php
namespace App;

final class Names
{
    /**
     * @param array<string> $names
     */
    public function upper(array $names): array
    {
        $names = array_map(static fn ($name) => strtoupper($name), $names);

        return $names;
    }
}"#;
        let expected = source.replace("fn ($name)", "fn (string $name)");
        let mut collector = Collector::new();
        rustor_base::testing::with_root(source, |_, root| collector.collect(root));
        assert_rule(
            &AddArrayCallbackClosureParamType::with_collector(None, Arc::new(collector)),
            source,
            &expected,
        );
    }

    /// laravel/framework: Relation::buildMorphMapFromModels() maps a `?array` parameter documented
    /// `array<array-key, class-string<Model>>|null` once `is_null()` returned on null.
    #[test]
    fn types_the_items_of_a_nullable_documented_parameter_checked_for_null() {
        let source = r#"<?php
namespace App;

final class Models
{
    /** @param array<array-key, class-string<\App\Models>>|null $models */
    public static function build(?array $models = null)
    {
        if (is_null($models) || ! array_is_list($models)) {
            return $models;
        }
        return array_map(function ($model) { return new $model(); }, $models);
    }

    /** @param array<int, string>|null $names */
    public function identical(?array $names = null): array
    {
        if ($names === null) {
            return [];
        }
        return array_map(function ($name) { return $name; }, $names);
    }

    /** @param array<int, string>|null $unchecked */
    public function unchecked(?array $unchecked = null): array
    {
        return array_filter($unchecked, function ($maybe) { return $maybe !== ''; });
    }
}"#;
        let expected = source
            .replace("function ($model)", "function (string $model)")
            .replace("function ($name)", "function (string $name)");
        let mut collector = Collector::new();
        rustor_base::testing::with_root(source, |_, root| collector.collect(root));
        assert_rule(
            &AddArrayCallbackClosureParamType::with_collector(None, Arc::new(collector)),
            source,
            &expected,
        );
    }

    #[test]
    fn skips_a_parameter_cast_to_the_same_type() {
        let rule = AddArrayCallbackClosureParamType::new(None);
        let header = "<?php\n/**\n * @param array<string, bool> $sections\n */\nfunction run(array $sections)\n{\n";
        for body in [
            "    return array_map(fn ($enabled): bool => (bool) $enabled, $sections);\n}",
            "    return array_map(function ($enabled): bool {\n        return (bool) $enabled;\n    }, $sections);\n}",
            "    return array_filter($sections, fn ($enabled) => (bool) $enabled);\n}",
        ] {
            let source = format!("{header}{body}");
            assert_eq!(rustor_base::testing::apply_and_print(&rule, &source), source);
        }
        // a cast to another type is a conversion
        let source = format!("{header}    return array_map(fn ($enabled) => (string) $enabled, $sections);\n}}");
        assert_eq!(
            rustor_base::testing::apply_and_print(&rule, &source),
            source.replace("fn ($enabled)", "fn (bool $enabled)")
        );
    }

    #[test]
    fn skips_below_php_70() {
        let source = function("return array_filter([1, 2], function ($item) { return $item > 1; });");
        assert_rule(
            &AddArrayCallbackClosureParamType::new(Some(Version::new(5, 6))),
            &source,
            &source,
        );
    }

    /// laravel/framework: ValidatesAttributes::validateInArrayKeys() on PHP 8.3.
    #[test]
    fn types_array_any_and_array_all_from_php_84() {
        let source = "<?php\nclass SomeClass\n{\n    /**\n     * @param array<int, int|string> $parameters\n     */\n    public function validateInArrayKeys($value, $parameters)\n    {\n        return array_any($parameters, fn ($param) => isset($value[$param]));\n    }\n}";
        let typed = source.replace("fn ($param)", "fn (int|string $param)");
        assert_rule(
            &AddArrayCallbackClosureParamType::new(Some(Version::new(8, 3))),
            source,
            source,
        );
        assert_rule(
            &AddArrayCallbackClosureParamType::new(Some(Version::new(8, 4))),
            source,
            &typed,
        );
    }

    /// symfony/symfony: ContentSecurityPolicyHandler::generateCspHeader() and MatchingNode::getSpecificity() reduce
    /// with an arrow function; laravel/framework: ScheduleTestCommand maps the keys of an array with its values.
    #[test]
    fn types_callbacks_rector_reads() {
        let rule = AddArrayCallbackClosureParamType::new(None);
        let same = |body: &str| {
            let source = function(body);
            assert_rule(&rule, &source, &source);
        };
        same("return array_reduce(array_keys([1, 2]), static fn ($carry, $key) => $carry . $key, '');");
        same("return array_map(fn ($value, $key) => $value . $key, [1, 2]);");
        assert_rule(
            &rule,
            "<?php\nfunction run(array $names)\n{\n    return array_map(function ($index, $value) {\n        return \"$value [$index]\";\n    }, array_keys($names), $names);\n}",
            "<?php\nfunction run(array $names)\n{\n    return array_map(function (int|string $index, $value) {\n        return \"$value [$index]\";\n    }, array_keys($names), $names);\n}",
        );
    }

    #[test]
    fn types_items_of_an_untyped_documented_parameter_without_null_default() {
        let source = |default: &str, parameter: &str| {
            format!(
                "<?php\n/**\n * @param string[] $names\n */\nfunction run($names{default})\n{{\n    return array_map(fn ({parameter}) => $name . 'x', $names);\n}}"
            )
        };
        let rule = AddArrayCallbackClosureParamType::new(None);
        assert_rule(&rule, &source("", "$name"), &source("", "string $name"));
        assert_rule(&rule, &source(" = []", "$name"), &source(" = []", "string $name"));
        assert_rule(&rule, &source(" = null", "$name"), &source(" = null", "$name"));
    }

    /// symfony/symfony: PhpDumper indents the lines of explode(), which PHPStan reads as a non-empty list, an array
    /// of mixed to Rector.
    #[test]
    fn types_items_counted_from_own_items_and_sorted() {
        let rule = AddArrayCallbackClosureParamType::new(None);
        let run = |write: &str, sort: &str, callback: &str| {
            format!(
                "<?php\nfunction run(string $name, array $names)\n{{\n    $found = [];\n    foreach ($names as $item) {{\n        $lev = levenshtein($name, $item);\n        $found[$item] = {write};\n    }}\n{sort}    return array_filter($found, static fn ({callback}) => $lev < 2);\n}}"
            )
        };
        let counted = "isset($found[$item]) ? $found[$item] - $lev : $lev";
        let sorted = "    ksort($found);\n";
        let cases = [
            (
                "types items counted from own items",
                run(counted, "", "$lev"),
                run(counted, "", "int $lev"),
            ),
            (
                "types items of a sorted array",
                run(counted, sorted, "$lev"),
                run(counted, sorted, "int $lev"),
            ),
            (
                "types items of int products",
                run("$lev * 2", "", "$lev"),
                run("$lev * 2", "", "int $lev"),
            ),
            (
                "leaves items of an array sorted with another argument",
                run(counted, "    array_multisort($found, $names);\n", "$lev"),
                run(counted, "    array_multisort($found, $names);\n", "$lev"),
            ),
        ];
        check_all(&rule, &cases);
    }

    #[test]
    fn leaves_items_of_a_non_empty_explode_list() {
        let rule = AddArrayCallbackClosureParamType::new(None);
        let same = |body: &str| {
            let source = function(body);
            assert_rule(&rule, &source, &source);
        };
        same("return array_map(static fn ($line) => $line ? '    '.$line : $line, explode(\"\\n\", $code));");
        same(
            "$segments = explode('/', $path);\n    return array_filter($segments, function ($value) {\n        return $value !== '';\n    });",
        );
        same("return array_map(fn ($part) => $part, explode(',', $value, 2));");
        // a list or false is maybe no array
        same("return array_map(fn ($part) => $part, preg_split('/,/', $value));");
        let typed = [
            "return array_map(fn ($part) => $part, explode(',', $value, $limit));",
            "return array_map(fn ($part) => $part, array_filter(explode('|', $value)));",
            "return array_map(fn ($part) => $part, str_split($value));",
        ];
        for body in typed {
            assert_rule(
                &rule,
                &function(body),
                &function(&body.replace("fn ($part)", "fn (string $part)")),
            );
        }
    }

    #[test]
    fn narrows_nullable() {
        let cases = [
            (
                "narrows an array_any arrow function parameter",
                function(
                    "$items = ['a', 'b'];\n    return array_any($items, fn (?string $item): bool => $item !== '');",
                ),
                function(
                    "$items = ['a', 'b'];\n    return array_any($items, fn (string $item): bool => $item !== '');",
                ),
            ),
            (
                "narrows an array_all closure parameter",
                function(
                    "return array_all([1, 2], function (?int $number): bool {\n        return $number > 0;\n    });",
                ),
                function(
                    "return array_all([1, 2], function (int $number): bool {\n        return $number > 0;\n    });",
                ),
            ),
            (
                "narrows array_find_key",
                function("return array_find_key(['a'], fn (?string $item) => $item === 'a');"),
                function("return array_find_key(['a'], fn (string $item) => $item === 'a');"),
            ),
            (
                "leaves an item type other than the nullable one untouched",
                function("return array_any([1, 2], fn (?string $item) => $item !== '');"),
                function("return array_any([1, 2], fn (?string $item) => $item !== '');"),
            ),
            (
                "leaves null items untouched",
                function("return array_any(['a', null], fn (?string $item) => $item !== '');"),
                function("return array_any(['a', null], fn (?string $item) => $item !== '');"),
            ),
            (
                "leaves array_filter untouched",
                function("return array_filter(['a'], fn (?string $item) => $item !== '');"),
                function("return array_filter(['a'], fn (?string $item) => $item !== '');"),
            ),
            (
                "leaves an untyped parameter untouched",
                function("return array_any(['a'], fn ($item) => $item !== '');"),
                function("return array_any(['a'], fn ($item) => $item !== '');"),
            ),
        ];
        check_all(&AddArrayCallbackClosureParamType::narrow_nullable(None), &cases);
    }

    #[test]
    fn narrow_nullable_skips_below_php_84() {
        let source = function("return array_any(['a'], fn (?string $item) => $item !== '');");
        assert_rule(
            &AddArrayCallbackClosureParamType::narrow_nullable(Some(Version::new(8, 3))),
            &source,
            &source,
        );
    }

    #[test]
    fn types_offset_read_parameters() {
        let cases = [
            (
                "types an offset-read array_map parameter over array items",
                function("$array = [['name' => 'John']];\n    return array_map(fn ($item) => $item['name']['nested'], $array);"),
                function("$array = [['name' => 'John']];\n    return array_map(fn (array $item) => $item['name']['nested'], $array);"),
            ),
            (
                "types both usort operands",
                function("$items = [['key' => 2], ['key' => 1]];\n    usort($items, fn ($a, $b): int => $a['key'] <=> $b['key']);\n    return $items;"),
                function("$items = [['key' => 2], ['key' => 1]];\n    usort($items, fn (array $a, array $b): int => $a['key'] <=> $b['key']);\n    return $items;"),
            ),
            (
                "types the operands over items of unknown type",
                "<?php\nfunction run(array $items)\n{\n    usort($items, fn ($a, $b): int => $a['key'] <=> $b['key']);\n}".to_string(),
                "<?php\nfunction run(array $items)\n{\n    usort($items, fn (array $a, array $b): int => $a['key'] <=> $b['key']);\n}".to_string(),
            ),
            (
                "leaves a parameter without an offset read untouched",
                function("return array_map(fn ($item) => count($item), [[1]]);"),
                function("return array_map(fn ($item) => count($item), [[1]]);"),
            ),
            (
                "leaves an is_array() checked parameter untouched",
                function("return array_map(fn ($item) => is_array($item) ? $item['name'] : null, [['name' => 'a']]);"),
                function("return array_map(fn ($item) => is_array($item) ? $item['name'] : null, [['name' => 'a']]);"),
            ),
            (
                "leaves string items untouched",
                function("return array_map(fn ($name) => $name[0], ['john', 'jane']);"),
                function("return array_map(fn ($name) => $name[0], ['john', 'jane']);"),
            ),
            (
                "leaves an offset read in a nested closure untouched",
                function("return array_map(fn ($item) => function () use ($item) {\n        return $item['name'];\n    }, [['name' => 'a']]);"),
                function("return array_map(fn ($item) => function () use ($item) {\n        return $item['name'];\n    }, [['name' => 'a']]);"),
            ),
            (
                "leaves a parameter used as a null coalesce fallback untouched",
                function("return array_map(fn ($info) => $info['label'] ?? $info, $statuses);"),
                function("return array_map(fn ($info) => $info['label'] ?? $info, $statuses);"),
            ),
            (
                "leaves a parameter passed as an argument and reassigned untouched",
                function("return array_map(function ($tag): array {\n        $tag = Html::parseTag($tag);\n        return [$tag['children'][0]['value'], $tag['attributes']];\n    }, $tags);"),
                function("return array_map(function ($tag): array {\n        $tag = Html::parseTag($tag);\n        return [$tag['children'][0]['value'], $tag['attributes']];\n    }, $tags);"),
            ),
        ];
        check_all(&AddArrayCallbackClosureParamType::dim_fetch(None), &cases);
    }
    #[test]
    fn types_array_reduce_carries_from_rss_bridge() {
        let rule = AddArrayCallbackClosureParamType::new(None);
        let olx = "$query = array_reduce($paths, function ($q, $p) {\n        if (preg_match('/^q-(.+)$/i', $p, $matches)) {\n            $q[] = urldecode($matches[1]);\n        }\n\n        return $q;\n    });";
        let vk = "return array_reduce(['/impf/', '/impg/'], function ($a, $c) use ($src) {\n        if ($a) {\n            return $a;\n        }\n        if (str_starts_with($src, $c)) {\n            return $c;\n        }\n        return $a;\n    }, '');";
        check_all(
            &rule,
            &[
                (
                    "types a carry only appended to without an initial value as ?array",
                    function(olx),
                    function(&olx.replace("function ($q, $p)", "function (?array $q, $p)")),
                ),
                (
                    "types a carry passing back itself or the value parameter",
                    function(vk),
                    function(&vk.replace("function ($a, $c)", "function (string $a, string $c)")),
                ),
            ],
        );
        let unchanged = [
            (
                "keeps the carry of an arrow function with a declared return",
                function("return array_reduce($items, static fn ($carry, $item): string => $carry . $item, '');"),
            ),
            (
                "keeps a carry also assigned without an initial value",
                function(
                    "return array_reduce($items, function ($q, $p) {\n        $q[] = $p;\n        $q = array_unique($q);\n        return $q;\n    });",
                ),
            ),
            (
                "keeps a carry returned alongside another value without an initial value",
                function(
                    "return array_reduce($items, function ($q, $p) {\n        $q[] = $p;\n        if ($p) {\n            return [];\n        }\n        return $q;\n    });",
                ),
            ),
        ];
        for (name, source) in unchanged {
            assert_eq!(rustor_base::testing::apply_and_print(&rule, &source), source, "{name}");
        }
    }

    #[test]
    fn types_a_carry_without_initial_value_as_nullable() {
        let rule = AddArrayCallbackClosureParamType::new(None);
        let doc = |body: &str| {
            format!(
                "<?php\n/**\n * @param list<string> $names\n */\nfunction run(array $names, bool $flag)\n{{\n    {body}\n}}"
            )
        };
        let union = "return array_reduce($names, function ($carry, $name) use ($flag) {\n        return $flag ? strlen($name) : $name;\n    });";
        let single = "return array_reduce($names, function ($carry, $name) {\n        return $carry . $name;\n    });";
        check_all(
            &rule,
            &[
                (
                    "types the carry as the returned union with null",
                    doc(union),
                    doc(&union.replace(
                        "function ($carry, $name)",
                        "function (int|string|null $carry, string $name)",
                    )),
                ),
                (
                    "types the carry as the nullable returned type",
                    doc(single),
                    doc(&single.replace("function ($carry, $name)", "function (?string $carry, string $name)")),
                ),
            ],
        );
    }

    #[test]
    fn types_a_carry_written_by_offset_as_array() {
        let rule = AddArrayCallbackClosureParamType::new(None);
        let reduce = |initial: &str| {
            format!(
                "array_reduce($items, function ($carry, $item) {{\n        $carry[$item] = 1;\n\n        return $carry;\n    }}{initial})"
            )
        };
        let typed = |initial: &str, carry: &str| {
            reduce(initial).replace("function ($carry, $item)", &format!("function ({carry} $carry, $item)"))
        };
        let run = |body: String| format!("<?php\nfunction run(array $items, array $all, $any)\n{{\n    {body}\n}}");
        let typed_case = |name, body: &str, initial: &str, carry: &str| {
            (
                name,
                run(body.replace("{}", &reduce(initial))),
                run(body.replace("{}", &typed(initial, carry))),
            )
        };
        let same = |name, body: &str| (name, run(body.to_string()), run(body.to_string()));
        let rewritten = reduce(", []").replace(
            "        return",
            "        $carry = array_filter($carry);\n        return",
        );
        let cases = [
            typed_case(
                "types the carry of an empty array as array",
                "return {};",
                ", []",
                "array",
            ),
            typed_case(
                "types the carry of an array variable as array",
                "return {};",
                ", $all",
                "array",
            ),
            typed_case(
                "types the carry without initial value as nullable array",
                "return {};",
                "",
                "?array",
            ),
            typed_case(
                "types the carry in the first array literal item",
                "return [$any => {}];",
                ", []",
                "array",
            ),
            typed_case(
                "types the carry in a closure in a keyed item",
                "return ['a' => function () use ($items) {\n        return {};\n    }];",
                ", []",
                "array",
            ),
            same(
                "leaves the carry of an unknown initial value",
                &format!("return {};", reduce(", $any")),
            ),
            same(
                "leaves the carry in a keyed array literal item",
                &format!("return ['a' => {}];", reduce(", []")),
            ),
            same(
                "leaves the carry in a later array literal item",
                &format!("return [1, {}];", reduce(", []")),
            ),
            same("leaves a carry written otherwise", &format!("return {rewritten};")),
        ];
        check_all(&rule, &cases);
    }

    #[test]
    fn types_items_of_own_constants_and_int_ranges() {
        let rule = AddArrayCallbackClosureParamType::new(None);
        let class = |body: &str| {
            format!(
                "<?php\nclass DiarioDoAlentejoBridge\n{{\n    const PT_MONTH_NAMES = ['janeiro', 'fevereiro'];\n    public function run()\n    {{\n        {body}\n    }}\n}}"
            )
        };
        check_all(
            &rule,
            &[
                (
                    "types items of an own array constant",
                    class("return array_map(fn($name): string => ' ' . $name . ' ', self::PT_MONTH_NAMES);"),
                    class("return array_map(fn(string $name): string => ' ' . $name . ' ', self::PT_MONTH_NAMES);"),
                ),
                (
                    "types items of a range of ints",
                    class(
                        "return array_map(fn($num): string => sprintf('-%02d-', $num), range(1, count(self::PT_MONTH_NAMES)));",
                    ),
                    class(
                        "return array_map(fn(int $num): string => sprintf('-%02d-', $num), range(1, count(self::PT_MONTH_NAMES)));",
                    ),
                ),
            ],
        );
        let unchanged = [
            (
                "keeps items of another class constant",
                class("return array_map(fn($name) => $name, Other::PT_MONTH_NAMES);"),
            ),
            (
                "keeps items of a range with a step",
                class("return array_map(fn($num) => $num, range(1, 10, 2));"),
            ),
            (
                "keeps items of a range with a float bound",
                class("return array_map(fn($num) => $num, range(1, 2.5));"),
            ),
        ];
        for (name, source) in unchanged {
            assert_eq!(rustor_base::testing::apply_and_print(&rule, &source), source, "{name}");
        }
    }

    /// laravel/framework: Blueprint::removeColumn() reads ColumnDefinition objects by offset.
    #[test]
    fn dim_fetch_reads_the_documented_items_of_a_property() {
        let rule = AddArrayCallbackClosureParamType::dim_fetch(None);
        let class = |item: &str, parameter: &str| {
            format!(
                "<?php\nclass Blueprint\n{{\n    /** @var {item} */\n    protected $columns = [];\n\n    public function removeColumn($name)\n    {{\n        return array_filter($this->columns, function ({parameter}$c) use ($name) {{\n            return $c['name'] != $name;\n        }});\n    }}\n}}"
            )
        };
        let objects = class("ColumnDefinition[]", "");
        assert_eq!(rustor_base::testing::apply_and_print(&rule, &objects), objects);
        check_all(
            &rule,
            &[(
                "types documented array items",
                class("array[]", ""),
                class("array[]", "array "),
            )],
        );
    }

    /// OpnForm#1594: a null item read with a `??` fallback works, an `array` type throws.
    #[test]
    fn dim_fetch_skips_offsets_read_null_safe() {
        let rule = AddArrayCallbackClosureParamType::dim_fetch(None);
        let unchanged = [
            "return array_map(fn ($choice) => $choice['label'] ?? '', $choices);",
            "return array_map(fn ($opt) => trim($opt['label'] ?? null) ?: ($opt['value'] ?? ''), $choices);",
            "return array_map(fn ($f) => $f['options']['label'] ?? '', $choices);",
            "return array_filter($choices, fn ($choice) => isset($choice['id']));",
            "return array_filter($choices, fn ($choice) => !empty($choice['id']));",
            "return array_map(function ($choice) {\n        $choice['id'] ??= 0;\n        return $choice['id'];\n    }, $choices);",
        ];
        for body in unchanged {
            let source = function(body);
            assert_eq!(rustor_base::testing::apply_and_print(&rule, &source), source, "{body}");
        }
        check_all(
            &rule,
            &[(
                "types an offset read without a fallback",
                function("return array_map(fn ($choice) => $choice['label'], $choices);"),
                function("return array_map(fn (array $choice) => $choice['label'], $choices);"),
            )],
        );
    }

    /// Laravel DevListCommand and Exception: Rector types a parameter also passed on whole, and one read null
    /// safe when the items are proven arrays.
    #[test]
    fn dim_fetch_types_parameters_used_whole_or_read_null_safe_over_arrays() {
        let rule = AddArrayCallbackClosureParamType::dim_fetch(None);
        let items = "$items = [['file' => 'a'], ['file' => 'b']];\n    ";
        check_all(
            &rule,
            &[
                (
                    "types a parameter also passed as an argument",
                    function("return array_map(fn ($c) => array_merge($c, ['s' => $c['source']]), $commands);"),
                    function("return array_map(fn (array $c) => array_merge($c, ['s' => $c['source']]), $commands);"),
                ),
                (
                    "types a parameter read with isset() over arrays",
                    function(&format!(
                        "{items}return array_filter($items, fn ($t) => isset($t['file']));"
                    )),
                    function(&format!(
                        "{items}return array_filter($items, fn (array $t) => isset($t['file']));"
                    )),
                ),
                (
                    "types a parameter read with ?? over arrays",
                    function(&format!(
                        "{items}return array_filter($items, fn ($t) => $t['file'] ?? null);"
                    )),
                    function(&format!(
                        "{items}return array_filter($items, fn (array $t) => $t['file'] ?? null);"
                    )),
                ),
            ],
        );
    }

    /// rector-src#9364: array_map() over strings, or over what may be no array at all.
    /// symfony/symfony: LintCommand::displayJson() walks its rows by reference.
    #[test]
    fn types_by_reference_parameters() {
        let source = "<?php\n/**\n * @param string[] $names\n */\nfunction run(array $rows, array $names)\n{\n    array_walk($rows, static function (&$row) { unset($row['Scheme']); });\n    array_walk($names, static function (&$name) { $name = trim($name); });\n    return array_map(static function (&$name) { return $name; }, $names);\n}";
        let offset_read = source.replace("function (&$row)", "function (array &$row)");
        assert_rule(&AddArrayCallbackClosureParamType::dim_fetch(None), source, &offset_read);
        let filled = source.replace("function (&$name)", "function (string &$name)");
        assert_rule(&AddArrayCallbackClosureParamType::new(None), source, &filled);
    }

    /// symfony/symfony: RemoveMissingDependenciesPass filters `$container->getParameter()`, which returns a scalar too.
    #[test]
    fn dim_fetch_skips_a_call_returning_maybe_no_array() {
        let source = r#"<?php
class Container
{
    public function getParameter(string $name): array|bool|string|int|float|\UnitEnum|null {}

    public function getList(): array {}
}

class Builder extends Container {}

class Pass
{
    public function process(Builder $container): array
    {
        $kept = array_filter($container->getParameter('ids'), static fn ($item) => $item['id'] !== 'a');
        return array_filter($container->getList(), static fn ($item) => $item['id'] !== 'a');
    }
}"#;
        let expected = source.replace(
            "array_filter($container->getList(), static fn ($item)",
            "array_filter($container->getList(), static fn (array $item)",
        );
        let mut collector = Collector::new();
        rustor_base::testing::with_root(source, |_, root| collector.collect(root));
        assert_rule(
            &AddArrayCallbackClosureParamType::dim_fetch_with_collector(None, Arc::new(collector)),
            source,
            &expected,
        );
    }

    #[test]
    fn dim_fetch_skips_items_maybe_not_arrays() {
        let rule = AddArrayCallbackClosureParamType::dim_fetch(None);
        let read = "return array_map(fn ($part) => $part[0], $parts);";
        let unchanged = [
            function(&format!("$parts = preg_split('/,/', $value);\n    {read}")),
            function("return array_map(fn ($part) => $part[0], explode('.', $value));"),
            format!("<?php\nfunction run(iterable $parts)\n{{\n    {read}\n}}"),
            format!("<?php\nfunction run(?iterable $parts)\n{{\n    {read}\n}}"),
            format!(
                "<?php\n/**\n * @param iterable<string> $parts\n */\nfunction run(iterable $parts)\n{{\n    {read}\n}}"
            ),
            format!("<?php\n/**\n * @param list<string>|string $parts\n */\nfunction run($parts)\n{{\n    {read}\n}}"),
        ];
        for source in unchanged {
            assert_eq!(rustor_base::testing::apply_and_print(&rule, &source), source);
        }
        let typed = |doc: &str, parameter: &str, read: &str| {
            format!("<?php\n{doc}function run({parameter}$parts)\n{{\n    {read}\n}}")
        };
        let typed_read = "return array_map(fn (array $part) => $part[0], $parts);";
        check_all(
            &rule,
            &[
                ("types unknown items", typed("", "", read), typed("", "", typed_read)),
                (
                    "types items of a documented array or false",
                    typed("/**\n * @param list<array>|false|null $parts\n */\n", "", read),
                    typed("/**\n * @param list<array>|false|null $parts\n */\n", "", typed_read),
                ),
                (
                    "types items of a nullable documented array",
                    typed("/**\n * @param ?array $parts\n */\n", "", read),
                    typed("/**\n * @param ?array $parts\n */\n", "", typed_read),
                ),
                (
                    "types items of an iterable documented as array",
                    typed("/**\n * @param array[] $parts\n */\n", "iterable ", read),
                    typed("/**\n * @param array[] $parts\n */\n", "iterable ", typed_read),
                ),
                (
                    "types items of a mixed union",
                    typed("/**\n * @param string|mixed $parts\n */\n", "", read),
                    typed("/**\n * @param string|mixed $parts\n */\n", "", typed_read),
                ),
            ],
        );
    }

    /// Kunena/Kunena-Forum: the offset of a SimpleXMLElement is its attribute, `array` would be a TypeError.
    #[test]
    fn dim_fetch_skips_xml_elements() {
        let rule = AddArrayCallbackClosureParamType::dim_fetch_with_collector(None, Arc::new(Collector::new()));
        let read = |array: &str| format!("return array_map(fn ($item) => (string) $item['name'], {array});");
        let unchanged = [
            format!(
                "$xml = new \\SimpleXMLElement($value);\n    {}",
                read("$xml->xpath('//item')")
            ),
            format!(
                "$xml = simplexml_load_string($value);\n    {}",
                read("$xml->xpath('//item')")
            ),
            format!(
                "$items = simplexml_load_string($value)->xpath('//item');\n    {}",
                read("$items")
            ),
            format!(
                "$fields = simplexml_load_file($value)->xpath('//field');\n    {}",
                read("$fields[0]->xpath('option')")
            ),
            format!(
                "$xml = simplexml_load_string($value);\n    $field = $xml->xpath('//field')[0];\n    {}",
                read("iterator_to_array($field->option, false)")
            ),
        ];
        for source in unchanged.map(|body| function(&body)) {
            assert_eq!(rustor_base::testing::apply_and_print(&rule, &source), source);
        }
    }

    /// laravel/framework: Processor::processTables() casts its documented array rows to objects, which leaves them
    /// arrays, as an `(object)` cast does not hold an array.
    #[test]
    fn types_items_the_callback_casts_to_an_object() {
        let rule = AddArrayCallbackClosureParamType::new(None);
        let source = "<?php\n/**\n * @param  list<array<string, mixed>>  $results\n */\nfunction processTables($results)\n{\n    return array_map(function ($result) {\n        $result = (object) $result;\n\n        return $result->name;\n    }, $results);\n}";
        assert_eq!(
            rustor_base::testing::apply_and_print(&rule, source),
            source.replace("function ($result)", "function (array $result)")
        );
    }

    /// symfony/symfony: Lox24Transport and BackedEnumNormalizer map the cases of an enum, which PHPStan reads as
    /// `list<static>`, also of a `class-string` narrowed by is_subclass_of(); a native constructor taking nothing by
    /// reference leaves the narrowed string as it is.
    #[test]
    fn types_the_cases_of_an_enum() {
        let source = r#"<?php
namespace App;

enum Lang: string
{
    case En = 'en';
}

final class OrderedMap
{
    public function __construct(array &$elements)
    {
    }
}

final class Normalizer
{
    /** @var class-string<\UnitEnum> */
    private $type;

    public function cases()
    {
        return array_map(static fn ($case) => $case->value, Lang::cases());
    }

    public function expected(string $type)
    {
        if (!is_subclass_of($type, \BackedEnum::class)) {
            throw new \InvalidArgumentException();
        }
        $backing = (new \ReflectionEnum($type))->getBackingType();

        return array_map(static fn ($case) => $case->value, $type::cases());
    }

    public function documented()
    {
        return array_filter($this->type::cases(), fn ($case): bool => $case !== null);
    }

    public function unknown(string $type)
    {
        return array_map(static fn ($case) => $case->value, $type::cases());
    }
}"#;
        let expected = source
            .replacen("static fn ($case)", "static fn (\\App\\Lang $case)", 1)
            .replacen("static fn ($case)", "static fn (\\BackedEnum $case)", 1)
            .replace("fn ($case): bool", "fn (\\UnitEnum $case): bool");
        let mut collector = Collector::new();
        rustor_base::testing::with_root(source, |_, root| collector.collect(root));
        assert_rule(
            &AddArrayCallbackClosureParamType::with_collector(None, Arc::new(collector)),
            source,
            &expected,
        );
    }

    #[test]
    fn types_items_of_documented_arrays_passed_through_array_functions() {
        let source = r#"<?php
final class Repository
{
    public function __construct(
        /** @var array<string> */
        private readonly array $hosts,
    ) {
    }

    /**
     * @param array<int|string> $ids
     * @param string[] $names
     */
    public function run(array $ids, array $names)
    {
        array_filter($this->hosts, fn ($host): bool => $host !== '');
        array_map(function ($id): int { return (int) $id; }, array_unique($ids));
        array_filter(array_unique(array_merge($names, $names)), fn ($name): bool => $name !== '');
    }
}"#;
        let expected = source
            .replace("fn ($host)", "fn (string $host)")
            .replace("function ($id)", "function (int|string $id)")
            .replace("fn ($name)", "fn (string $name)");
        let mut collector = Collector::new();
        rustor_base::testing::with_root(source, |_, root| collector.collect(root));
        assert_rule(
            &AddArrayCallbackClosureParamType::with_collector(None, Arc::new(collector)),
            source,
            &expected,
        );
    }

    /// laravel/framework: ReplacesAttributes maps the keys of `is_array($value) ? array_keys(...) : []`, symfony/symfony:
    /// PhraseProvider those merged from a list of key lists.
    #[test]
    fn types_keys_of_unknown_arrays() {
        let source = r#"<?php
final class Keys
{
    public function unexpected($value, array $parameters)
    {
        $unexpected = is_array($value)
            ? array_keys(array_diff_key($value, array_fill_keys($parameters, '')))
            : [];

        return array_map(fn ($key) => $key, $unexpected);
    }

    public function names(array $catalogues)
    {
        $keys = [[]];
        foreach ($catalogues as $catalogue) {
            $keys[] = array_keys($catalogue->all());
        }
        $keys = array_unique(array_merge(...$keys));

        return array_map(static fn ($key) => $key, $keys);
    }

    public function resolved($arguments)
    {
        return array_map(static fn ($key) => $key, array_keys($this->resolve($arguments)));
    }

    private function resolve(mixed $value): mixed
    {
        return $value;
    }
}"#;
        let expected = source.replace("fn ($key)", "fn (int|string $key)");
        let mut collector = Collector::new();
        rustor_base::testing::with_root(source, |_, root| collector.collect(root));
        assert_rule(
            &AddArrayCallbackClosureParamType::with_collector(None, Arc::new(collector)),
            source,
            &expected,
        );
    }

    /// symfony/symfony: EnumRequirement maps the cases of `@param class-string<T>|list<T>`, a template of the method
    /// PHPStan reads as its bound.
    #[test]
    fn types_items_of_a_method_template_by_its_bound() {
        let source = r#"<?php
final class Requirement
{
    /**
     * @template T of \BackedEnum
     *
     * @param class-string<T>|list<T> $cases
     */
    public function bounded(string|array $cases)
    {
        if (\is_string($cases)) {
            $cases = $cases::cases();
        }

        return array_map(static fn ($case) => $case->value, $cases);
    }

    /**
     * @template T
     *
     * @param list<T> $items
     */
    public function unbounded(array $items)
    {
        if ($items === []) {
            $items = [];
        }

        return array_map(static fn ($item) => $item, $items);
    }
}"#;
        let expected = source.replace("static fn ($case)", "static fn (\\BackedEnum $case)");
        let mut collector = Collector::new();
        rustor_base::testing::with_root(source, |_, root| collector.collect(root));
        assert_rule(
            &AddArrayCallbackClosureParamType::with_collector(None, Arc::new(collector)),
            source,
            &expected,
        );
    }

    /// symfony/symfony: DoctrineExtractor filters the field names of an ORM ClassMetadata, whose `{@inheritDoc}` reads
    /// the `@return array<int, string>` of the interface method it implements.
    #[test]
    fn types_items_of_a_return_documented_by_the_overridden_method() {
        let source = r#"<?php
interface Metadata
{
    /**
     * @return array<int, string>
     */
    public function getFieldNames(): array;

    /**
     * @return array<int, string>
     */
    public function getAssociationNames(): array;
}

class EntityMetadata implements Metadata
{
    /**
     * {@inheritDoc}
     */
    public function getFieldNames(): array
    {
        return [];
    }

    /**
     * @return array
     */
    public function getAssociationNames(): array
    {
        return [];
    }
}

final class Extractor
{
    public function properties(EntityMetadata $metadata): array
    {
        $fields = array_filter($metadata->getFieldNames(), static fn ($field) => $field !== '');
        $associations = array_filter($metadata->getAssociationNames(), static fn ($association) => $association !== '');

        return array_merge($fields, $associations);
    }
}"#;
        let expected = source.replace("static fn ($field)", "static fn (string $field)");
        let mut collector = Collector::new();
        rustor_base::testing::with_root(source, |_, root| collector.collect(root));
        assert_rule(
            &AddArrayCallbackClosureParamType::with_collector(None, Arc::new(collector)),
            source,
            &expected,
        );
    }

    /// symfony/symfony: Application filters the alternatives of `if ($alternatives = ...)`, a non-empty array Rector
    /// reads as an array of mixed.
    #[test]
    fn leaves_items_of_an_array_proven_non_empty() {
        let source = r#"<?php
final class Finder
{
    /** @var non-empty-array<string> */
    private readonly array $sources;

    /** @param string[] $sources */
    public function __construct(array $sources)
    {
        $this->sources = $sources;
    }

    /** @return string[] */
    private function all(): array
    {
        return [];
    }

    /** @return non-empty-list<string> */
    private function some(): array
    {
        return ['a'];
    }

    /**
     * @param string[] $names
     * @param non-empty-list<string> $required
     */
    public function run(array $names, array $required)
    {
        if ($found = $this->all()) {
            array_filter($found, fn ($name): bool => $name !== '');
        }
        if ($names) {
            array_map(fn ($name) => $name, $names);
        }
        if ($names !== []) {
            array_map(fn ($name) => $name, $names);
        }
        if (count($names) > 0) {
            array_map(fn ($name) => $name, $names);
        }
        if (empty($names)) {
            return;
        }
        array_map(fn ($name) => $name, $required);
        array_map(fn ($name) => $name, $this->some());
        array_map(fn ($source) => $source, $this->sources);
    }

    /** @param string[] $names */
    public function plain(array $names)
    {
        array_map(fn ($name) => $name, $names);
        array_map(fn ($name) => $name, $this->all());
    }
}"#;
        let (head, tail) = source.split_at(source.find("public function plain").unwrap_or_default());
        let expected = format!(
            "{}{}",
            head.replace("fn ($source)", "fn (string $source)"),
            tail.replace("fn ($name)", "fn (string $name)")
        );
        let mut collector = Collector::new();
        rustor_base::testing::with_root(source, |_, root| collector.collect(root));
        assert_rule(
            &AddArrayCallbackClosureParamType::with_collector(None, Arc::new(collector)),
            source,
            &expected,
        );
    }
}
