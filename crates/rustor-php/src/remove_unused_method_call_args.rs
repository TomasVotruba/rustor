//! Drops surplus arguments from a `$this->method()` or `self::method()` call
//! when the call passes more than the resolved method declares, and from a
//! `Foo::method()` or `(new Foo())->method()` call, which reach Foo's own
//! method. Variadic methods, named arguments and first-class callables are
//! skipped. An unqualified call to a function declared at the top level of the
//! same file is trimmed the same way, and so is a call to a native function.
//! In a closure, a call to a method returning a closure is kept: it may call a mixin's closure.
//! A call on any other object of exactly one class the flow pass knows, not nullable, as a typed property or a local assigned a `new`,
//! is trimmed against the method that class declares or inherits, unless it is abstract, reads its arguments or
//! comes from PHPStan's phar.

mod native;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Arena, Node, StmtClass, Vec as ArenaVec};
use php_parser::token::Token;
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::flow::{Atom, TypeMap};
use rustor_base::rule::internal::methodreturn::{collect_returns, file_registry};
use rustor_base::rule::internal::nodeutil::node_id;
use rustor_base::rule::internal::{funcname, localcallee, nodeutil, nodewalk, samefile, sideeffect};

/// Functions that read the arguments a function was called with, past its
/// declared parameters.
const ARGUMENT_READERS: &[&str] = &["func_get_args", "func_get_arg", "func_num_args"];

/// Drops surplus method call arguments beyond the resolved parameter count.
#[derive(Default)]
pub struct RemoveUnusedMethodCallArgs {
    class_registry: Option<Arc<Registry>>,
    signatures: Option<Arc<Collector>>,
}

impl RemoveUnusedMethodCallArgs {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves method signatures against project-wide data, reaching methods
    /// inherited from parent classes in other files.
    pub fn with_registry(class_registry: Arc<Registry>, signatures: Arc<Collector>) -> Self {
        RemoveUnusedMethodCallArgs {
            class_registry: Some(class_registry),
            signatures: Some(signatures),
        }
    }
}

impl Rule for RemoveUnusedMethodCallArgs {
    fn name(&self) -> &'static str {
        "remove-unused-method-call-args"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let file_wide_registry;
        let class_registry = match self.class_registry.as_deref() {
            Some(class_registry) => class_registry,
            None => {
                file_wide_registry = file_registry(root);
                &file_wide_registry
            }
        };
        let file_wide_signatures;
        let signatures = match self.signatures.as_deref() {
            Some(signatures) => signatures,
            None => {
                let mut collector = Collector::new();
                collector.collect(root);
                file_wide_signatures = collector;
                &file_wide_signatures
            }
        };
        let types = match self.signatures.as_deref() {
            Some(signatures) => context.types(root, Some(signatures)),
            None => context.file_types_alone(root),
        };
        let typed_plans = typed_receiver_plans(root, &types, signatures);
        let mut changed = false;
        if !typed_plans.is_empty() {
            nodewalk::inspect_mut(root, &mut |node| {
                if let Some(parameter_names) = typed_plans.get(&node_id(node))
                    && let Some((arguments, separators)) = call_arguments_mut(node)
                {
                    changed |= trim_arguments(context.arena, arguments, separators, parameter_names);
                }
                true
            });
        }
        let trimmer = Trimmer {
            class_registry,
            signatures,
        };
        nodewalk::inspect_mut(root, &mut |node| {
            if matches!(node, Node::StmtClass(_)) {
                changed |= trimmer.trim_class(context.arena, node);
            }
            true
        });

        let functions = samefile::collect(root).map(|declarations| {
            declarations
                .functions
                .iter()
                .filter_map(|(name, function)| Some((name.clone(), function_parameter_names(function)?)))
                .collect::<HashMap<_, _>>()
        });
        if let Some(functions) = functions
            && !functions.is_empty()
        {
            changed |= trim_function_calls(context.arena, root, &functions);
        }
        changed |= trim_native_calls(context.arena, root, signatures);
        changed
    }
}

struct Trimmer<'r> {
    class_registry: &'r Registry,
    signatures: &'r Collector,
}

