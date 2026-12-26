//! Turns a closure or arrow function that only forwards its parameters to
//! another call into that call's first-class callable, `fn ($x) =>
//! $this->run($x)` into `$this->run(...)`.
//!
//! The callee must be known: a method of the enclosing class, a function of
//! the file, a method of an object of one collected class, a public static
//! method of a scanned class, or a native function with no by-reference
//! parameter - taking the arguments exactly as the closure passes them, in
//! as many parameters. As in Rector, a closure handed to a call
//! stays, unless the callee is a native function with no plain callable
//! parameter, and one kept as a value never forwards to a native function.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Arena, Argument, IntoNode, Node, StmtClass, StmtClassMethod, StmtFunction, Vec as ArenaVec};
use php_parser::token::{Token, TokenId};
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use super::flow::{Atom, TypeMap};
use super::localcallee::{self, Signature};
use super::nativefunction::{self, Function};
use super::nodeutil::{identifier_name, node_id, text};
use super::nodewalk::{self, comment_text, leading_token, set_leading_trivia, token_comments};
use super::tokens;
use crate::classsignature::{Collector, Method};

/// Finds the call a closure-like node forwards to, when it is of the shape the
/// rule handles.
pub type BodyCall = for<'t, 'a> fn(&'t Node<'a>) -> Option<&'t Node<'a>>;

/// Takes the call [`BodyCall`] found out of the closure-like node.
pub type TakeBodyCall = for<'a> fn(&mut Node<'a>) -> Option<Node<'a>>;

/// Calls taking a closure to rebind it, which a first-class callable of a
/// method refuses.
const REBINDING_CALLS: &[&str] = &["bind", "bindto", "call", "fromcallable"];

/// What the code at one point of the tree can reach.
#[derive(Clone, Copy, Default)]
struct Scope<'t, 'a> {
    class: Option<&'t StmtClass<'a>>,
    this_available: bool,
}

struct Converter<'t, 'a> {
    body_call: BodyCall,
    /// The flow types of the file, which tell the class of an object a method is called on.
    types: Option<&'t TypeMap>,
    collector: Option<&'t Collector>,
    /// Set when the file rebinds any closure, maybe one handed on.
    rebinds: bool,
    functions: HashMap<String, &'t StmtFunction<'a>>,
    skipped: HashSet<usize>,
    /// Closures kept as a value, whose caller may pass more arguments than
    /// they declare.
    unknown_caller: HashSet<usize>,
    /// Closures handed straight to a native function, which calls them without strict types either way.
    native_called: HashSet<usize>,
    replacements: HashSet<usize>,
}

/// Replaces every closure-like node body_call accepts with the first-class
/// callable of the call it forwards to, when that is safe. Without types and
/// a collector only the methods of the enclosing class are known.
pub fn convert<'a>(
    arena: &'a Arena,
    root: &mut Node<'a>,
    body_call: BodyCall,
    take_body_call: TakeBodyCall,
    types: Option<&TypeMap>,
    collector: Option<&Collector>,
) {
    let replacements = {
        let root: &Node<'a> = root;
        let mut converter = Converter {
            body_call,
            types,
            collector,
            rebinds: rebinds_closure(root),
            functions: file_functions(root),
            skipped: rebound(root),
            unknown_caller: unknown_caller(root),
            native_called: HashSet::new(),
            replacements: HashSet::new(),
        };
        converter.skip_call_arguments(root);
        converter.walk(root, Scope::default());
        converter.replacements
    };
    if replacements.is_empty() {
        return;
    }

    nodewalk::replace(root, &mut |node| {
        if !replacements.contains(&node_id(node)) {
            return None;
        }
        let trivia = leading_token(node).and_then(|leading| leading.free_floating);
        let mut call = take_body_call(node)?;
        set_leading_trivia(arena, &mut call, trivia);
        set_first_class_callable(arena, &mut call);
        Some(call)
    });
}

