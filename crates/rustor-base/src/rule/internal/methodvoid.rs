//! Body analysis for the rules adding `void` to a method that never returns a
//! value. The rules gate on visibility; skipping typed, bodyless, abstract,
//! non-void `@return`-documented, generator and framework-contract methods lives here.
//!
//! A method throwing on every path is left to the never rules, but a public or
//! protected method no subclass can override takes `void` first, as Rector does.

use std::collections::HashSet;

use php_parser::ast::{Arena, Node, StmtClass, StmtClassMethod};

use super::classscope::has_final_modifier;
use super::methodnever::{body_statements, extends_short_name, never_returns, yields_in_own_scope};
use super::methodreturn::{add_type, collect_returns};
use super::nodeutil::{has_modifier, has_non_void_return_docblock, identifier_name, is_return_type_forbidden};
use super::nodewalk::{inspect, inspect_mut, token_comments};
use crate::classresolver::{Override, Registry};

/// Framework base classes by short name, with the methods whose non-void
/// return type they fix: Symfony's `Command::execute(): int`.
const FRAMEWORK_CONTRACTS: &[(&str, &[&str])] = &[("Command", &["execute"])];

/// Adds `void` to every method accept recognises that never returns a value.
/// accept decides on visibility; the remaining gating is handled here.
pub fn type_methods<'a>(arena: &'a Arena, root: &mut Node<'a>, accept: &dyn Fn(&StmtClassMethod<'a>) -> bool) {
    let contract_methods = contract_methods(root);
    let sealed_methods = sealed_methods(root);
    inspect_mut(root, &mut |node| {
        if let Node::StmtClassMethod(method) = node {
            let address = std::ptr::from_ref(&**method);
            if is_typeable(method, accept)
                && !contract_methods.contains(&address)
                && !throws_unless_sealed(method, &sealed_methods)
            {
                add_type(arena, method, "void");
            }
        }
        true
    });
}

fn is_typeable<'a>(method: &StmtClassMethod<'a>, accept: &dyn Fn(&StmtClassMethod<'a>) -> bool) -> bool {
    let Some(body) = &method.stmt else {
        return false;
    };
    if method.return_type.is_some() || matches!(body, Node::StmtNop(_)) {
        return false;
    }
    if !accept(method) || has_modifier(method, "abstract") {
        return false;
    }
    !has_non_void_return_docblock(method)
        && !is_return_type_forbidden(method)
        && !returns_value_or_yields(body_statements(body))
}

/// Whether the void rules type the method declared in the class, visibility
/// and subclasses aside: what a parent relies on when a subclass overrides it.
pub fn takes_void(class: &StmtClass<'_>, method: &StmtClassMethod<'_>) -> bool {
    if !is_typeable(method, &|_| true) || is_overridable_hook(class, method) || is_contract_method(class, method) {
        return false;
    }
    let sealed = has_final_modifier(class) || has_modifier(method, "final");
    sealed
        || method
            .stmt
            .as_ref()
            .is_none_or(|body| !never_returns(body_statements(body)))
}

/// Whether a subclass override keeps `void` on its parent legal: it declares
/// `void`, or the same rule types it, which needs a visibility accept allows.
pub fn override_keeps_void(r#override: &Override, class_registry: &Registry, accept: impl Fn(&str) -> bool) -> bool {
    if r#override.method.return_type.text.eq_ignore_ascii_case("void") {
        return true;
    }
    r#override.takes_void
        && accept(&r#override.method.visibility)
        && !unresolved_trait_may_declare(class_registry, &r#override.class_fqn, &r#override.method.name)
}

/// Whether an unscanned trait may declare the method abstract. An override of
/// a collected ancestor method follows the ancestor, so its subclass-side
/// `void` comes along with the ancestor's.
pub fn unresolved_trait_may_declare(class_registry: &Registry, class_fqn: &str, method_name: &str) -> bool {
    class_registry.uses_unresolved_trait(class_fqn)
        && !class_registry.overrides_inherited_method(class_fqn, method_name)
}

/// Whether a method throwing on every path belongs to the never rules: any
/// private method, and any other one a subclass may override.
fn throws_unless_sealed<'a>(
    method: &StmtClassMethod<'a>,
    sealed_methods: &HashSet<*const StmtClassMethod<'a>>,
) -> bool {
    let Some(body) = &method.stmt else {
        return false;
    };
    never_returns(body_statements(body))
        && (is_private(method) || !sealed_methods.contains(&std::ptr::from_ref(method)))
}

