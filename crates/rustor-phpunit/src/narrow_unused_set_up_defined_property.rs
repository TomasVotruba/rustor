//! Turns a test property that only setUp() uses into a local variable of
//! setUp(), dropping the property.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{
    ExprArrowFunction, ExprPropertyFetch, ExprVariable, IntoNode, Node, StmtClass, StmtClassMethod, StmtPropertyList,
};
use php_parser::token::TokenId;
use php_parser::visitor::classresolver::Registry;
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use rustor_base::classresolver::Registry as ProjectRegistry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::localcallee::is_this;
use rustor_base::rule::internal::memberaccess::{self, Kind};
use rustor_base::rule::internal::nodeutil::{has_modifier_in, identifier, identifier_name, text};
use rustor_base::rule::internal::nodewalk::{
    inspect, inspect_mut, leading_token, remove_statements, replace, set_leading_trivia,
};
use rustor_base::rule::internal::phpunit::TestClasses;

const TEST_CASE_CLASS: &str = "PHPUnit\\Framework\\TestCase";

/// Functions reading or writing the local scope by name.
const VARIABLE_SCOPE_FUNCTIONS: [&str; 4] = ["compact", "extract", "get_defined_vars", "parse_str"];

/// Narrows setUp-only properties to local variables.
#[derive(Default)]
pub struct NarrowUnusedSetUpDefinedProperty {
    class_registry: Option<Arc<ProjectRegistry>>,
    member_collector: Option<Arc<memberaccess::Collector>>,
}

impl NarrowUnusedSetUpDefinedProperty {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<ProjectRegistry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }

    /// Sees the traits declared in other files.
    pub fn with_member_collector(mut self, member_collector: Arc<memberaccess::Collector>) -> Self {
        self.member_collector = Some(member_collector);
        self
    }
}

impl Rule for NarrowUnusedSetUpDefinedProperty {
    fn name(&self) -> &'static str {
        "narrow-unused-set-up-defined-property"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let file_members;
        let member_collector = match self.member_collector.as_deref() {
            Some(member_collector) => member_collector,
            None => {
                let mut collector = memberaccess::Collector::new();
                collector.collect(root);
                file_members = collector;
                &file_members
            }
        };
        let narrowed = narrowed_properties(root, &test_classes, member_collector);
        if narrowed.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            let Some(names) = narrowed.get(&class_key(class)) else {
                return true;
            };
            if let Some(statements) = class.stmts.as_mut() {
                remove_statements(
                    context.arena,
                    statements,
                    &mut |statement| matches!(statement, Node::StmtPropertyList(list) if sole_property(list).is_some_and(|name| names.contains(&name))),
                );
            }
            for statement in class.stmts.iter_mut().flatten() {
                let Node::StmtClassMethod(method) = statement else {
                    continue;
                };
                if !is_named(method, "setUp") {
                    continue;
                }
                let Some(body) = &mut method.stmt else {
                    break;
                };
                replace(body, &mut |node| {
                    let Node::ExprPropertyFetch(fetch) = &*node else {
                        return None;
                    };
                    let name = names.iter().find(|name| is_property_fetch(fetch, name))?;
                    Some(local_variable(context, node, name))
                });
                break;
            }
            true
        });
        true
    }
}

fn class_key(class: &StmtClass<'_>) -> usize {
    std::ptr::from_ref(class) as usize
}

