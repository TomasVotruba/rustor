//! Turns `==`/`!=` into `===`/`!==` when both operands provably share one
//! scalar type: bool, int or float. Strings count only when one side is a
//! non-numeric literal, a constant or a local holding one, or a `::class`, since two numeric strings compare as
//! numbers under `==`. A call to a native function is typed by its PHP 8.0+
//! signature, also through a local it seeds. A variable read after an
//! `is_string()` check that nothing in between may undo is a string. A class
//! constant another file declares is typed by its literal value. A method
//! call on a parameter typed with a class or interface takes the native return
//! type the project declares for it. The flow pass types an operand first; these cover what it leaves open.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{
    ExprBinaryIdentical, ExprBinaryNotIdentical, ExprClassConstFetch, ExprFunctionCall, ExprMethodCall, IntoNode, Node,
};
use php_parser::token::{Token, TokenId};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::literalvalue::is_non_numeric_string;

use rustor_base::classsignature::ConstantLookup;
use rustor_base::rule::internal::callarg::is_first_class_callable;
use rustor_base::rule::internal::flow::{Atom, Kind, Type, TypeMap};
use rustor_base::rule::internal::localvalue::Values;
use rustor_base::rule::internal::nodeutil::{identifier_name, node_id, text};
use rustor_base::rule::internal::types;
use rustor_base::rule::internal::variablescope::has_hidden_access;
use rustor_base::rule::internal::{funccall, methodreturn, nativefunction, nodewalk, tokens};

/// The PHP constants holding a string that is never a number.
const TEXT_CONSTANTS: [&str; 5] = [
    "DIRECTORY_SEPARATOR",
    "PATH_SEPARATOR",
    "PHP_EOL",
    "PHP_OS",
    "PHP_OS_FAMILY",
];

/// The PHP constants holding a string that may read as a number.
const STRING_CONSTANTS: [&str; 2] = ["ICONV_IMPL", "PHP_VERSION"];

/// The PHP constants holding an int.
const INT_CONSTANTS: [&str; 18] = [
    "E_ALL",
    "E_COMPILE_ERROR",
    "E_COMPILE_WARNING",
    "E_CORE_ERROR",
    "E_CORE_WARNING",
    "E_DEPRECATED",
    "E_ERROR",
    "E_NOTICE",
    "E_PARSE",
    "E_RECOVERABLE_ERROR",
    "E_USER_DEPRECATED",
    "E_USER_ERROR",
    "E_USER_NOTICE",
    "E_USER_WARNING",
    "E_WARNING",
    "PHP_VERSION_ID",
    "SORT_ASC",
    "SORT_DESC",
];

/// Replaces a loose comparison of same-typed scalars with a strict one.
#[derive(Default)]
pub struct UseIdenticalOverEqualWithSameType {
    php_version: Option<Version>,
    project_constants: Option<ConstantLookup>,
    collector: Option<Arc<Collector>>,
}

impl UseIdenticalOverEqualWithSameType {
    pub fn new(php_version: Option<Version>) -> Self {
        UseIdenticalOverEqualWithSameType {
            php_version,
            project_constants: None,
            collector: None,
        }
    }

    /// Types a fetch of a class constant from the literal the project declares it with.
    pub fn with_project_constants(mut self, lookup: ConstantLookup) -> Self {
        self.project_constants = Some(lookup);
        self
    }

    /// Also reads the return types of methods the project declares.
    pub fn with_collector(mut self, collector: Arc<Collector>) -> Self {
        self.collector = Some(collector);
        self
    }
}

impl Rule for UseIdenticalOverEqualWithSameType {
    fn name(&self) -> &'static str {
        "use-identical-over-equal-with-same-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if !has_loose_comparison(root) {
            return false;
        }
        let native_functions = self
            .php_version
            .is_none_or(|version| !version.less(&Version::new(8, 0)));
        // the flow pass reads the PHP 8 signatures
        let flow = native_functions.then(|| context.types(root, self.collector.as_deref()));
        let same_typed = same_typed_comparisons(
            root,
            context,
            native_functions,
            flow.as_deref(),
            self.project_constants.as_ref(),
            self.collector.as_deref(),
        );
        if same_typed.is_empty() {
            return false;
        }
        let arena = context.arena;
        let operator = |original: Option<&Token<'a>>, id: TokenId, value: &str| {
            Some(tokens::with_trivia(
                arena,
                tokens::token(arena, id, value),
                original.and_then(|token| token.free_floating),
            ))
        };
        let mut changed = false;
        nodewalk::replace(root, &mut |node| {
            if !same_typed.contains(&node_id(node)) {
                return None;
            }
            let replacement = match node {
                Node::ExprBinaryEqual(comparison) => Some(
                    ExprBinaryIdentical {
                        left: comparison.left.take(),
                        op_tkn: operator(comparison.op_tkn, TokenId::T_IS_IDENTICAL, "==="),
                        right: comparison.right.take(),
                        ..Default::default()
                    }
                    .node(arena),
                ),
                Node::ExprBinaryNotEqual(comparison) => Some(
                    ExprBinaryNotIdentical {
                        left: comparison.left.take(),
                        op_tkn: operator(comparison.op_tkn, TokenId::T_IS_NOT_IDENTICAL, "!=="),
                        right: comparison.right.take(),
                        ..Default::default()
                    }
                    .node(arena),
                ),
                _ => None,
            };
            changed |= replacement.is_some();
            replacement
        });
        changed
    }
}

fn has_loose_comparison(root: &Node<'_>) -> bool {
    let mut found = false;
    nodewalk::inspect(root, &mut |node| {
        found |= matches!(node, Node::ExprBinaryEqual(_) | Node::ExprBinaryNotEqual(_));
        !found
    });
    found
}

/// The loose comparisons, by address, whose operands share one scalar type.
fn same_typed_comparisons<'a>(
    root: &Node<'a>,
    context: &FileContext<'a>,
    native_functions: bool,
    flow: Option<&TypeMap>,
    project_constants: Option<&ConstantLookup>,
    collector: Option<&Collector>,
) -> HashSet<usize> {
    let types = Types {
        resolver: Values::new(root, context),
        kinds: if native_functions {
            context.file_object_types(root)
        } else {
            context.file_object_types_before_php80(root)
        },
        native_functions,
        flow,
        narrowed_strings: narrowed_strings(root),
        project_constants,
        method_calls: collector
            .map(|collector| parameter_method_calls(root, collector))
            .unwrap_or_default(),
    };
    let mut found = HashSet::new();
    nodewalk::inspect(root, &mut |node| {
        let operands = match node {
            Node::ExprBinaryEqual(comparison) => (comparison.left.as_ref(), comparison.right.as_ref()),
            Node::ExprBinaryNotEqual(comparison) => (comparison.left.as_ref(), comparison.right.as_ref()),
            _ => return true,
        };
        if let (Some(left), Some(right)) = operands
            && have_same_type(left, right, &types)
        {
            found.insert(node_id(node));
        }
        true
    });
    found
}