impl Trimmer<'_> {
    /// Trims the calls of one class, keyed by its fully qualified name so
    /// lookups reach inherited signatures.
    fn trim_class<'a>(&self, arena: &'a Arena, class_node: &mut Node<'a>) -> bool {
        let plans = self.plan_class(class_node);
        if plans.is_empty() {
            return false;
        }
        let mut changed = false;
        nodewalk::inspect_mut(class_node, &mut |node| {
            if let Some(parameter_names) = plans.get(&node_id(node))
                && let Some((arguments, separators)) = call_arguments_mut(node)
            {
                changed |= trim_arguments(arena, arguments, separators, parameter_names);
            }
            true
        });
        changed
    }

    fn plan_class(&self, class_node: &Node<'_>) -> HashMap<usize, Vec<String>> {
        let mut plans = HashMap::new();
        let Node::StmtClass(class) = class_node else {
            return plans;
        };
        let Some(class_fqn) = attributes_resolved_name(&class.attributes) else {
            return plans;
        };
        let in_closures = calls_in_anonymous_functions(class_node);
        let is_mixin_closure_call = |node: &Node<'_>, method_name: &str| {
            in_closures.contains(&node_id(node)) && self.returns_closure(class, class_fqn, method_name)
        };

        for node in collect_this_calls(class_node) {
            let Node::ExprMethodCall(call) = node else {
                continue;
            };
            let Some(method_name) = nodeutil::identifier_name(call.method.as_ref()) else {
                continue;
            };
            if is_mixin_closure_call(node, method_name) {
                continue;
            }
            let Some(parameter_names) = self
                .class_registry
                .lookup_method_parameter_names(class_fqn, method_name)
            else {
                continue;
            };
            // an abstract method's implementation, in a subclass, may take more
            if self
                .signatures
                .method(class_fqn, method_name)
                .is_some_and(|method| method.is_abstract)
            {
                continue;
            }
            let arguments = call.args.as_deref().unwrap_or_default();
            if has_named_argument(arguments) || is_first_class_callable(arguments) {
                continue;
            }
            if arguments.len() <= parameter_names.len() || self.is_in_phpstan_phar(class_fqn, method_name) {
                continue;
            }
            plans.insert(node_id(node), parameter_names.to_vec());
        }

        for node in collect_self_calls(class) {
            let Node::ExprStaticCall(call) = node else {
                continue;
            };
            let Some(method_name) = nodeutil::identifier_name(call.call.as_ref()) else {
                continue;
            };
            if is_mixin_closure_call(node, method_name) {
                continue;
            }
            let arguments = call.args.as_deref().unwrap_or_default();
            let Some(parameter_names) = self
                .class_registry
                .lookup_method_parameter_names(class_fqn, method_name)
            else {
                continue;
            };
            if has_named_argument(arguments) || is_first_class_callable(arguments) {
                continue;
            }
            if arguments.len() <= parameter_names.len() || self.is_in_phpstan_phar(class_fqn, method_name) {
                continue;
            }
            plans.insert(node_id(node), parameter_names.to_vec());
        }

        for node in collect_named_class_calls(class) {
            let Node::ExprStaticCall(call) = node else {
                continue;
            };
            let arguments = call.args.as_deref().unwrap_or_default();
            if let Some(parameter_names) =
                self.named_class_call(class_fqn, true, call.class.as_ref(), call.call.as_ref(), arguments)
            {
                plans.entry(node_id(node)).or_insert(parameter_names);
            }
        }
        for node in collect_method_calls(class_node) {
            let Node::ExprMethodCall(call) = node else {
                continue;
            };
            if let Some(Node::ExprNew(new)) = call.var.as_ref().map(unwrap_brackets) {
                let arguments = call.args.as_deref().unwrap_or_default();
                if let Some(parameter_names) =
                    self.named_class_call(class_fqn, false, new.class.as_ref(), call.method.as_ref(), arguments)
                {
                    plans.entry(node_id(node)).or_insert(parameter_names);
                }
            }
        }
        plans
    }

    /// Whether the method is declared inside PHPStan's phar, whose classes Rector leaves alone.
    fn is_in_phpstan_phar(&self, class_fqn: &str, method_name: &str) -> bool {
        self.signatures
            .declaring_class(class_fqn, method_name)
            .and_then(|declaring| self.signatures.class_file(&declaring))
            .is_some_and(|(_, file)| file.to_string_lossy().contains("phpstan.phar"))
    }

    /// Whether the method returns a closure: its declared or documented return type is Closure, or
    /// each of its returns, at least one, hands back a closure or an arrow function. The closures
    /// of a mixin are bound to another object, e.g. with Builder::mixin() of Laravel, where
    /// `$this->method()` calls the closure method() returns, with the parameters of that closure.
    fn returns_closure(&self, class: &StmtClass<'_>, class_fqn: &str, method_name: &str) -> bool {
        let is_closure = |type_name: &str| type_name.trim_start_matches('\\').eq_ignore_ascii_case("Closure");
        if self
            .signatures
            .method(class_fqn, method_name)
            .is_some_and(|method| is_closure(&method.return_type.text) || is_closure(&method.doc_return_type))
        {
            return true;
        }
        let Some(method) = localcallee::method(class, method_name) else {
            return false;
        };
        let returns: Vec<_> = method.stmt.iter().flat_map(collect_returns).collect();
        !returns.is_empty()
            && returns
                .iter()
                .all(|statement| matches!(statement.expr, Some(Node::ExprClosure(_) | Node::ExprArrowFunction(_))))
    }

    /// The parameter names to trim a call against whose method resolves on the
    /// named class itself: `Foo::method()` binds without late static binding
    /// and `new Foo()` is exactly a Foo. From another class, only a public
    /// method (static for `Foo::method()`) is callable; any other is not the
    /// one PHP runs, e.g. a test stub declaring the same class name.
    fn named_class_call(
        &self,
        caller_fqn: &str,
        is_static_call: bool,
        class: Option<&Node<'_>>,
        method: Option<&Node<'_>>,
        arguments: &[Node<'_>],
    ) -> Option<Vec<String>> {
        let class = class?;
        match class {
            Node::Name(name) => {
                if is_reserved_class_name(name.parts.as_deref().unwrap_or_default()) {
                    return None;
                }
            }
            Node::NameFullyQualified(_) | Node::NameRelative(_) => {}
            _ => return None,
        }
        let class_fqn = resolved_name(class)?;
        let method_name = nodeutil::identifier_name(method)?;
        let parameter_names = self
            .class_registry
            .lookup_method_parameter_names(class_fqn, method_name)?;
        if has_named_argument(arguments)
            || is_first_class_callable(arguments)
            || arguments.len() <= parameter_names.len()
        {
            return None;
        }
        let signature = self.signatures.method(class_fqn, method_name)?;
        if signature.is_abstract || self.is_in_phpstan_phar(class_fqn, method_name) {
            return None;
        }
        if !class_fqn.eq_ignore_ascii_case(caller_fqn)
            && (signature.visibility != "public" || (is_static_call && !signature.is_static))
        {
            return None;
        }
        Some(parameter_names.to_vec())
    }
}

