//! Unwraps `if ($this->name instanceof Foo)` and drops `if (!$this->name
//! instanceof Foo)` when the property is declared `Foo` (or a subtype) and is
//! always initialized once the constructor is done. Checks inside the
//! constructor, a static method or a closure (which may be rebound) are left
//! alone, as are traits and classes with property hooks or a Doctrine-style
//! mapping. Like Rector, an untyped property counts as the class its
//! constructor assigns it - a `new Foo` or a parameter typed `Foo`. A
//! check against `parent` counts as one against the extended class, on a
//! declared type alone, as in Rector.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Node, StmtClass, StmtIf};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::deadinstanceof::{class_name, implies, initialized_property_types, match_condition};
use rustor_base::rule::internal::ifunwrap::{self, Branch};
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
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
        let typed = typed_or_promoted_properties(class);
        let parent = class_name(class.extends.as_ref());
        if types.is_empty() && typed.is_empty() {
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
                    let branch = self.branch(if_node, &types, &typed, parent.as_deref());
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
    fn branch(
        &self,
        if_node: &StmtIf<'_>,
        types: &HashMap<String, String>,
        typed: &HashMap<&str, String>,
        parent: Option<&str>,
    ) -> Branch {
        if if_node.else_if.as_ref().is_some_and(|else_if| !else_if.is_empty()) || if_node.r#else.is_some() {
            return Branch::Keep;
        }
        let Some((instance_of, negated)) = match_condition(if_node.cond.as_ref()) else {
            return Branch::Keep;
        };
        let Some(name) = propertyinit::this_property_name(instance_of.expr.as_ref()) else {
            return Branch::Keep;
        };
        let dead = if is_parent_name(instance_of.class.as_ref()) {
            parent
                .zip(typed.get(name))
                .is_some_and(|(parent, declared)| implies(declared, parent, self.class_registry.as_deref()))
        } else {
            class_name(instance_of.class.as_ref()).is_some_and(|checked| {
                types
                    .get(name)
                    .is_some_and(|declared| implies(declared, &checked, self.class_registry.as_deref()))
            })
        };
        if !dead {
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
        ifunwrap::rewrite(context, root, &mut |if_node| {
            dead.get(&address(if_node)).copied().unwrap_or_default()
        });
        true
    }
}

/// Whether the class of an instanceof is the plain name `parent`.
fn is_parent_name(name: Option<&Node<'_>>) -> bool {
    let Some(Node::Name(name)) = name else {
        return false;
    };
    matches!(name.parts.as_deref(), Some([Node::NamePart(part)]) if text(part.value).eq_ignore_ascii_case("parent"))
}

/// The class each non-static or promoted property is declared with, by property name.
fn typed_or_promoted_properties<'a>(class: &StmtClass<'a>) -> HashMap<&'a str, String> {
    let mut names = HashMap::new();
    for statement in class.stmts.iter().flatten() {
        match statement {
            Node::StmtPropertyList(list) if !propertyinit::has_modifier(list.modifiers.as_deref(), "static") => {
                let Some(declared) = class_name(list.r#type.as_ref()) else {
                    continue;
                };
                for property in list.props.iter().flatten() {
                    if let Node::StmtProperty(property) = property
                        && let Some(name) = propertyinit::variable_name(property.var.as_ref())
                    {
                        names.insert(name, declared.clone());
                    }
                }
            }
            Node::StmtClassMethod(method) => {
                for parameter in method.params.iter().flatten() {
                    if let Node::Parameter(parameter) = parameter
                        && parameter
                            .modifiers
                            .as_ref()
                            .is_some_and(|modifiers| !modifiers.is_empty())
                        && let Some(name) = propertyinit::variable_name(parameter.var.as_ref())
                        && let Some(declared) = class_name(parameter.r#type.as_ref())
                    {
                        names.insert(name, declared);
                    }
                }
            }
            _ => {}
        }
    }
    names
}

fn address(if_node: &StmtIf<'_>) -> usize {
    std::ptr::from_ref(&if_node.attributes) as usize
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::version::Version;

    use super::RemoveTypedPropertyDeadInstanceOf;
    use rustor_base::testing::{assert_rule_as, registry};

    fn check(source: &str, expected: &str) {
        let rule = RemoveTypedPropertyDeadInstanceOf::with_registry(Arc::new(registry(&[source])));
        assert_rule_as(&rule, Version::new(8, 2), source, expected);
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

    #[test]
    fn drops_a_check_against_the_extended_class_as_parent() {
        check(
            r#"<?php
namespace App;
class Command
{
}
final class LazyCommand extends Command
{
    private Command $command;
    private \Closure|Command $either;
    private int $count;
    public function run(): void
    {
        if ($this->command instanceof parent) {
            echo 1;
        }
        if ($this->either instanceof parent) {
            echo 2;
        }
        if (!$this->count instanceof parent) {
            echo 3;
        }
    }
}"#,
            r#"<?php
namespace App;
class Command
{
}
final class LazyCommand extends Command
{
    private Command $command;
    private \Closure|Command $either;
    private int $count;
    public function run(): void
    {
        echo 1;
        if ($this->either instanceof parent) {
            echo 2;
        }
        if (!$this->count instanceof parent) {
            echo 3;
        }
    }
}"#,
        );
    }
}
