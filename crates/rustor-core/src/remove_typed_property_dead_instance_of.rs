//! Unwraps `if ($this->name instanceof Foo)` and drops `if (!$this->name
//! instanceof Foo)` when the property is declared `Foo` (or a subtype) and is
//! always initialized once the constructor is done. Checks inside the
//! constructor, a static method or a closure (which may be rebound) are left
//! alone, as are traits and classes with property hooks or a Doctrine-style
//! mapping. Like Rector, an untyped property counts as the class its
//! constructor assigns it - a `new Foo` or a parameter typed `Foo`.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Node, StmtIf};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::deadinstanceof::{class_name, implies, initialized_property_types, match_condition};
use rustor_base::rule::internal::ifunwrap::{self, Branch};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect;
use rustor_base::rule::internal::propertyinit;

/// Removes instanceof checks a typed property already guarantees.
#[derive(Default)]
pub struct RemoveTypedPropertyDeadInstanceOf {
    class_registry: Option<Arc<Registry>>,
}

impl RemoveTypedPropertyDeadInstanceOf {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        RemoveTypedPropertyDeadInstanceOf {
            class_registry: Some(class_registry),
        }
    }

    fn collect(&self, class_node: &Node<'_>, dead: &mut HashMap<usize, Branch>) {
        let Node::StmtClass(class) = class_node else {
            return;
        };
        let types = initialized_property_types(class_node, self.class_registry.as_deref());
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
                Some(name) if !name.eq_ignore_ascii_case("__construct") => {}
                _ => continue,
            }
            let Some(body) = &method.stmt else {
                continue;
            };
            inspect(body, &mut |node| match node {
                Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => false,
                Node::StmtIf(if_node) => {
                    let branch = self.branch(if_node, &types);
                    if branch != Branch::Keep {
                        dead.insert(address(if_node), branch);
                    }
                    true
                }
                _ => true,
            });
        }
    }

    /// Which part of an `if` without elseif or else survives.
    fn branch(&self, if_node: &StmtIf<'_>, types: &HashMap<String, String>) -> Branch {
        if if_node.else_if.as_ref().is_some_and(|else_if| !else_if.is_empty()) || if_node.r#else.is_some() {
            return Branch::Keep;
        }
        let Some((instance_of, negated)) = match_condition(if_node.cond.as_ref()) else {
            return Branch::Keep;
        };
        let Some(declared) =
            propertyinit::this_property_name(instance_of.expr.as_ref()).and_then(|name| types.get(name))
        else {
            return Branch::Keep;
        };
        let Some(checked) = class_name(instance_of.class.as_ref()) else {
            return Branch::Keep;
        };
        if !implies(declared, &checked, self.class_registry.as_deref()) {
            return Branch::Keep;
        }
        if negated { Branch::Else } else { Branch::Body }
    }
}

impl Rule for RemoveTypedPropertyDeadInstanceOf {
    fn name(&self) -> &'static str {
        "remove-typed-property-dead-instance-of"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["instanceof"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut dead = HashMap::new();
        inspect(root, &mut |node| {
            if matches!(node, Node::StmtClass(_)) {
                self.collect(node, &mut dead);
            }
            true
        });
        if dead.is_empty() {
            return false;
        }
        ifunwrap::rewrite(context.arena, root, &mut |if_node| {
            dead.get(&address(if_node)).copied().unwrap_or_default()
        });
        true
    }
}

