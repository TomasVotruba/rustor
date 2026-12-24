//! Removes a mock property that setUp() creates and that nothing but its own
//! configuring calls ever touches: the property, its createMock() assignment
//! and those calls all go.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{
    ExprAssign, ExprMethodCall, ExprPropertyFetch, Node, StmtClass, StmtClassMethod, StmtPropertyList,
};
use php_parser::visitor::classresolver::Registry;
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use rustor_base::classresolver::Registry as ProjectRegistry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::localcallee::is_this;
use rustor_base::rule::internal::nodeutil::{has_modifier_in, identifier_name, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, remove_statements};
use rustor_base::rule::internal::phpunit::{TestClasses, droppable_mock_arguments};

const TEST_CASE_CLASS: &str = "PHPUnit\\Framework\\TestCase";

/// Removes mock properties nothing uses.
#[derive(Default)]
pub struct RemoveNeverUsedMockProperty {
    class_registry: Option<Arc<ProjectRegistry>>,
}

impl RemoveNeverUsedMockProperty {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<ProjectRegistry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for RemoveNeverUsedMockProperty {
    fn name(&self) -> &'static str {
        "remove-never-used-mock-property"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["createmock"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let candidates = candidate_properties(root, &test_classes);
        if candidates.is_empty() {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            let Some(property_names) = candidates.get(&(&**class as *const StmtClass<'a> as usize)) else {
                return true;
            };
            for property_name in property_names {
                let Some(removal) = removal(class, property_name) else {
                    continue;
                };
                let Some(statements) = class.stmts.as_mut() else {
                    continue;
                };
                changed = true;
                let mut index = 0;
                remove_statements(context.arena, statements, &mut |_| {
                    index += 1;
                    index - 1 == removal.property_index
                });
                for (class_index, statement) in statements.iter_mut().enumerate() {
                    let Node::StmtClassMethod(method) = statement else {
                        continue;
                    };
                    let Some(Node::StmtStmtList(body)) = &mut method.stmt else {
                        continue;
                    };
                    let Some(body_statements) = body.stmts.as_mut() else {
                        continue;
                    };
                    let mut index = 0;
                    remove_statements(context.arena, body_statements, &mut |_| {
                        index += 1;
                        removal.statements.contains(&(class_index, index - 1))
                    });
                }
            }
            true
        });
        changed
    }
}

/// What dropping a property takes: its declaration index in the class body,
/// and the method statements by class body index (after the declaration is
/// gone) and body index.
struct Removal {
    property_index: usize,
    statements: HashSet<(usize, usize)>,
}

/// Per test class address, the properties setUp() creates a mock for that
/// only the class can reach.
fn candidate_properties(root: &Node<'_>, test_classes: &TestClasses) -> HashMap<usize, Vec<String>> {
    let mut registry = Registry::new();
    registry.collect_with_resolved_names(root);
    let mut candidates = HashMap::new();
    inspect(root, &mut |node| {
        let Node::StmtClass(class) = node else {
            return true;
        };
        if !test_classes.is_test_case(class) || uses_trait(class) {
            return true;
        }
        // an abstract-like test case is extended, its children may use the mock
        if identifier_name(class.name.as_ref()).is_none_or(|name| name.ends_with("TestCase")) {
            return true;
        }
        let Some(set_up) = find_method(class, "setUp") else {
            return true;
        };
        let names: Vec<String> = mock_property_names(set_up)
            .into_iter()
            .filter(|name| {
                find_property_list(class, name).is_some_and(|(_, list)| owns_property(class, list, name, &registry))
            })
            .map(str::to_string)
            .collect();
        if !names.is_empty() {
            candidates.insert(&**class as *const StmtClass<'_> as usize, names);
        }
        true
    });
    candidates
}

/// The property declaration and statements to drop with the property, none
/// when it is gone or something else touches it.
fn removal(class: &StmtClass<'_>, property_name: &str) -> Option<Removal> {
    let (property_index, _) = find_property_list(class, property_name)?;
    let statements = removable_statements(class, property_name)?;
    let statements = statements
        .into_iter()
        .map(|(class_index, body_index)| {
            let shifted = if class_index > property_index {
                class_index - 1
            } else {
                class_index
            };
            (shifted, body_index)
        })
        .collect();
    Some(Removal {
        property_index,
        statements,
    })
}

/// The properties a top-level `$this->name = $this->createMock()` statement of
/// setUp() assigns.
fn mock_property_names<'t>(set_up: &StmtClassMethod<'t>) -> Vec<&'t str> {
    let Some(Node::StmtStmtList(body)) = &set_up.stmt else {
        return Vec::new();
    };
    body.stmts
        .iter()
        .flatten()
        .filter_map(assignment)
        .filter(|assign| assign.expr.as_ref().is_some_and(is_create_mock))
        .filter_map(|assign| assign.var.as_ref().and_then(this_property_name))
        .collect()
}