/// The calls on an object neither `$this` nor a `new`, of exactly one class the flow pass knows, that pass more
/// arguments than the method of that class takes, as Rector reads the method from the caller's type.
fn typed_receiver_plans(root: &Node<'_>, types: &TypeMap, signatures: &Collector) -> HashMap<usize, Vec<String>> {
    let mut plans = HashMap::new();
    nodewalk::inspect(root, &mut |node| {
        let Node::ExprMethodCall(call) = node else {
            return true;
        };
        let Some(object) = call.var.as_ref() else {
            return true;
        };
        let is_this = matches!(object, Node::ExprVariable(variable)
            if nodeutil::identifier_name(variable.name.as_ref()) == Some("$this"));
        if is_this || matches!(unwrap_brackets(object), Node::ExprNew(_)) {
            return true;
        }
        let arguments = call.args.as_deref().unwrap_or_default();
        if arguments.is_empty() || has_named_argument(arguments) || is_first_class_callable(arguments) {
            return true;
        }
        let Some(known) = types.get(object).or_else(|| types.bound(object)) else {
            return true;
        };
        let [Atom::Class(class_name)] = known.atoms() else {
            return true;
        };
        let Some(method_name) = nodeutil::identifier_name(call.method.as_ref()) else {
            return true;
        };
        let Some(method) = signatures.method(class_name, method_name) else {
            return true;
        };
        let in_phpstan_phar = signatures
            .declaring_class(class_name, method_name)
            .and_then(|declaring| signatures.class_file(&declaring))
            .is_some_and(|(_, file)| file.to_string_lossy().contains("phpstan.phar"));
        if in_phpstan_phar
            || method.is_abstract
            || method.reads_arguments
            || method.params.iter().any(|parameter| parameter.variadic)
            || arguments.len() <= method.params.len()
        {
            return true;
        }
        let parameter_names = method
            .params
            .iter()
            .map(|parameter| format!("${}", parameter.name))
            .collect();
        plans.insert(node_id(node), parameter_names);
        true
    });
    plans
}

type Arguments<'a> = Option<ArenaVec<'a, Node<'a>>>;
type Separators<'a> = Option<ArenaVec<'a, &'a Token<'a>>>;

/// The arguments and separators of a function, method or static call.
fn call_arguments_mut<'t, 'a>(node: &'t mut Node<'a>) -> Option<(&'t mut Arguments<'a>, &'t mut Separators<'a>)> {
    match node {
        Node::ExprMethodCall(call) => Some((&mut call.args, &mut call.separator_tkns)),
        Node::ExprStaticCall(call) => Some((&mut call.args, &mut call.separator_tkns)),
        Node::ExprFunctionCall(call) => Some((&mut call.args, &mut call.separator_tkns)),
        _ => None,
    }
}

/// Trims calls to a native function past its parameter count. A `use function`
/// import names another function, and an unqualified call may resolve to one
/// the file or its namespace declares instead.
fn trim_native_calls<'a>(arena: &'a Arena, root: &mut Node<'a>, signatures: &Collector) -> bool {
    let mut declared = std::collections::HashSet::new();
    nodewalk::inspect(root, &mut |node| {
        if let Node::StmtFunction(function) = node
            && let Some(name) = nodeutil::identifier_name(function.name.as_ref())
        {
            declared.insert(name.to_lowercase());
        }
        true
    });

    let mut parameter_counts = HashMap::new();
    funcname::calls(root, &mut |call, name| {
        let arguments = call.args.as_deref().unwrap_or_default();
        if arguments.is_empty() || has_named_argument(arguments) || is_first_class_callable(arguments) {
            return;
        }
        let name = name.to_lowercase();
        let Some(parameter_count) = native::parameter_count(&name) else {
            return;
        };
        if arguments.len() <= parameter_count {
            return;
        }
        if let Some(function @ Node::Name(_)) = call.function.as_ref()
            && (declared.contains(&name) || is_namespaced_function(function, signatures))
        {
            return;
        }
        parameter_counts.insert(std::ptr::from_ref(&call.attributes) as usize, parameter_count);
    });
    if parameter_counts.is_empty() {
        return false;
    }

    let mut changed = false;
    nodewalk::inspect_mut(root, &mut |node| {
        if let Some(&parameter_count) = parameter_counts.get(&node_id(node))
            && let Some((arguments, separators)) = call_arguments_mut(node)
        {
            changed |= trim_arguments(arena, arguments, separators, &vec![String::new(); parameter_count]);
        }
        true
    });
    changed
}

/// Whether an unqualified name reaches a function its namespace declares,
/// possibly in another file.
fn is_namespaced_function(function: &Node<'_>, signatures: &Collector) -> bool {
    resolved_name(function)
        .is_some_and(|name| name.trim_start_matches('\\').contains('\\') && signatures.function(name).is_some())
}

/// Trims unqualified calls to the functions the file declares.
fn trim_function_calls<'a>(arena: &'a Arena, root: &mut Node<'a>, functions: &HashMap<String, Vec<String>>) -> bool {
    let mut changed = false;
    nodewalk::inspect_mut(root, &mut |node| {
        let Node::ExprFunctionCall(call) = node else {
            return true;
        };
        let Some(name) = samefile::unqualified_name(call.function.as_ref()) else {
            return true;
        };
        let Some(parameter_names) = functions.get(&name.to_lowercase()) else {
            return true;
        };
        let arguments = call.args.as_deref().unwrap_or_default();
        if has_named_argument(arguments)
            || is_first_class_callable(arguments)
            || arguments.len() <= parameter_names.len()
        {
            return true;
        }
        changed |= trim_arguments(arena, &mut call.args, &mut call.separator_tkns, parameter_names);
        true
    });
    changed
}

