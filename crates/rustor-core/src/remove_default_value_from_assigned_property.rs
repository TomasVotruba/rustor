//! Drops the default of a typed property the constructor always overwrites
//! before anything can read it. The property must be non-static and either
//! sit in a final class, or be private in a concrete class nothing scanned
//! extends. A class with property hooks, a Doctrine-style mapping or a
//! `newInstanceWithoutConstructor()` call is left alone.

use std::sync::Arc;

use php_parser::ast::{Node, StmtClass};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{comment_text, inspect, inspect_mut, token_comments};
use rustor_base::rule::internal::propertyinit::{
    assigned_first, has_hooks, has_modifier, is_mapped, is_unextended_concrete, variable_name,
};

/// Removes defaults of properties the constructor assigns first.
#[derive(Default)]
pub struct RemoveDefaultValueFromAssignedProperty {
    class_registry: Option<Arc<Registry>>,
    treat_classes_as_final: bool,
}

impl RemoveDefaultValueFromAssignedProperty {
    pub fn new() -> Self {
        Self::default()
    }

    /// Judges whether a class is extended against project-wide data.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        RemoveDefaultValueFromAssignedProperty {
            class_registry: Some(class_registry),
            treat_classes_as_final: false,
        }
    }

    /// Treats every non-abstract class as final, like Rector's
    /// treatClassesAsFinal().
    pub fn treat_classes_as_final(&mut self) {
        self.treat_classes_as_final = true;
    }
}

impl Rule for RemoveDefaultValueFromAssignedProperty {
    fn name(&self) -> &'static str {
        "remove-default-value-from-assigned-property"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["__construct"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, _context: &FileContext<'a>) -> bool {
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if !matches!(node, Node::StmtClass(_)) || is_mapped(node) || skips_constructor(node) {
                return true;
            }
            if let Node::StmtClass(class) = node {
                changed |= self.refactor(class);
            }
            true
        });
        changed
    }
}

impl RemoveDefaultValueFromAssignedProperty {
    fn refactor(&self, class: &mut StmtClass<'_>) -> bool {
        if has_hooks(class) {
            return false;
        }
        let is_final = has_modifier(class.modifiers.as_deref(), "final")
            || (self.treat_classes_as_final && !has_modifier(class.modifiers.as_deref(), "abstract"));
        if !is_final && !is_unextended_concrete(class, self.class_registry.as_deref()) {
            return false;
        }
        let assigned = assigned_first(class);
        if assigned.is_empty() {
            return false;
        }
        let mut changed = false;

        for statement in class.stmts.iter_mut().flatten() {
            let Node::StmtPropertyList(property_list) = statement else {
                continue;
            };
            if property_list.r#type.is_none() || has_modifier(property_list.modifiers.as_deref(), "static") {
                continue;
            }
            if !is_final && !has_modifier(property_list.modifiers.as_deref(), "private") {
                continue;
            }
            for property in property_list.props.iter_mut().flatten() {
                let Node::StmtProperty(property) = property else {
                    continue;
                };
                let Some(expr) = &property.expr else {
                    continue;
                };
                if !variable_name(property.var.as_ref()).is_some_and(|name| assigned.contains(name)) {
                    continue;
                }
                if !token_comments(property.equal_tkn).is_empty() || !comment_text(expr).is_empty() {
                    continue;
                }
                property.equal_tkn = None;
                property.expr = None;
                changed = true;
            }
        }
        changed
    }
}