fn address(if_node: &StmtIf<'_>) -> usize {
    std::ptr::from_ref(&if_node.attributes) as usize
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::ast::Arena;
    use php_parser::version::Version;
    use php_parser::{Config, parse};

    use super::RemoveTypedPropertyDeadInstanceOf;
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
        let changed = RemoveTypedPropertyDeadInstanceOf::with_registry(Arc::new(registry)).apply(&mut root, &context);
        let actual = print(&root);
        assert!(
            changed || before == actual,
            "the rule changed the tree but reported no change"
        );
        assert_eq!(actual, expected, "\nexpected:\n{expected}\n\ngot:\n{actual}");
    }

    #[test]
    fn drops_a_negated_check_on_a_property_the_constructor_assigns() {
        check(
            r#"<?php
class SomeClass
{
    private stdClass $var;

    public function __construct()
    {
        $this->var = new stdClass;
    }

    public function go()
    {
        if (! $this->var instanceof stdClass) {
            echo 'not set';
            return;
        }

        echo 'success';
    }
}"#,
            r#"<?php
class SomeClass
{
    private stdClass $var;

    public function __construct()
    {
        $this->var = new stdClass;
    }

    public function go()
    {
        echo 'success';
    }
}"#,
        );
    }

    #[test]
    fn unwraps_a_check_on_a_promoted_property() {
        check(
            r#"<?php
final class SomeClass
{
    public function __construct(protected stdClass $var)
    {
    }

    public function go()
    {
        if ($this->var instanceof stdClass) {
            return true;
        }
        return false;
    }
}"#,
            r#"<?php
final class SomeClass
{
    public function __construct(protected stdClass $var)
    {
    }

    public function go()
    {
        return true;
        return false;
    }
}"#,
        );
    }

    #[test]
    fn drops_a_check_on_an_untyped_property_the_constructor_assigns_a_new_object() {
        check(
            "<?php\nclass SomeClass\n{\n    private $var;\n    public function __construct()\n    {\n        $this->var = new stdClass;\n    }\n    public function go()\n    {\n        if (! $this->var instanceof stdClass) {\n            return;\n        }\n        echo 1;\n    }\n}",
            "<?php\nclass SomeClass\n{\n    private $var;\n    public function __construct()\n    {\n        $this->var = new stdClass;\n    }\n    public function go()\n    {\n        echo 1;\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_check_on_an_untyped_property_the_constructor_assigns_an_untyped_parameter() {
        check(
            "<?php\nclass SomeClass\n{\n    private $var;\n    public function __construct($var)\n    {\n        $this->var = $var;\n    }\n    public function go()\n    {\n        if (! $this->var instanceof stdClass) {\n            return;\n        }\n    }\n}",
            "<?php\nclass SomeClass\n{\n    private $var;\n    public function __construct($var)\n    {\n        $this->var = $var;\n    }\n    public function go()\n    {\n        if (! $this->var instanceof stdClass) {\n            return;\n        }\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_check_on_a_property_assigned_outside_the_constructor() {
        check(
            "<?php\nclass SomeClass\n{\n    private stdClass $var;\n    public function init()\n    {\n        $this->var = new stdClass;\n    }\n    public function go()\n    {\n        if (! $this->var instanceof stdClass) {\n            return;\n        }\n    }\n}",
            "<?php\nclass SomeClass\n{\n    private stdClass $var;\n    public function init()\n    {\n        $this->var = new stdClass;\n    }\n    public function go()\n    {\n        if (! $this->var instanceof stdClass) {\n            return;\n        }\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_check_on_a_nullable_property() {
        check(
            "<?php\nclass SomeClass\n{\n    public function __construct(private ?stdClass $var)\n    {\n    }\n    public function go()\n    {\n        if (! $this->var instanceof stdClass) {\n            return;\n        }\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function __construct(private ?stdClass $var)\n    {\n    }\n    public function go()\n    {\n        if (! $this->var instanceof stdClass) {\n            return;\n        }\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_check_on_a_property_something_unsets() {
        check(
            "<?php\nclass SomeClass\n{\n    public function __construct(private stdClass $var)\n    {\n    }\n    public function reset()\n    {\n        unset($this->var);\n    }\n    public function go()\n    {\n        if (! $this->var instanceof stdClass) {\n            return;\n        }\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function __construct(private stdClass $var)\n    {\n    }\n    public function reset()\n    {\n        unset($this->var);\n    }\n    public function go()\n    {\n        if (! $this->var instanceof stdClass) {\n            return;\n        }\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_check_in_an_extended_class() {
        check(
            "<?php\nclass SomeClass\n{\n    public function __construct(private stdClass $var)\n    {\n    }\n    public function go()\n    {\n        if (! $this->var instanceof stdClass) {\n            return;\n        }\n    }\n}\nclass ChildClass extends SomeClass\n{\n}",
            "<?php\nclass SomeClass\n{\n    public function __construct(private stdClass $var)\n    {\n    }\n    public function go()\n    {\n        if (! $this->var instanceof stdClass) {\n            return;\n        }\n    }\n}\nclass ChildClass extends SomeClass\n{\n}",
        );
    }

    #[test]
    fn keeps_a_check_on_a_public_property() {
        check(
            "<?php\nfinal class SomeClass\n{\n    public function __construct(public stdClass $var)\n    {\n    }\n    public function go()\n    {\n        if (! $this->var instanceof stdClass) {\n            return;\n        }\n    }\n}",
            "<?php\nfinal class SomeClass\n{\n    public function __construct(public stdClass $var)\n    {\n    }\n    public function go()\n    {\n        if (! $this->var instanceof stdClass) {\n            return;\n        }\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_check_against_a_different_class() {
        check(
            "<?php\nfinal class SomeClass\n{\n    public function __construct(private stdClass $var)\n    {\n    }\n    public function go()\n    {\n        if (! $this->var instanceof DateTime) {\n            return;\n        }\n    }\n}",
            "<?php\nfinal class SomeClass\n{\n    public function __construct(private stdClass $var)\n    {\n    }\n    public function go()\n    {\n        if (! $this->var instanceof DateTime) {\n            return;\n        }\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_check_inside_a_closure() {
        check(
            "<?php\nfinal class SomeClass\n{\n    public function __construct(private stdClass $var)\n    {\n    }\n    public function go()\n    {\n        return function () {\n            if (! $this->var instanceof stdClass) {\n                return;\n            }\n        };\n    }\n}",
            "<?php\nfinal class SomeClass\n{\n    public function __construct(private stdClass $var)\n    {\n    }\n    public function go()\n    {\n        return function () {\n            if (! $this->var instanceof stdClass) {\n                return;\n            }\n        };\n    }\n}",
        );
    }
}