/// The top-level method statements to drop with the property, by class body
/// and method body index: its createMock() assignment in setUp() and every
/// call chain on it. None unless those statements hold every fetch of the
/// property, each of their arguments can go too, and no fetch on $this has a
/// computed name.
fn removable_statements(class: &StmtClass<'_>, property_name: &str) -> Option<HashSet<(usize, usize)>> {
    let mut removable = HashSet::new();
    let mut covered = HashSet::new();
    for (class_index, statement) in class.stmts.iter().flatten().enumerate() {
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        let Some(Node::StmtStmtList(body)) = &method.stmt else {
            continue;
        };
        let is_set_up = identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("setUp"));
        for (body_index, method_statement) in body.stmts.iter().flatten().enumerate() {
            if let Some(assign) = assignment(method_statement)
                && assign.expr.as_ref().is_some_and(is_create_mock)
                && let Some(Node::ExprPropertyFetch(fetch)) = &assign.var
                && assign.var.as_ref().and_then(this_property_name) == Some(property_name)
                && is_set_up
            {
                removable.insert((class_index, body_index));
                covered.insert(&**fetch as *const ExprPropertyFetch<'_> as usize);
                continue;
            }
            if let Some(fetch) = chain_on_property(method_statement, property_name) {
                removable.insert((class_index, body_index));
                covered.insert(fetch as *const ExprPropertyFetch<'_> as usize);
            }
        }
    }

    let mut safe = true;
    for statement in class.stmts.iter().flatten() {
        inspect(statement, &mut |node| {
            let Node::ExprPropertyFetch(fetch) = node else {
                return safe;
            };
            if !is_this(fetch.var.as_ref()) {
                return safe;
            }
            let key = &**fetch as *const ExprPropertyFetch<'_> as usize;
            match identifier_name(fetch.prop.as_ref()) {
                Some(name) if name != property_name || covered.contains(&key) => {}
                _ => safe = false,
            }
            safe
        });
    }
    safe.then_some(removable)
}

/// The `$this->name` fetch a statement makes a method call chain on, when the
/// chain's arguments only configure the mock.
fn chain_on_property<'t, 'a>(statement: &'t Node<'a>, property_name: &str) -> Option<&'t ExprPropertyFetch<'a>> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let Some(Node::ExprMethodCall(first)) = expression.expr.as_ref() else {
        return None;
    };
    let mut call: &ExprMethodCall<'a> = first;
    loop {
        if !droppable_mock_arguments(call.args.as_deref().unwrap_or_default()) {
            return None;
        }
        match call.var.as_ref() {
            Some(Node::ExprMethodCall(inner)) => call = inner,
            _ => break,
        }
    }
    let Some(Node::ExprPropertyFetch(fetch)) = call.var.as_ref() else {
        return None;
    };
    (this_property_name(call.var.as_ref()?) == Some(property_name)).then_some(&**fetch)
}

/// Whether only this class can reach the property: it is private, or no
/// class extends this one and no parent declares it.
fn owns_property(class: &StmtClass<'_>, list: &StmtPropertyList<'_>, property_name: &str, registry: &Registry) -> bool {
    if has_modifier_in(list.modifiers.as_deref(), "private") {
        return true;
    }
    let Some(class_fqn) = attributes_resolved_name(&class.attributes) else {
        return false;
    };
    if !registry.is_unique(class_fqn) || registry.extended_class_names().contains(class_fqn) {
        return false;
    }
    let parent_fqn = class.extends.as_ref().and_then(resolved_name).unwrap_or_default();
    if parent_fqn == TEST_CASE_CLASS {
        return true;
    }
    let (found, resolvable) = registry.inherits_visible_property(parent_fqn, property_name);
    !found && resolvable
}

/// The index and declaration of the single, hookless, non-static property.
fn find_property_list<'t, 'a>(
    class: &'t StmtClass<'a>,
    property_name: &str,
) -> Option<(usize, &'t StmtPropertyList<'a>)> {
    class.stmts.iter().flatten().enumerate().find_map(|(index, statement)| {
        let Node::StmtPropertyList(list) = statement else {
            return None;
        };
        let props = list.props.as_deref().unwrap_or_default();
        if list.hooks.is_some() || props.len() != 1 || has_modifier_in(list.modifiers.as_deref(), "static") {
            return None;
        }
        let Node::StmtProperty(property) = &props[0] else {
            return None;
        };
        let Some(Node::ExprVariable(variable)) = &property.var else {
            return None;
        };
        let name = identifier_name(variable.name.as_ref())?;
        (name.strip_prefix('$') == Some(property_name)).then_some((index, &**list))
    })
}

