//! Narrows a test property typed `MockObject|Foo` or `MockObject&Foo` to plain
//! `MockObject`, the type createMock() hands back.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Node, StmtClass, StmtPropertyList};
use php_parser::visitor::classresolver::Registry;
use php_parser::visitor::nsresolver::resolved_name;
use php_parser::visitor::walk::for_each_child;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classscope::has_final_modifier;
use rustor_base::rule::internal::localcallee::is_this;
use rustor_base::rule::internal::nodeutil::{identifier_name, move_leading_trivia, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::phpunit::{MOCK_OBJECT_CLASS, extends_test_case};

const TEST_CASE_CLASS: &str = "PHPUnit\\Framework\\TestCase";

/// The TestCase methods whose result is a MockObject.
const MOCK_FACTORIES: [&str; 3] = ["createmock", "createpartialmock", "createconfiguredmock"];

/// Narrows two-member mock property types to MockObject. An intersection,
/// which only widens the type, is narrowed on a private property or one of a
/// final class no parent declares. A union narrows the type, so it is changed
/// only on a private property assigned nothing but createMock() results.
pub struct SingleMockPropertyType;

impl Rule for SingleMockPropertyType {
    fn name(&self) -> &'static str {
        "single-mock-property-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let narrowed = narrowed_properties(root);
        if narrowed.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            let Node::StmtPropertyList(property_list) = node else {
                return true;
            };
            let key = &**property_list as *const StmtPropertyList<'a> as usize;
            if let Some(&mock_index) = narrowed.get(&key)
                && let Some(mut type_node) = property_list.r#type.take()
            {
                let members = match &mut type_node {
                    Node::Union(union) => union.types.as_mut(),
                    Node::Intersection(intersection) => intersection.types.as_mut(),
                    _ => None,
                };
                match members.filter(|members| mock_index < members.len()) {
                    Some(members) => {
                        let mut mock = members.remove(mock_index);
                        move_leading_trivia(arena, &type_node, &mut mock);
                        property_list.r#type = Some(mock);
                    }
                    None => property_list.r#type = Some(type_node),
                }
            }
            true
        });
        true
    }
}

/// The property lists to narrow, by address, with the index of their
/// MockObject member.
fn narrowed_properties(root: &Node<'_>) -> HashMap<usize, usize> {
    let mut registry = Registry::new();
    registry.collect_with_resolved_names(root);
    let mut narrowed = HashMap::new();
    inspect(root, &mut |node| {
        let Node::StmtClass(class) = node else {
            return true;
        };
        if !extends_test_case(class) {
            return true;
        }
        for statement in class.stmts.iter().flatten() {
            let Node::StmtPropertyList(property_list) = statement else {
                continue;
            };
            if property_list.hooks.is_some() {
                continue;
            }
            let (members, is_union) = match &property_list.r#type {
                Some(Node::Union(union)) => (union.types.as_deref().unwrap_or_default(), true),
                Some(Node::Intersection(intersection)) => (intersection.types.as_deref().unwrap_or_default(), false),
                _ => continue,
            };
            if members.len() != 2 {
                continue;
            }
            let Some(mock_index) = members
                .iter()
                .rposition(|member| resolved_name(member).is_some_and(|name| is_class(name, MOCK_OBJECT_CLASS)))
            else {
                continue;
            };
            let private = has_modifier(property_list.modifiers.as_deref().unwrap_or_default(), "private");
            if is_union && (!private || !only_mocks_assigned(class, property_list)) {
                continue;
            }
            if !is_union && !private && !owns_property(class, property_list, &registry) {
                continue;
            }
            narrowed.insert(&**property_list as *const StmtPropertyList<'_> as usize, mock_index);
        }
        true
    });
    narrowed
}

fn is_class(resolved: &str, class: &str) -> bool {
    resolved.strip_prefix('\\').unwrap_or(resolved) == class
}

/// Whether no subclass can redeclare the property, as the class is final, and
/// no parent declares it.
fn owns_property(class: &StmtClass<'_>, property_list: &StmtPropertyList<'_>, registry: &Registry<'_, '_>) -> bool {
    if !has_final_modifier(class) {
        return false;
    }
    let Some(extends) = &class.extends else {
        return false;
    };
    let parent_fqn = resolved_name(extends).unwrap_or_default();
    if is_class(parent_fqn, TEST_CASE_CLASS) {
        return true;
    }
    for property in property_list.props.iter().flatten() {
        let Some(name) = property_name(property) else {
            return false;
        };
        let (found, resolvable) = registry.inherits_visible_property(parent_fqn, name);
        if found || !resolvable {
            return false;
        }
    }
    true
}

/// Whether the listed properties have no default and are only written with
/// createMock() results: every fetch of them is such an assignment target, the
/// object of a call, an argument passed by value or a value assigned or
/// returned. Any other use, or a computed property name on $this, keeps the type.
fn only_mocks_assigned(class: &StmtClass<'_>, property_list: &StmtPropertyList<'_>) -> bool {
    let mut names = HashSet::new();
    for property in property_list.props.iter().flatten() {
        let Node::StmtProperty(typed) = property else {
            return false;
        };
        if typed.expr.is_some() {
            return false;
        }
        let Some(name) = property_name(property) else {
            return false;
        };
        names.insert(name);
    }

    let mut safe = true;
    for statement in class.stmts.iter().flatten() {
        check_fetches(statement, &names, &mut safe);
    }
    safe
}

