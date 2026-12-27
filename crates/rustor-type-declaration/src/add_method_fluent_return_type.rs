//! Adds a `static` or `self` return type to a method whose every return yields
//! `$this` or `new static()` - or a variable assigned once from one up front, or what the flow pass proves
//! `static`, like `clone $this` -
//! and `self` to one whose every return yields `new self()`. `$this` and
//! `new static()` are typed `self` in a final or anonymous class, an enum, and
//! below PHP 8.0, which lacks `static`. Requires PHP 7.0+.
//!
//! A public or protected method is held back when its hierarchy cannot be
//! proven; unlike in Rector, also when a child class override would not fit the type.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{ExprNew, Node, StmtReturn};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classscope::has_final_modifier;
use rustor_base::rule::internal::docclass::ClassHierarchy;
use rustor_base::rule::internal::flow::{Atom, TypeMap};
use rustor_base::rule::internal::methodreturn::{
    body_write_count, contains_yield, file_registry, type_overridable_methods,
};
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::inspect;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    This,
    SelfType,
}

/// Types fluent methods returning the current or a new object of the class.
#[derive(Default)]
pub struct AddMethodFluentReturnType {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
}

impl AddMethodFluentReturnType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddMethodFluentReturnType {
            php_version,
            class_registry: None,
        }
    }

    /// Resolves the hierarchy against project-wide data, so a parent declared
    /// in another file is read.
    pub fn with_registry(php_version: Option<Version>, class_registry: Arc<Registry>) -> Self {
        AddMethodFluentReturnType {
            php_version,
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for AddMethodFluentReturnType {
    fn name(&self) -> &'static str {
        "add-method-fluent-return-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        let static_allowed = self
            .php_version
            .is_none_or(|version| !version.less(&Version::new(8, 0)));
        let file_wide;
        let class_registry = match self.class_registry.as_deref() {
            Some(class_registry) => class_registry,
            None => {
                file_wide = file_registry(root);
                &file_wide
            }
        };
        let closed_bodies = collect_closed_bodies(root, class_registry);
        let own_classes = own_classes(root);
        let types = context.types(root, class_registry.signatures());
        let mut changed = false;
        type_overridable_methods(context.arena, root, class_registry, &mut |returns, method_body| {
            if contains_yield(method_body) {
                return None;
            }
            let mut kind = None;
            for return_node in returns {
                let own_class = own_classes.get(&(std::ptr::from_ref(method_body) as usize));
                let return_kind = classify(return_node, method_body)
                    .or_else(|| proven_kind(return_node.expr.as_ref()?, &types, own_class?))?;
                if kind.is_some_and(|kind| kind != return_kind) {
                    return None;
                }
                kind = Some(return_kind);
            }
            let address = std::ptr::from_ref(method_body) as usize;
            if kind == Some(Kind::This) && static_allowed && !closed_bodies.contains(&address) {
                changed = true;
                return Some("static".to_string());
            }
            changed |= kind.is_some();
            kind.map(|_| "self".to_string())
        });
        changed
    }
}

/// Whether a return yields the current object or a new one of the class,
/// following a variable to its single up-front assignment.
fn classify(return_node: &StmtReturn<'_>, method_body: &Node<'_>) -> Option<Kind> {
    match return_node.expr.as_ref()? {
        Node::ExprVariable(node) => {
            let name = identifier_name(node.name.as_ref())?;
            if name == "$this" {
                return Some(Kind::This);
            }
            classify_new(up_front_assignment(method_body, name, return_node)?)
        }
        expr @ Node::ExprNew(_) => classify_new(expr),
        _ => None,
    }
}

/// What the flow pass proves a return yields: the current object, a clone of it or the `static` a method of it
/// declares, or an object of the class itself.
fn proven_kind(expr: &Node<'_>, types: &TypeMap, own_class: &str) -> Option<Kind> {
    let atoms = types.get_defined(expr)?.atoms();
    let is_own = |atom: &Atom| matches!(atom, Atom::Class(name) if name.eq_ignore_ascii_case(own_class));
    if atoms.is_empty() || !atoms.iter().all(|atom| *atom == Atom::Static || is_own(atom)) {
        return None;
    }
    Some(if atoms.iter().any(is_own) {
        Kind::SelfType
    } else {
        Kind::This
    })
}

/// The name of the named class around each method body, by address.
fn own_classes(root: &Node<'_>) -> HashMap<usize, String> {
    let mut classes = HashMap::new();
    inspect(root, &mut |node| {
        if let Node::StmtClass(class) = node
            && class.name.is_some()
            && let Some(class_fqn) = attributes_resolved_name(&class.attributes)
        {
            for statement in class.stmts.iter().flatten() {
                if let Node::StmtClassMethod(method) = statement
                    && let Some(body) = &method.stmt
                {
                    classes.insert(std::ptr::from_ref(body) as usize, class_fqn.to_string());
                }
            }
        }
        true
    });
    classes
}

fn classify_new(expr: &Node<'_>) -> Option<Kind> {
    let Node::ExprNew(new_expr) = expr else {
        return None;
    };
    let class_name = new_class_name(new_expr)?;
    if class_name.eq_ignore_ascii_case("static") {
        Some(Kind::This)
    } else if class_name.eq_ignore_ascii_case("self") {
        Some(Kind::SelfType)
    } else {
        None
    }
}

fn new_class_name<'a>(new_expr: &ExprNew<'a>) -> Option<&'a str> {
    match &new_expr.class {
        Some(Node::Name(name)) if name.parts.as_ref().is_some_and(|parts| parts.len() == 1) => {
            match name.parts.as_deref() {
                Some([Node::NamePart(part)]) => Some(text(part.value)),
                _ => None,
            }
        }
        class => identifier_name(class.as_ref()),
    }
}

