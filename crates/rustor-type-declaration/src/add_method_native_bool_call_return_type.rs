//! Adds a `bool` return type to a method or function when every return yields a call to a
//! native function that always returns bool, another expression that is bool
//! by its syntax or a true/false literal, with at least one return that is not
//! a literal. A `@return bool` tag the native type now restates is removed.
//! Requires PHP 7.0+.
//!
//! A public or protected method is held back when its hierarchy cannot be
//! proven; unlike in Rector, also when a child class override would not fit the type.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Arena, Node, StmtClassMethod, StmtFunction, StmtReturn};
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::boolexpr;
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::methodreturn;
use rustor_base::rule::internal::nativefunction;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};

const CONST_AND_STRICT_RECTOR: &str = "BoolReturnTypeFromBooleanConstAndStrictReturnsRector";
const STRICT_RECTOR: &str = "BoolReturnTypeFromBooleanStrictReturnsRector";

/// Types methods returning native bool calls.
#[derive(Default)]
pub struct AddMethodNativeBoolCallReturnType {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
    /// Whether a true/false literal must be among the returns, or must not be, when only one of the Rector
    /// rules is picked.
    literal_return: Option<bool>,
}

impl AddMethodNativeBoolCallReturnType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddMethodNativeBoolCallReturnType {
            php_version,
            ..Default::default()
        }
    }

    /// Resolves the hierarchy against project-wide data, so a parent declared
    /// in another file is read.
    pub fn with_registry(php_version: Option<Version>, class_registry: Option<Arc<Registry>>) -> Self {
        AddMethodNativeBoolCallReturnType {
            php_version,
            class_registry,
            literal_return: None,
        }
    }
}

impl Rule for AddMethodNativeBoolCallReturnType {
    fn name(&self) -> &'static str {
        "add-method-native-bool-call-return-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        let built;
        let class_registry = match &self.class_registry {
            Some(class_registry) => class_registry.as_ref(),
            None => {
                built = methodreturn::file_registry(root);
                &built
            }
        };
        let untyped_methods = collect_untyped_methods(root);
        let mut changed = false;
        methodreturn::type_overridable_methods(context.arena, root, class_registry, &mut |returns, _| {
            let type_name = self.are_typed_returns(returns).then(|| "bool".to_string());
            changed |= type_name.is_some();
            type_name
        });
        inspect_mut(root, &mut |node| {
            if let Node::StmtClassMethod(method) = node
                && method.return_type.is_some()
                && untyped_methods.contains(&std::ptr::from_ref(&**method))
            {
                remove_return_bool_tag(context.arena, method);
            }
            if let Node::StmtFunction(function) = node
                && function.return_type.is_none()
                && self.is_bool_function(function)
            {
                function.return_type = Some(methodreturn::type_identifier(context.arena, "bool"));
                changed = true;
            }
            true
        });
        changed
    }

    fn only_rector_rules(&mut self, rector_rules: &[String]) {
        let with_literal = rector_rules.iter().any(|rule| rule == CONST_AND_STRICT_RECTOR);
        let without_literal = rector_rules.iter().any(|rule| rule == STRICT_RECTOR);
        self.literal_return = (with_literal != without_literal).then_some(with_literal);
    }
}

impl AddMethodNativeBoolCallReturnType {
    /// Whether the function never falls off the end and its returns are typed, as for a method.
    fn is_bool_function(&self, function: &StmtFunction<'_>) -> bool {
        let Some(statements) = function.stmts.as_deref() else {
            return false;
        };
        if !statements.last().is_some_and(methodreturn::always_returns) {
            return false;
        }
        let returns: Vec<_> = statements.iter().flat_map(methodreturn::collect_returns).collect();
        self.are_typed_returns(&returns)
    }