/// The properties to narrow, by class.
fn narrowed_properties(
    root: &Node<'_>,
    test_classes: &TestClasses,
    member_collector: &memberaccess::Collector,
) -> HashMap<usize, Vec<String>> {
    let mut registry = Registry::new();
    registry.collect_with_resolved_names(root);
    let mut narrowed = HashMap::new();
    inspect(root, &mut |node| {
        let Node::StmtClass(class) = node else {
            return true;
        };
        if !test_classes.is_test_case(class) || has_computed_this_fetch(node) {
            return true;
        }
        let Some(set_up) = find_method(class, "setUp") else {
            return true;
        };
        let Some(set_up_body) = &set_up.stmt else {
            return true;
        };
        if touches_scope_by_name(set_up_body) {
            return true;
        }
        let is_final = has_modifier_in(class.modifiers.as_deref(), "final");
        let mut names = Vec::new();
        for statement in class.stmts.iter().flatten() {
            let Node::StmtPropertyList(property_list) = statement else {
                continue;
            };
            let Some(name) = sole_property(property_list) else {
                continue;
            };
            let modifiers = property_list.modifiers.as_deref();
            if has_modifier_in(modifiers, "static") || property_list.hooks.is_some() {
                continue;
            }
            if !has_modifier_in(modifiers, "private") && (!is_final || !parent_leaves_property(class, &name, &registry))
            {
                continue;
            }
            if used_outside(class, set_up, &name)
                || !safe_in_set_up(set_up_body, &name)
                || declares_variable(set_up, &name)
                || used_by_trait(class, &name, member_collector)
            {
                continue;
            }
            names.push(name);
        }
        if !names.is_empty() {
            narrowed.insert(class_key(class), names);
        }
        true
    });
    narrowed
}

/// The name of a property list declaring exactly one property without a
/// default value.
fn sole_property(property_list: &StmtPropertyList<'_>) -> Option<String> {
    let [Node::StmtProperty(property)] = property_list.props.as_deref()? else {
        return None;
    };
    if property.expr.is_some() {
        return None;
    }
    let Some(Node::ExprVariable(variable)) = &property.var else {
        return None;
    };
    let name = identifier_name(variable.name.as_ref())?;
    Some(name.strip_prefix('$').unwrap_or(name).to_string())
}

/// Whether no parent declares the property, so the property of a final class is
/// reachable from its own methods only.
fn parent_leaves_property(class: &StmtClass<'_>, name: &str, registry: &Registry<'_, '_>) -> bool {
    let parent = class.extends.as_ref().and_then(resolved_name).unwrap_or_default();
    if parent == TEST_CASE_CLASS {
        return true;
    }
    let (found, resolvable) = registry.inherits_visible_property(parent, name);
    !found && resolvable
}

/// Whether a method other than setUp() fetches the property.
fn used_outside<'a>(class: &StmtClass<'a>, set_up: &StmtClassMethod<'a>, name: &str) -> bool {
    class.stmts.iter().flatten().any(|statement| {
        matches!(statement, Node::StmtClassMethod(method) if !std::ptr::eq(&**method, set_up) && fetches_property(statement, name))
    })
}

/// Whether a trait of the class, directly or nested, may declare or fetch the property: one that cannot be read counts.
fn used_by_trait(class: &StmtClass<'_>, name: &str, member_collector: &memberaccess::Collector) -> bool {
    if !uses_trait(class) {
        return false;
    }
    let Some(class_fqn) = attributes_resolved_name(&class.attributes) else {
        return true;
    };
    let (touched, resolvable) = member_collector.trait_touches(class_fqn, Kind::Property, name);
    touched || !resolvable
}

/// Whether every fetch in setUp() reads the same value a local variable would:
/// none sits in a closure, which does not capture without a `use`, nor in a
/// nested class, where `$this` is another object, and an arrow function reading
/// it comes after the property is assigned, as it captures by value.
fn safe_in_set_up(body: &Node<'_>, name: &str) -> bool {
    let mut safe = true;
    inspect(body, &mut |node| {
        if !safe {
            return false;
        }
        match node {
            Node::ExprClosure(_) | Node::StmtClass(_) | Node::StmtFunction(_) => {
                if fetches_property(node, name) {
                    safe = false;
                }
                false
            }
            Node::ExprArrowFunction(arrow_function) => {
                if fetches_property(node, name) && !assigned_before(body, name, arrow_function) {
                    safe = false;
                }
                true
            }
            _ => true,
        }
    });
    safe
}