/// The class methods no subclass can override: declared `final`, or of a
/// final class.
fn sealed_methods<'a>(root: &Node<'a>) -> HashSet<*const StmtClassMethod<'a>> {
    let mut methods = HashSet::new();
    inspect(root, &mut |node| {
        if let Node::StmtClass(class) = node {
            let class_sealed = has_final_modifier(class);
            for statement in class.stmts.iter().flatten() {
                if let Node::StmtClassMethod(method) = statement
                    && (class_sealed || has_modifier(method, "final"))
                {
                    methods.insert(std::ptr::from_ref(&**method));
                }
            }
        }
        true
    });
    methods
}

/// The methods overriding a framework contract that fixes a non-void return
/// type.
fn contract_methods<'a>(root: &Node<'a>) -> HashSet<*const StmtClassMethod<'a>> {
    let mut methods = HashSet::new();
    inspect(root, &mut |node| {
        let Node::StmtClass(class) = node else {
            return true;
        };
        for statement in class.stmts.iter().flatten() {
            if let Node::StmtClassMethod(method) = statement
                && is_contract_method(class, method)
            {
                methods.insert(std::ptr::from_ref(&**method));
            }
        }
        true
    });
    methods
}

/// Whether the method overrides a framework contract fixing a non-void return
/// type.
fn is_contract_method(class: &StmtClass<'_>, method: &StmtClassMethod<'_>) -> bool {
    let Some(parent_name) = extends_short_name(class) else {
        return false;
    };
    FRAMEWORK_CONTRACTS.iter().any(|(name, contract)| {
        *name == parent_name && identifier_name(method.name.as_ref()).is_some_and(|method| contract.contains(&method))
    })
}

/// Whether a method declares `private`.
pub fn is_private(method: &StmtClassMethod<'_>) -> bool {
    has_modifier(method, "private")
}

/// Whether a method declares `protected`.
pub fn is_protected(method: &StmtClassMethod<'_>) -> bool {
    has_modifier(method, "protected")
}

/// Whether a method is public, declaring no visibility included.
pub fn is_public(method: &StmtClassMethod<'_>) -> bool {
    has_modifier(method, "public") || (!is_private(method) && !is_protected(method))
}

/// Whether a method is an empty, non-final body in a non-final class: a hook a
/// subclass, maybe outside the scan, may fill in. A PHPUnit test method is no
/// hook, and neither is a body holding a comment, as Rector reads it.
pub fn is_overridable_hook(class: &StmtClass<'_>, method: &StmtClassMethod<'_>) -> bool {
    if has_modifier(method, "final") || has_final_modifier(class) {
        return false;
    }
    let Some(Node::StmtStmtList(body)) = &method.stmt else {
        return false;
    };
    if body.stmts.as_ref().is_some_and(|stmts| !stmts.is_empty())
        || !token_comments(body.close_curly_bracket_tkn).is_empty()
    {
        return false;
    }
    !is_test_method(class, method)
}

/// Whether a method is a PHPUnit test: named test* in a class extending a
/// *TestCase.
fn is_test_method(class: &StmtClass<'_>, method: &StmtClassMethod<'_>) -> bool {
    if !extends_short_name(class).is_some_and(|name| name.ends_with("TestCase")) {
        return false;
    }
    identifier_name(method.name.as_ref()).is_some_and(|name| name.to_lowercase().starts_with("test"))
}

/// Whether the statements return a value or yield, in their own scope.
pub fn returns_value_or_yields(statements: &[Node<'_>]) -> bool {
    statements
        .iter()
        .any(|statement| collect_returns(statement).iter().any(|node| node.expr.is_some()))
        || yields_in_own_scope(statements)
}

/// Whether a closure or function body earns `void`: no value return, no
/// generator, and no throw on every path, which is `never`.
pub fn is_void_body(statements: &[Node<'_>]) -> bool {
    !returns_value_or_yields(statements) && !never_returns(statements)
}
