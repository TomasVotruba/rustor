//! Which properties a class's constructor assigns before anything can read
//! them, and the class traits that make such an answer unreliable: property
//! hooks, or a mapper building objects without running the constructor.

use std::collections::HashSet;

use php_parser::ast::{Node, StmtClass, StmtClassMethod, StmtIf};
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use crate::classresolver::Registry;
use crate::rule::internal::funccall::single_name_part;
use crate::rule::internal::nativeclass;
use crate::rule::internal::nodeutil::text;
use crate::rule::internal::nodewalk::{inspect, token_text};

pub use super::nodeutil::has_modifier_in as has_modifier;

/// The class's own `__construct` with a body.
pub fn constructor<'t, 'a>(class: &'t StmtClass<'a>) -> Option<&'t StmtClassMethod<'a>> {
    for statement in class.stmts.iter().flatten() {
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        if let Some(Node::Identifier(name)) = &method.name
            && text(name.value).eq_ignore_ascii_case("__construct")
        {
            return matches!(method.stmt, Some(Node::StmtStmtList(_))).then_some(&**method);
        }
    }
    None
}

/// Whether a class declares a property hook, on a property or a promoted
/// parameter.
pub fn has_hooks(class: &StmtClass<'_>) -> bool {
    class.stmts.iter().flatten().any(|statement| match statement {
        Node::StmtPropertyList(member) => member.hooks.is_some() || member.open_curly_bracket_tkn.is_some(),
        Node::StmtClassMethod(member) => member
            .params
            .iter()
            .flatten()
            .any(|parameter| matches!(parameter, Node::Parameter(parameter) if parameter.hooks.is_some())),
        _ => false,
    })
}

/// Markers of a Doctrine-style mapping, whose hydrator creates objects without
/// calling their constructor.
const MAPPER_MARKERS: [&str; 6] = [
    "@ORM\\",
    "@ODM\\",
    "@Entity",
    "@Document",
    "@Embeddable",
    "@MappedSuperclass",
];

const MAPPER_ATTRIBUTES: [&str; 4] = ["entity", "document", "embeddable", "mappedsuperclass"];

/// Whether a class looks hydrated by a mapper, through a docblock tag or an
/// attribute.
pub fn is_mapped(class_node: &Node<'_>) -> bool {
    let Node::StmtClass(class) = class_node else {
        return false;
    };
    let class_text = token_text(class_node);
    if MAPPER_MARKERS.iter().any(|marker| class_text.contains(marker)) {
        return true;
    }
    class.attr_groups.iter().flatten().any(|group| {
        let mut mapped = false;
        inspect(group, &mut |node| {
            if let Node::Attribute(attribute) = node
                && MAPPER_ATTRIBUTES.contains(&last_name_part(attribute.name.as_ref()).to_lowercase().as_str())
            {
                mapped = true;
            }
            true
        });
        mapped
    })
}

fn last_name_part<'a>(name: Option<&Node<'a>>) -> &'a str {
    let parts = match name {
        Some(Node::Name(name)) => name.parts.as_deref(),
        Some(Node::NameFullyQualified(name)) => name.parts.as_deref(),
        Some(Node::NameRelative(name)) => name.parts.as_deref(),
        _ => None,
    };
    match parts.unwrap_or_default().last() {
        Some(Node::NamePart(part)) => text(part.value),
        _ => "",
    }
}

/// Whether a class is neither abstract nor extended by any scanned class; an
/// anonymous class can never be extended. Without a registry only an
/// anonymous class qualifies.
pub fn is_unextended_concrete(class: &StmtClass<'_>, class_registry: Option<&Registry>) -> bool {
    if has_modifier(class.modifiers.as_deref(), "abstract") {
        return false;
    }
    if class.name.is_none() {
        return true;
    }
    let Some(class_registry) = class_registry else {
        return false;
    };
    attributes_resolved_name(&class.attributes).is_some_and(|class_name| !class_registry.is_extended(class_name))
}

/// The names, without `$`, of the properties a class declares, promoted ones
/// included.
pub fn declared_properties(class: &StmtClass<'_>) -> HashSet<String> {
    let mut names = HashSet::new();
    for statement in class.stmts.iter().flatten() {
        match statement {
            Node::StmtPropertyList(member) => {
                for property in member.props.iter().flatten() {
                    if let Node::StmtProperty(property) = property
                        && let Some(name) = variable_name(property.var.as_ref())
                    {
                        names.insert(name.to_string());
                    }
                }
            }
            Node::StmtClassMethod(member) => {
                for parameter in member.params.iter().flatten() {
                    if let Node::Parameter(parameter) = parameter
                        && parameter
                            .modifiers
                            .as_ref()
                            .is_some_and(|modifiers| !modifiers.is_empty())
                        && let Some(name) = variable_name(parameter.var.as_ref())
                    {
                        names.insert(name.to_string());
                    }
                }
            }
            _ => {}
        }
    }
    names
}