/// Whether setUp() assigns the property in an assignment that ends before the
/// arrow function starts.
fn assigned_before(body: &Node<'_>, name: &str, arrow_function: &ExprArrowFunction<'_>) -> bool {
    let Some(arrow_position) = arrow_function.position else {
        return false;
    };
    let mut found = false;
    inspect(body, &mut |node| {
        if let Node::ExprAssign(assign) = node
            && assign
                .position
                .is_some_and(|position| position.end_pos <= arrow_position.start_pos)
            && let Some(Node::ExprPropertyFetch(fetch)) = &assign.var
            && is_property_fetch(fetch, name)
        {
            found = true;
        }
        !found
    });
    found
}

/// Whether setUp() already has a variable or parameter of the property's
/// name, which the narrowed property would clash with.
fn declares_variable(set_up: &StmtClassMethod<'_>, name: &str) -> bool {
    if set_up.params.as_ref().is_some_and(|params| !params.is_empty()) {
        return true;
    }
    let Some(body) = &set_up.stmt else {
        return false;
    };
    let variable = format!("${name}");
    let mut found = false;
    inspect(body, &mut |node| {
        if let Node::ExprVariable(typed) = node
            && identifier_name(typed.name.as_ref()) == Some(variable.as_str())
        {
            found = true;
        }
        !found
    });
    found
}

/// Whether a body reaches local variables by a name only known at runtime: a
/// variable variable or a compact()-like call.
fn touches_scope_by_name(body: &Node<'_>) -> bool {
    let mut found = false;
    inspect(body, &mut |node| {
        match node {
            Node::ExprVariable(variable) if !matches!(variable.name, Some(Node::Identifier(_))) => found = true,
            Node::ExprFunctionCall(call) => {
                if let Some(Node::Name(name)) = &call.function
                    && let [Node::NamePart(part)] = name.parts.as_deref().unwrap_or_default()
                {
                    let function = text(part.value).to_lowercase();
                    found = VARIABLE_SCOPE_FUNCTIONS.contains(&function.as_str());
                }
            }
            _ => {}
        }
        !found
    });
    found
}

fn has_computed_this_fetch(class: &Node<'_>) -> bool {
    let mut found = false;
    inspect(class, &mut |node| {
        if let Node::ExprPropertyFetch(fetch) = node
            && is_this(fetch.var.as_ref())
            && !matches!(fetch.prop, Some(Node::Identifier(_)))
        {
            found = true;
        }
        !found
    });
    found
}

fn fetches_property(node: &Node<'_>, name: &str) -> bool {
    let mut found = false;
    inspect(node, &mut |child| {
        if let Node::ExprPropertyFetch(fetch) = child
            && is_property_fetch(fetch, name)
        {
            found = true;
        }
        !found
    });
    found
}

fn is_property_fetch(fetch: &ExprPropertyFetch<'_>, name: &str) -> bool {
    is_this(fetch.var.as_ref()) && identifier_name(fetch.prop.as_ref()) == Some(name)
}

/// Builds `$name` for `$this->name`, keeping the fetch's leading trivia.
fn local_variable<'a>(context: &FileContext<'a>, fetch: &Node<'a>, name: &str) -> Node<'a> {
    let arena = context.arena;
    let mut variable = ExprVariable {
        name: Some(identifier(arena, TokenId::T_VARIABLE, &format!("${name}"))),
        ..Default::default()
    }
    .node(arena);
    if let Some(leading) = leading_token(fetch) {
        set_leading_trivia(arena, &mut variable, leading.free_floating);
    }
    variable
}

fn is_named(method: &StmtClassMethod<'_>, name: &str) -> bool {
    identifier_name(method.name.as_ref()).is_some_and(|method_name| method_name.eq_ignore_ascii_case(name))
}

