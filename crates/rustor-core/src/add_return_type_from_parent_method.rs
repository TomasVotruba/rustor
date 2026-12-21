//! Copies the native return type of the nearest ancestor method onto an
//! override that declares none, as PHP requires an override to keep a
//! compatible return type. The ancestor must be a class declared in a scanned
//! file - or, when no ancestor class types the method, the scanned interfaces
//! above the class, all agreeing on one type. A type naming self or parent is
//! left alone. Requires PHP 7.0+. On PHP 8.0+ `__toString()` takes `string`
//! from `Stringable`, which PHP adds to the class itself, and `jsonSerialize()`
//! takes `mixed` from an implemented `JsonSerializable`.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Node, StmtClass};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::methodreturn;
use rustor_base::rule::internal::nodeutil::{identifier_name, is_return_type_forbidden};
use rustor_base::rule::internal::nodewalk::inspect;

/// Types overrides with their ancestor's return type.
#[derive(Default)]
pub struct AddReturnTypeFromParentMethod {
    php_version: Option<Version>,
    collector: Option<Arc<Collector>>,
}

impl AddReturnTypeFromParentMethod {
    /// Knows only the classes of the file itself.
    pub fn new(php_version: Option<Version>) -> Self {
        AddReturnTypeFromParentMethod {
            php_version,
            collector: None,
        }
    }

    /// Reads ancestor methods from the project-wide collector.
    pub fn with_collector(php_version: Option<Version>, collector: Arc<Collector>) -> Self {
        AddReturnTypeFromParentMethod {
            php_version,
            collector: Some(collector),
        }
    }
}

impl Rule for AddReturnTypeFromParentMethod {
    fn name(&self) -> &'static str {
        "add-return-type-from-parent-method"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["extends", "implements", "__tostring"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        let built;
        let collector = match &self.collector {
            Some(collector) => collector.as_ref(),
            None => {
                let mut own = Collector::new();
                own.collect(root);
                built = own;
                &built
            }
        };

        let native_interfaces = self
            .php_version
            .is_none_or(|version| !version.less(&Version::new(8, 0)));
        let mut types = HashMap::new();
        inspect(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            let class_fqn = attributes_resolved_name(&class.attributes);
            for statement in class.stmts.iter().flatten() {
                let Node::StmtClassMethod(method) = statement else {
                    continue;
                };
                if method.return_type.is_some() || is_return_type_forbidden(method) {
                    continue;
                }
                let Some(method_name) = identifier_name(method.name.as_ref()) else {
                    continue;
                };
                if native_interfaces && let Some(type_name) = native_return_type(class, method_name) {
                    types.insert(
                        std::ptr::from_ref(statement.attributes()) as usize,
                        type_name.to_string(),
                    );
                    continue;
                }
                let declared = class_fqn.and_then(|class_fqn| {
                    collector
                        .inherited_return_type(class_fqn, method_name)
                        .or_else(|| collector.interface_return_type(class_fqn, method_name))
                });
                if let Some(declared) = declared
                    && !declared.source.is_empty()
                {
                    types.insert(
                        std::ptr::from_ref(statement.attributes()) as usize,
                        declared.source.clone(),
                    );
                }
            }
            true
        });
        let changed = !types.is_empty();
        methodreturn::add_types(context.arena, root, &types);
        changed
    }
}