impl<'t, 'a> Converter<'t, 'a> {
    fn walk(&mut self, root: &'t Node<'a>, current: Scope<'t, 'a>) {
        nodewalk::inspect(root, &mut |node| {
            if std::ptr::eq(node, root) {
                return true;
            }
            match node {
                Node::StmtClass(class) => self.walk(
                    node,
                    Scope {
                        class: Some(class),
                        this_available: false,
                    },
                ),
                Node::StmtTrait(_) | Node::StmtInterface(_) | Node::StmtEnum(_) | Node::StmtFunction(_) => {
                    self.walk(node, Scope::default())
                }
                Node::StmtClassMethod(method) => self.walk(
                    node,
                    Scope {
                        class: current.class,
                        this_available: current.class.is_some() && !localcallee::is_static(method),
                    },
                ),
                Node::ExprClosure(closure) => {
                    self.consider(node, current);
                    let this_available = current.this_available && closure.static_tkn.is_none();
                    self.walk(
                        node,
                        Scope {
                            class: current.class,
                            this_available,
                        },
                    );
                }
                Node::ExprArrowFunction(arrow) => {
                    self.consider(node, current);
                    let this_available = current.this_available && arrow.static_tkn.is_none();
                    self.walk(
                        node,
                        Scope {
                            class: current.class,
                            this_available,
                        },
                    );
                }
                _ => return true,
            }
            false
        });
    }

    fn consider(&mut self, node: &'t Node<'a>, current: Scope<'t, 'a>) {
        if self.skipped.contains(&node_id(node)) {
            return;
        }
        let Some(params) = plain_signature(node) else {
            return;
        };
        let Some(call) = (self.body_call)(node) else {
            return;
        };
        if let Some(native) = self.native_function(call) {
            // a native function takes the forwarded arguments in any count, so
            // extra arguments the closure drops would reach it
            if native.takes_by_reference
                || !forwards_parameters(params, call_arguments(call))
                || self.unknown_caller.contains(&node_id(node))
            {
                return;
            }
        } else if let Some((arguments, signature)) = self.resolve(call, current) {
            if !forwards_parameters(params, arguments) || signature.takes_by_reference() {
                return;
            }
            if !is_variadic(params) && signature.params.len() != params.len() {
                return;
            }
        } else if let Some(method) = self.object_method(call, params, current) {
            if method.by_reference_return || method.params.iter().any(|parameter| parameter.by_reference) {
                return;
            }
            if !is_variadic(params) && method.params.len() != params.len() {
                return;
            }
        } else if !self.forwards_to_scanned_static(call, params, self.native_called.contains(&node_id(node))) {
            return;
        }
        // a comment inside the closure would go with it
        if comment_text(node) != token_comments(leading_token(node)) {
            return;
        }
        if leading_token(call).is_none() {
            return;
        }
        self.replacements.insert(node_id(node));
    }

