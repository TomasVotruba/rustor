//! The shared steps of the rules moving container lookups to constructor injection.

use php_parser::ast::{Arena, Node, StmtClass};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::attributes_resolved_name;

use super::argumentvalue::class_constant_class;
use super::constructorinjection::{
    Dependency, Injection, container_gets, replace_container_gets, service_property_name,
};
use crate::rule::internal::nodewalk::inspect_mut;
use crate::rule::internal::objecttype;

/// Maps a `$this->get(SomeType::class)` argument to the service it fetches.
pub fn class_type_dependency(argument: &Node<'_>) -> Option<Dependency> {
    let Node::ExprClassConstFetch(fetch) = argument else {
        return None;
    };
    let class_name = class_constant_class(fetch)?;
    let property_name = service_property_name(&class_name);
    if property_name.is_empty() {
        return None;
    }
    Some(Dependency {
        property_name,
        class_name,
    })
}

/// Moves the container lookups of class matched by dependency into constructor injection. None, with the class
/// untouched, when there are none or the injection cannot be done safely.
pub fn inject_container_gets<'a>(
    arena: &'a Arena,
    class: &mut StmtClass<'a>,
    dependency: &dyn Fn(&Node<'_>) -> Option<Dependency>,
    php_version: Option<Version>,
) -> Option<Injection> {
    let (dependencies, lookups) = container_gets(class, dependency)?;
    let injection = Injection::plan(class, dependencies, php_version)?;
    if !injection.apply(arena, class) {
        return None;
    }
    replace_container_gets(arena, class, &lookups);
    Some(injection)
}

/// Calls visit for every named class under root, with its fully qualified name.
pub fn each_class<'t, 'a>(root: &'t Node<'a>, visit: &mut dyn FnMut(&'t StmtClass<'a>, &str)) {
    objecttype::walk(root, &mut |node, scope| {
        if let Node::StmtClass(class) = node
            && class.name.is_some()
        {
            visit(class, &scope.class_name);
        }
    });
}

/// Like [`each_class`], with classes the visit may change.
pub fn each_class_mut<'a>(root: &mut Node<'a>, visit: &mut dyn FnMut(&mut StmtClass<'a>, &str)) {
    inspect_mut(root, &mut |node| {
        if let Node::StmtClass(class) = node
            && class.name.is_some()
        {
            let resolved = attributes_resolved_name(&class.attributes).unwrap_or_default();
            let class_name = resolved.strip_prefix('\\').unwrap_or(resolved).to_string();
            visit(class, &class_name);
        }
        true
    });
}
