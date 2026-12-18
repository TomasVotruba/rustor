//! Adds a `static` or `self` return type to a method whose every return yields
//! `$this` or `new static()` - or a variable assigned once from one up front -
//! and `self` to one whose every return yields `new self()`. `$this` and
//! `new static()` are typed `self` in a final or anonymous class, an enum, and
//! below PHP 8.0, which lacks `static`. Requires PHP 7.0+.
//!
//! A public or protected method is held back when a subclass overrides it or
//! its hierarchy cannot be proven.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{ExprNew, Node, StmtReturn};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classscope::has_final_modifier;
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::methodreturn::{
    body_write_count, contains_yield, file_registry, type_overridable_methods,
};
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};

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

    /// Resolves subclasses against project-wide data, so an override declared
    /// in another file blocks the change.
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
        let mut changed = false;
        let mut typed_static = HashSet::new();
        type_overridable_methods(context.arena, root, class_registry, &mut |returns, method_body| {
            if contains_yield(method_body) {
                return None;
            }
            let mut kind = None;
            for return_node in returns {
                let return_kind = classify(return_node, method_body)?;
                if kind.is_some_and(|kind| kind != return_kind) {
                    return None;
                }
                kind = Some(return_kind);
            }
            let address = std::ptr::from_ref(method_body) as usize;
            if kind == Some(Kind::This) && static_allowed && !closed_bodies.contains(&address) {
                changed = true;
                typed_static.insert(address);
                return Some("static".to_string());
            }
            changed |= kind.is_some();
            kind.map(|_| "self".to_string())
        });
        retag_own_class_returns(context, root, &typed_static);
        changed
    }
}

/// Rewrites `@return self` or `@return` naming the class itself to `static` on
/// the methods just typed `static`, which the narrower type would contradict.
fn retag_own_class_returns<'a>(context: &FileContext<'a>, root: &mut Node<'a>, typed_static: &HashSet<usize>) {
    if typed_static.is_empty() {
        return;
    }
    inspect_mut(root, &mut |node| {
        let Node::StmtClass(class) = node else {
            return true;
        };
        let short_name = identifier_name(class.name.as_ref()).unwrap_or_default().to_string();
        let class_fqn = attributes_resolved_name(&class.attributes)
            .unwrap_or_default()
            .to_string();
        for statement in class.stmts.iter_mut().flatten() {
            let Node::StmtClassMethod(method) = statement else {
                continue;
            };
            let typed = method
                .stmt
                .as_ref()
                .is_some_and(|body| typed_static.contains(&(std::ptr::from_ref(body) as usize)));
            if !typed {
                continue;
            }
            let Some(carrier) = docblock::method_leading_token_mut(method) else {
                continue;
            };
            let Some((doc_index, comment)) = docblock::doc_comment(Some(carrier)) else {
                continue;
            };
            if let Some(retagged) = retag_comment(comment, &short_name, &class_fqn) {
                docblock::update(context.arena, carrier, doc_index, &retagged);
            }
        }
        true
    });
}

/// The comment with each `@return` union member naming `self` or the class
/// swapped for `static`, None when no member does.
fn retag_comment(comment: &str, short_name: &str, class_fqn: &str) -> Option<String> {
    let mut changed = false;
    let lines: Vec<String> = comment
        .split('\n')
        .map(|line| {
            let Some(return_tag) = docblock::parse_return_line(line) else {
                return line.to_string();
            };
            let Some(retyped) = retype(&return_tag.r#type, short_name, class_fqn) else {
                return line.to_string();
            };
            let Some(tag_end) = line.find("@return").map(|start| start + "@return".len()) else {
                return line.to_string();
            };
            let (head, tail) = line.split_at(tag_end);
            if !tail.trim_start().starts_with(return_tag.r#type.as_str()) {
                return line.to_string();
            }
            changed = true;
            let gap = tail.len() - tail.trim_start().len();
            format!(
                "{head}{}{retyped}{}",
                &tail[..gap],
                &tail[gap + return_tag.r#type.len()..]
            )
        })
        .collect();
    changed.then(|| lines.join("\n"))
}

/// The union with members naming `self` or the class turned into one `static`,
/// None when no member does.
fn retype(type_text: &str, short_name: &str, class_fqn: &str) -> Option<String> {
    let is_own = |member: &str| {
        let member = member.trim_start_matches('\\');
        ["self", short_name, class_fqn]
            .iter()
            .any(|name| !name.is_empty() && member.eq_ignore_ascii_case(name))
    };
    let members: Vec<&str> = type_text.split('|').collect();
    if !members.iter().any(|member| is_own(member)) {
        return None;
    }
    let mut retyped: Vec<&str> = Vec::new();
    for member in members {
        let member = if is_own(member) { "static" } else { member };
        if !retyped.contains(&member) {
            retyped.push(member);
        }
    }
    Some(retyped.join("|"))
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
            // leaves a public method a subclass overrides untouched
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
            // rewrites a `@return` naming the class or self to static, union members included, which the native type would contradict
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
     * @return $this|static the timer
     */
    public function start(string $name): static
    {
        return $this;
    }

    /**
     * @return static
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
