//! Counts the property writes of a subtree, the ones readonly forbids included.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Argument, Node, StmtClassMethod};

use super::{is_this_fetch, variable_name};
use rustor_base::rule::internal::doctrine::last_name_part;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::inspect;

/// The PHP functions writing through an argument; a property passed at any
/// position stops the change.
const BY_REFERENCE_FUNCTIONS: [&str; 33] = [
    "array_multisort",
    "array_pop",
    "array_push",
    "array_shift",
    "array_splice",
    "array_unshift",
    "array_walk",
    "array_walk_recursive",
    "arsort",
    "asort",
    "end",
    "extract",
    "krsort",
    "ksort",
    "natcasesort",
    "natsort",
    "next",
    "preg_match",
    "preg_match_all",
    "preg_replace",
    "prev",
    "reset",
    "rsort",
    "settype",
    "shuffle",
    "similar_text",
    "sort",
    "sscanf",
    "str_replace",
    "str_ireplace",
    "uasort",
    "uksort",
    "usort",
];

/// The enclosing class's methods by lower-cased name.
pub(super) type ClassMethods<'t, 'a> = HashMap<String, &'t StmtClassMethod<'a>>;

/// What is known of the callees taking arguments by reference: the project's
/// functions, and the arguments (by address) bound to a by-reference parameter
/// of a resolved method.
#[derive(Default)]
pub(super) struct ReferenceSites {
    pub functions: HashSet<String>,
    pub arguments: HashSet<usize>,
}

/// Every write of a subtree by property name. `total` counts any kind,
/// `plain_this_assign` only a whole-value `$this->name = …`; `dynamic` marks a
/// write through a name the syntax cannot resolve.
#[derive(Default)]
pub(super) struct Writes {
    pub total: HashMap<String, usize>,
    pub plain_this_assign: HashMap<String, usize>,
    pub dynamic: bool,
}

/// Records every property write in a subtree, nested scopes included.
pub(super) fn scan_writes(
    node: &Node<'_>,
    class_methods: &ClassMethods<'_, '_>,
    references: &ReferenceSites,
) -> Writes {
    let mut scanner = Scanner {
        writes: Writes::default(),
        class_methods,
        references,
    };
    inspect(node, &mut |child| {
        scanner.visit(child);
        true
    });
    scanner.writes
}

/// The properties written inside a closure or arrow function of the subtree.
pub(super) fn scan_nested_scopes(
    node: &Node<'_>,
    class_methods: &ClassMethods<'_, '_>,
    references: &ReferenceSites,
) -> HashSet<String> {
    let mut scopes = Vec::new();
    inspect(node, &mut |child| {
        if matches!(child, Node::ExprClosure(_) | Node::ExprArrowFunction(_)) {
            scopes.push(child);
        }
        true
    });
    let mut touched = HashSet::new();
    for scope in scopes {
        touched.extend(scan_writes(scope, class_methods, references).total.into_keys());
    }
    touched
}

struct Scanner<'s, 'm, 't, 'a> {
    writes: Writes,
    class_methods: &'m ClassMethods<'t, 'a>,
    references: &'s ReferenceSites,
}

