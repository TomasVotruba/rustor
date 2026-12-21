//! Drops `assert($value instanceof Foo);` when $value is already known to be
//! a Foo: a parameter declared `Foo` (or a subtype), non-nullable and without
//! default, that nothing in the function writes or passes on, or a
//! `$this->name` property typed `Foo` that is always initialized outside the
//! constructor. An assert carrying a message is kept.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Node, StmtClass};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::deadinstanceof::{class_name, implies, initialized_property_types};
use rustor_base::rule::internal::funccall::named;
use rustor_base::rule::internal::methodreturn::is_written;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect, remove_statements, rewrite_statements};
use rustor_base::rule::internal::propertyinit;
use rustor_base::rule::internal::variablescope::has_hidden_access;

/// Removes instanceof asserts the declared type already guarantees.
#[derive(Default)]
pub struct RemoveDeadInstanceOfAssert {
    class_registry: Option<Arc<Registry>>,
}

impl RemoveDeadInstanceOfAssert {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        RemoveDeadInstanceOfAssert {
            class_registry: Some(class_registry),
        }
    }

    /// Records the dead asserts of one function body, outside nested
    /// functions and classes.
    fn collect(
        &self,
        parameters: &[Node<'_>],
        body: &[Node<'_>],
        properties: Option<&HashMap<String, String>>,
        dead: &mut HashSet<usize>,
    ) {
        let types = stable_parameter_types(parameters, body);
        if types.is_empty() && properties.is_none_or(HashMap::is_empty) {
            return;
        }
        for statement in body {
            inspect(statement, &mut |node| match node {
                Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => false,
                Node::StmtExpression(expression) => {
                    if expression
                        .expr
                        .as_ref()
                        .is_some_and(|expr| self.is_dead_assert(expr, &types, properties))
                    {
                        dead.insert(address(node));
                    }
                    false
                }
                _ => true,
            });
        }
    }

    fn is_dead_assert(
        &self,
        expr: &Node<'_>,
        types: &HashMap<String, String>,
        properties: Option<&HashMap<String, String>>,
    ) -> bool {
        let Some(call) = named(expr, "assert", 1) else {
            return false;
        };
        let Some(Node::Argument(argument)) = call.args.as_deref().and_then(<[Node<'_>]>::first) else {
            return false;
        };
        let Some(Node::ExprInstanceOf(instance_of)) = &argument.expr else {
            return false;
        };
        let Some(checked) = class_name(instance_of.class.as_ref()) else {
            return false;
        };
        let declared = match &instance_of.expr {
            Some(Node::ExprVariable(subject)) => {
                identifier_name(subject.name.as_ref()).and_then(|name| types.get(name))
            }
            subject @ Some(Node::ExprPropertyFetch(_)) => propertyinit::this_property_name(subject.as_ref())
                .and_then(|name| properties.and_then(|properties| properties.get(name))),
            _ => None,
        };
        declared.is_some_and(|declared| implies(declared, &checked, self.class_registry.as_deref()))
    }
}

impl Rule for RemoveDeadInstanceOfAssert {
    fn name(&self) -> &'static str {
        "remove-dead-instance-of-assert"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["assert"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut method_properties: HashMap<usize, HashMap<String, String>> = HashMap::new();
        let mut dead = HashSet::new();
        inspect(root, &mut |node| {
            match node {
                Node::StmtClass(class) => {
                    let types = initialized_property_types(node, self.class_registry.as_deref());
                    collect_method_properties(class, &types, &mut method_properties);
                }
                Node::StmtFunction(function) => self.collect(
                    function.params.as_deref().unwrap_or_default(),
                    function.stmts.as_deref().unwrap_or_default(),
                    None,
                    &mut dead,
                ),
                Node::StmtClassMethod(method) => {
                    if let Some(Node::StmtStmtList(body)) = &method.stmt {
                        self.collect(
                            method.params.as_deref().unwrap_or_default(),
                            body.stmts.as_deref().unwrap_or_default(),
                            method_properties.get(&address(node)),
                            &mut dead,
                        );
                    }
                }
                Node::ExprClosure(closure) => self.collect(
                    closure.params.as_deref().unwrap_or_default(),
                    closure.stmts.as_deref().unwrap_or_default(),
                    None,
                    &mut dead,
                ),
                _ => {}
            }
            true
        });
        if dead.is_empty() {
            return false;
        }
        let arena = context.arena;
        rewrite_statements(root, &mut |statements| {
            remove_statements(arena, statements, &mut |statement| dead.contains(&address(statement)));
        });
        true
    }
}

/// Identifies a node by its payload, which stays put while slots move.
fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

/// Hands the initialized property types to every non-static method but the
/// constructor, which may read a property before assigning it.
fn collect_method_properties(
    class: &StmtClass<'_>,
    types: &HashMap<String, String>,
    method_properties: &mut HashMap<usize, HashMap<String, String>>,
) {
    if types.is_empty() {
        return;
    }
    for statement in class.stmts.iter().flatten() {
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        if propertyinit::has_modifier(method.modifiers.as_deref(), "static") {
            continue;
        }
        match identifier_name(method.name.as_ref()) {
            Some(name) if !name.eq_ignore_ascii_case("__construct") => {
                method_properties.insert(address(statement), types.clone());
            }
            _ => {}
        }
    }
}

/// Maps each parameter declared a plain class, without default, by-reference
/// or variadic, to that class, unless the body may rebind it: a write, a pass
/// as a call argument (possibly by reference), or a hidden scope access.
fn stable_parameter_types(parameters: &[Node<'_>], body: &[Node<'_>]) -> HashMap<String, String> {
    let mut types = HashMap::new();
    for parameter in parameters {
        let Node::Parameter(parameter) = parameter else {
            continue;
        };
        if parameter.ampersand_tkn.is_some() || parameter.variadic_tkn.is_some() || parameter.default_value.is_some() {
            continue;
        }
        let Some(declared) = class_name(parameter.r#type.as_ref()) else {
            continue;
        };
        let Some(Node::ExprVariable(variable)) = &parameter.var else {
            continue;
        };
        if let Some(name) = identifier_name(variable.name.as_ref()) {
            types.insert(name.to_string(), declared);
        }
    }
    if types.is_empty() || body.iter().any(has_hidden_access) {
        return HashMap::new();
    }
    let passed = passed_variables(body);
    types.retain(|name, _| !passed.contains(name) && !body.iter().any(|statement| is_written(statement, name)));
    types
}

/// The variables passed straight as a call argument.
fn passed_variables(body: &[Node<'_>]) -> HashSet<String> {
    let mut passed = HashSet::new();
    for statement in body {
        inspect(statement, &mut |node| {
            if let Node::Argument(argument) = node
                && let Some(Node::ExprVariable(variable)) = &argument.expr
                && let Some(name) = identifier_name(variable.name.as_ref())
            {
                passed.insert(name.to_string());
            }
            true
        });
    }
    passed
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::ast::Arena;
    use php_parser::version::Version;
    use php_parser::{Config, parse};

    use super::RemoveDeadInstanceOfAssert;
    use rustor_base::classresolver::Registry;
    use rustor_base::rector::{FileContext, Rule};
    use rustor_base::testing::print;

    fn check(source: &str, expected: &str) {
        let arena = Arena::new();
        let config = Config {
            version: Some(Version::new(8, 2)),
        };
        let mut root = parse(&arena, source.as_bytes(), config)
            .expect("supported version")
            .root
            .expect("root node");
        let context = FileContext::new(&arena, &mut root);
        let mut registry = Registry::new();
        registry.collect(&root);
        let before = print(&root);
        let changed = RemoveDeadInstanceOfAssert::with_registry(Arc::new(registry)).apply(&mut root, &context);
        let actual = print(&root);
        assert!(changed || before == actual, "changed the tree but returned false");
        assert_eq!(actual, expected, "\nexpected:\n{expected}\n\ngot:\n{actual}");
    }

    #[test]
    fn drops_an_assert_on_a_promoted_property() {
        check(
            "<?php\nfinal class SomeClass {\n    public function __construct(private UserRepository $userRepository) {\n    }\n    public function run(): void {\n        assert($this->userRepository instanceof UserRepository);\n    }\n}\n",
            "<?php\nfinal class SomeClass {\n    public function __construct(private UserRepository $userRepository) {\n    }\n    public function run(): void {\n    }\n}\n",
        );
    }

    #[test]
    fn drops_an_assert_on_a_typed_parameter() {
        check(
            "<?php\nfunction run(UserRepository $userRepository): void {\n    assert($userRepository instanceof UserRepository);\n    $userRepository->save();\n}\n",
            "<?php\nfunction run(UserRepository $userRepository): void {\n    $userRepository->save();\n}\n",
        );
    }

    #[test]
    fn drops_an_assert_against_a_parent_class() {
        check(
            "<?php\nclass Repository {}\nfinal class UserRepository extends Repository {}\nfunction run(UserRepository $userRepository): void {\n    assert($userRepository instanceof Repository);\n}\n",
            "<?php\nclass Repository {}\nfinal class UserRepository extends Repository {}\nfunction run(UserRepository $userRepository): void {\n}\n",
        );
    }

    #[test]
    fn keeps_a_nullable_property() {
        check(
            "<?php\nfinal class SomeClass {\n    public function __construct(private ?UserRepository $userRepository = null) {\n    }\n    public function run(): void {\n        assert($this->userRepository instanceof UserRepository);\n    }\n}\n",
            "<?php\nfinal class SomeClass {\n    public function __construct(private ?UserRepository $userRepository = null) {\n    }\n    public function run(): void {\n        assert($this->userRepository instanceof UserRepository);\n    }\n}\n",
        );
    }

    #[test]
    fn keeps_an_untyped_property() {
        check(
            "<?php\nfinal class SomeClass {\n    private $userRepository;\n    public function run(): void {\n        assert($this->userRepository instanceof UserRepository);\n    }\n}\n",
            "<?php\nfinal class SomeClass {\n    private $userRepository;\n    public function run(): void {\n        assert($this->userRepository instanceof UserRepository);\n    }\n}\n",
        );
    }

    #[test]
    fn keeps_a_self_check() {
        check(
            "<?php\nfinal class SomeClass {\n    private self $item;\n    public function run(): void {\n        assert($this->item instanceof self);\n    }\n}\n",
            "<?php\nfinal class SomeClass {\n    private self $item;\n    public function run(): void {\n        assert($this->item instanceof self);\n    }\n}\n",
        );
    }

    #[test]
    fn keeps_an_assert_with_a_message() {
        check(
            "<?php\nfunction run(UserRepository $userRepository): void {\n    assert($userRepository instanceof UserRepository, 'must be set');\n}\n",
            "<?php\nfunction run(UserRepository $userRepository): void {\n    assert($userRepository instanceof UserRepository, 'must be set');\n}\n",
        );
    }

    #[test]
    fn keeps_a_parameter_reassigned_in_the_function() {
        check(
            "<?php\nfunction run(Repository $repository): void {\n    $repository = load();\n    assert($repository instanceof UserRepository);\n}\n",
            "<?php\nfunction run(Repository $repository): void {\n    $repository = load();\n    assert($repository instanceof UserRepository);\n}\n",
        );
    }

    #[test]
    fn keeps_a_parameter_passed_to_a_call() {
        check(
            "<?php\nfunction run(UserRepository $userRepository): void {\n    reset($userRepository);\n    assert($userRepository instanceof UserRepository);\n}\n",
            "<?php\nfunction run(UserRepository $userRepository): void {\n    reset($userRepository);\n    assert($userRepository instanceof UserRepository);\n}\n",
        );
    }

    #[test]
    fn keeps_a_property_of_a_class_that_may_be_extended() {
        check(
            "<?php\nclass SomeClass {\n    public function __construct(private UserRepository $userRepository) {\n    }\n    public function run(): void {\n        assert($this->userRepository instanceof UserRepository);\n    }\n}\nclass Child extends SomeClass {}\n",
            "<?php\nclass SomeClass {\n    public function __construct(private UserRepository $userRepository) {\n    }\n    public function run(): void {\n        assert($this->userRepository instanceof UserRepository);\n    }\n}\nclass Child extends SomeClass {}\n",
        );
    }
}