fn find_method<'t, 'a>(class: &'t StmtClass<'a>, name: &str) -> Option<&'t StmtClassMethod<'a>> {
    class.stmts.iter().flatten().find_map(|statement| match statement {
        Node::StmtClassMethod(method) if is_named(method, name) => Some(&**method),
        _ => None,
    })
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
    use std::sync::Arc;

    use super::NarrowUnusedSetUpDefinedProperty;
    use rustor_base::rule::internal::memberaccess;
    use rustor_base::testing::{assert_rule, with_root};

    const HEADER: &str = "<?php use PHPUnit\\Framework\\MockObject\\MockObject;\nuse PHPUnit\\Framework\\TestCase;\n\n";

    fn with_header(source: &str) -> String {
        format!("{HEADER}{source}")
    }

    #[test]
    fn narrows_a_property_only_setup_uses() {
        assert_rule(
            &NarrowUnusedSetUpDefinedProperty::default(),
            &with_header(
                "final class DefinedOnlyInSetup extends TestCase\n{\n    private MockObject $someMock;\n\n    private MockObject $anotherMock;\n\n    protected function setUp(): void\n    {\n        $this->someMock = $this->createMock(SomeType::class);\n        $this->anotherMock = $this->createMock(SomeType::class);\n    }\n\n    public function test()\n    {\n        $this->anotherMock->expects($this->once());\n    }\n}",
            ),
            &with_header(
                "final class DefinedOnlyInSetup extends TestCase\n{\n    private MockObject $anotherMock;\n\n    protected function setUp(): void\n    {\n        $someMock = $this->createMock(SomeType::class);\n        $this->anotherMock = $this->createMock(SomeType::class);\n    }\n\n    public function test()\n    {\n        $this->anotherMock->expects($this->once());\n    }\n}",
            ),
        );
    }

    #[test]
    fn keeps_the_next_property_indentation_when_the_removed_one_opens_with_a_comment_at_column_zero() {
        assert_rule(
            &NarrowUnusedSetUpDefinedProperty::default(),
            &with_header(
                "final class CommentAtColumnZero extends TestCase\n{\n//     some comment\n    private SomeType $removed;\n    private SomeType $kept;\n\n    protected function setUp(): void\n    {\n        $this->removed = new SomeType();\n        $this->kept = new SomeType();\n    }\n\n    public function test()\n    {\n        $this->kept->run();\n    }\n}",
            ),
            &with_header(
                "final class CommentAtColumnZero extends TestCase\n{\n    private SomeType $kept;\n\n    protected function setUp(): void\n    {\n        $removed = new SomeType();\n        $this->kept = new SomeType();\n    }\n\n    public function test()\n    {\n        $this->kept->run();\n    }\n}",
            ),
        );
    }

    #[test]
    fn narrows_a_protected_property_of_a_final_class() {
        assert_rule(
            &NarrowUnusedSetUpDefinedProperty::default(),
            &with_header(
                "final class NonPrivateOnFinalClass extends TestCase\n{\n    protected SomeType $someMock;\n\n    protected function setUp(): void\n    {\n        $this->someMock = new SomeType();\n    }\n}",
            ),
            &with_header(
                "final class NonPrivateOnFinalClass extends TestCase\n{\n    protected function setUp(): void\n    {\n        $someMock = new SomeType();\n    }\n}",
            ),
        );
    }

    #[test]
    fn skips_a_protected_property_of_an_open_class() {
        assert_rule(
            &NarrowUnusedSetUpDefinedProperty::default(),
            &with_header(
                "class SkipOpen extends TestCase\n{\n    protected SomeType $someMock;\n\n    protected function setUp(): void\n    {\n        $this->someMock = new SomeType();\n    }\n}",
            ),
            &with_header(
                "class SkipOpen extends TestCase\n{\n    protected SomeType $someMock;\n\n    protected function setUp(): void\n    {\n        $this->someMock = new SomeType();\n    }\n}",
            ),
        );
    }

    #[test]
    fn skips_a_property_read_in_a_closure() {
        assert_rule(
            &NarrowUnusedSetUpDefinedProperty::default(),
            &with_header(
                "final class SkipClosure extends TestCase\n{\n    private array $dataSource;\n\n    protected function setUp(): void\n    {\n        $this->dataSource = [1];\n        $this->resolver = function () {\n            return $this->dataSource;\n        };\n    }\n}",
            ),
            &with_header(
                "final class SkipClosure extends TestCase\n{\n    private array $dataSource;\n\n    protected function setUp(): void\n    {\n        $this->dataSource = [1];\n        $this->resolver = function () {\n            return $this->dataSource;\n        };\n    }\n}",
            ),
        );
    }

    #[test]
    fn skips_a_property_an_arrow_function_reads_before_it_is_assigned() {
        assert_rule(
            &NarrowUnusedSetUpDefinedProperty::default(),
            &with_header(
                "final class SkipArrow extends TestCase\n{\n    private Container $container;\n\n    protected function setUp(): void\n    {\n        $this->container = new Container(fn () => $this->container);\n    }\n}",
            ),
            &with_header(
                "final class SkipArrow extends TestCase\n{\n    private Container $container;\n\n    protected function setUp(): void\n    {\n        $this->container = new Container(fn () => $this->container);\n    }\n}",
            ),
        );
    }

    #[test]
    fn skips_a_property_with_a_default_a_static_one_and_a_variable_clash() {
        assert_rule(
            &NarrowUnusedSetUpDefinedProperty::default(),
            &with_header(
                "final class SkipMisc extends TestCase\n{\n    private array $items = [];\n    private static SomeType $shared;\n    private SomeType $value;\n\n    protected function setUp(): void\n    {\n        sort($this->items);\n        self::$shared = new SomeType();\n        $value = 1;\n        $this->value = new SomeType($value);\n    }\n}",
            ),
            &with_header(
                "final class SkipMisc extends TestCase\n{\n    private array $items = [];\n    private static SomeType $shared;\n    private SomeType $value;\n\n    protected function setUp(): void\n    {\n        sort($this->items);\n        self::$shared = new SomeType();\n        $value = 1;\n        $this->value = new SomeType($value);\n    }\n}",
            ),
        );
    }

    const CLASS_WITH_TRAIT: &str = "final class UsesTrait extends TestCase\n{\n    use SomeBehaviour;\n\n    private IdsCollection $ids;\n\n    protected function setUp(): void\n    {\n        $this->ids = new IdsCollection();\n        $this->boot($this->ids->create('channel'));\n    }\n}";

    /// Checks [`CLASS_WITH_TRAIT`] with the traits declared in another file.
    fn check_with_traits(traits: &str, narrows: bool) {
        let source = with_header(CLASS_WITH_TRAIT);
        let mut member_collector = memberaccess::Collector::new();
        for collected in [traits, &source] {
            with_root(collected, |_, root| member_collector.collect(root));
        }
        let expected = if narrows {
            source
                .replace("    private IdsCollection $ids;\n\n", "")
                .replace("$this->ids", "$ids")
        } else {
            source.clone()
        };
        assert_rule(
            &NarrowUnusedSetUpDefinedProperty::default().with_member_collector(Arc::new(member_collector)),
            &source,
            &expected,
        );
    }

    #[test]
    fn narrows_a_property_no_trait_touches() {
        check_with_traits(
            "<?php trait SomeBehaviour { use Nested; private $other; } trait Nested { function run() { return $this->other; } }",
            true,
        );
    }

    #[test]
    fn skips_a_property_a_trait_fetches() {
        check_with_traits(
            "<?php trait SomeBehaviour { function run() { return $this->ids; } }",
            false,
        );
    }

    #[test]
    fn skips_a_property_a_nested_trait_fetches() {
        check_with_traits(
            "<?php trait SomeBehaviour { use Nested; } trait Nested { function run() { return $this->ids; } }",
            false,
        );
    }

    #[test]
    fn skips_a_property_a_trait_fetches_by_a_computed_name() {
        check_with_traits(
            "<?php trait SomeBehaviour { function run($name) { return $this->{$name}; } }",
            false,
        );
    }

    #[test]
    fn skips_a_class_using_an_unknown_trait() {
        check_with_traits("<?php trait Unrelated {}", false);
    }
}