/// Whether the class creates an object by `newInstanceWithoutConstructor()`, where only the default sets the property.
fn skips_constructor(class: &Node<'_>) -> bool {
    let mut found = false;
    inspect(class, &mut |node| {
        let name = match node {
            Node::ExprMethodCall(call) => identifier_name(call.method.as_ref()),
            Node::ExprNullsafeMethodCall(call) => identifier_name(call.method.as_ref()),
            _ => None,
        };
        found |= name.is_some_and(|name| name.eq_ignore_ascii_case("newInstanceWithoutConstructor"));
        !found
    });
    found
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::ast::Arena;
    use php_parser::version::Version;
    use php_parser::{Config, parse};

    use super::RemoveDefaultValueFromAssignedProperty;
    use rustor_base::classresolver::Registry;
    use rustor_base::rector::{FileContext, Rule};
    use rustor_base::testing::print;

    fn apply_and_print(source: &str, set_up: fn(&mut RemoveDefaultValueFromAssignedProperty)) -> String {
        let arena = Arena::new();
        let config = Config {
            version: Some(Version::new(8, 2)),
        };
        let result = parse(&arena, source.as_bytes(), config).expect("supported version");
        let mut root = result.root.expect("root node");
        let context = FileContext::new(&arena, &mut root);
        let mut registry = Registry::new();
        registry.collect(&root);
        let mut rule = RemoveDefaultValueFromAssignedProperty::with_registry(Arc::new(registry));
        set_up(&mut rule);
        let before = print(&root);
        let changed = rule.apply(&mut root, &context);
        let after = print(&root);
        assert!(changed || before == after, "changed the tree but returned false");
        after
    }

    fn check(source: &str, expected: &str) {
        let actual = apply_and_print(source, |_| {});
        assert_eq!(actual, expected, "\nexpected:\n{expected}\n\ngot:\n{actual}");
    }

    #[test]
    fn removes_defaults_the_constructor_overwrites() {
        check(
            "<?php
final class SomeClass
{
    private ?\\stdClass $value = null;
    public int $count = 5;

    public function __construct(\\stdClass $value, int $count)
    {
        $this->value = $value;
        $this->count = $count * 2;
    }
}",
            "<?php
final class SomeClass
{
    private ?\\stdClass $value;
    public int $count;

    public function __construct(\\stdClass $value, int $count)
    {
        $this->value = $value;
        $this->count = $count * 2;
    }
}",
        );
    }

    #[test]
    fn removes_a_private_default_in_a_class_nothing_extends() {
        check(
            "<?php\nclass SomeClass\n{\n    private int $count = 0;\n    public function __construct(int $count)\n    {\n        $this->count = $count;\n    }\n}",
            "<?php\nclass SomeClass\n{\n    private int $count;\n    public function __construct(int $count)\n    {\n        $this->count = $count;\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_private_default_in_an_extended_class() {
        let source = "<?php\nclass SomeClass\n{\n    private int $count = 0;\n    public function __construct(int $count)\n    {\n        $this->count = $count;\n    }\n}\nclass ChildClass extends SomeClass\n{\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_protected_default_in_a_non_final_class() {
        let source = "<?php\nclass SomeClass\n{\n    protected int $count = 0;\n    public function __construct(int $count)\n    {\n        $this->count = $count;\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_default_an_earlier_method_call_could_read() {
        let source = "<?php\nfinal class SomeClass\n{\n    private int $count = 0;\n    public function __construct(int $count)\n    {\n        $this->init();\n        $this->count = $count;\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_default_the_assigned_value_reads() {
        let source = "<?php\nfinal class SomeClass\n{\n    private array $items = [];\n    public function __construct(array $items)\n    {\n        $this->items = array_merge($this->items, $items);\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_default_behind_an_early_return() {
        let source = "<?php\nfinal class SomeClass\n{\n    public int $count = 0;\n    public function __construct(bool $skip)\n    {\n        if ($skip) {\n            return;\n        }\n        $this->count = 100;\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_conditionally_assigned_default() {
        let source = "<?php\nfinal class SomeClass\n{\n    private ?int $count = null;\n    public function __construct(?int $count)\n    {\n        if ($count !== null) {\n            $this->count = $count;\n        }\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_partially_assigned_array_default() {
        let source = "<?php\nfinal class SomeClass\n{\n    private array $config = ['name' => null];\n    public function __construct()\n    {\n        $this->config['name'] = 'value';\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_untyped_and_a_static_property() {
        let source = "<?php\nfinal class SomeClass\n{\n    private $value = null;\n    private static ?int $count = null;\n    public function __construct(int $value)\n    {\n        $this->value = $value;\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_default_of_a_doctrine_entity() {
        let source = "<?php\n#[ORM\\Entity]\nfinal class SomeClass\n{\n    private int $count = 0;\n    public function __construct(int $count)\n    {\n        $this->count = $count;\n    }\n}";
        check(source, source);
    }

    #[test]
    fn removes_a_default_assigned_through_a_closure_call() {
        check(
            "<?php\nfinal class SomeClass\n{\n    private ?string $name = null;\n    public function __construct(string $name)\n    {\n        $this->name = (function () use ($name): string {\n            return $name;\n        })();\n    }\n}",
            "<?php\nfinal class SomeClass\n{\n    private ?string $name;\n    public function __construct(string $name)\n    {\n        $this->name = (function () use ($name): string {\n            return $name;\n        })();\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_default_of_a_class_created_without_constructor() {
        let source = "<?php\nfinal class SomeClass\n{\n    private ?string $data = null;\n    public function __construct(string $data)\n    {\n        $this->data = $data;\n    }\n    public static function load(): self\n    {\n        return (new \\ReflectionClass(self::class))->newInstanceWithoutConstructor();\n    }\n}";
        check(source, source);
    }

    #[test]
    fn treats_classes_as_final() {
        let source = "<?php\nclass Foo\n{\n    public int $count = 0;\n\n    public function __construct()\n    {\n        $this->count = 1;\n    }\n}\nclass Bar extends Foo\n{\n}";
        let expected = "<?php\nclass Foo\n{\n    public int $count;\n\n    public function __construct()\n    {\n        $this->count = 1;\n    }\n}\nclass Bar extends Foo\n{\n}";
        let actual = apply_and_print(source, RemoveDefaultValueFromAssignedProperty::treat_classes_as_final);
        assert_eq!(actual, expected, "\nexpected:\n{expected}\n\ngot:\n{actual}");
    }
}