    /// The arguments of a forwarded call and the signature of the declaration
    /// it reaches.
    fn resolve(&self, call: &'t Node<'a>, current: Scope<'t, 'a>) -> Option<(&'t [Node<'a>], Signature<'t, 'a>)> {
        match call {
            Node::ExprFunctionCall(call) => {
                let name = unqualified_name(call.function.as_ref())?;
                let function = self.functions.get(&name.to_lowercase())?;
                Some((args(&call.args), Signature::of_function(function)))
            }
            Node::ExprMethodCall(call) => {
                let class = current.class?;
                if !current.this_available || !localcallee::is_this(call.var.as_ref()) {
                    return None;
                }
                let method = class_method(class, call.method.as_ref())?;
                Some((args(&call.args), Signature::of_method(method)))
            }
            Node::ExprStaticCall(call) => {
                let class = current.class?;
                let class_name = match &call.class {
                    Some(Node::Identifier(identifier)) => text(identifier.value),
                    other => unqualified_name(other.as_ref())?,
                }
                .to_lowercase();
                let own_name = is_own_name(class, &class_name);
                if class_name != "self" && class_name != "static" && !own_name {
                    return None;
                }
                let method = class_method(class, call.call.as_ref())?;
                // the class written out reaches its own static method, never an override
                if own_name && !localcallee::is_static(method) {
                    return None;
                }
                // an instance method reached statically needs the `$this` it forwards
                if !localcallee::is_static(method) && !current.this_available {
                    return None;
                }
                Some((args(&call.args), Signature::of_method(method)))
            }
            _ => None,
        }
    }

    /// The native function a call reaches, when no function of the file takes
    /// its name.
    fn native_function(&self, call: &Node<'_>) -> Option<Function> {
        let Node::ExprFunctionCall(call) = call else {
            return None;
        };
        let name = function_name(call.function.as_ref())?;
        if self.functions.contains_key(&name.to_lowercase()) {
            return None;
        }
        nativefunction::lookup(name)
    }

    /// Skips the closures handed to a call, as Rector does unless the callee
    /// is a native function with no plain callable parameter.
    fn skip_call_arguments(&mut self, root: &Node<'_>) {
        let mut skipped = std::vec::Vec::new();
        let mut native_called = std::vec::Vec::new();
        nodewalk::inspect(root, &mut |node| {
            let mut native = Function {
                takes_variadic_callable: true,
                ..Function::default()
            };
            let arguments = match node {
                Node::ExprFunctionCall(call) => {
                    if let Some(function) = self.native_function(node) {
                        native = function;
                    }
                    args(&call.args)
                }
                Node::ExprMethodCall(call) => args(&call.args),
                Node::ExprNullsafeMethodCall(call) => args(&call.args),
                Node::ExprStaticCall(call) => args(&call.args),
                Node::ExprNew(call) => args(&call.args),
                _ => &[],
            };
            let closures = if native.takes_variadic_callable {
                &mut skipped
            } else {
                &mut native_called
            };
            for argument in arguments {
                if let Node::Argument(argument) = argument
                    && let Some(expr @ (Node::ExprClosure(_) | Node::ExprArrowFunction(_))) = &argument.expr
                {
                    closures.push(node_id(expr));
                }
            }
            true
        });
        self.skipped.extend(skipped);
        self.native_called.extend(native_called);
    }

    /// The declared method a call on a typed object reaches, when it forwards the parameters: as Rector, a
    /// call neither chained nor on an object a parameter takes part in, on an object of one class the collector
    /// knows.
    fn object_method(&self, call: &Node<'_>, params: &[Node<'_>], current: Scope<'t, 'a>) -> Option<&'t Method> {
        let (Some(types), Some(collector)) = (self.types, self.collector) else {
            return None;
        };
        let Node::ExprMethodCall(call) = call else {
            return None;
        };
        let object = call.var.as_ref()?;
        let method_name = identifier_name(call.method.as_ref())?;
        if !forwards_parameters(params, args(&call.args)) || is_call_like(object) || mentions_any(object, params) {
            return None;
        }
        let class_fqn = if localcallee::is_this(Some(object)) {
            if !current.this_available || self.rebinds {
                return None;
            }
            attributes_resolved_name(&current.class?.attributes)?.to_string()
        } else {
            match types.documented(object)?.atoms() {
                [Atom::Class(name)] => name.to_string(),
                _ => return None,
            }
        };
        collector
            .method(&class_fqn, method_name)
            .or_else(|| collector.object_interface_method(&class_fqn, method_name))
    }

    /// Whether the call forwards the parameters to a public static method of a
    /// scanned class called by its name, which takes them exactly as the
    /// closure passes them.
    fn forwards_to_scanned_static(&self, call: &Node<'_>, params: &[Node<'_>], native_called: bool) -> bool {
        let Node::ExprStaticCall(call) = call else {
            return false;
        };
        let Some(collector) = self.collector else {
            return false;
        };
        if self.rebinds || !forwards_parameters(params, args(&call.args)) {
            return false;
        }
        let class = match &call.class {
            Some(class @ (Node::Name(_) | Node::NameFullyQualified(_))) => class,
            _ => return false,
        };
        let (Some(class_name), Some(Node::Identifier(method_name))) = (resolved_name(class), &call.call) else {
            return false;
        };
        let bare = class_name.strip_prefix('\\').unwrap_or(class_name).to_lowercase();
        if matches!(bare.as_str(), "self" | "static" | "parent") {
            return false;
        }
        if !collector.is_class(class_name) {
            return false;
        }
        let Some(method) = collector.declared_method(class_name, text(method_name.value)) else {
            return false;
        };
        if !method.is_static || method.is_abstract || method.visibility != "public" || method.by_reference_return {
            return false;
        }
        if method
            .params
            .iter()
            .any(|parameter| parameter.by_reference || (!native_called && mentions_scalar(&parameter.r#type.text)))
        {
            return false;
        }
        if is_variadic(params) {
            return true;
        }
        if method.params.len() != params.len() || method.reads_arguments {
            return false;
        }
        !method
            .params
            .iter()
            .any(|parameter| parameter.has_default || parameter.variadic)
    }
}

/// Whether a scanned type text names a scalar, whose argument check follows
/// the strict_types mode of the calling site.
fn mentions_scalar(type_text: &str) -> bool {
    type_text
        .split(['|', '&', '?', '(', ')'])
        .any(|member| matches!(member, "int" | "float" | "string" | "bool" | "false" | "true"))
}

/// Whether an unqualified class name is the enclosing class.
fn is_own_name(class: &StmtClass<'_>, class_name: &str) -> bool {
    identifier_name(class.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case(class_name))
}

fn class_method<'t, 'a>(class: &'t StmtClass<'a>, name: Option<&Node<'_>>) -> Option<&'t StmtClassMethod<'a>> {
    let Some(Node::Identifier(identifier)) = name else {
        return None;
    };
    localcallee::method(class, text(identifier.value))
}

fn args<'t, 'a>(arguments: &'t Option<ArenaVec<'a, Node<'a>>>) -> &'t [Node<'a>] {
    arguments.as_deref().unwrap_or_default()
}

fn call_arguments<'t, 'a>(call: &'t Node<'a>) -> &'t [Node<'a>] {
    match call {
        Node::ExprFunctionCall(call) => args(&call.args),
        _ => &[],
    }
}

/// The parameters of a closure-like node that declares nothing a first-class
/// callable would lose: no reference return, attribute, default or
/// by-reference parameter. Rector drops the parameter and return types.
fn plain_signature<'t, 'a>(node: &'t Node<'a>) -> Option<&'t [Node<'a>]> {
    let params = match node {
        Node::ExprClosure(closure) => {
            if closure.ampersand_tkn.is_some() || !closure.attr_groups.as_deref().unwrap_or_default().is_empty() {
                return None;
            }
            args(&closure.params)
        }
        Node::ExprArrowFunction(arrow) => {
            if arrow.ampersand_tkn.is_some() || !arrow.attr_groups.as_deref().unwrap_or_default().is_empty() {
                return None;
            }
            args(&arrow.params)
        }
        _ => return None,
    };
    for (index, parameter) in params.iter().enumerate() {
        let Node::Parameter(parameter) = parameter else {
            return None;
        };
        if parameter.default_value.is_some()
            || parameter.ampersand_tkn.is_some()
            || !parameter.attr_groups.as_deref().unwrap_or_default().is_empty()
            || !parameter.modifiers.as_deref().unwrap_or_default().is_empty()
        {
            return None;
        }
        if parameter.variadic_tkn.is_some() && index != params.len() - 1 {
            return None;
        }
        variable_name(parameter.var.as_ref())?;
    }
    Some(params)
}

/// Whether the arguments are the parameters, in order, a variadic one spread.
fn forwards_parameters(params: &[Node<'_>], arguments: &[Node<'_>]) -> bool {
    if params.len() != arguments.len() {
        return false;
    }
    params.iter().zip(arguments).all(|(parameter, argument)| {
        let (Node::Parameter(parameter), Node::Argument(argument)) = (parameter, argument) else {
            return false;
        };
        if argument.name.is_some() || argument.ampersand_tkn.is_some() || argument.expr.is_none() {
            return false;
        }
        if argument.variadic_tkn.is_some() != parameter.variadic_tkn.is_some() {
            return false;
        }
        match variable_name(argument.expr.as_ref()) {
            Some(argument_name) => variable_name(parameter.var.as_ref()) == Some(argument_name),
            None => false,
        }
    })
}

fn is_variadic(params: &[Node<'_>]) -> bool {
    matches!(params.last(), Some(Node::Parameter(parameter)) if parameter.variadic_tkn.is_some())
}

/// Whether the object is a call, which Rector leaves.
fn is_call_like(object: &Node<'_>) -> bool {
    matches!(
        object,
        Node::ExprMethodCall(_)
            | Node::ExprNullsafeMethodCall(_)
            | Node::ExprStaticCall(_)
            | Node::ExprFunctionCall(_)
            | Node::ExprNew(_)
    )
}

/// Whether an expression reads one of the parameters.
fn mentions_any(expr: &Node<'_>, params: &[Node<'_>]) -> bool {
    let names: HashSet<&str> = params
        .iter()
        .filter_map(|parameter| match parameter {
            Node::Parameter(parameter) => variable_name(parameter.var.as_ref()),
            _ => None,
        })
        .collect();
    let mut found = false;
    nodewalk::inspect(expr, &mut |node| {
        found |= variable_name(Some(node)).is_some_and(|name| names.contains(name));
        !found
    });
    found
}

fn variable_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::ExprVariable(variable)) = node else {
        return None;
    };
    identifier_name(variable.name.as_ref()).filter(|name| *name != "$this")
}