fn find_method<'t, 'a>(class: &'t StmtClass<'a>, name: &str) -> Option<&'t StmtClassMethod<'a>> {
    class.stmts.iter().flatten().find_map(|statement| match statement {
        Node::StmtClassMethod(method)
            if identifier_name(method.name.as_ref())
                .unwrap_or_default()
                .eq_ignore_ascii_case(name) =>
        {
            Some(&**method)
        }
        _ => None,
    })
}

fn assignment<'t, 'a>(statement: &'t Node<'a>) -> Option<&'t ExprAssign<'a>> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    match expression.expr.as_ref() {
        Some(Node::ExprAssign(assign)) => Some(assign),
        _ => None,
    }
}

/// Whether an expression is `$this->createMock(...)` or `self::createMock(...)`,
/// with arguments that can be dropped.
fn is_create_mock(expression: &Node<'_>) -> bool {
    let (name, arguments) = match expression {
        Node::ExprMethodCall(call) if is_this(call.var.as_ref()) => (call.method.as_ref(), call.args.as_deref()),
        Node::ExprStaticCall(call) if call.class.as_ref().is_some_and(is_self_or_static) => {
            (call.call.as_ref(), call.args.as_deref())
        }
        _ => return false,
    };
    identifier_name(name) == Some("createMock") && droppable_mock_arguments(arguments.unwrap_or_default())
}

fn is_self_or_static(class: &Node<'_>) -> bool {
    match class {
        Node::Identifier(identifier) => text(identifier.value).eq_ignore_ascii_case("static"),
        Node::Name(name) => match name.parts.as_deref().unwrap_or_default() {
            [Node::NamePart(part)] => text(part.value).eq_ignore_ascii_case("self"),
            _ => false,
        },
        _ => false,
    }
}

fn this_property_name<'a>(node: &Node<'a>) -> Option<&'a str> {
    let Node::ExprPropertyFetch(fetch) = node else {
        return None;
    };
    if !is_this(fetch.var.as_ref()) {
        return None;
    }
    identifier_name(fetch.prop.as_ref())
}

fn uses_trait(class: &StmtClass<'_>) -> bool {
    class
        .stmts
        .iter()
        .flatten()
        .any(|statement| matches!(statement, Node::StmtTraitUse(_)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    const HEADER: &str = "<?php use PHPUnit\\Framework\\MockObject\\MockObject;\nuse PHPUnit\\Framework\\TestCase;\n\n";

    const UNUSED_MOCK: &str = "    private MockObject $mockProperty;\n\n    protected function setUp(): void\n    {\n        $this->mockProperty = $this->createMock(\\stdClass::class);\n        $this->mockProperty->expects($this->once())\n            ->method('someMethod')\n            ->willReturn('someValue');\n";

    fn assert_unchanged(source: &str) {
        assert_rule(&RemoveNeverUsedMockProperty::default(), source, source);
    }

    #[test]
    fn removes_a_mock_property_nothing_uses() {
        assert_rule(
            &RemoveNeverUsedMockProperty::default(),
            &format!("{HEADER}final class SomeTest extends TestCase\n{{\n{UNUSED_MOCK}    }}\n}}"),
            &format!(
                "{HEADER}final class SomeTest extends TestCase\n{{\n    protected function setUp(): void\n    {{\n    }}\n}}"
            ),
        );
    }

    #[test]
    fn keeps_a_mock_assigned_elsewhere() {
        assert_unchanged(&format!(
            "{HEADER}final class SomeTest extends TestCase\n{{\n{UNUSED_MOCK}\n        $anotherObject = new \\stdClass();\n        $anotherObject->nested = $this->mockProperty;\n    }}\n}}"
        ));
    }

    #[test]
    fn keeps_a_mock_passed_to_a_test() {
        assert_unchanged(&format!(
            "{HEADER}final class SomeTest extends TestCase\n{{\n{UNUSED_MOCK}    }}\n\n    public function test()\n    {{\n        $someMock = new \\stdClass($this->mockProperty);\n    }}\n}}"
        ));
    }

    #[test]
    fn keeps_a_mock_whose_call_result_is_used() {
        assert_unchanged(&format!(
            "{HEADER}final class SomeTest extends TestCase\n{{\n{UNUSED_MOCK}    }}\n\n    public function test()\n    {{\n        $value = $this->mockProperty->someMethod();\n    }}\n}}"
        ));
    }

    #[test]
    fn keeps_a_mock_in_a_class_using_a_trait() {
        assert_unchanged(&format!(
            "{HEADER}final class SomeTest extends TestCase\n{{\n    use UsesMockPropertyTrait;\n\n{UNUSED_MOCK}    }}\n}}"
        ));
    }

    #[test]
    fn keeps_a_mock_of_a_test_case_suffixed_class() {
        assert_unchanged(&format!(
            "{HEADER}abstract class SomeAbstractTestCase extends TestCase\n{{\n{UNUSED_MOCK}    }}\n}}"
        ));
    }
}