/// A plain variable's name without `$`.
pub fn variable_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::ExprVariable(variable)) = node else {
        return None;
    };
    let Some(Node::Identifier(identifier)) = &variable.name else {
        return None;
    };
    let name = text(identifier.value);
    Some(name.strip_prefix('$').unwrap_or(name))
}

/// The name of a `$this->name` fetch.
pub fn this_property_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::ExprPropertyFetch(fetch)) = node else {
        return None;
    };
    if variable_name(fetch.var.as_ref()) != Some("this") {
        return None;
    }
    match &fetch.prop {
        Some(Node::Identifier(identifier)) => Some(text(identifier.value)),
        _ => None,
    }
}

/// The properties the constructor assigns in a plain top-level
/// `$this->name = expr;` before anything could read them, walking into an
/// `if`/`else` whose condition leaves the object alone: a property both
/// branches assign first counts as assigned.
pub fn assigned_on_every_path(class: &StmtClass<'_>) -> HashSet<String> {
    let Some(constructor) = constructor(class) else {
        return HashSet::new();
    };
    let Some(Node::StmtStmtList(body)) = &constructor.stmt else {
        return HashSet::new();
    };
    let walker = AssignWalker {
        declared: declared_properties(class),
        follow_branches: true,
    };
    walker.walk(body.stmts.as_deref().unwrap_or_default()).0
}

struct AssignWalker {
    declared: HashSet<String>,
    follow_branches: bool,
}

impl AssignWalker {
    /// The properties the statements assign first, and whether every statement
    /// was walked without reaching the object.
    fn walk(&self, statements: &[Node<'_>]) -> (HashSet<String>, bool) {
        let mut assigned = HashSet::new();
        // once a static property holds the object, any project code could read it
        let mut is_shared = false;
        for statement in statements {
            if is_shared && !runs_no_project_code(statement) {
                return (assigned, false);
            }
            if stores_object_in_static_property(statement) {
                is_shared = true;
                continue;
            }
            if let Node::StmtExpression(expression) = statement
                && let Some(Node::ExprAssign(assign)) = &expression.expr
                && let Some(name) = this_property_name(assign.var.as_ref())
                && !name.is_empty()
            {
                // an undeclared target would run __set, which sees $this
                if !self.declared.contains(name) || !cannot_reach_object(assign.expr.as_ref()) {
                    return (assigned, false);
                }
                assigned.insert(name.to_string());
                continue;
            }
            if let Node::StmtIf(if_statement) = statement
                && self.follow_branches
            {
                let (branch_assigned, complete) = self.walk_if_else(if_statement, statement);
                assigned.extend(branch_assigned);
                if !complete {
                    return (assigned, false);
                }
                continue;
            }
            if !cannot_reach_object(Some(statement)) {
                return (assigned, false);
            }
        }
        (assigned, !is_shared)
    }

    /// The properties both branches of an `if`/`else` assign first; a stop in
    /// either branch stops the walk after it.
    fn walk_if_else(&self, if_statement: &StmtIf<'_>, statement: &Node<'_>) -> (HashSet<String>, bool) {
        let else_statement = match &if_statement.r#else {
            Some(Node::StmtElse(else_statement)) => Some(else_statement),
            _ => None,
        };
        let Some(else_statement) = else_statement.filter(|_| {
            if_statement.else_if.as_ref().is_none_or(|else_ifs| else_ifs.is_empty())
                && cannot_reach_object(if_statement.cond.as_ref())
        }) else {
            return (HashSet::new(), cannot_reach_object(Some(statement)));
        };
        let (then_assigned, then_complete) = self.walk(branch_statements(if_statement.stmt.as_ref()));
        let (else_assigned, else_complete) = self.walk(branch_statements(else_statement.stmt.as_ref()));
        let assigned = then_assigned
            .into_iter()
            .filter(|name| else_assigned.contains(name))
            .collect();
        (assigned, then_complete && else_complete)
    }
}

/// Matches `self::$name = $this;`, which only stores the object.
fn stores_object_in_static_property(statement: &Node<'_>) -> bool {
    let Node::StmtExpression(expression) = statement else {
        return false;
    };
    matches!(&expression.expr, Some(Node::ExprAssign(assign))
        if matches!(&assign.var, Some(Node::ExprStaticPropertyFetch(fetch)) if variable_name(fetch.prop.as_ref()).is_some())
            && variable_name(assign.expr.as_ref()) == Some("this"))
}