fn unqualified_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::Name(name)) = node else {
        return None;
    };
    match name.parts.as_deref()? {
        [Node::NamePart(part)] => Some(text(part.value)),
        _ => None,
    }
}

/// The name of a function called by a plain name, with no namespace part.
fn function_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    if let Some(Node::NameFullyQualified(name)) = node {
        return match name.parts.as_deref()? {
            [Node::NamePart(part)] => Some(text(part.value)),
            _ => None,
        };
    }
    unqualified_name(node)
}

/// Replaces the call's arguments with `...`, which keeps the whitespace before
/// the first argument, as a line break of a multi-line call.
fn set_first_class_callable<'a>(arena: &'a Arena, call: &mut Node<'a>) {
    let (arguments, separators) = match call {
        Node::ExprFunctionCall(call) => (&mut call.args, &mut call.separator_tkns),
        Node::ExprMethodCall(call) => (&mut call.args, &mut call.separator_tkns),
        Node::ExprStaticCall(call) => (&mut call.args, &mut call.separator_tkns),
        _ => return,
    };
    let whitespace: std::vec::Vec<Token<'a>> = arguments
        .as_deref()
        .and_then(<[Node<'a>]>::first)
        .and_then(leading_token)
        .and_then(|leading| leading.free_floating)
        .unwrap_or_default()
        .iter()
        .filter(|trivia| trivia.id == TokenId::T_WHITESPACE)
        .copied()
        .collect();
    let mut ellipsis = tokens::token(arena, TokenId::T_ELLIPSIS, "...");
    if !whitespace.is_empty() {
        ellipsis = tokens::with_trivia(arena, ellipsis, Some(arena.alloc_slice_copy(&whitespace)));
    }
    let mut replaced = ArenaVec::new_in(arena);
    replaced.push(
        Argument {
            variadic_tkn: Some(ellipsis),
            ..Default::default()
        }
        .node(arena),
    );
    *arguments = Some(replaced);
    *separators = None;
}

/// The functions declared at the top level of the file, by lowercased name.
/// With more than one namespace an unqualified call could mean a function of
/// another one, so nothing is indexed.
fn file_functions<'t, 'a>(root: &'t Node<'a>) -> HashMap<String, &'t StmtFunction<'a>> {
    let mut functions = HashMap::new();
    let Node::Root(file) = root else {
        return functions;
    };
    let statements = args(&file.stmts);
    let mut collect = |statements: &'t [Node<'a>]| {
        for statement in statements {
            if let Node::StmtFunction(function) = statement
                && let Some(name) = identifier_name(function.name.as_ref())
            {
                functions.insert(name.to_lowercase(), &**function);
            }
        }
    };
    collect(statements);
    let mut namespace_count = 0;
    for statement in statements {
        if let Node::StmtNamespace(namespace) = statement {
            namespace_count += 1;
            collect(args(&namespace.stmts));
        }
    }
    if namespace_count > 1 {
        return HashMap::new();
    }
    functions
}

