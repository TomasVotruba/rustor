//! Adds a nullable return type to a method whose returns mix `null` with
//! values of one other type fixed by their syntax: a number, string or array
//! literal, or a bool expression. On PHP 8.2+, `null` next to only `false`
//! gives `?false`. Requires PHP 7.1+.
//!
//! A public or protected method is held back when a subclass overrides it or
//! its hierarchy cannot be proven.

use std::sync::Arc;

use php_parser::ast::{Node, StmtReturn};
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::boolexpr;
use rustor_base::rule::internal::funccall::is_constant;
use rustor_base::rule::internal::methodreturn;

/// Types methods returning null or one other syntax-fixed type.
#[derive(Default)]
pub struct AddMethodNullableReturnType {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
}

impl AddMethodNullableReturnType {
    /// Resolves subclasses against project-wide data, so an override declared
    /// in another file blocks the change.
    pub fn with_registry(php_version: Option<Version>, class_registry: Option<Arc<Registry>>) -> Self {
        AddMethodNullableReturnType {
            php_version,
            class_registry,
        }
    }
}

impl Rule for AddMethodNullableReturnType {
    fn name(&self) -> &'static str {
        "add-method-nullable-return-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 1)))
        {
            return false;
        }
        let false_type_allowed = self
            .php_version
            .is_none_or(|version| !version.less(&Version::new(8, 2)));
        let built;
        let class_registry = match &self.class_registry {
            Some(class_registry) => class_registry.as_ref(),
            None => {
                built = methodreturn::file_registry(root);
                &built
            }
        };
        let mut changed = false;
        methodreturn::type_overridable_methods(context.arena, root, class_registry, &mut |returns, body| {
            if methodreturn::contains_yield(body) {
                return None;
            }
            let type_name = resolve_nullable(returns, false_type_allowed);
            changed |= type_name.is_some();
            type_name
        });
        changed
    }
}

/// Requires at least one `null` return and every other return to share one
/// type.
fn resolve_nullable(returns: &[&StmtReturn<'_>], false_type_allowed: bool) -> Option<String> {
    let mut has_null = false;
    let mut only_false = true;
    let mut type_name: Option<&str> = None;
    for return_node in returns {
        let expr = return_node.expr.as_ref()?;
        if is_constant(expr, "null") {
            has_null = true;
            continue;
        }
        let return_type = classify(expr)?;
        if type_name.is_some_and(|type_name| type_name != return_type) {
            return None;
        }
        type_name = Some(return_type);
        only_false = only_false && boolexpr::is_false(expr);
    }
    let type_name = type_name.filter(|_| has_null)?;
    if only_false && false_type_allowed {
        return Some("?false".to_string());
    }
    Some(format!("?{type_name}"))
}

/// The type an expression's syntax fixes.
fn classify(expr: &Node<'_>) -> Option<&'static str> {
    match expr {
        Node::ScalarLnumber(_) => Some("int"),
        Node::ScalarDnumber(_) => Some("float"),
        Node::ScalarString(_) | Node::ScalarEncapsed(_) | Node::ScalarHeredoc(_) => Some("string"),
        Node::ExprArray(_) => Some("array"),
        _ => boolexpr::is_bool(expr).then_some("bool"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn method(visibility: &str, params: &str, return_type: &str, body: &str) -> String {
        format!(
            "<?php\nclass Repository\n{{\n    {visibility}function handle({params}){return_type}\n    {{\n        {body}\n    }}\n}}"
        )
    }

    fn check(source: &str, expected: &str, php_version: Option<Version>) {
        assert_rule(
            &AddMethodNullableReturnType::with_registry(php_version, None),
            source,
            expected,
        );
    }

    #[test]
    fn types_int_from_null_and_an_int_literal() {
        check(
            &method(
                "public ",
                "$value",
                "",
                "if ($value) { return null; }\n        return 1;",
            ),
            &method(
                "public ",
                "$value",
                ": ?int",
                "if ($value) { return null; }\n        return 1;",
            ),
            None,
        );
    }

    #[test]
    fn types_bool_from_null_and_a_comparison() {
        check(
            &method(
                "private ",
                "$value",
                "",
                "if ($value === null) { return null; }\n        return $value > 5;",
            ),
            &method(
                "private ",
                "$value",
                ": ?bool",
                "if ($value === null) { return null; }\n        return $value > 5;",
            ),
            None,
        );
    }

    #[test]
    fn types_false_from_null_and_only_false_on_php_8_2() {
        check(
            &method(
                "public ",
                "$value",
                "",
                "if ($value) { return null; }\n        return false;",
            ),
            &method(
                "public ",
                "$value",
                ": ?false",
                "if ($value) { return null; }\n        return false;",
            ),
            None,
        );
    }

    #[test]
    fn types_string_from_null_and_strings() {
        check(
            &method(
                "protected ",
                "$value",
                "",
                "if ($value) { return \"x{$value}\"; }\n        return null;",
            ),
            &method(
                "protected ",
                "$value",
                ": ?string",
                "if ($value) { return \"x{$value}\"; }\n        return null;",
            ),
            None,
        );
    }

    #[test]
    fn leaves_only_null_untouched() {
        let source = method("public ", "$value", "", "return null;");
        check(&source, &source, None);
    }

    #[test]
    fn leaves_a_method_without_null_untouched() {
        let source = method("public ", "$value", "", "if ($value) { return 2; }\n        return 1;");
        check(&source, &source, None);
    }

    #[test]
    fn leaves_an_unknown_value_next_to_null_untouched() {
        let source = method(
            "public ",
            "$value",
            "",
            "if ($value) { return $this->value; }\n        return null;",
        );
        check(&source, &source, None);
    }

    #[test]
    fn leaves_two_different_types_next_to_null_untouched() {
        let source = method(
            "public ",
            "$value",
            "",
            "if ($value) { return 'x'; }\n        if (!$value) { return 1; }\n        return null;",
        );
        check(&source, &source, None);
    }

    #[test]
    fn leaves_a_public_method_a_subclass_overrides_untouched() {
        let source = r#"<?php
class Repository
{
    public function handle($value)
    {
        if ($value) { return null; }
        return 1;
    }
}
class SpecialRepository extends Repository
{
    public function handle($value)
    {
        return 'x';
    }
}"#;
        check(source, source, None);
    }

    #[test]
    fn skips_below_php71() {
        let source = method(
            "public ",
            "$value",
            "",
            "if ($value) { return null; }\n        return 1;",
        );
        check(&source, &source, Some(Version::new(7, 0)));
    }

    #[test]
    fn types_nullable_bool_for_false_below_php82() {
        check(
            &method(
                "public ",
                "$value",
                "",
                "if ($value) { return null; }\n        return false;",
            ),
            &method(
                "public ",
                "$value",
                ": ?bool",
                "if ($value) { return null; }\n        return false;",
            ),
            Some(Version::new(8, 1)),
        );
    }
}