/// Clears safe when a `$this` fetch under parent is computed or a disallowed
/// use of one of the names.
fn check_fetches(parent: &Node<'_>, names: &HashSet<&str>, safe: &mut bool) {
    for_each_child(parent, &mut |child| {
        if let Node::ExprPropertyFetch(fetch) = child
            && is_this(fetch.var.as_ref())
        {
            match identifier_name(fetch.prop.as_ref()) {
                None => *safe = false,
                Some(name) if names.contains(name) && !is_allowed_use(child, parent) => *safe = false,
                Some(_) => {}
            }
        }
        check_fetches(child, names, safe);
    });
}

fn is_allowed_use<'a>(fetch: &Node<'a>, parent: &Node<'a>) -> bool {
    let is_fetch = |node: &Option<Node<'a>>| node.as_ref().is_some_and(|node| std::ptr::eq(node, fetch));
    match parent {
        Node::ExprAssign(assign) => is_fetch(&assign.expr) || assign.expr.as_ref().is_some_and(is_mock_creation),
        Node::ExprMethodCall(call) => is_fetch(&call.var),
        Node::ExprNullsafeMethodCall(call) => is_fetch(&call.var),
        Node::Argument(argument) => argument.ampersand_tkn.is_none() && argument.variadic_tkn.is_none(),
        Node::StmtReturn(_) => true,
        _ => false,
    }
}

/// Whether an expression is `$this->createMock(...)` or a static call to one
/// of the mock factories.
fn is_mock_creation(expression: &Node<'_>) -> bool {
    let name = match expression {
        Node::ExprMethodCall(call) if is_this(call.var.as_ref()) => call.method.as_ref(),
        Node::ExprStaticCall(call) => call.call.as_ref(),
        _ => return false,
    };
    identifier_name(name).is_some_and(|method| MOCK_FACTORIES.contains(&method.to_lowercase().as_str()))
}

fn property_name<'a>(node: &Node<'a>) -> Option<&'a str> {
    let Node::StmtProperty(property) = node else {
        return None;
    };
    let Some(Node::ExprVariable(variable)) = &property.var else {
        return None;
    };
    let name = identifier_name(variable.name.as_ref())?;
    Some(name.strip_prefix('$').unwrap_or(name))
}

fn has_modifier(modifiers: &[Node<'_>], name: &str) -> bool {
    modifiers.iter().any(|modifier| {
        matches!(modifier, Node::Identifier(identifier) if text(identifier.value).eq_ignore_ascii_case(name))
    })
}

#[cfg(test)]
mod tests {
    use super::SingleMockPropertyType;
    use rustor_base::testing::assert_rule;

    const HEADER: &str = "<?php use PHPUnit\\Framework\\MockObject\\MockObject;\nuse PHPUnit\\Framework\\TestCase;\n\n";

    fn check(source: &str, expected: &str) {
        assert_rule(
            &SingleMockPropertyType,
            &format!("{HEADER}{source}"),
            &format!("{HEADER}{expected}"),
        );
    }

    #[test]
    fn narrows_a_union_with_mock_object() {
        check(
            "final class UnionTypeMock extends TestCase\n{\n    private MockObject|AnyBook $anyBook;\n}",
            "final class UnionTypeMock extends TestCase\n{\n    private MockObject $anyBook;\n}",
        );
    }

    #[test]
    fn narrows_an_intersection_with_mock_object_in_second_place() {
        check(
            "final class IntersectionMock extends TestCase\n{\n    protected AnyBook&MockObject $anyBook;\n}",
            "final class IntersectionMock extends TestCase\n{\n    protected MockObject $anyBook;\n}",
        );
    }

    #[test]
    fn narrows_a_union_assigned_only_mocks() {
        check(
            "final class AssignedMock extends TestCase\n{\n    private MockObject|AnyBook $anyBook;\n\n    protected function setUp(): void\n    {\n        $this->anyBook = $this->createMock(AnyBook::class);\n        $this->anyBook->method('x');\n    }\n}",
            "final class AssignedMock extends TestCase\n{\n    private MockObject $anyBook;\n\n    protected function setUp(): void\n    {\n        $this->anyBook = $this->createMock(AnyBook::class);\n        $this->anyBook->method('x');\n    }\n}",
        );
    }

    #[test]
    fn skips_a_union_assigned_a_real_object() {
        let source = "final class RealObject extends TestCase\n{\n    private MockObject|AnyBook $anyBook;\n\n    protected function setUp(): void\n    {\n        $this->anyBook = new AnyBook();\n    }\n}";
        check(source, source);
    }

    #[test]
    fn skips_a_protected_union() {
        let source = "final class ProtectedUnion extends TestCase\n{\n    protected MockObject|AnyBook $anyBook;\n}";
        check(source, source);
    }

    #[test]
    fn skips_a_sole_and_a_native_type() {
        let source = "final class SkipSoleType extends TestCase\n{\n    private MockObject $mock;\n    private AnyBook $anyBook;\n}";
        check(source, source);
    }
}