/// The return type a native interface of the class gives the method.
fn native_return_type(class: &StmtClass<'_>, method_name: &str) -> Option<&'static str> {
    if method_name.eq_ignore_ascii_case("__toString") {
        return Some("string");
    }
    let implements_json = || {
        class
            .implements
            .iter()
            .flatten()
            .any(|name| resolved_name(name).is_some_and(|name| name.eq_ignore_ascii_case("JsonSerializable")))
    };
    (method_name.eq_ignore_ascii_case("jsonSerialize") && implements_json()).then_some("mixed")
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{assert_rule, with_root};

    const PARENT_SOURCE: &str = r"<?php
namespace App;
class Base
{
    public function count(): int {}
    public function item(): ?Item {}
    public function own(): self {}
    private function hidden(): int {}
    public function untyped() {}
}
class Middle extends Base
{
    public function count() {}
}
interface Named
{
    public function name(): string;
    public function value(): mixed;
    public function label(): string;
}
interface Labelled
{
    public function label(): int;
}";

    fn child(body: &str) -> String {
        format!("<?php\nnamespace App;\nfinal class Child extends Middle\n{{\n    {body}\n}}")
    }

    fn implementing(interfaces: &str, body: &str) -> String {
        format!("<?php\nnamespace App;\nabstract class Child implements {interfaces}\n{{\n    {body}\n}}")
    }

    fn check(source: &str, expected: &str) {
        let mut collector = Collector::new();
        for code in [PARENT_SOURCE, source] {
            with_root(code, |_, root| collector.collect(root));
        }
        assert_rule(
            &AddReturnTypeFromParentMethod::with_collector(None, Arc::new(collector)),
            source,
            expected,
        );
    }

    #[test]
    fn copies_a_scalar_return_type() {
        check(
            &child("public function count()\n    {\n        return 1;\n    }"),
            &child("public function count(): int\n    {\n        return 1;\n    }"),
        );
    }

    #[test]
    fn copies_a_class_return_type_fully_qualified() {
        check(
            &child("public function item()\n    {\n        return null;\n    }"),
            &child("public function item(): ?\\App\\Item\n    {\n        return null;\n    }"),
        );
    }

    #[test]
    fn leaves_a_self_return_type_alone() {
        check(
            &child("public function own()\n    {\n        return $this;\n    }"),
            &child("public function own()\n    {\n        return $this;\n    }"),
        );
    }

    #[test]
    fn leaves_a_method_overriding_a_private_one_alone() {
        check(
            &child("public function hidden()\n    {\n        return 1;\n    }"),
            &child("public function hidden()\n    {\n        return 1;\n    }"),
        );
    }

    #[test]
    fn leaves_an_untyped_parent_method_alone() {
        check(
            &child("public function untyped()\n    {\n        return 1;\n    }"),
            &child("public function untyped()\n    {\n        return 1;\n    }"),
        );
    }

    #[test]
    fn copies_a_mixed_return_type_unqualified() {
        check(
            &implementing("Named", "public function value()\n    {\n    }"),
            &implementing("Named", "public function value(): mixed\n    {\n    }"),
        );
    }

    #[test]
    fn copies_a_return_type_from_an_implemented_interface() {
        check(
            &implementing("Named", "public function name()\n    {\n    }"),
            &implementing("Named", "public function name(): string\n    {\n    }"),
        );
    }

    #[test]
    fn leaves_interfaces_disagreeing_on_the_type_alone() {
        check(
            &implementing("Named, Labelled", "public function label()\n    {\n    }"),
            &implementing("Named, Labelled", "public function label()\n    {\n    }"),
        );
    }

    #[test]
    fn leaves_a_constructor_alone() {
        check(
            &child("public function __construct()\n    {\n    }"),
            &child("public function __construct()\n    {\n    }"),
        );
    }

    #[test]
    fn unknown_parent() {
        let source = "<?php\nclass Child extends \\Vendor\\Base\n{\n    public function count()\n    {\n        return 1;\n    }\n}";
        check(source, source);
    }

    #[test]
    fn types_the_methods_of_native_interfaces() {
        let source = r#"<?php
class Label implements \JsonSerializable
{
    public function __toString()
    {
        return 'a';
    }

    public function jsonSerialize()
    {
        return null;
    }
}
class Plain
{
    public function jsonSerialize()
    {
        return null;
    }
}"#;
        let expected = source.replacen("__toString()", "__toString(): string", 1).replacen(
            "jsonSerialize()",
            "jsonSerialize(): mixed",
            1,
        );
        check(source, &expected);
        assert_rule(
            &AddReturnTypeFromParentMethod::new(Some(Version::new(7, 4))),
            source,
            source,
        );
    }
}