fn have_same_type(left: &Node<'_>, right: &Node<'_>, types: &Types<'_, '_, '_>) -> bool {
    let left_kind = types.kind(Some(left));
    if left_kind != types.kind(Some(right)) {
        return false;
    }
    match left_kind {
        Kind::Bool | Kind::Int | Kind::Float => true,
        Kind::String => types.is_non_numeric(left) || types.is_non_numeric(right),
        _ => false,
    }
}

/// The types of the flow pass, extended for this rule.
struct Types<'t, 'a, 'l> {
    /// Reads the value a local was assigned
    resolver: Values<'t, 'a>,
    kinds: types::Types<'t>,
    /// Whether native functions are typed by their PHP 8.0+ signatures
    native_functions: bool,
    flow: Option<&'l TypeMap>,
    /// The variable reads an `is_string()` check proves to be strings
    narrowed_strings: HashSet<usize>,
    project_constants: Option<&'l ConstantLookup>,
    /// The method calls on typed parameters, by address, typed from the project's declarations
    method_calls: HashMap<usize, Kind>,
}

impl Types<'_, '_, '_> {
    /// Whether an operand is a string PHP never reads as a number: a literal, a class name, a constant holding one,
    /// or a local assigned one.
    fn is_non_numeric(&self, expr: &Node<'_>) -> bool {
        match expr {
            Node::ExprBrackets(brackets) => {
                return brackets.expr.as_ref().is_some_and(|expr| self.is_non_numeric(expr));
            }
            Node::ExprConstFetch(_) if TEXT_CONSTANTS.iter().any(|name| funccall::is_constant(expr, name)) => {
                return true;
            }
            _ => {}
        }
        is_non_numeric_string(expr)
            || self.flow.is_some_and(|flow| flow.is_non_numeric_constant(expr))
            || matches!(expr, Node::ExprVariable(_)) && self.resolver.get(expr).is_some_and(is_non_numeric_string)
    }

    /// The flow pass first, then what this rule proves where flow knows no scalar.
    fn kind(&self, expr: Option<&Node<'_>>) -> Kind {
        match expr
            .and_then(|expr| self.flow?.get(expr))
            .map_or(Kind::Unknown, flow_kind)
        {
            Kind::Unknown => self.proven_kind(expr),
            known => known,
        }
    }

    /// Extends the native type resolver with a ternary whose branches agree, a
    /// `::class` fetch, a native function call and a local only its seed writes.
    fn proven_kind(&self, expr: Option<&Node<'_>>) -> Kind {
        let Some(expr) = expr else {
            return Kind::Unknown;
        };
        match expr {
            Node::ExprBrackets(brackets) => return self.kind(brackets.expr.as_ref()),
            Node::ExprTernary(ternary) => {
                if ternary.if_true.is_none() {
                    return Kind::Unknown;
                }
                let branch_kind = self.kind(ternary.if_true.as_ref());
                if branch_kind != self.kind(ternary.if_false.as_ref()) {
                    return Kind::Unknown;
                }
                return branch_kind;
            }
            Node::ExprClassConstFetch(fetch) if is_class_name_fetch(fetch) => return Kind::String,
            Node::ExprClassConstFetch(fetch) => {
                if let Some(kind) = self.project_constant_kind(fetch) {
                    return kind;
                }
            }
            Node::ExprVariable(_) if self.narrowed_strings.contains(&node_id(expr)) => return Kind::String,
            Node::ExprMethodCall(call) => {
                if let Some(&kind) = self.method_calls.get(&node_id(expr)) {
                    return kind;
                }
                if self.native_functions
                    && let Some(kind) = new_native_method_kind(call)
                {
                    return kind;
                }
            }
            Node::ExprConstFetch(_) => {
                let is_any = |names: &[&str]| names.iter().any(|name| funccall::is_constant(expr, name));
                if is_any(&TEXT_CONSTANTS) || is_any(&STRING_CONSTANTS) {
                    return Kind::String;
                }
                if is_any(&INT_CONSTANTS) {
                    return Kind::Int;
                }
            }
            Node::ExprFunctionCall(_) if self.native_functions => {
                if let Some(kind) = nativefunction::return_type(expr).and_then(scalar_kind) {
                    return kind;
                }
            }
            _ => {}
        }
        let kind = self.kinds.get(expr).map_or(Kind::Unknown, Type::kind);
        if kind != Kind::Unknown {
            return kind;
        }
        if matches!(expr, Node::ExprVariable(_))
            && let Some(value) = self.resolver.get(expr)
        {
            return self.kind(Some(value));
        }
        Kind::Unknown
    }
}

/// The variable reads, by address, an `is_string()` check proves to be
/// strings: in the right side of `is_string($a) && ...`, and in the body of
/// `if (is_string($a))`, followed through plain copies like `$b = $a;`. A read
/// counts only when nothing between the check and it may write the variable.
fn narrowed_strings(root: &Node<'_>) -> HashSet<usize> {
    let mut found = HashSet::new();
    nodewalk::inspect(root, &mut |node| {
        let (params, body): (&[Node<'_>], &[Node<'_>]) = match node {
            Node::StmtFunction(function) => (slice(&function.params), slice(&function.stmts)),
            Node::StmtClassMethod(method) => match &method.stmt {
                Some(Node::StmtStmtList(list)) => (slice(&method.params), slice(&list.stmts)),
                _ => return true,
            },
            Node::ExprClosure(closure) => (slice(&closure.params), slice(&closure.stmts)),
            _ => return true,
        };
        if body
            .iter()
            .any(|statement| has_hidden_access(statement) || has_goto(statement))
        {
            return true;
        }
        let aliased = aliased_variables(params, body);
        let narrowing = Narrowing { aliased: &aliased };
        for statement in body {
            narrowing.visit(statement, &mut found);
        }
        true
    });
    found
}

struct Narrowing<'s> {
    /// Variables a reference, global or static may change behind a call
    aliased: &'s HashSet<String>,
}