impl<'t, 'a> Scanner<'_, '_, 't, 'a> {
    fn visit(&mut self, node: &Node<'_>) {
        match node {
            Node::ExprAssign(assign) => match assign.var.as_ref() {
                Some(fetch @ Node::ExprPropertyFetch(_)) => self.record(fetch, true),
                var => self.record_through(var),
            },
            Node::ExprAssignReference(assign) => {
                self.record_through(assign.var.as_ref());
                self.record_through(assign.expr.as_ref());
            }
            Node::StmtUnset(unset) => {
                for target in unset.vars.iter().flatten() {
                    self.record_through(Some(target));
                }
            }
            Node::StmtForeach(foreach) => {
                if foreach.ampersand_tkn.is_some() {
                    self.record_through(foreach.expr.as_ref());
                }
                // each iteration assigns the key and value targets
                self.record_through(foreach.key.as_ref());
                self.record_through(foreach.var.as_ref());
            }
            // `[&$this->items]` binds a reference to the property
            Node::ExprArrayItem(item) if item.ampersand_tkn.is_some() => self.record_through(item.val.as_ref()),
            Node::ExprFunctionCall(call) => {
                let native = function_name(call.function.as_ref())
                    .is_some_and(|name| BY_REFERENCE_FUNCTIONS.contains(&name.as_str()));
                let user_declared = self
                    .references
                    .functions
                    .contains(&last_name_part(call.function.as_ref()).to_lowercase());
                if !native && !user_declared {
                    return;
                }
                for argument in call.args.iter().flatten() {
                    if let Node::Argument(argument) = argument {
                        self.record_through(argument.expr.as_ref());
                    }
                }
            }
            Node::ExprMethodCall(call) => {
                let callee = self.own_method(is_this_variable(call.var.as_ref()), call.method.as_ref());
                self.record_arguments(call.args.as_deref().unwrap_or_default(), callee);
            }
            Node::ExprNullsafeMethodCall(call) => {
                let callee = self.own_method(is_this_variable(call.var.as_ref()), call.method.as_ref());
                self.record_arguments(call.args.as_deref().unwrap_or_default(), callee);
            }
            Node::ExprStaticCall(call) => {
                let callee = self.own_method(is_self_reference(call.class.as_ref()), call.call.as_ref());
                self.record_arguments(call.args.as_deref().unwrap_or_default(), callee);
            }
            Node::ExprNew(new) => self.record_arguments(new.args.as_deref().unwrap_or_default(), None),
            Node::StmtClassMethod(method) if method.ampersand_tkn.is_some() => {
                if let Some(body) = method.stmt.as_ref() {
                    self.record_returns(body);
                }
            }
            Node::ExprClosure(closure) if closure.ampersand_tkn.is_some() => {
                for statement in closure.stmts.iter().flatten() {
                    self.record_returns(statement);
                }
            }
            Node::ExprArrowFunction(arrow) if arrow.ampersand_tkn.is_some() => self.record_through(arrow.expr.as_ref()),
            Node::ExprPreInc(typed) => self.record_through(typed.var.as_ref()),
            Node::ExprPreDec(typed) => self.record_through(typed.var.as_ref()),
            Node::ExprPostInc(typed) => self.record_through(typed.var.as_ref()),
            Node::ExprPostDec(typed) => self.record_through(typed.var.as_ref()),
            // the compound assignments read the property before writing it
            Node::ExprAssignBitwiseAnd(typed) => self.record_through(typed.var.as_ref()),
            Node::ExprAssignBitwiseOr(typed) => self.record_through(typed.var.as_ref()),
            Node::ExprAssignBitwiseXor(typed) => self.record_through(typed.var.as_ref()),
            Node::ExprAssignCoalesce(typed) => self.record_through(typed.var.as_ref()),
            Node::ExprAssignConcat(typed) => self.record_through(typed.var.as_ref()),
            Node::ExprAssignDiv(typed) => self.record_through(typed.var.as_ref()),
            Node::ExprAssignMinus(typed) => self.record_through(typed.var.as_ref()),
            Node::ExprAssignMod(typed) => self.record_through(typed.var.as_ref()),
            Node::ExprAssignMul(typed) => self.record_through(typed.var.as_ref()),
            Node::ExprAssignPlus(typed) => self.record_through(typed.var.as_ref()),
            Node::ExprAssignPow(typed) => self.record_through(typed.var.as_ref()),
            Node::ExprAssignShiftLeft(typed) => self.record_through(typed.var.as_ref()),
            Node::ExprAssignShiftRight(typed) => self.record_through(typed.var.as_ref()),
            _ => {}
        }
    }

    /// Marks one write of the property a fetch names; plain for a whole-value
    /// write through `$this`.
    fn record(&mut self, target: &Node<'_>, plain: bool) {
        let Node::ExprPropertyFetch(fetch) = target else {
            return;
        };
        let Some(name) = identifier_name(fetch.prop.as_ref()) else {
            // `$this->$name = …`
            self.writes.dynamic = true;
            return;
        };
        *self.writes.total.entry(name.to_string()).or_default() += 1;
        if plain && is_this_fetch(target) {
            *self.writes.plain_this_assign.entry(name.to_string()).or_default() += 1;
        }
    }

    /// Marks a write reaching a property through an element or a destructuring
    /// target as a write of the property itself.
    fn record_through(&mut self, target: Option<&Node<'_>>) {
        match target {
            Some(fetch @ Node::ExprPropertyFetch(_)) => self.record(fetch, false),
            Some(Node::ExprArrayDimFetch(fetch)) => self.record_through(fetch.var.as_ref()),
            Some(Node::ExprArray(array)) => self.record_items(array.items.as_deref().unwrap_or_default()),
            Some(Node::ExprList(list)) => self.record_items(list.items.as_deref().unwrap_or_default()),
            _ => {}
        }
    }