    /// Whether the returns are bool, with or without a literal as the picked Rector rule asks.
    fn are_typed_returns(&self, returns: &[&StmtReturn<'_>]) -> bool {
        are_bool_returns(returns)
            && self.literal_return.is_none_or(|literal_return| {
                returns.iter().any(|return_node| is_literal(return_node)) == literal_return
            })
    }
}

/// Every method without a return type, so the ones this rule types can be
/// found afterwards.
fn collect_untyped_methods<'a>(root: &Node<'a>) -> HashSet<*const StmtClassMethod<'a>> {
    let mut methods = HashSet::new();
    inspect(root, &mut |node| {
        if let Node::StmtClassMethod(method) = node
            && method.return_type.is_none()
        {
            methods.insert(std::ptr::from_ref(&**method));
        }
        true
    });
    methods
}

/// Drops a `@return bool` tag the native type now restates. A tag carrying a
/// description is kept, so no prose is lost.
fn remove_return_bool_tag<'a>(arena: &'a Arena, method: &mut StmtClassMethod<'a>) {
    let Some(carrier) = docblock::leading_token_mut(method) else {
        return;
    };
    let Some((doc_index, comment)) = docblock::doc_comment(Some(carrier)) else {
        return;
    };
    let mut kept = Vec::new();
    let mut removed = false;
    for line in comment.split('\n') {
        if !removed
            && let Some(return_tag) = docblock::parse_return_line(line)
            && return_tag.description.is_empty()
            && is_bool_type(&return_tag.r#type)
        {
            removed = true;
            continue;
        }
        kept.push(line);
    }
    if removed {
        docblock::update(arena, carrier, doc_index, &docblock::tidy(&kept.join("\n")));
    }
}

fn is_bool_type(type_text: &str) -> bool {
    type_text.eq_ignore_ascii_case("bool") || type_text.eq_ignore_ascii_case("boolean")
}