/// The closures stored in a variable, handed to a rebinding call or rebound by one, where a
/// first-class callable of a method would refuse the new binding.
fn rebound(root: &Node<'_>) -> HashSet<usize> {
    let mut skipped = HashSet::new();
    nodewalk::inspect(root, &mut |node| {
        match node {
            Node::ExprAssign(assign) => {
                if let Some(expr) = &assign.expr {
                    skipped.insert(node_id(expr));
                }
            }
            Node::ExprAssignReference(assign) => {
                if let Some(expr) = &assign.expr {
                    skipped.insert(node_id(expr));
                }
            }
            Node::ExprMethodCall(call) => {
                mark_rebinding_arguments(call.method.as_ref(), &call.args, &mut skipped);
                // `(fn () => ...)->call($object)` runs the closure itself on another object
                if identifier_name(call.method.as_ref())
                    .is_some_and(|name| name.eq_ignore_ascii_case("call") || name.eq_ignore_ascii_case("bindto"))
                {
                    let mut receiver = call.var.as_ref();
                    while let Some(Node::ExprBrackets(brackets)) = receiver {
                        receiver = brackets.expr.as_ref();
                    }
                    if let Some(closure @ (Node::ExprClosure(_) | Node::ExprArrowFunction(_))) = receiver {
                        skipped.insert(node_id(closure));
                    }
                }
            }
            Node::ExprStaticCall(call) => mark_rebinding_arguments(call.call.as_ref(), &call.args, &mut skipped),
            Node::ExprNullsafeMethodCall(call) => {
                mark_rebinding_arguments(call.method.as_ref(), &call.args, &mut skipped)
            }
            _ => {}
        }
        true
    });
    skipped
}