impl Narrowing<'_> {
    /// Narrows inside one node of a function body, skipping nested function-likes.
    fn visit(&self, node: &Node<'_>, found: &mut HashSet<usize>) {
        nodewalk::inspect(node, &mut |node| match node {
            Node::StmtFunction(_) | Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtClass(_) => false,
            Node::ExprBinaryBooleanAnd(and) => {
                let (Some(left), Some(right)) = (&and.left, &and.right) else {
                    return true;
                };
                let names: Vec<&str> = self
                    .checked_strings(left)
                    .into_iter()
                    .filter(|name| !may_write(left, name) && !may_write(right, name))
                    .collect();
                mark_reads(right, &names, found);
                true
            }
            Node::StmtIf(statement) => {
                let (Some(cond), Some(body)) = (&statement.cond, &statement.stmt) else {
                    return true;
                };
                let names: Vec<&str> = self
                    .checked_strings(cond)
                    .into_iter()
                    .filter(|name| !may_write(cond, name))
                    .collect();
                if !names.is_empty() {
                    let body = match body {
                        Node::StmtStmtList(list) => slice(&list.stmts),
                        single => std::slice::from_ref(single),
                    };
                    self.narrow_statements(body, names, found);
                }
                true
            }
            _ => true,
        });
    }

    /// Follows the string variables through statements run in order.
    fn narrow_statements<'a>(&self, statements: &[Node<'a>], mut known: Vec<&'a str>, found: &mut HashSet<usize>) {
        for statement in statements {
            if known.is_empty() {
                return;
            }
            known.retain(|name| !may_write(statement, name));
            mark_reads(statement, &known, found);
            if let Some((target, source)) = variable_copy(statement)
                && known.contains(&source)
                && !self.aliased.contains(target)
                && is_plain_local(target)
            {
                known.push(target);
            }
        }
    }

    /// The local variables the top-level conjuncts of a condition check with `is_string()`.
    fn checked_strings<'a>(&self, cond: &Node<'a>) -> Vec<&'a str> {
        let mut names = Vec::new();
        let mut pending = vec![cond];
        while let Some(expr) = pending.pop() {
            match expr {
                Node::ExprBrackets(brackets) => pending.extend(brackets.expr.as_ref()),
                Node::ExprBinaryBooleanAnd(and) => {
                    pending.extend(and.left.as_ref());
                    pending.extend(and.right.as_ref());
                }
                Node::ExprFunctionCall(call) => {
                    let Some(name) = is_string_argument(call) else {
                        continue;
                    };
                    if is_plain_local(name) && !self.aliased.contains(name) {
                        names.push(name);
                    }
                }
                _ => {}
            }
        }
        names
    }
}

/// The variable `is_string($name)` checks.
fn is_string_argument<'a>(call: &ExprFunctionCall<'a>) -> Option<&'a str> {
    let part = funccall::single_name_part(call.function.as_ref())?;
    if !text(part.value).eq_ignore_ascii_case("is_string") {
        return None;
    }
    let [Node::Argument(argument)] = slice(&call.args) else {
        return None;
    };
    if argument.variadic_tkn.is_some() || argument.placeholder_tkn.is_some() || argument.name.is_some() {
        return None;
    }
    let Some(Node::ExprVariable(variable)) = &argument.expr else {
        return None;
    };
    identifier_name(variable.name.as_ref())
}

/// The target and source of a statement `$target = $source;`.
fn variable_copy<'a>(statement: &Node<'a>) -> Option<(&'a str, &'a str)> {
    let Node::StmtExpression(statement) = statement else {
        return None;
    };
    let Some(Node::ExprAssign(assign)) = &statement.expr else {
        return None;
    };
    let (Some(Node::ExprVariable(target)), Some(Node::ExprVariable(source))) = (&assign.var, &assign.expr) else {
        return None;
    };
    Some((
        identifier_name(target.name.as_ref())?,
        identifier_name(source.name.as_ref())?,
    ))
}

/// Whether a name is a local nothing outside the function may change.
fn is_plain_local(name: &str) -> bool {
    name != "$this" && name != "$GLOBALS" && !name.starts_with("$_")
}

/// Whether a node may write the variable: any write [`methodreturn::is_written`]
/// sees, or passing it to a call that may take it by reference; a native
/// function taking every argument by value is safe.
fn may_write(node: &Node<'_>, name: &str) -> bool {
    if methodreturn::is_written(node, name) {
        return true;
    }
    let mut by_value = HashSet::new();
    let mut passed = false;
    nodewalk::inspect(node, &mut |node| {
        match node {
            Node::ExprFunctionCall(call) => {
                let native_by_value = funccall::single_name_part(call.function.as_ref())
                    .and_then(|part| nativefunction::lookup(text(part.value)))
                    .is_some_and(|function| !function.takes_by_reference);
                if native_by_value {
                    by_value.extend(slice(&call.args).iter().map(node_id));
                }
            }
            Node::Argument(argument) => {
                passed |= !by_value.contains(&node_id(node))
                    && argument.expr.as_ref().is_some_and(|expr| roots_at(expr, name));
            }
            _ => {}
        }
        !passed
    });
    passed
}

/// Whether an expression is the variable or a dim or property fetch on it.
fn roots_at(mut expr: &Node<'_>, name: &str) -> bool {
    loop {
        expr = match expr {
            Node::ExprVariable(variable) => return identifier_name(variable.name.as_ref()) == Some(name),
            Node::ExprArrayDimFetch(fetch) => match &fetch.var {
                Some(var) => var,
                None => return false,
            },
            Node::ExprPropertyFetch(fetch) => match &fetch.var {
                Some(var) => var,
                None => return false,
            },
            _ => return false,
        };
    }
}

/// Marks the reads of the named variables, outside nested function-likes.
fn mark_reads(node: &Node<'_>, names: &[&str], found: &mut HashSet<usize>) {
    if names.is_empty() {
        return;
    }
    nodewalk::inspect(node, &mut |node| match node {
        Node::StmtFunction(_) | Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtClass(_) => false,
        Node::ExprVariable(variable) => {
            if identifier_name(variable.name.as_ref()).is_some_and(|own| names.contains(&own)) {
                found.insert(node_id(node));
            }
            true
        }
        _ => true,
    });
}