/// Requires every return to be bool and at least one not to be a literal;
/// literal-only methods are left to add-private-method-bool-return-type.
fn are_bool_returns(returns: &[&StmtReturn<'_>]) -> bool {
    let is_bool = |return_node: &&StmtReturn<'_>| return_node.expr.as_ref().and_then(classify_bool_return).is_some();
    !returns.is_empty() && returns.iter().all(is_bool) && !returns.iter().all(|return_node| is_literal(return_node))
}

fn is_literal(return_node: &StmtReturn<'_>) -> bool {
    return_node
        .expr
        .as_ref()
        .is_some_and(|expr| boolexpr::is_true(expr) || boolexpr::is_false(expr))
}

/// Maps a native bool function call, a syntactically bool expression or a
/// true/false literal to `bool`.
fn classify_bool_return(expr: &Node<'_>) -> Option<&'static str> {
    let is_bool = match expr {
        Node::ExprFunctionCall(_) => nativefunction::is_bool_call(expr),
        _ => boolexpr::is_bool(expr),
    };
    is_bool.then_some("bool")
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{assert_rule, assert_rule_as};

    fn method(visibility: &str, return_type: &str, body: &str) -> String {
        format!(
            "<?php\nclass Repository\n{{\n    {visibility}function handle($field){return_type}\n    {{\n        {body}\n    }}\n}}"
        )
    }

    fn check(source: &str, expected: &str) {
        assert_rule(&AddMethodNativeBoolCallReturnType::default(), source, expected);
    }

    fn check_for(rector_rule: &str, source: &str, expected: &str) {
        let mut rule = AddMethodNativeBoolCallReturnType::default();
        rule.only_rector_rules(&[rector_rule.to_string()]);
        assert_rule(&rule, source, expected);
    }

    #[test]
    fn types_only_returns_mixed_with_a_literal_for_bool_from_const_and_strict_returns() {
        let strict = "if ($field) {\n            return true;\n        }\n        return is_string($field);";
        check_for(
            "BoolReturnTypeFromBooleanConstAndStrictReturnsRector",
            &method("public ", "", strict),
            &method("public ", ": bool", strict),
        );
        let only_strict = "return is_string($field);";
        check_for(
            "BoolReturnTypeFromBooleanConstAndStrictReturnsRector",
            &method("public ", "", only_strict),
            &method("public ", "", only_strict),
        );
    }

    #[test]
    fn types_only_returns_without_a_literal_for_bool_from_strict_returns() {
        let mixed = "if ($field) {\n            return true;\n        }\n        return is_string($field);";
        check_for(
            "BoolReturnTypeFromBooleanStrictReturnsRector",
            &method("public ", "", mixed),
            &method("public ", "", mixed),
        );
        let only_strict = "return is_string($field);";
        check_for(
            "BoolReturnTypeFromBooleanStrictReturnsRector",
            &method("public ", "", only_strict),
            &method("public ", ": bool", only_strict),
        );
    }

    #[test]
    fn types_bool_from_property_exists_on_a_protected_method() {
        check(
            &method("protected ", "", "return property_exists($entity, 'is_deleted');"),
            &method("protected ", ": bool", "return property_exists($entity, 'is_deleted');"),
        );
    }

    #[test]
    fn types_bool_from_in_array_on_a_public_method() {
        check(
            &method("public ", "", "return in_array($field, ['a', 'b'], true);"),
            &method("public ", ": bool", "return in_array($field, ['a', 'b'], true);"),
        );
    }

    #[test]
    fn types_bool_on_a_private_method() {
        check(
            &method("private ", "", "return is_string($field);"),
            &method("private ", ": bool", "return is_string($field);"),
        );
    }

    #[test]
    fn types_a_method_with_no_visibility_modifier_which_is_public_in_php() {
        check(
            &method("", "", "return is_numeric($field);"),
            &method("", ": bool", "return is_numeric($field);"),
        );
    }

    #[test]
    fn matches_a_root_qualified_and_differently_cased_name() {
        check(
            &method("public ", "", "return \\Method_Exists($this, $field);"),
            &method("public ", ": bool", "return \\Method_Exists($this, $field);"),
        );
    }

    #[test]
    fn types_bool_when_calls_mix_with_true_false_literals() {
        check(
            &method(
                "public ",
                "",
                "if (!$field) { return false; }\n        return array_key_exists($field, $this->data);",
            ),
            &method(
                "public ",
                ": bool",
                "if (!$field) { return false; }\n        return array_key_exists($field, $this->data);",
            ),
        );
    }

    #[test]
    fn types_bool_when_a_comparison_mixes_with_a_true_literal() {
        check(
            &method(
                "public ",
                "",
                "if ($field === []) { return true; }\n        return count($field) > 0;",
            ),
            &method(
                "public ",
                ": bool",
                "if ($field === []) { return true; }\n        return count($field) > 0;",
            ),
        );
    }

    #[test]
    fn types_bool_from_empty_isset_and_negation() {
        check(
            &method(
                "public ",
                "",
                "if (empty($field)) { return !$this->flag; }\n        return isset($field['a']);",
            ),
            &method(
                "public ",
                ": bool",
                "if (empty($field)) { return !$this->flag; }\n        return isset($field['a']);",
            ),
        );
    }

    #[test]
    fn leaves_untyped_when_a_literal_mixes_with_a_plain_variable() {
        check(
            &method("public ", "", "if ($field) { return true; }\n        return $field;"),
            &method("public ", "", "if ($field) { return true; }\n        return $field;"),
        );
    }

    #[test]
    fn leaves_a_method_returning_only_true_false_literals_untouched() {
        check(
            &method("public ", "", "if ($field) { return true; }\n        return false;"),
            &method("public ", "", "if ($field) { return true; }\n        return false;"),
        );
    }

    #[test]
    fn leaves_a_function_that_does_not_always_return_bool_untouched() {
        check(
            &method("public ", "", "return strpos($field, 'x');"),
            &method("public ", "", "return strpos($field, 'x');"),
        );
    }

    #[test]
    fn leaves_a_namespaced_function_untouched() {
        check(
            &method("public ", "", "return Foo\\is_string($field);"),
            &method("public ", "", "return Foo\\is_string($field);"),
        );
    }

    #[test]
    fn leaves_a_first_class_callable_untouched() {
        check(
            &method("public ", "", "return is_string(...);"),
            &method("public ", "", "return is_string(...);"),
        );
    }

    #[test]
    fn leaves_untyped_when_another_return_is_not_bool() {
        check(
            &method(
                "public ",
                "",
                "if ($field) { return null; }\n        return is_string($field);",
            ),
            &method(
                "public ",
                "",
                "if ($field) { return null; }\n        return is_string($field);",
            ),
        );
    }

    #[test]
    fn leaves_untyped_when_a_path_falls_through() {
        check(
            &method("public ", "", "if ($field) { return is_string($field); }"),
            &method("public ", "", "if ($field) { return is_string($field); }"),
        );
    }

    #[test]
    fn removes_a_docblock_holding_only_the_restated_return_bool() {
        check(
            r#"<?php
class Repository
{
    /**
     * @return bool
     */
    public function handle($field)
    {
        return is_string($field);
    }
}"#,
            r#"<?php
class Repository
{
    public function handle($field): bool
    {
        return is_string($field);
    }
}"#,
        );
    }

    #[test]
    fn removes_a_restated_return_boolean_and_keeps_the_other_tags() {
        check(
            r#"<?php
class Repository
{
    /**
     * @param string $field
     * @return boolean
     * @throws Exception
     */
    public function handle($field)
    {
        return is_string($field);
    }
}"#,
            r#"<?php
class Repository
{
    /**
     * @param string $field
     * @throws Exception
     */
    public function handle($field): bool
    {
        return is_string($field);
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_return_bool_tag_carrying_a_description() {
        check(
            r#"<?php
class Repository
{
    /**
     * @return bool true when the field is a string
     */
    public function handle($field)
    {
        return is_string($field);
    }
}"#,
            r#"<?php
class Repository
{
    /**
     * @return bool true when the field is a string
     */
    public function handle($field): bool
    {
        return is_string($field);
    }
}"#,
        );
    }

    #[test]
    fn keeps_the_return_bool_tag_on_a_method_left_untyped() {
        check(
            r#"<?php
class Repository
{
    /**
     * @return bool
     */
    public function handle($field)
    {
        return strpos($field, 'x');
    }
}"#,
            r#"<?php
class Repository
{
    /**
     * @return bool
     */
    public function handle($field)
    {
        return strpos($field, 'x');
    }
}"#,
        );
    }

    #[test]
    fn skips_a_public_method_a_same_file_subclass_overrides() {
        check(
            r#"<?php
class Repository
{
    public function has($field)
    {
        return is_string($field);
    }
}
class SpecialRepository extends Repository
{
    public function has($field)
    {
        return 1;
    }
}"#,
            r#"<?php
class Repository
{
    public function has($field)
    {
        return is_string($field);
    }
}
class SpecialRepository extends Repository
{
    public function has($field)
    {
        return 1;
    }
}"#,
        );
    }

    #[test]
    fn types_a_protected_method_a_trait_declares() {
        check(
            r#"<?php
trait HasTrait
{
    protected function has($field)
    {
        return is_string($field);
    }
}"#,
            r#"<?php
trait HasTrait
{
    protected function has($field): bool
    {
        return is_string($field);
    }
}"#,
        );
    }

    #[test]
    fn skips_below_php70() {
        let source = method("public ", "", "return is_string($field);");
        assert_rule_as(
            &AddMethodNativeBoolCallReturnType::new(Some(Version::new(5, 6))),
            Version::new(5, 6),
            &source,
            &source,
        );
    }

    #[test]
    fn types_conditionally_declared_polyfill_functions() {
        let source = |return_type: &str| {
            format!(
                "<?php\nif (!function_exists('str_ends_with')) {{\n    function str_ends_with($haystack, $needle){return_type}\n    {{\n        return $needle !== '' && substr($haystack, -strlen($needle)) === (string)$needle;\n    }}\n}}\n\nfunction array_is_list(array $arr){return_type}\n{{\n    if ($arr === []) {{\n        return true;\n    }}\n    return array_keys($arr) === range(0, count($arr) - 1);\n}}"
            )
        };
        check(&source(""), &source(": bool"));
    }

    #[test]
    fn leaves_functions_falling_off_the_end_or_returning_only_literals_untouched() {
        let source = "<?php\nfunction maybe($a)\n{\n    if ($a) {\n        return $a === 1;\n    }\n}\n\nfunction always()\n{\n    return true;\n}\n\nfunction mixed($a)\n{\n    if ($a) {\n        return $a === 1;\n    }\n    return $a;\n}";
        check(source, source);
    }
}