/// The value a variable gets from its only write, a top-level `$name = ...;`
/// statement of the method body placed before the return.
fn up_front_assignment<'t, 'a>(
    method_body: &'t Node<'a>,
    name: &str,
    return_node: &StmtReturn<'_>,
) -> Option<&'t Node<'a>> {
    let Node::StmtStmtList(body) = method_body else {
        return None;
    };
    if body_write_count(method_body, name) != 1 {
        return None;
    }
    for stmt in body.stmts.iter().flatten() {
        let Node::StmtExpression(expression) = stmt else {
            continue;
        };
        let Some(Node::ExprAssign(assign)) = &expression.expr else {
            continue;
        };
        let Some(Node::ExprVariable(variable)) = &assign.var else {
            continue;
        };
        if identifier_name(variable.name.as_ref()) != Some(name) {
            continue;
        }
        let (Some(stmt_position), Some(return_position)) = (stmt.position(), return_node.position) else {
            return None;
        };
        if stmt_position.end_pos > return_position.start_pos {
            return None;
        }
        return assign.expr.as_ref();
    }
    None
}

/// The method bodies of final and anonymous classes and of enums, by address,
/// where no subclass exists and `self` says all `static` would. A method whose parent returns `static` or `$this`
/// is left out, as `self` there breaks the parent's contract.
fn collect_closed_bodies(root: &Node<'_>, class_registry: &Registry) -> HashSet<usize> {
    let mut bodies = HashSet::new();
    inspect(root, &mut |node| {
        let (stmts, parent) = match node {
            Node::StmtClass(class) if class.name.is_none() || has_final_modifier(class) => {
                (class.stmts.as_deref(), class.extends.as_ref().and_then(resolved_name))
            }
            Node::StmtEnum(node) => (node.stmts.as_deref(), None),
            _ => return true,
        };
        for stmt in stmts.unwrap_or_default() {
            if let Node::StmtClassMethod(method) = stmt
                && let Some(body) = &method.stmt
            {
                let parent_static = parent
                    .zip(identifier_name(method.name.as_ref()))
                    .is_some_and(|(parent, name)| {
                        class_registry
                            .inherited_override(parent, name)
                            .and_then(|parent_method| parent_method.return_type.as_deref())
                            .is_some_and(|return_type| return_type.eq_ignore_ascii_case("static"))
                    });
                if !parent_static {
                    bodies.insert(std::ptr::from_ref(body) as usize);
                }
            }
        }
        true
    });
    bodies
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use std::sync::Arc;

    use super::AddMethodFluentReturnType;
    use rustor_base::classresolver::Registry;
    use rustor_base::testing::assert_rule;

    fn method(class_keyword: &str, visibility: &str, return_type: &str, body: &str) -> String {
        format!(
            "<?php\n{class_keyword} Repository\n{{\n    private $ready = false;\n\n    {visibility}function handle(){return_type}\n    {{\n        {body}\n    }}\n}}"
        )
    }

    #[test]
    fn applies() {
        let cases = [
            // types static from $this in a non-final class
            (
                method("class", "public ", "", "return $this;"),
                method("class", "public ", ": static", "return $this;"),
            ),
            // types static from a clone of $this
            (
                method("class", "public ", "", "return clone $this;"),
                method("class", "public ", ": static", "return clone $this;"),
            ),
            // types static from a variable holding a clone of $this
            (
                method(
                    "class",
                    "public ",
                    "",
                    "$copy = clone $this;\n        $copy->ready = true;\n        return $copy;",
                ),
                method(
                    "class",
                    "public ",
                    ": static",
                    "$copy = clone $this;\n        $copy->ready = true;\n        return $copy;",
                ),
            ),
            // types self from a clone of $this in a final class
            (
                method("final class", "public ", "", "return clone $this;"),
                method("final class", "public ", ": self", "return clone $this;"),
            ),
            // types static when only a nested closure yields
            (
                method(
                    "class",
                    "public ",
                    "",
                    "return new static(function () {\n            yield 1;\n        });",
                ),
                method(
                    "class",
                    "public ",
                    ": static",
                    "return new static(function () {\n            yield 1;\n        });",
                ),
            ),
            // types self from $this in a final class
            (
                method(
                    "final class",
                    "public ",
                    "",
                    "if ($this->ready) {\n            return $this;\n        }\n        return $this;",
                ),
                method(
                    "final class",
                    "public ",
                    ": self",
                    "if ($this->ready) {\n            return $this;\n        }\n        return $this;",
                ),
            ),
            // types self from a variable holding new self
            (
                method(
                    "final class",
                    "public ",
                    "",
                    "$object = new self();\n        $object->ready = true;\n        return $object;",
                ),
                method(
                    "final class",
                    "public ",
                    ": self",
                    "$object = new self();\n        $object->ready = true;\n        return $object;",
                ),
            ),
            // types static from a variable holding new static
            (
                method(
                    "class",
                    "private ",
                    "",
                    "$object = new static();\n        return $object;",
                ),
                method(
                    "class",
                    "private ",
                    ": static",
                    "$object = new static();\n        return $object;",
                ),
            ),
            // types self from new self in a non-final class
            (
                method("class", "public ", "", "return new self();"),
                method("class", "public ", ": self", "return new self();"),
            ),
            // leaves a new object of another class untouched
            (
                method("final class", "public ", "", "return new stdClass();"),
                method("final class", "public ", "", "return new stdClass();"),
            ),
            // leaves a possible void return untouched
            (
                method(
                    "final class",
                    "public ",
                    "",
                    "if ($this->ready) {\n            return;\n        }\n        return $this;",
                ),
                method(
                    "final class",
                    "public ",
                    "",
                    "if ($this->ready) {\n            return;\n        }\n        return $this;",
                ),
            ),
            // leaves $this mixed with another value untouched
            (
                method(
                    "final class",
                    "public ",
                    "",
                    "if ($this->ready) {\n            return 1;\n        }\n        return $this;",
                ),
                method(
                    "final class",
                    "public ",
                    "",
                    "if ($this->ready) {\n            return 1;\n        }\n        return $this;",
                ),
            ),
            // leaves a reassigned variable untouched
            (
                method(
                    "final class",
                    "public ",
                    "",
                    "$object = new self();\n        $object = null;\n        return $object;",
                ),
                method(
                    "final class",
                    "public ",
                    "",
                    "$object = new self();\n        $object = null;\n        return $object;",
                ),
            ),
            // leaves a conditionally assigned variable untouched
            (
                method(
                    "final class",
                    "public ",
                    "",
                    "if ($this->ready) {\n            $object = new self();\n        }\n        return $object;",
                ),
                method(
                    "final class",
                    "public ",
                    "",
                    "if ($this->ready) {\n            $object = new self();\n        }\n        return $object;",
                ),
            ),
            // types self in an anonymous class
            (
                r#"<?php
$object = new class {
    public function run()
    {
        return $this;
    }
};"#
                .to_string(),
                r#"<?php
$object = new class {
    public function run(): self
    {
        return $this;
    }
};"#
                .to_string(),
            ),
            // skips a public method a subclass overrides with no fitting type
            (
                r#"<?php
class Repository
{
    public function handle()
    {
        return $this;
    }
}
class SpecialRepository extends Repository
{
    public function handle()
    {
        return 1;
    }
}"#
                .to_string(),
                r#"<?php
class Repository
{
    public function handle()
    {
        return $this;
    }
}
class SpecialRepository extends Repository
{
    public function handle()
    {
        return 1;
    }
}"#
                .to_string(),
            ),
            // types static a method whose result a @return $this method returns
            (
                r#"<?php
class Subscriber
{
    /**
     * @return $this
     */
    protected function addContactRepositories(array $names)
    {
        return $this->addRepositories($names);
    }

    protected function addRepositories(array $names)
    {
        return $this;
    }
}"#
                .to_string(),
                r#"<?php
class Subscriber
{
    /**
     * @return $this
     */
    protected function addContactRepositories(array $names)
    {
        return $this->addRepositories($names);
    }

    protected function addRepositories(array $names): static
    {
        return $this;
    }
}"#
                .to_string(),
            ),
            // leaves a method of an abstract class untouched
            (
                "<?php\nabstract class Subscriber\n{\n    public function start()\n    {\n        return $this;\n    }\n}"
                    .to_string(),
                "<?php\nabstract class Subscriber\n{\n    public function start()\n    {\n        return $this;\n    }\n}"
                    .to_string(),
            ),
            // types static when the caller documents no $this return
            (
                r#"<?php
class Subscriber
{
    protected function addContactRepositories(array $names)
    {
        return $this->addRepositories($names);
    }

    protected function addRepositories(array $names)
    {
        return $this;
    }
}"#
                .to_string(),
                r#"<?php
class Subscriber
{
    protected function addContactRepositories(array $names)
    {
        return $this->addRepositories($names);
    }

    protected function addRepositories(array $names): static
    {
        return $this;
    }
}"#
                .to_string(),
            ),
            // leaves a `@return` naming the class or self as it is, as Rector does
            (
                r#"<?php
namespace App;

class Timer
{
    /**
     * Starts a timer.
     *
     * @return $this|Timer the timer
     */
    public function start(string $name)
    {
        return $this;
    }

    /**
     * @return \App\Timer
     */
    public static function create()
    {
        return new static();
    }
}"#
                .to_string(),
                r#"<?php
namespace App;

class Timer
{
    /**
     * Starts a timer.
     *
     * @return $this|Timer the timer
     */
    public function start(string $name): static
    {
        return $this;
    }

    /**
     * @return \App\Timer
     */
    public static function create(): static
    {
        return new static();
    }
}"#
                .to_string(),
            ),
        ];
        for (source, expected) in cases {
            assert_rule(&AddMethodFluentReturnType::new(None), &source, &expected);
        }
    }

    #[test]
    fn types_static_in_an_anonymous_class_overriding_a_fluent_parent() {
        let source = |parent: &str, child: &str| {
            format!(
                "<?php\nclass Base\n{{\n    public function useKey($key){parent}\n    {{\n        return $this;\n    }}\n}}\n\n$base = new class extends Base {{\n    public function useKey($key){child}\n    {{\n        return $this;\n    }}\n\n    public function chain(){child}\n    {{\n        return $this;\n    }}\n}};"
            )
        };
        let mut registry = Registry::new();
        rustor_base::testing::with_root(&source("", ""), |_, root| registry.collect(root));
        let rule = AddMethodFluentReturnType::with_registry(None, Arc::new(registry));
        // self in the anonymous class would break the parent's static, a method of its own keeps self
        let expected = source(": static", ": static").replacen("chain(): static", "chain(): self", 1);
        assert_rule(&rule, &source("", ""), &expected);
    }

    #[test]
    fn types_self_from_a_lazily_created_instance_of_the_class() {
        let source = |return_type: &str| {
            format!(
                "<?php\nclass Once\n{{\n    protected static ?self $instance = null;\n\n    public static function instance(){return_type}\n    {{\n        return static::$instance ??= new static();\n    }}\n}}"
            )
        };
        assert_rule(&AddMethodFluentReturnType::new(None), &source(""), &source(": self"));
    }

    #[test]
    fn types_self_below_php80() {
        let source = method("class", "public ", "", "return $this;");
        let expected = method("class", "public ", ": self", "return $this;");
        assert_rule(
            &AddMethodFluentReturnType::new(Some(Version::new(7, 4))),
            &source,
            &expected,
        );
    }
}