/// The variables a function body binds by reference, declares global or
/// static, or takes as a by-reference parameter.
fn aliased_variables(params: &[Node<'_>], body: &[Node<'_>]) -> HashSet<String> {
    let mut aliased = HashSet::new();
    for parameter in params {
        if let Node::Parameter(parameter) = parameter
            && parameter.ampersand_tkn.is_some()
            && let Some(Node::ExprVariable(variable)) = &parameter.var
            && let Some(name) = identifier_name(variable.name.as_ref())
        {
            aliased.insert(name.to_string());
        }
    }
    for statement in body {
        nodewalk::inspect(statement, &mut |node| {
            let mut add = |target: Option<&Node<'_>>| {
                if let Some(Node::ExprVariable(variable)) = target
                    && let Some(name) = identifier_name(variable.name.as_ref())
                {
                    aliased.insert(name.to_string());
                }
            };
            match node {
                Node::ExprAssignReference(assign) => {
                    add(assign.var.as_ref());
                    add(assign.expr.as_ref());
                }
                Node::ExprArrayItem(item) if item.ampersand_tkn.is_some() => add(item.val.as_ref()),
                Node::ExprClosureUse(closure_use) if closure_use.ampersand_tkn.is_some() => {
                    add(closure_use.var.as_ref())
                }
                Node::StmtForeach(foreach) if foreach.ampersand_tkn.is_some() => add(foreach.var.as_ref()),
                Node::StmtGlobal(global) => global.vars.iter().flatten().for_each(|variable| add(Some(variable))),
                Node::StmtStaticVar(variable) => add(variable.var.as_ref()),
                _ => {}
            }
            true
        });
    }
    aliased
}

fn has_goto(statement: &Node<'_>) -> bool {
    let mut found = false;
    nodewalk::inspect(statement, &mut |node| {
        found |= matches!(node, Node::StmtGoto(_) | Node::StmtLabel(_));
        !found
    });
    found
}

fn slice<'t, 'a>(nodes: &'t Option<php_parser::ast::Vec<'a, Node<'a>>>) -> &'t [Node<'a>] {
    nodes.as_deref().unwrap_or_default()
}

impl Types<'_, '_, '_> {
    /// Types a fetch of a constant of a named class from the literal it holds.
    fn project_constant_kind(&self, fetch: &ExprClassConstFetch<'_>) -> Option<Kind> {
        let lookup = self.project_constants?;
        let class = fetch.class.as_ref()?;
        if !matches!(
            class,
            Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_)
        ) {
            return None;
        }
        let class_name = resolved_name(class)?;
        let bare = class_name.strip_prefix('\\').unwrap_or(class_name);
        if matches!(bare.to_lowercase().as_str(), "self" | "static" | "parent") {
            return None;
        }
        let constant_name = identifier_name(fetch.r#const.as_ref())?;
        scalar_kind(&lookup(class_name, constant_name)?)
    }
}

/// Types, by address, the `$param->name()` calls on a parameter declared with
/// one class or interface that nothing rebinds, from the native scalar return
/// type the project declares for that method. An override may only narrow it.
fn parameter_method_calls(root: &Node<'_>, collector: &Collector) -> HashMap<usize, Kind> {
    let mut calls = HashMap::new();
    nodewalk::inspect(root, &mut |node| {
        let (params, body): (&[Node<'_>], &[Node<'_>]) = match node {
            Node::StmtFunction(function) => (slice(&function.params), slice(&function.stmts)),
            Node::StmtClassMethod(method) => match &method.stmt {
                Some(Node::StmtStmtList(list)) => (slice(&method.params), slice(&list.stmts)),
                _ => return true,
            },
            Node::ExprClosure(closure) => (slice(&closure.params), slice(&closure.stmts)),
            Node::ExprArrowFunction(function) => (slice(&function.params), function.expr.as_slice()),
            _ => return true,
        };
        if body.iter().any(has_hidden_access) {
            return true;
        }
        let classes: HashMap<&str, &str> = params
            .iter()
            .filter_map(parameter_class)
            .filter(|(name, _)| !body.iter().any(|statement| may_rebind(statement, name)))
            .collect();
        if classes.is_empty() {
            return true;
        }
        for statement in body {
            nodewalk::inspect(statement, &mut |node| match node {
                Node::StmtFunction(_) | Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtClass(_) => false,
                Node::ExprMethodCall(call) => {
                    if let Some(Node::ExprVariable(variable)) = &call.var
                        && let Some(class_name) =
                            identifier_name(variable.name.as_ref()).and_then(|name| classes.get(name))
                        && let Some(method_name) = identifier_name(call.method.as_ref())
                        && !is_first_class_callable(slice(&call.args))
                        && let Some(method) = collector.declared_method(class_name, method_name)
                        && let Some(kind) = declared_scalar_kind(&method.return_type.source)
                    {
                        calls.insert(node_id(node), kind);
                    }
                    true
                }
                _ => true,
            });
        }
        true
    });
    calls
}

/// The variable and fully qualified class of a by-value parameter declared
/// with one class or interface and no default.
fn parameter_class<'a>(parameter: &Node<'a>) -> Option<(&'a str, &'a str)> {
    let Node::Parameter(parameter) = parameter else {
        return None;
    };
    if parameter.ampersand_tkn.is_some() || parameter.variadic_tkn.is_some() || parameter.default_value.is_some() {
        return None;
    }
    let type_node = parameter.r#type.as_ref()?;
    if !matches!(type_node, Node::Name(_) | Node::NameFullyQualified(_)) {
        return None;
    }
    let class_name = resolved_name(type_node)?;
    let bare = class_name.strip_prefix('\\').unwrap_or(class_name);
    if matches!(bare.to_lowercase().as_str(), "self" | "static" | "parent") {
        return None;
    }
    let Some(Node::ExprVariable(variable)) = &parameter.var else {
        return None;
    };
    Some((identifier_name(variable.name.as_ref())?, class_name))
}

/// Whether a statement may rebind the variable: any write
/// [`methodreturn::is_written`] sees, or passing it to a call that may take it
/// by reference.
fn may_rebind(statement: &Node<'_>, name: &str) -> bool {
    if methodreturn::is_written(statement, name) {
        return true;
    }
    let mut passed = false;
    nodewalk::inspect(statement, &mut |node| {
        passed |= matches!(node, Node::Argument(argument)
            if matches!(&argument.expr, Some(Node::ExprVariable(variable))
                if identifier_name(variable.name.as_ref()) == Some(name)));
        !passed
    });
    passed
}

/// The scalar kind of a declared return type, `bool` included.
fn declared_scalar_kind(type_name: &str) -> Option<Kind> {
    match type_name.to_ascii_lowercase().as_str() {
        "bool" => Some(Kind::Bool),
        lowered => scalar_kind(lowered),
    }
}

