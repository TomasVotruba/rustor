//! Adds a `string` return type to a method whose every return is a string by
//! its syntax: a string literal, an interpolated string, a concatenation, a
//! `(string)` cast or a `string` parameter the body never rebinds. Returns all
//! of one kind a sibling rule covers are left to it. Requires PHP 7.0+.
//!
//! A public or protected method is held back when a subclass overrides it or
//! its hierarchy cannot be proven.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::methodreturn::{
    contains_yield, file_registry, is_written, method_parameter_types, type_overridable_methods,
};
use rustor_base::rule::internal::nodeutil::identifier_name;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Literal,
    Cast,
    Parameter,
    Operation,
}

/// Types methods returning strings of mixed kinds.
#[derive(Default)]
pub struct AddMethodStrictStringReturnType {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
}

impl AddMethodStrictStringReturnType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddMethodStrictStringReturnType {
            php_version,
            class_registry: None,
        }
    }

    /// Resolves subclasses against project-wide data, so an override declared
    /// in another file blocks the change.
    pub fn with_registry(php_version: Option<Version>, class_registry: Arc<Registry>) -> Self {
        AddMethodStrictStringReturnType {
            php_version,
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for AddMethodStrictStringReturnType {
    fn name(&self) -> &'static str {
        "add-method-strict-string-return-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        let parameter_types = method_parameter_types(root);
        let no_types = HashMap::new();
        let file_wide;
        let class_registry = match self.class_registry.as_deref() {
            Some(class_registry) => class_registry,
            None => {
                file_wide = file_registry(root);
                &file_wide
            }
        };
        let mut changed = false;
        type_overridable_methods(context.arena, root, class_registry, &mut |returns, method_body| {
            if contains_yield(method_body) {
                return None;
            }
            let types = parameter_types
                .get(&std::ptr::from_ref(method_body))
                .unwrap_or(&no_types);
            let mut kinds = HashSet::new();
            for return_node in returns {
                kinds.insert(classify(return_node.expr.as_ref()?, types, method_body)?);
            }
            // returns all of one sibling-covered kind belong to that rule
            if kinds.len() == 1 && !kinds.contains(&Kind::Operation) {
                return None;
            }
            changed = true;
            Some("string".to_string())
        });
        changed
    }
}

/// Which kind of string an expression is, or none when its syntax does not
/// make it a string.
fn classify(expr: &Node<'_>, parameter_types: &HashMap<String, String>, method_body: &Node<'_>) -> Option<Kind> {
    match expr {
        Node::ExprBrackets(node) => classify(node.expr.as_ref()?, parameter_types, method_body),
        Node::ScalarString(_) | Node::ScalarEncapsed(_) | Node::ScalarHeredoc(_) => Some(Kind::Literal),
        Node::ExprCastString(_) => Some(Kind::Cast),
        Node::ExprBinaryConcat(_) => Some(Kind::Operation),
        Node::ExprVariable(node) => {
            let name = identifier_name(node.name.as_ref())?;
            if parameter_types.get(name).map(String::as_str) != Some("string") || is_written(method_body, name) {
                return None;
            }
            Some(Kind::Parameter)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::AddMethodStrictStringReturnType;
    use rustor_base::testing::assert_rule;

    fn method(visibility: &str, params: &str, return_type: &str, body: &str) -> String {
        format!(
            "<?php\nclass Repository\n{{\n    {visibility}function handle({params}){return_type}\n    {{\n        {body}\n    }}\n}}"
        )
    }

    #[test]
    fn applies() {
        let cases = [
            // types string from a concatenation
            (
                method("public ", "$value", "", "return $value . '/';"),
                method("public ", "$value", ": string", "return $value . '/';"),
            ),
            // types string when a literal mixes with a cast
            (
                method(
                    "protected ",
                    "$value",
                    "",
                    "if (!$value) { return ''; }\n        return (string) $value;",
                ),
                method(
                    "protected ",
                    "$value",
                    ": string",
                    "if (!$value) { return ''; }\n        return (string) $value;",
                ),
            ),
            // types string when an interpolated string mixes with a string parameter
            (
                method(
                    "private ",
                    "string $value",
                    "",
                    "if ($value === '') { return \"none: {$value}\"; }\n        return $value;",
                ),
                method(
                    "private ",
                    "string $value",
                    ": string",
                    "if ($value === '') { return \"none: {$value}\"; }\n        return $value;",
                ),
            ),
            // leaves only literals to the literal rule
            (
                method(
                    "public ",
                    "$value",
                    "",
                    "if ($value) { return 'yes'; }\n        return 'no';",
                ),
                method(
                    "public ",
                    "$value",
                    "",
                    "if ($value) { return 'yes'; }\n        return 'no';",
                ),
            ),
            // leaves only casts to the cast rule
            (
                method("public ", "$value", "", "return (string) $value;"),
                method("public ", "$value", "", "return (string) $value;"),
            ),
            // leaves a boolean return untouched
            (
                method(
                    "public ",
                    "$value",
                    "",
                    "if ($value) { return 'x' . $value; }\n        return false;",
                ),
                method(
                    "public ",
                    "$value",
                    "",
                    "if ($value) { return 'x' . $value; }\n        return false;",
                ),
            ),
            // leaves a rebound string parameter untouched
            (
                method(
                    "public ",
                    "string $value",
                    "",
                    "$value = 1;\n        if ($value) { return 'x' . $value; }\n        return $value;",
                ),
                method(
                    "public ",
                    "string $value",
                    "",
                    "$value = 1;\n        if ($value) { return 'x' . $value; }\n        return $value;",
                ),
            ),
            // leaves a generator untouched
            (
                method("public ", "$value", "", "yield 1;\n        return $value . 'x';"),
                method("public ", "$value", "", "yield 1;\n        return $value . 'x';"),
            ),
            // leaves a public method a subclass overrides untouched
            (
                r#"<?php
class Repository
{
    public function handle($value)
    {
        return $value . 'x';
    }
}
class SpecialRepository extends Repository
{
    public function handle($value)
    {
        return 1;
    }
}"#
                .to_string(),
                r#"<?php
class Repository
{
    public function handle($value)
    {
        return $value . 'x';
    }
}
class SpecialRepository extends Repository
{
    public function handle($value)
    {
        return 1;
    }
}"#
                .to_string(),
            ),
        ];
        for (source, expected) in cases {
            assert_rule(&AddMethodStrictStringReturnType::new(None), &source, &expected);
        }
    }

    #[test]
    fn skips_below_php70() {
        let source = method("public ", "$value", "", "return $value . 'x';");
        assert_rule(
            &AddMethodStrictStringReturnType::new(Some(Version::new(5, 6))),
            &source,
            &source,
        );
    }
}