/// A function's parameter names (each with its leading $), none for a
/// variadic function or one whose body reads its arguments through
/// func_get_args() and friends.
fn function_parameter_names(function: &php_parser::ast::StmtFunction<'_>) -> Option<Vec<String>> {
    let mut parameter_names = Vec::new();
    for parameter in function.params.iter().flatten() {
        let Node::Parameter(parameter) = parameter else {
            return None;
        };
        if parameter.variadic_tkn.is_some() {
            return None;
        }
        let Some(Node::ExprVariable(variable)) = parameter.var.as_ref() else {
            return None;
        };
        parameter_names.push(nodeutil::identifier_name(variable.name.as_ref())?.to_string());
    }

    let mut reads_arguments = false;
    for statement in function.stmts.iter().flatten() {
        nodewalk::inspect(statement, &mut |node| {
            if let Node::ExprFunctionCall(call) = node
                && let Some(name) = samefile::unqualified_name(call.function.as_ref())
                && ARGUMENT_READERS.contains(&name.to_lowercase().as_str())
            {
                reads_arguments = true;
            }
            !reads_arguments
        });
    }
    (!reads_arguments).then_some(parameter_names)
}

/// Every static call in a class's methods.
fn collect_named_class_calls<'t, 'a>(class: &'t php_parser::ast::StmtClass<'a>) -> Vec<&'t Node<'a>> {
    let mut calls = Vec::new();
    for statement in class.stmts.iter().flatten() {
        nodewalk::inspect(statement, &mut |node| {
            if matches!(node, Node::ExprStaticCall(_)) {
                calls.push(node);
            }
            true
        });
    }
    calls
}

fn is_reserved_class_name(parts: &[Node<'_>]) -> bool {
    let [part] = parts else {
        return false;
    };
    let Node::NamePart(part) = part else {
        return true;
    };
    let name = nodeutil::text(part.value);
    ["self", "static", "parent"]
        .iter()
        .any(|reserved| name.eq_ignore_ascii_case(reserved))
}

fn unwrap_brackets<'t, 'a>(node: &'t Node<'a>) -> &'t Node<'a> {
    let mut node = node;
    while let Node::ExprBrackets(brackets) = node {
        let Some(inner) = brackets.expr.as_ref() else {
            return node;
        };
        node = inner;
    }
    node
}

/// The `self::method()` calls of a class's own methods, leaving out nested
/// classes, where `self` is another class.
fn collect_self_calls<'t, 'a>(class: &'t php_parser::ast::StmtClass<'a>) -> Vec<&'t Node<'a>> {
    let mut calls = Vec::new();
    for statement in class.stmts.iter().flatten() {
        nodewalk::inspect(statement, &mut |node| match node {
            Node::StmtClass(_) | Node::StmtFunction(_) => false,
            Node::ExprStaticCall(call) => {
                if is_self_name(call.class.as_ref()) {
                    calls.push(node);
                }
                true
            }
            _ => true,
        });
    }
    calls
}

fn is_self_name(node: Option<&Node<'_>>) -> bool {
    let Some(Node::Name(name)) = node else {
        return false;
    };
    matches!(name.parts.as_deref(), Some([Node::NamePart(part)]) if nodeutil::text(part.value).eq_ignore_ascii_case("self"))
}

/// Drops surplus arguments, keeping those that best line up with the declared
/// parameters by name (aligning from the right). With no names it trims
/// trailing arguments. A kept argument moving to the front takes over the
/// first argument's leading whitespace. An argument with a side effect, like
/// `array_shift($items)`, is never dropped, so the call is left untouched.
fn trim_arguments<'a>(
    arena: &'a Arena,
    arguments: &mut Option<ArenaVec<'a, Node<'a>>>,
    separators: &mut Option<ArenaVec<'a, &'a Token<'a>>>,
    parameter_names: &[String],
) -> bool {
    let Some(arguments) = arguments.as_mut() else {
        return false;
    };
    let keep = kept_argument_indexes(arguments, parameter_names);
    if arguments
        .iter()
        .zip(&keep)
        .any(|(argument, kept)| !kept && !is_pure_argument(argument))
    {
        return false;
    }
    if let Some(first_kept) = keep.iter().position(|kept| *kept)
        && first_kept > 0
    {
        let (head, tail) = arguments.split_at_mut(first_kept);
        nodeutil::move_leading_trivia(arena, &head[0], &mut tail[0]);
    }
    let argument_count = arguments.len();
    let mut index = 0;
    arguments.retain(|_| {
        index += 1;
        keep[index - 1]
    });
    let mut changed = arguments.len() != argument_count;
    let separator_count = arguments.len().saturating_sub(1);
    if let Some(separators) = separators.as_mut()
        && separators.len() > separator_count
    {
        separators.truncate(separator_count);
        changed = true;
    }
    changed
}

fn is_pure_argument(argument: &Node<'_>) -> bool {
    matches!(argument, Node::Argument(argument)
        if argument.variadic_tkn.is_none() && argument.ampersand_tkn.is_none() && sideeffect::pure(argument.expr.as_ref()))
}