/// The closures kept as a value - an array item, a ternary or `??` branch, a
/// `??=` value, a match arm, a returned or yielded value or an arrow function
/// body - as Rector's ClosureWithUnknownCallerNodeVisitor marks them.
fn unknown_caller(root: &Node<'_>) -> HashSet<usize> {
    let mut marked = HashSet::new();
    nodewalk::inspect(root, &mut |node| {
        let values: [Option<&Node<'_>>; 2] = match node {
            Node::ExprArrayItem(item) => [item.val.as_ref(), None],
            Node::ExprTernary(ternary) => [ternary.if_true.as_ref(), ternary.if_false.as_ref()],
            Node::ExprBinaryCoalesce(coalesce) => [coalesce.left.as_ref(), coalesce.right.as_ref()],
            Node::ExprAssignCoalesce(assign) => [assign.expr.as_ref(), None],
            Node::StmtReturn(stmt) => [stmt.expr.as_ref(), None],
            Node::ExprArrowFunction(arrow) => [arrow.expr.as_ref(), None],
            Node::ExprYield(stmt) => [stmt.val.as_ref(), None],
            Node::MatchArm(arm) => [arm.return_expr.as_ref(), None],
            _ => [None, None],
        };
        for mut value in values.into_iter().flatten() {
            while let Node::ExprBrackets(brackets) = value {
                let Some(inner) = &brackets.expr else {
                    break;
                };
                value = inner;
            }
            if matches!(value, Node::ExprClosure(_) | Node::ExprArrowFunction(_)) {
                marked.insert(node_id(value));
            }
        }
        true
    });
    marked
}

/// Whether the file makes any rebinding call, which may reach a closure handed
/// to a function.
fn rebinds_closure(root: &Node<'_>) -> bool {
    let mut found = false;
    nodewalk::inspect(root, &mut |node| {
        let name = match node {
            Node::ExprMethodCall(call) => call.method.as_ref(),
            Node::ExprStaticCall(call) => call.call.as_ref(),
            Node::ExprNullsafeMethodCall(call) => call.method.as_ref(),
            _ => None,
        };
        if is_rebinding_call(name) {
            found = true;
        }
        !found
    });
    found
}

fn is_rebinding_call(name: Option<&Node<'_>>) -> bool {
    matches!(name, Some(Node::Identifier(identifier))
        if REBINDING_CALLS.contains(&text(identifier.value).to_lowercase().as_str()))
}

fn mark_rebinding_arguments<'a>(
    name: Option<&Node<'_>>,
    arguments: &Option<ArenaVec<'a, Node<'a>>>,
    skipped: &mut HashSet<usize>,
) {
    if !is_rebinding_call(name) {
        return;
    }
    for argument in args(arguments) {
        if let Node::Argument(argument) = argument
            && let Some(expr) = &argument.expr
        {
            skipped.insert(node_id(expr));
        }
    }
}