    fn record_items(&mut self, items: &[Node<'_>]) {
        for item in items {
            if let Node::ExprArrayItem(item) = item
                && item.val.is_some()
            {
                self.record_through(item.val.as_ref());
            }
        }
    }

    /// Marks every property a return statement of the subtree hands out.
    fn record_returns(&mut self, node: &Node<'_>) {
        let mut returned = Vec::new();
        inspect(node, &mut |child| {
            if let Node::StmtReturn(statement) = child
                && let Some(expr) = statement.expr.as_ref()
            {
                returned.push(expr);
            }
            true
        });
        for expr in returned {
            self.record_through(Some(expr));
        }
    }

    /// The declaration of a method the class calls on itself.
    fn own_method(&self, on_itself: bool, method: Option<&Node<'_>>) -> Option<&'t StmtClassMethod<'a>> {
        if !on_itself {
            return None;
        }
        let name = identifier_name(method)?;
        self.class_methods.get(&name.to_lowercase()).copied()
    }

    /// Marks each property passed straight to a call as written, unless the
    /// callee is known and takes that parameter by value.
    fn record_arguments(&mut self, arguments: &[Node<'_>], callee: Option<&StmtClassMethod<'_>>) {
        for (index, argument) in arguments.iter().enumerate() {
            let Node::Argument(typed) = argument else {
                continue;
            };
            if !reaches_property(typed.expr.as_ref()) {
                continue;
            }
            match callee {
                Some(callee) if !takes_reference(callee, index, typed) => continue,
                None if !self.references.arguments.contains(&node_id(argument)) => continue,
                _ => {}
            }
            self.record_through(typed.expr.as_ref());
        }
    }
}

/// The address identifying a node across the read and write passes.
pub(super) fn node_id(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node) as usize
}

/// Whether an argument is a property, or an element of one.
pub(super) fn reaches_property(node: Option<&Node<'_>>) -> bool {
    match node {
        Some(Node::ExprPropertyFetch(_)) => true,
        Some(Node::ExprArrayDimFetch(fetch)) => reaches_property(fetch.var.as_ref()),
        _ => false,
    }
}

/// Whether the callee parameter receiving the argument at index is by reference.
fn takes_reference(callee: &StmtClassMethod<'_>, index: usize, argument: &Argument<'_>) -> bool {
    let parameters: Vec<_> = callee
        .params
        .iter()
        .flatten()
        .filter_map(|parameter| match parameter {
            Node::Parameter(parameter) => Some(parameter),
            _ => None,
        })
        .collect();

    if argument.name.is_some() {
        let argument_name = identifier_name(argument.name.as_ref()).unwrap_or_default();
        return parameters
            .iter()
            .find(|parameter| variable_name(parameter.var.as_ref()) == Some(argument_name))
            .is_some_and(|parameter| parameter.ampersand_tkn.is_some());
    }

    if let Some(parameter) = parameters.get(index) {
        return parameter.ampersand_tkn.is_some();
    }
    // extra arguments land in a trailing variadic parameter
    parameters
        .last()
        .is_some_and(|last| last.variadic_tkn.is_some() && last.ampersand_tkn.is_some())
}

fn is_this_variable(node: Option<&Node<'_>>) -> bool {
    variable_name(node) == Some("this")
}

/// Whether a static call targets the class through `self` or `static`.
fn is_self_reference(node: Option<&Node<'_>>) -> bool {
    let Some(Node::Name(name)) = node else {
        return false;
    };
    match name.parts.as_deref() {
        Some([Node::NamePart(part)]) => {
            let lowered = text(part.value).to_lowercase();
            lowered == "self" || lowered == "static"
        }
        _ => false,
    }
}

/// A called function's lower-cased name, for a one-part name only.
fn function_name(node: Option<&Node<'_>>) -> Option<String> {
    let parts = match node? {
        Node::Name(name) => name.parts.as_deref(),
        Node::NameFullyQualified(name) => name.parts.as_deref(),
        _ => None,
    };
    match parts {
        Some([Node::NamePart(part)]) => Some(text(part.value).to_lowercase()),
        _ => None,
    }
}