/// Whether a statement assigns a property a plain value or a native object, which reaches no project code.
fn runs_no_project_code(statement: &Node<'_>) -> bool {
    let Node::StmtExpression(expression) = statement else {
        return false;
    };
    matches!(&expression.expr, Some(Node::ExprAssign(assign))
        if matches!(&assign.var, Some(Node::ExprPropertyFetch(_) | Node::ExprStaticPropertyFetch(_)))
            && assign.expr.as_ref().is_some_and(is_plain_value))
}

fn is_plain_value(value: &Node<'_>) -> bool {
    match value {
        Node::ExprVariable(_)
        | Node::ScalarString(_)
        | Node::ScalarLnumber(_)
        | Node::ScalarDnumber(_)
        | Node::ExprConstFetch(_) => true,
        Node::ExprArray(array) => array.items.iter().flatten().all(|item| match item {
            Node::ExprArrayItem(item) => item.key.iter().chain(&item.val).all(is_plain_value),
            _ => false,
        }),
        Node::ExprNew(new) => {
            new.class
                .as_ref()
                .and_then(resolved_name)
                .is_some_and(nativeclass::exists)
                && new
                    .args
                    .iter()
                    .flatten()
                    .all(|argument| matches!(argument, Node::Argument(argument) if argument.expr.as_ref().is_some_and(is_plain_value)))
        }
        _ => false,
    }
}

fn branch_statements<'t, 'a>(statement: Option<&'t Node<'a>>) -> &'t [Node<'a>] {
    match statement {
        Some(Node::StmtStmtList(list)) => list.stmts.as_deref().unwrap_or_default(),
        Some(statement) => std::slice::from_ref(statement),
        None => &[],
    }
}

/// Whether a subtree has no way to the object under construction: no `$this`,
/// no `self::`/`static::`/`parent::` call, no dynamic call, no backtrace and no
/// early return.
fn cannot_reach_object(node: Option<&Node<'_>>) -> bool {
    node.is_none_or(|node| !reaches_object(node, false))
}

/// Walks a subtree; inside a closure a `return` is the closure's own, yet the
/// closure is bound to `$this`, so the other checks still apply.
fn reaches_object(node: &Node<'_>, inside_closure: bool) -> bool {
    let mut reaches = false;
    inspect(node, &mut |child| {
        if reaches {
            return false;
        }
        match child {
            Node::ExprVariable(variable) => {
                if !matches!(variable.name, Some(Node::Identifier(_))) || variable_name(Some(child)) == Some("this") {
                    reaches = true;
                }
            }
            Node::StmtReturn(_) | Node::StmtGoto(_) => {
                if !inside_closure {
                    reaches = true;
                }
            }
            Node::ExprStaticCall(call) => {
                if is_relative_class(call.class.as_ref()) {
                    reaches = true;
                }
            }
            Node::ExprFunctionCall(call) => {
                // an immediately called closure is walked as part of the subtree
                if !is_closure_literal(call.function.as_ref()) {
                    match single_name_part(call.function.as_ref()) {
                        Some(part) if !text(part.value).eq_ignore_ascii_case("debug_backtrace") => {}
                        _ => reaches = true,
                    }
                }
            }
            Node::ExprClosure(closure) => {
                if closure
                    .stmts
                    .iter()
                    .flatten()
                    .any(|statement| reaches_object(statement, true))
                {
                    reaches = true;
                }
                return false;
            }
            _ => {}
        }
        !reaches
    });
    reaches
}

fn is_closure_literal(function: Option<&Node<'_>>) -> bool {
    let mut function = function;
    while let Some(Node::ExprBrackets(brackets)) = function {
        function = brackets.expr.as_ref();
    }
    matches!(function, Some(Node::ExprClosure(_) | Node::ExprArrowFunction(_)))
}

fn is_relative_class(class: Option<&Node<'_>>) -> bool {
    let Some(Node::Name(name)) = class else {
        // a variable class or a dynamic expression may name the class itself
        return !matches!(class, Some(Node::NameFullyQualified(_)));
    };
    matches!(
        last_name_part(class).to_lowercase().as_str(),
        "self" | "static" | "parent"
    ) && name.parts.as_ref().is_some_and(|parts| parts.len() == 1)
}

/// The properties the constructor assigns in a plain top-level
/// `$this->name = expr;` before anything could read them; the walk stops at
/// the first statement that could reach the object.
pub fn assigned_first(class: &StmtClass<'_>) -> HashSet<String> {
    let Some(constructor) = constructor(class) else {
        return HashSet::new();
    };
    let Some(Node::StmtStmtList(body)) = &constructor.stmt else {
        return HashSet::new();
    };
    let walker = AssignWalker {
        declared: declared_properties(class),
        follow_branches: false,
    };
    walker.walk(body.stmts.as_deref().unwrap_or_default()).0
}