/// A keep-mask over arguments. Walking from the right, it pairs each parameter
/// with an argument; while surplus remains, an argument that does not match
/// the current parameter by name is dropped rather than paired.
fn kept_argument_indexes(arguments: &[Node<'_>], parameter_names: &[String]) -> Vec<bool> {
    let mut keep = vec![false; arguments.len()];
    let mut drop_budget = arguments.len().saturating_sub(parameter_names.len());
    let mut parameter_index = parameter_names.len();
    for argument_index in (0..arguments.len()).rev() {
        let matches_parameter = parameter_index > 0
            && argument_matches_parameter(&arguments[argument_index], &parameter_names[parameter_index - 1]);
        if parameter_index > 0 && (drop_budget == 0 || matches_parameter) {
            keep[argument_index] = true;
            parameter_index -= 1;
            continue;
        }
        drop_budget = drop_budget.saturating_sub(1);
    }
    keep
}

/// Whether the argument is a plain variable named like the parameter.
fn argument_matches_parameter(argument: &Node<'_>, parameter_name: &str) -> bool {
    if parameter_name.is_empty() {
        return false;
    }
    let Node::Argument(argument) = argument else {
        return false;
    };
    let Some(Node::ExprVariable(variable)) = argument.expr.as_ref() else {
        return false;
    };
    nodeutil::identifier_name(variable.name.as_ref()) == Some(parameter_name)
}

/// Every method call under a node, in source order.
fn collect_method_calls<'t, 'a>(node: &'t Node<'a>) -> Vec<&'t Node<'a>> {
    let mut calls = Vec::new();
    nodewalk::inspect(node, &mut |node| {
        if matches!(node, Node::ExprMethodCall(_)) {
            calls.push(node);
        }
        true
    });
    calls
}

/// Addresses of the calls inside closures and arrow functions under a node.
fn calls_in_anonymous_functions(node: &Node<'_>) -> HashSet<usize> {
    let mut calls = HashSet::new();
    nodewalk::inspect(node, &mut |node| {
        if !matches!(node, Node::ExprClosure(_) | Node::ExprArrowFunction(_)) {
            return true;
        }
        nodewalk::inspect(node, &mut |inner| {
            if matches!(inner, Node::ExprMethodCall(_) | Node::ExprStaticCall(_)) {
                calls.insert(node_id(inner));
            }
            true
        });
        false
    });
    calls
}

/// The `$this->method()` calls under a node.
fn collect_this_calls<'t, 'a>(node: &'t Node<'a>) -> Vec<&'t Node<'a>> {
    let mut calls = Vec::new();
    nodewalk::inspect(node, &mut |node| match node {
        Node::ExprMethodCall(call) => {
            if call.var.as_ref().is_some_and(is_this_variable) {
                calls.push(node);
            }
            true
        }
        _ => true,
    });
    calls
}

fn is_this_variable(node: &Node<'_>) -> bool {
    let Node::ExprVariable(variable) = node else {
        return false;
    };
    nodeutil::identifier_name(variable.name.as_ref()) == Some("$this")
}

/// Whether the call is the first-class callable form `$this->method(...)`, a
/// lone argument holding no expression.
fn is_first_class_callable(arguments: &[Node<'_>]) -> bool {
    matches!(arguments, [Node::Argument(argument)] if argument.expr.is_none())
}

fn has_named_argument(arguments: &[Node<'_>]) -> bool {
    arguments
        .iter()
        .any(|argument| matches!(argument, Node::Argument(argument) if argument.name.is_some()))
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use super::RemoveUnusedMethodCallArgs;
    use rustor_base::classresolver::Registry;
    use rustor_base::classsignature::Collector;
    use rustor_base::testing::{assert_rule, with_root};

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveUnusedMethodCallArgs::new(), source, expected);
    }

    #[test]
    fn trims_a_call_on_an_object_of_one_known_class() {
        check(
            r"<?php
namespace App;

class Connection
{
    public function keepalive(string $id): void
    {
    }
}

abstract class Base
{
    abstract public function run(string $id): void;
}

class Reader
{
    public function read(): iterable
    {
        return func_get_args();
    }
}

final class Receiver
{
    public function __construct(private Connection $connection, private Base $base, private ?Connection $maybe = null)
    {
    }

    public function keepalive(string $id, ?int $seconds): void
    {
        $this->connection->keepalive($id, $seconds);
        $this->maybe?->keepalive($id, $seconds);
        $this->maybe->keepalive($id, $seconds);
        $this->base->run($id, $seconds);
        $local = new Connection();
        $local->keepalive($id, $seconds);
        (new Reader())->read($id);
        $reader = new Reader();
        $reader->read($id);
        $this->connection()->keepalive($id, $seconds);
    }

    private function connection(): Connection
    {
        return $this->connection;
    }
}",
            r"<?php
namespace App;

class Connection
{
    public function keepalive(string $id): void
    {
    }
}

abstract class Base
{
    abstract public function run(string $id): void;
}

class Reader
{
    public function read(): iterable
    {
        return func_get_args();
    }
}

final class Receiver
{
    public function __construct(private Connection $connection, private Base $base, private ?Connection $maybe = null)
    {
    }

    public function keepalive(string $id, ?int $seconds): void
    {
        $this->connection->keepalive($id);
        $this->maybe?->keepalive($id, $seconds);
        $this->maybe->keepalive($id, $seconds);
        $this->base->run($id, $seconds);
        $local = new Connection();
        $local->keepalive($id);
        (new Reader())->read($id);
        $reader = new Reader();
        $reader->read($id);
        $this->connection()->keepalive($id);
    }

    private function connection(): Connection
    {
        return $this->connection;
    }
}",
        );
    }

    #[test]
    fn trims_surplus_args_on_private_method_call() {
        check(
            r#"<?php
class Calculator
{
    private function sum($first, $second)
    {
        return $first + $second;
    }

    public function run()
    {
        return $this->sum(1, 2, 3);
    }
}"#,
            r#"<?php
class Calculator
{
    private function sum($first, $second)
    {
        return $first + $second;
    }

    public function run()
    {
        return $this->sum(1, 2);
    }
}"#,
        );
    }

    #[test]
    fn keeps_args_to_an_abstract_method_whose_implementation_may_take_more() {
        check(
            r#"<?php
abstract class Base
{
    abstract protected function handle();
}

abstract class Worker extends Base
{
    public function run($value)
    {
        $this->handle($value);
    }
}"#,
            r#"<?php
abstract class Base
{
    abstract protected function handle();
}

abstract class Worker extends Base
{
    public function run($value)
    {
        $this->handle($value);
    }
}"#,
        );
    }

    #[test]
    fn trims_surplus_args_on_inherited_method_call() {
        check(
            r#"<?php
class BaseBookingController
{
    protected function addChange($reservation)
    {
        return $reservation;
    }
}

class RoomController extends BaseBookingController
{
    public function run($reservation, $scopingService)
    {
        return $this->addChange($reservation, $scopingService);
    }
}"#,
            r#"<?php
class BaseBookingController
{
    protected function addChange($reservation)
    {
        return $reservation;
    }
}

class RoomController extends BaseBookingController
{
    public function run($reservation, $scopingService)
    {
        return $this->addChange($reservation);
    }
}"#,
        );
    }

    #[test]
    fn leaves_call_untouched_when_class_name_is_ambiguous() {
        check(
            r#"<?php
class Ledger
{
    private function record($entity, $data)
    {
        return $entity;
    }

    public function run($x, $y)
    {
        return $this->record($x, $y);
    }
}

class Ledger
{
    private function record($row)
    {
        return $row;
    }
}"#,
            r#"<?php
class Ledger
{
    private function record($entity, $data)
    {
        return $entity;
    }

    public function run($x, $y)
    {
        return $this->record($x, $y);
    }
}

class Ledger
{
    private function record($row)
    {
        return $row;
    }
}"#,
        );
    }

    #[test]
    fn drops_every_arg_when_method_takes_none() {
        check(
            r#"<?php
class Runner
{
    private function tick()
    {
        return 1;
    }

    public function run()
    {
        return $this->tick(1, 2);
    }
}"#,
            r#"<?php
class Runner
{
    private function tick()
    {
        return 1;
    }

    public function run()
    {
        return $this->tick();
    }
}"#,
        );
    }

    #[test]
    fn leaves_matching_arg_count_untouched() {
        check(
            r#"<?php
class Calculator
{
    private function sum($first, $second)
    {
        return $first + $second;
    }

    public function run()
    {
        return $this->sum(1, 2);
    }
}"#,
            r#"<?php
class Calculator
{
    private function sum($first, $second)
    {
        return $first + $second;
    }

    public function run()
    {
        return $this->sum(1, 2);
    }
}"#,
        );
    }

    #[test]
    fn trims_surplus_args_on_public_method_call() {
        check(
            r#"<?php
class Calculator
{
    public function sum($first, $second)
    {
        return $first + $second;
    }

    public function run()
    {
        return $this->sum(1, 2, 3);
    }
}"#,
            r#"<?php
class Calculator
{
    public function sum($first, $second)
    {
        return $first + $second;
    }

    public function run()
    {
        return $this->sum(1, 2);
    }
}"#,
        );
    }

    #[test]
    fn trims_surplus_args_on_protected_method_call() {
        check(
            r#"<?php
class Calculator
{
    protected function sum($first, $second)
    {
        return $first + $second;
    }

    public function run()
    {
        return $this->sum(1, 2, 3);
    }
}"#,
            r#"<?php
class Calculator
{
    protected function sum($first, $second)
    {
        return $first + $second;
    }

    public function run()
    {
        return $this->sum(1, 2);
    }
}"#,
        );
    }

    #[test]
    fn drops_the_non_matching_arg_keeps_the_name_matching_trailing_one() {
        check(
            r#"<?php
class SomeClass
{
    public function process($first = null, $second = null, $third = null)
    {
        return $third;
    }

    public function run($first, $second, $third)
    {
        return $this->process($first, $second, [], $third);
    }
}"#,
            r#"<?php
class SomeClass
{
    public function process($first = null, $second = null, $third = null)
    {
        return $third;
    }

    public function run($first, $second, $third)
    {
        return $this->process($first, $second, $third);
    }
}"#,
        );
    }

    #[test]
    fn leaves_variadic_method_call_untouched() {
        check(
            r#"<?php
class Logger
{
    private function log($level, ...$parts)
    {
        return $level;
    }

    public function run()
    {
        return $this->log(1, 2, 3);
    }
}"#,
            r#"<?php
class Logger
{
    private function log($level, ...$parts)
    {
        return $level;
    }

    public function run()
    {
        return $this->log(1, 2, 3);
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_call_untouched_when_the_method_reads_func_get_args() {
        check(
            r#"<?php
class Logger
{
    private function log($message)
    {
        return implode(',', func_get_args());
    }

    public function run()
    {
        return $this->log('a', 'b');
    }
}"#,
            r#"<?php
class Logger
{
    private function log($message)
    {
        return implode(',', func_get_args());
    }

    public function run()
    {
        return $this->log('a', 'b');
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_call_untouched_when_the_method_reads_func_get_arg_and_func_num_args() {
        check(
            r#"<?php
class Logger
{
    private function log($message)
    {
        return func_num_args() . func_get_arg(1);
    }

    public function run()
    {
        return $this->log('a', 'b');
    }
}"#,
            r#"<?php
class Logger
{
    private function log($message)
    {
        return func_num_args() . func_get_arg(1);
    }

    public function run()
    {
        return $this->log('a', 'b');
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_call_untouched_when_the_inherited_method_reads_func_get_args() {
        check(
            r#"<?php
class BaseLogger
{
    protected function log($message)
    {
        return implode(',', func_get_args());
    }
}

class Logger extends BaseLogger
{
    public function run()
    {
        return $this->log('a', 'b');
    }
}"#,
            r#"<?php
class BaseLogger
{
    protected function log($message)
    {
        return implode(',', func_get_args());
    }
}

class Logger extends BaseLogger
{
    public function run()
    {
        return $this->log('a', 'b');
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_first_class_callable_which_passes_no_arguments_at_all() {
        check(
            r#"<?php
class Mocker
{
    private function build()
    {
        $this->mock->willReturnCallback($this->resultStatement(...));
        $this->resultStatement(...);
    }

    private function resultStatement()
    {
    }
}"#,
            r#"<?php
class Mocker
{
    private function build()
    {
        $this->mock->willReturnCallback($this->resultStatement(...));
        $this->resultStatement(...);
    }

    private function resultStatement()
    {
    }
}"#,
        );
    }

    #[test]
    fn trims_surplus_args_on_a_self_static_call() {
        check(
            r#"<?php
class Runner
{
    public static function run()
    {
        self::perform(1, 2);
        SELF::perform(1, 2, 3);
    }

    private static function perform($value)
    {
    }
}"#,
            r#"<?php
class Runner
{
    public static function run()
    {
        self::perform(1);
        SELF::perform(1);
    }

    private static function perform($value)
    {
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_static_call_that_late_static_binding_may_route_to_an_override() {
        check(
            r#"<?php
class Runner
{
    public static function run()
    {
        static::perform(1, 2);
    }

    public static function perform($value)
    {
    }
}"#,
            r#"<?php
class Runner
{
    public static function run()
    {
        static::perform(1, 2);
    }

    public static function perform($value)
    {
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_self_call_inside_a_nested_anonymous_class() {
        check(
            r#"<?php
class Runner
{
    public function run()
    {
        return new class {
            public function go()
            {
                self::perform(1, 2);
            }

            public static function perform(...$values)
            {
            }
        };
    }

    private static function perform($value)
    {
    }
}"#,
            r#"<?php
class Runner
{
    public function run()
    {
        return new class {
            public function go()
            {
                self::perform(1, 2);
            }

            public static function perform(...$values)
            {
            }
        };
    }

    private static function perform($value)
    {
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_self_call_with_a_named_argument() {
        check(
            r#"<?php
class Runner
{
    public static function run()
    {
        self::perform(1, value: 2);
    }

    private static function perform($value)
    {
    }
}"#,
            r#"<?php
class Runner
{
    public static function run()
    {
        self::perform(1, value: 2);
    }

    private static function perform($value)
    {
    }
}"#,
        );
    }

    #[test]
    fn trims_surplus_args_on_a_call_to_a_same_file_function() {
        check(
            r#"<?php
namespace App;

function run()
{
    return format('a', 'b');
}

function format($value)
{
    return $value;
}"#,
            r#"<?php
namespace App;

function run()
{
    return format('a');
}

function format($value)
{
    return $value;
}"#,
        );
    }

    #[test]
    fn trims_a_fully_qualified_call_against_the_native_function_not_the_namespaced_one() {
        check(
            r#"<?php
namespace App;

\strlen('a', 'b');

function strlen()
{
}"#,
            r#"<?php
namespace App;

\strlen('a');

function strlen()
{
}"#,
        );
    }

    #[test]
    fn trims_a_native_function_call_past_its_parameter_count() {
        check(
            r#"<?php if (function_exists($name, 'abc')) { strlen('a', 1); }"#,
            r#"<?php if (function_exists($name)) { strlen('a'); }"#,
        );
    }

    #[test]
    fn keeps_a_call_to_an_imported_function_named_as_a_native_one() {
        let source = r#"<?php
namespace App;

use function Sentry\flush;

flush(7);"#;
        check(source, source);
    }

    #[test]
    fn trims_a_call_to_an_imported_native_function() {
        check(
            r#"<?php
namespace App;

use function strlen;

strlen('a', 'b');"#,
            r#"<?php
namespace App;

use function strlen;

strlen('a');"#,
        );
    }

    #[test]
    fn keeps_a_call_to_a_function_of_the_namespace_declared_in_another_file() {
        let mut signatures = Collector::new();
        with_root(
            "<?php namespace Sentry; function flush(?int $timeout = null): void {}",
            |_, root| signatures.collect(root),
        );
        let rule = RemoveUnusedMethodCallArgs::with_registry(Arc::new(Registry::default()), Arc::new(signatures));

        let source = "<?php namespace Sentry; flush(7);";
        assert_rule(&rule, source, source);
        assert_rule(
            &rule,
            "<?php namespace Other; flush(7);",
            "<?php namespace Other; flush();",
        );
    }

    #[test]
    fn keeps_a_native_call_within_its_parameter_count() {
        check(
            r#"<?php version_compare('1', '2', '<');"#,
            r#"<?php version_compare('1', '2', '<');"#,
        );
    }

    #[test]
    fn keeps_a_call_to_a_same_file_function_reading_its_arguments() {
        check(
            r#"<?php
function run()
{
    return format('a', 'b');
}

function format($value)
{
    return func_num_args();
}"#,
            r#"<?php
function run()
{
    return format('a', 'b');
}

function format($value)
{
    return func_num_args();
}"#,
        );
    }

    #[test]
    fn trims_a_call_to_a_named_class_s_static_method_or_a_fresh_instance_s_method() {
        check(
            r#"<?php
final class Other
{
    public function hide($value)
    {
    }

    public static function seek($value)
    {
    }
}

class Runner
{
    public function run()
    {
        (new Other())->hide(1, 2);
        Other::seek(1, 2);
        static::seek(1, 2);
    }
}"#,
            r#"<?php
final class Other
{
    public function hide($value)
    {
    }

    public static function seek($value)
    {
    }
}

class Runner
{
    public function run()
    {
        (new Other())->hide(1);
        Other::seek(1);
        static::seek(1, 2);
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_named_class_call_whose_method_reads_its_arguments() {
        check(
            r#"<?php
final class Other
{
    public static function seek($value)
    {
        return func_get_args();
    }
}

class Runner
{
    public function run()
    {
        Other::seek(1, 2);
    }
}"#,
            r#"<?php
final class Other
{
    public static function seek($value)
    {
        return func_get_args();
    }
}

class Runner
{
    public function run()
    {
        Other::seek(1, 2);
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_call_to_a_conditionally_declared_function() {
        check(
            r#"<?php
format('a', 'b');

if (!function_exists('format')) {
    function format($value)
    {
    }
}"#,
            r#"<?php
format('a', 'b');

if (!function_exists('format')) {
    function format($value)
    {
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_this_call_inside_a_closure_whose_this_may_be_rebound() {
        check(
            r#"<?php
class TestsColumns
{
    public function assertTableColumnExists(): Closure
    {
        return function (string $name): static {
            return $this;
        };
    }

    public function assertCanRenderTableColumn(): Closure
    {
        return function (string $name): static {
            $this->assertTableColumnExists($name);

            return $this;
        };
    }

    public function assertCanNotRenderTableColumn(): Closure
    {
        return fn (string $name) => $this->assertTableColumnExists($name);
    }
}"#,
            r#"<?php
class TestsColumns
{
    public function assertTableColumnExists(): Closure
    {
        return function (string $name): static {
            return $this;
        };
    }

    public function assertCanRenderTableColumn(): Closure
    {
        return function (string $name): static {
            $this->assertTableColumnExists($name);

            return $this;
        };
    }

    public function assertCanNotRenderTableColumn(): Closure
    {
        return fn (string $name) => $this->assertTableColumnExists($name);
    }
}"#,
        );
    }

    #[test]
    fn trims_a_this_call_inside_a_closure_to_a_method_returning_no_closure() {
        check(
            r#"<?php
final class RemoveExtraArgumentInClosure
{
    public function run(array $items): array
    {
        return array_map(function ($item) {
            return $this->format($item, 'extra');
        }, $items);
    }

    private function format($item): string
    {
        return (string) $item;
    }
}"#,
            r#"<?php
final class RemoveExtraArgumentInClosure
{
    public function run(array $items): array
    {
        return array_map(function ($item) {
            return $this->format($item);
        }, $items);
    }

    private function format($item): string
    {
        return (string) $item;
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_self_call_inside_a_closure_to_a_method_returning_a_closure() {
        let source = r#"<?php
final class SkipMixinClosureStaticCall
{
    public static function rightJoin()
    {
        return function (string $table) {
            return self::newJoinClause($table, 'right');
        };
    }

    public static function newJoinClause()
    {
        return function (string $table, string $type) {
            return $type . ' join ' . $table;
        };
    }
}"#;
        check(source, source);
    }

    #[test]
    fn keeps_a_static_call_to_a_private_method_of_a_same_named_stub() {
        let source = r#"<?php
namespace OCA\DAV\Connector\Sabre {
    class PublicAuth
    {
        private function isShareInSession($share)
        {
        }
    }
}

namespace OCA\Richdocuments {
    use OCA\DAV\Connector\Sabre\PublicAuth;

    class Helper
    {
        public static function isShareInSession($session, $share)
        {
            (new PublicAuth())->isShareInSession($session, $share);
            return PublicAuth::isShareInSession($session, $share);
        }
    }
}"#;
        check(source, source);
    }

    #[test]
    fn keeps_a_call_to_a_class_inside_the_phpstan_phar() {
        let declaration = "<?php\nfinal class Stan\n{\n    public static function bar(): void\n    {\n    }\n}";
        let source =
            "<?php\nfinal class Caller\n{\n    public function run()\n    {\n        Stan::bar(1, 2);\n    }\n}";
        let mut registry = Registry::new();
        let mut collector = Collector::new();
        with_root(declaration, |_, root| {
            registry.collect(root);
            collector.collect_file(Path::new("vendor/phpstan/phpstan/phpstan.phar/Stan.php"), root);
        });
        with_root(source, |_, root| {
            registry.collect(root);
            collector.collect(root);
        });
        let rule = RemoveUnusedMethodCallArgs::with_registry(Arc::new(registry), Arc::new(collector));
        assert_rule(&rule, source, source);
    }

    #[test]
    fn keeps_a_static_call_to_an_instance_method_of_another_class() {
        let source = r#"<?php
final class Other
{
    public function seek($value)
    {
    }
}

class Runner
{
    public function run()
    {
        Other::seek(1, 2);
    }
}"#;
        check(source, source);
    }

    #[test]
    fn keeps_a_call_to_an_unknown_class() {
        let source = r#"<?php
namespace App;

use Vendor\PublicAuth;

class Helper
{
    public function run($session, $share)
    {
        return PublicAuth::isShareInSession($session, $share);
    }
}"#;
        check(source, source);
    }

    #[test]
    fn drops_a_leading_arg_without_leaving_a_space() {
        check(
            r#"<?php
class Helper
{
    private function check($share)
    {
    }

    public function run($session, $share)
    {
        $this->check($session, $share);
    }
}"#,
            r#"<?php
class Helper
{
    private function check($share)
    {
    }

    public function run($session, $share)
    {
        $this->check($share);
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_surplus_arg_with_side_effect() {
        let source = r#"<?php

namespace Rector\Tests\Php71\Rector\FuncCall\RemoveExtraParametersRector\Fixture;

final class SkipArgWithSideEffect
{
    private int $position = 0;

    public function run(array $lines)
    {
        while ($lines !== []) {
            // the loop would never end
            $this->parseLine($lines[0], array_shift($lines));
        }

        $this->parseLine('', $this->position++);
        $this->parseLine('', $last = end($lines));

        return $last;
    }

    private function parseLine(string $line)
    {
        return $line;
    }
}"#;
        check(source, source);
    }
}