/// The scalar every member of a flow type is.
fn flow_kind(known: &Type) -> Kind {
    match known.atoms() {
        _ if known.is_truthy_int() => Kind::Int,
        [Atom::Int] => Kind::Int,
        [Atom::Float] => Kind::Float,
        [Atom::String] => Kind::String,
        [Atom::True | Atom::False] | [Atom::True, Atom::False] | [Atom::False, Atom::True] => Kind::Bool,
        _ => Kind::Unknown,
    }
}

fn scalar_kind(type_name: &str) -> Option<Kind> {
    match type_name {
        "int" => Some(Kind::Int),
        "float" => Some(Kind::Float),
        "string" => Some(Kind::String),
        _ => None,
    }
}

fn is_class_name_fetch(fetch: &ExprClassConstFetch<'_>) -> bool {
    identifier_name(fetch.r#const.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("class"))
}

/// The kind of `(new NativeClass(...))->method()`.
fn new_native_method_kind(call: &ExprMethodCall<'_>) -> Option<Kind> {
    if is_first_class_callable(slice(&call.args)) {
        return None;
    }
    let mut object = call.var.as_ref()?;
    while let Node::ExprBrackets(brackets) = object {
        object = brackets.expr.as_ref()?;
    }
    let Node::ExprNew(new) = object else {
        return None;
    };
    let class_name = resolved_name(new.class.as_ref()?)?;
    scalar_kind(nativefunction::method_return_type(
        class_name,
        identifier_name(call.method.as_ref())?,
    )?)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::UseIdenticalOverEqualWithSameType;
    use php_parser::version::Version;
    use rustor_base::classsignature::Collector;
    use rustor_base::classsignature::ConstantLookup;
    use rustor_base::testing::{assert_rule, with_root};

    const PROVIDER: &str = "<?php\nnamespace App;\ninterface MetaSearchProviderInterface {\n    public function getSortOrder(): int;\n    public function getLabel(): ?int;\n}";

    fn with_provider() -> UseIdenticalOverEqualWithSameType {
        let mut collector = Collector::new();
        with_root(PROVIDER, |_, root| collector.collect(root));
        UseIdenticalOverEqualWithSameType::default().with_collector(Arc::new(collector))
    }

    fn assert(source: &str, expected: &str) {
        assert_rule(&UseIdenticalOverEqualWithSameType::default(), source, expected);
    }

    #[test]
    fn rewrites_int_params() {
        assert(
            "<?php\nfunction run(int $first, int $second) {\n    $isSame = $first == $second;\n    $isDifferent = $first != $second;\n}",
            "<?php\nfunction run(int $first, int $second) {\n    $isSame = $first === $second;\n    $isDifferent = $first !== $second;\n}",
        );
    }

    #[test]
    fn rewrites_a_bool_method_against_true() {
        assert(
            "<?php\nclass Foo {\n    public function run() {\n        return $this->value() == true;\n    }\n    private function value(): bool { return true; }\n}",
            "<?php\nclass Foo {\n    public function run() {\n        return $this->value() === true;\n    }\n    private function value(): bool { return true; }\n}",
        );
    }

    #[test]
    fn rewrites_a_float_method_against_a_float_literal() {
        assert(
            "<?php\nclass Foo {\n    public function run() {\n        return $this->value() == 1.0;\n    }\n    private function value(): float { return 1.0; }\n}",
            "<?php\nclass Foo {\n    public function run() {\n        return $this->value() === 1.0;\n    }\n    private function value(): float { return 1.0; }\n}",
        );
    }

    #[test]
    fn rewrites_native_strings_and_a_native_method_call() {
        assert(
            "<?php\n$a = 'Windows' == PHP_OS_FAMILY;\n$b = gettype($first) == gettype($second);\n$c = (new ReflectionMethod('A', 'b'))->getNumberOfParameters() == 2;\n$d = '1' == PHP_VERSION;\n$e = (new Mine())->getNumberOfParameters() == 2;",
            "<?php\n$a = 'Windows' === PHP_OS_FAMILY;\n$b = gettype($first) === gettype($second);\n$c = (new ReflectionMethod('A', 'b'))->getNumberOfParameters() === 2;\n$d = '1' == PHP_VERSION;\n$e = (new Mine())->getNumberOfParameters() == 2;",
        );
    }

    #[test]
    fn rewrites_bracketed_int_ternaries() {
        assert(
            "<?php\nif ((true ? 1 : 0) != (true ? 1 : 0)) {\n}",
            "<?php\nif ((true ? 1 : 0) !== (true ? 1 : 0)) {\n}",
        );
    }

    #[test]
    fn rewrites_a_string_against_a_non_numeric_literal() {
        assert(
            "<?php\nclass Foo {\n    public function run() {\n        return $this->value() == 'hi';\n    }\n    private function value(): string { return 'hello'; }\n}",
            "<?php\nclass Foo {\n    public function run() {\n        return $this->value() === 'hi';\n    }\n    private function value(): string { return 'hello'; }\n}",
        );
    }

    #[test]
    fn rewrites_a_class_name_fetch_against_a_literal() {
        assert(
            "<?php\nabstract class Foo {\n    public function run() {\n        return 'SomeClass' == $this::class;\n    }\n}",
            "<?php\nabstract class Foo {\n    public function run() {\n        return 'SomeClass' === $this::class;\n    }\n}",
        );
    }

    #[test]
    fn rewrites_native_function_calls() {
        assert(
            "<?php\nfunction run($user, $current, $default) {\n    if (strtolower((string) $user) == 'admin') {\n    }\n    return strcasecmp((string) $current, $default) == 0;\n}",
            "<?php\nfunction run($user, $current, $default) {\n    if (strtolower((string) $user) === 'admin') {\n    }\n    return strcasecmp((string) $current, $default) === 0;\n}",
        );
    }

    #[test]
    fn rewrites_a_local_seeded_by_a_native_function_call() {
        assert(
            "<?php\nfunction run($object_guid) {\n    $hex_guid = bin2hex($object_guid);\n\n    if ($hex_guid == '') {\n        return '';\n    }\n}",
            "<?php\nfunction run($object_guid) {\n    $hex_guid = bin2hex($object_guid);\n\n    if ($hex_guid === '') {\n        return '';\n    }\n}",
        );
    }

    #[test]
    fn keeps_native_function_calls_before_php_8() {
        let rule = UseIdenticalOverEqualWithSameType::new(Some(Version::new(7, 4)));
        let source = "<?php\nfunction run($text) {\n    return substr($text, 5) == '';\n}";
        assert_rule(&rule, source, source);
    }

    #[test]
    fn keeps_a_local_written_after_its_native_function_seed() {
        let source = "<?php\nfunction run($object_guid) {\n    $hex_guid = bin2hex($object_guid);\n    if (rand(0, 1)) {\n        $hex_guid = null;\n    }\n    return $hex_guid == '';\n}";
        assert(source, source);
    }

    #[test]
    fn keeps_a_local_read_before_its_native_function_seed() {
        let source = "<?php\nfunction run($object_guid) {\n    $empty = $hex_guid == '';\n    $hex_guid = bin2hex($object_guid);\n}";
        assert(source, source);
    }

    #[test]
    fn keeps_a_namespaced_or_unknown_function_call() {
        let source = "<?php\nfunction run($text) {\n    return \\Foo\\strtolower($text) == 'admin' || custom($text) == 'admin';\n}";
        assert(source, source);
    }

    #[test]
    fn rewrites_a_variable_checked_by_is_string() {
        assert(
            "<?php\nfunction run(array $files) {\n    foreach ($files as $file) {\n        if (is_string($file) && $file != '') {\n        }\n    }\n}",
            "<?php\nfunction run(array $files) {\n    foreach ($files as $file) {\n        if (is_string($file) && $file !== '') {\n        }\n    }\n}",
        );
    }

    #[test]
    fn rewrites_a_copy_of_a_variable_checked_by_is_string() {
        assert(
            "<?php\nfunction run($params) {\n    if (is_string($params)) {\n        $suffix = $params;\n        $params = [];\n        if ($suffix != '') {\n            $params['variant'] = $suffix;\n        }\n    }\n}",
            "<?php\nfunction run($params) {\n    if (is_string($params)) {\n        $suffix = $params;\n        $params = [];\n        if ($suffix !== '') {\n            $params['variant'] = $suffix;\n        }\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_variable_written_after_its_is_string_check() {
        let source = "<?php\nfunction run($params) {\n    if (is_string($params)) {\n        $params = [];\n        if ($params != '') {\n        }\n    }\n    return is_string($params) && ($params = 1) && $params != '';\n}";
        assert(source, source);
    }

    #[test]
    fn keeps_a_variable_passed_on_after_its_is_string_check() {
        let source = "<?php\nfunction run($params) {\n    if (is_string($params)) {\n        fill($params);\n        if ($params != '') {\n        }\n    }\n}";
        assert(source, source);
    }

    #[test]
    fn keeps_a_variable_bound_by_reference() {
        let source = "<?php\nfunction run($params) {\n    $alias = &$params;\n    return is_string($params) && change() && $params != '';\n}";
        assert(source, source);
    }

    #[test]
    fn keeps_a_negated_is_string_check_and_an_else_branch() {
        let source = "<?php\nfunction run($params) {\n    if (!is_string($params) && $params != '') {\n    }\n    if (is_string($params)) {\n    } else {\n        return $params != '';\n    }\n    return is_string($params) || $params != '';\n}";
        assert(source, source);
    }

    #[test]
    fn keeps_a_closure_variable_of_the_same_name() {
        let source = "<?php\nfunction run($params) {\n    if (is_string($params)) {\n        $check = function ($params) {\n            return $params != '';\n        };\n    }\n}";
        assert(source, source);
    }

    #[test]
    fn rewrites_an_int_method_against_an_int_constant_of_another_file() {
        let lookup: ConstantLookup = Arc::new(|class_name, constant_name| {
            (class_name == "App\\MailSummaryForm" && constant_name == "LIMIT_MODE_INCLUDE").then(|| "int".to_string())
        });
        let rule = UseIdenticalOverEqualWithSameType::default().with_project_constants(lookup);
        assert_rule(
            &rule,
            "<?php\nnamespace App;\nclass ActiveQueryActivity {\n    public function run($user) {\n        return ($this->getLimitContentContainerMode(\n            $user,\n        ) == MailSummaryForm::LIMIT_MODE_INCLUDE) ? 'IN' : 'NOT IN';\n    }\n    private function getLimitContentContainerMode($user): int { return 1; }\n}",
            "<?php\nnamespace App;\nclass ActiveQueryActivity {\n    public function run($user) {\n        return ($this->getLimitContentContainerMode(\n            $user,\n        ) === MailSummaryForm::LIMIT_MODE_INCLUDE) ? 'IN' : 'NOT IN';\n    }\n    private function getLimitContentContainerMode($user): int { return 1; }\n}",
        );
    }

    #[test]
    fn keeps_an_unknown_or_late_static_constant() {
        let lookup: ConstantLookup = Arc::new(|_, _| Some("int".to_string()));
        let rule = UseIdenticalOverEqualWithSameType::default().with_project_constants(lookup);
        let source = "<?php\nfunction run(int $mode) {\n    return $mode == static::MODE || $mode == $class::MODE;\n}";
        assert_rule(&rule, source, source);
        let source = "<?php\nfunction run(int $mode) {\n    return $mode == Form::MODE;\n}";
        assert(source, source);
    }

    #[test]
    fn rewrites_interface_method_calls_on_typed_params() {
        assert_rule(
            &with_provider(),
            "<?php\nnamespace App;\nusort($providers, function (MetaSearchProviderInterface $a, MetaSearchProviderInterface $b) {\n    if ($a->getSortOrder() == $b->getSortOrder()) {\n        return 0;\n    }\n    return 1;\n});",
            "<?php\nnamespace App;\nusort($providers, function (MetaSearchProviderInterface $a, MetaSearchProviderInterface $b) {\n    if ($a->getSortOrder() === $b->getSortOrder()) {\n        return 0;\n    }\n    return 1;\n});",
        );
    }

    #[test]
    fn keeps_method_calls_on_rebound_or_unknown_params() {
        let source = "<?php\nnamespace App;\nfunction run(MetaSearchProviderInterface $a, MetaSearchProviderInterface $b, Unknown $d) {\n    $a = other();\n    fill($b);\n    return $a->getSortOrder() == 1 || $b->getSortOrder() == 1 || $d->getSortOrder() == 1;\n}";
        assert_rule(&with_provider(), source, source);
    }

    #[test]
    fn keeps_a_nullable_return_type() {
        let source =
            "<?php\nnamespace App;\nfunction run(MetaSearchProviderInterface $a) {\n    return $a->getLabel() == 1;\n}";
        assert_rule(&with_provider(), source, source);
    }

    #[test]
    fn rewrites_method_calls_on_nullable_params_by_their_class() {
        assert_rule(
            &with_provider(),
            "<?php\nnamespace App;\nfunction run(?MetaSearchProviderInterface $a, MetaSearchProviderInterface $b = null) {\n    return $a->getSortOrder() == 1 || $b->getSortOrder() != 1;\n}",
            "<?php\nnamespace App;\nfunction run(?MetaSearchProviderInterface $a, MetaSearchProviderInterface $b = null) {\n    return $a->getSortOrder() === 1 || $b->getSortOrder() !== 1;\n}",
        );
    }

    /// Runs the rule with the signatures of the project files and the source itself.
    fn assert_in_project(files: &[&str], source: &str, expected: &str) {
        let mut collector = Collector::new();
        for file in files.iter().chain(&[source]) {
            with_root(file, |_, root| collector.collect(root));
        }
        let rule = UseIdenticalOverEqualWithSameType::default().with_collector(Arc::new(collector));
        assert_rule(&rule, source, expected);
    }

    const CONSTANTS: &str =
        "<?php\nconst NEW_ENTRY = -1;\nconst NAME = 'name';\nconst LIST_IDS = [1];\ndefine('DEFINED', 1);";

    #[test]
    fn rewrites_a_global_constant_of_another_file() {
        assert_in_project(
            &[CONSTANTS],
            "<?php\nnamespace App;\nfunction run(int $id, string $name) {\n    return $id == NEW_ENTRY || $id != \\NEW_ENTRY || $name == NAME;\n}",
            "<?php\nnamespace App;\nfunction run(int $id, string $name) {\n    return $id === NEW_ENTRY || $id !== \\NEW_ENTRY || $name === NAME;\n}",
        );
    }

    #[test]
    fn keeps_a_constant_of_unclear_type() {
        let source = "<?php\nnamespace App;\nuse const Other\\NEW_ENTRY;\nfunction run(int $id, string $name, $any) {\n    return $id == NEW_ENTRY || $id == DEFINED || $id == UNKNOWN || $id == NAME || $any == \\NEW_ENTRY;\n}";
        assert_in_project(&[CONSTANTS], source, source);
        let source = "<?php\nfunction run(int $id) {\n    return $id == NEW_ENTRY;\n}";
        assert_in_project(&[CONSTANTS, "<?php\nconst NEW_ENTRY = 'new';"], source, source);
        assert_in_project(&[CONSTANTS, "<?php\ndefine('NEW_ENTRY', 'new');"], source, source);
        let source = "<?php\nnamespace App;\nfunction run(int $id) {\n    return $id == NEW_ENTRY;\n}";
        assert_in_project(
            &[CONSTANTS, "<?php\nnamespace App;\nconst NEW_ENTRY = 'new';"],
            source,
            source,
        );
    }

    const SALE_LIB: &str = "<?php\nclass Sale_lib {\n    public function get_mode(): string {}\n    public function get_customer(): int {}\n    public function get_table(): ?int {}\n    public function info(int $id) {}\n}";

    #[test]
    fn rewrites_a_method_call_on_a_typed_property() {
        assert_in_project(
            &[SALE_LIB],
            "<?php\nclass Sales {\n    private Sale_lib $lib;\n    public function run() {\n        $customer = $this->lib->get_customer();\n        $info = $this->lib->info($customer);\n        return $this->lib->get_mode() == 'return' || $customer != -1 || $this->lib->get_table() == 1;\n    }\n}",
            "<?php\nclass Sales {\n    private Sale_lib $lib;\n    public function run() {\n        $customer = $this->lib->get_customer();\n        $info = $this->lib->info($customer);\n        return $this->lib->get_mode() === 'return' || $customer !== -1 || $this->lib->get_table() == 1;\n    }\n}",
        );
    }

    #[test]
    fn rewrites_native_methods_of_a_directory_iterator_item() {
        assert_in_project(
            &[],
            "<?php\n$dir = new DirectoryIterator('themes');\nforeach ($dir as $file) {\n    if ($file->getExtension() == 'version' || $file->getFileName() != 'fonts') {\n    }\n}",
            "<?php\n$dir = new DirectoryIterator('themes');\nforeach ($dir as $file) {\n    if ($file->getExtension() === 'version' || $file->getFileName() !== 'fonts') {\n    }\n}",
        );
    }

    #[test]
    fn rewrites_a_bccomp_result() {
        assert_in_project(
            &[],
            "<?php\nfunction run(string $price, int $scale) {\n    $result = bccomp($price, '0', $scale);\n    return $result == 0 || bccomp($price, '1') != 0;\n}",
            "<?php\nfunction run(string $price, int $scale) {\n    $result = bccomp($price, '0', $scale);\n    return $result === 0 || bccomp($price, '1') !== 0;\n}",
        );
    }

    #[test]
    fn rewrites_a_by_reference_param() {
        assert_in_project(
            &[],
            "<?php\nfunction run(string &$label) {\n    if ($label == '') {\n        $label .= 'name';\n    }\n}",
            "<?php\nfunction run(string &$label) {\n    if ($label === '') {\n        $label .= 'name';\n    }\n}",
        );
        let source = "<?php\nfunction run(string &$label) {\n    $label = find();\n    return $label == '';\n}";
        assert_in_project(&[], source, source);
    }

    #[test]
    fn rewrites_a_nullable_int_after_a_loose_null_check() {
        assert_in_project(
            &[],
            "<?php\nfunction run(?int $id, ?int $other) {\n    if ($id == null || $id == 0) {\n        return $id == 0;\n    }\n    return $other != null && $other == 5;\n}",
            "<?php\nfunction run(?int $id, ?int $other) {\n    if ($id == null || $id === 0) {\n        return $id == 0;\n    }\n    return $other != null && $other === 5;\n}",
        );
    }

    #[test]
    fn rewrites_a_nullable_int_after_a_loose_zero_check() {
        assert_in_project(
            &["<?php\nconst ALL = 0;\nconst KIT = 1;"],
            "<?php\nfunction run(?int $option, ?int $other) {\n    return $option == ALL || $option == KIT || $other == KIT || $other == ALL;\n}",
            "<?php\nfunction run(?int $option, ?int $other) {\n    return $option == ALL || $option === KIT || $other == KIT || $other == ALL;\n}",
        );
    }

    #[test]
    fn rewrites_the_rest_of_an_int_by_an_untyped_value() {
        assert_in_project(
            &[],
            "<?php\nfunction run($config) {\n    $count = 0;\n    foreach ([1, 2] as $item) {\n        if ($count % $config['columns'] == 0 && $count != 0) {\n            echo 1;\n        }\n        $count++;\n    }\n    return $config % 2 == 0;\n}",
            "<?php\nfunction run($config) {\n    $count = 0;\n    foreach ([1, 2] as $item) {\n        if ($count % $config['columns'] === 0 && $count !== 0) {\n            echo 1;\n        }\n        $count++;\n    }\n    return $config % 2 == 0;\n}",
        );
    }

    #[test]
    fn keeps_two_string_params_numeric_strings_compare_as_numbers() {
        assert(
            "<?php\nfunction run(string $first, string $second) {\n    return $first == $second;\n}",
            "<?php\nfunction run(string $first, string $second) {\n    return $first == $second;\n}",
        );
    }

    #[test]
    fn keeps_a_string_against_a_numeric_literal() {
        assert(
            "<?php\nfunction run(string $first) {\n    return $first == '1e3';\n}",
            "<?php\nfunction run(string $first) {\n    return $first == '1e3';\n}",
        );
    }

    #[test]
    fn keeps_a_bool_against_a_nullable_local() {
        assert(
            "<?php\nfunction run() {\n    $value = rand(0, 1) ? 1.0 : null;\n    var_dump(true == $value);\n}",
            "<?php\nfunction run() {\n    $value = rand(0, 1) ? 1.0 : null;\n    var_dump(true == $value);\n}",
        );
    }

    #[test]
    fn keeps_objects() {
        assert(
            "<?php\nfunction run(\\stdClass $first, \\stdClass $second) {\n    return $first == $second;\n}",
            "<?php\nfunction run(\\stdClass $first, \\stdClass $second) {\n    return $first == $second;\n}",
        );
    }

    #[test]
    fn keeps_arrays_that_may_hold_objects() {
        assert(
            "<?php\nfunction run(\\stdClass $first, \\stdClass $second) {\n    return [$first] == [$second];\n}",
            "<?php\nfunction run(\\stdClass $first, \\stdClass $second) {\n    return [$first] == [$second];\n}",
        );
    }

    #[test]
    fn keeps_params_typed_only_in_a_docblock() {
        assert(
            "<?php\n/** @param int $first */\nfunction run($first, int $second) {\n    return $first == $second;\n}",
            "<?php\n/** @param int $first */\nfunction run($first, int $second) {\n    return $first == $second;\n}",
        );
    }

    #[test]
    fn keeps_union_params() {
        assert(
            "<?php\nfunction run(int|string $first, int|string $second) {\n    return $first == $second;\n}",
            "<?php\nfunction run(int|string $first, int|string $second) {\n    return $first == $second;\n}",
        );
    }

    #[test]
    fn keeps_an_int_against_a_float() {
        assert(
            "<?php\nfunction run(int $first, float $second) {\n    return $first == $second;\n}",
            "<?php\nfunction run(int $first, float $second) {\n    return $first == $second;\n}",
        );
    }

    const TABLE: &str = "<?php\nnamespace App;\ninterface Action {\n    const CASCADE = 'CASCADE';\n}\nclass Table {\n    public const string TEXT = 'text';\n    const LONG_TEXT = self::TEXT;\n    const ZERO = '0';\n    const LOOP = self::LOOP;\n}";

    #[test]
    fn rewrites_a_string_against_a_class_constant_holding_text() {
        assert_in_project(
            &[TABLE],
            "<?php\nnamespace App;\nclass Adapter extends Table {\n    const NAME = 'name';\n    public function run(string $type) {\n        $name = self::NAME;\n        return $type == Table::TEXT || $type != Table::LONG_TEXT || $type == Action::CASCADE || $type == self::NAME\n            || $type == self::TEXT || $type == parent::TEXT || $type == $name;\n    }\n}",
            "<?php\nnamespace App;\nclass Adapter extends Table {\n    const NAME = 'name';\n    public function run(string $type) {\n        $name = self::NAME;\n        return $type === Table::TEXT || $type !== Table::LONG_TEXT || $type === Action::CASCADE || $type === self::NAME\n            || $type === self::TEXT || $type === parent::TEXT || $type === $name;\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_string_against_a_constant_that_may_be_numeric() {
        let source = "<?php\nnamespace App;\nclass Adapter extends Table {\n    const ONE = '1';\n    public function run(string $type, $any) {\n        return $type == Table::ZERO || $type == self::ONE || $type == static::TEXT || $type == Table::LOOP || $type == Table::NONE || $any == Table::TEXT;\n    }\n}";
        assert_in_project(&[TABLE], source, source);
        let source = "<?php\nnamespace App;\nfunction run(string $type) {\n    return $type == Table::TEXT;\n}";
        assert_in_project(
            &[TABLE, "<?php\nnamespace App;\nclass Table {\n    const TEXT = '1';\n}"],
            source,
            source,
        );
    }

    #[test]
    fn rewrites_a_string_against_a_native_constant_or_a_local_holding_text() {
        assert_in_project(
            &[],
            "<?php\nfunction run(string $path) {\n    $empty = 'empty';\n    $number = '1';\n    return substr($path, 0, 1) == DIRECTORY_SEPARATOR || $path == $empty || $path == $number || $path == PHP_VERSION;\n}",
            "<?php\nfunction run(string $path) {\n    $empty = 'empty';\n    $number = '1';\n    return substr($path, 0, 1) === DIRECTORY_SEPARATOR || $path === $empty || $path == $number || $path == PHP_VERSION;\n}",
        );
    }

    #[test]
    fn rewrites_native_int_constants_and_the_iconv_implementation() {
        assert(
            "<?php\nclass Search {\n    private int $order = SORT_DESC;\n    public function run(int $errno) {\n        return $errno == E_WARNING || $this->order != SORT_DESC || ICONV_IMPL == 'libiconv' || $errno == PHP_OS;\n    }\n}",
            "<?php\nclass Search {\n    private int $order = SORT_DESC;\n    public function run(int $errno) {\n        return $errno === E_WARNING || $this->order !== SORT_DESC || ICONV_IMPL === 'libiconv' || $errno == PHP_OS;\n    }\n}",
        );
    }

    #[test]
    fn rewrites_the_keys_and_items_of_an_iterated_list() {
        assert(
            "<?php\nfunction run(string $path) {\n    $parts = explode('/', $path);\n    foreach ($parts as $index => $part) {\n        if ($index == 0 || $part == '..' || $part == '1') {\n            unset($parts[$index]);\n        }\n    }\n}",
            "<?php\nfunction run(string $path) {\n    $parts = explode('/', $path);\n    foreach ($parts as $index => $part) {\n        if ($index === 0 || $part === '..' || $part == '1') {\n            unset($parts[$index]);\n        }\n    }\n}",
        );
    }
}
