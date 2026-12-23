//! Adds a `bool` return type to a private method when every return yields a
//! boolean literal. Requires PHP 7.0+.
//! [`AddPrivateMethodBoolReturnType::public_protected`] builds the sibling typing
//! public and protected methods, held back when they may be overridden.

use std::sync::Arc;

use php_parser::ast::{Node, StmtReturn};
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::methodreturn;
use rustor_base::rule::internal::nodeutil::is_boolean_constant;

/// Types methods returning only `true` or `false`.
#[derive(Default)]
pub struct AddPrivateMethodBoolReturnType {
    php_version: Option<Version>,
    public_protected: bool,
    class_registry: Option<Arc<Registry>>,
    /// Only AddReturnTypeFromTryCatchTypeRector is picked: type only a body with a try and a catch.
    only_try_catch: bool,
}

impl AddPrivateMethodBoolReturnType {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_version(php_version: Version) -> Self {
        AddPrivateMethodBoolReturnType {
            php_version: Some(php_version),
            ..Self::default()
        }
    }

    /// Types public and protected methods, resolving subclasses against the
    /// registry. Without one only same-file subclasses are visible.
    pub fn public_protected(php_version: Option<Version>, class_registry: Option<Arc<Registry>>) -> Self {
        AddPrivateMethodBoolReturnType {
            php_version,
            public_protected: true,
            class_registry,
            only_try_catch: false,
        }
    }
}

impl Rule for AddPrivateMethodBoolReturnType {
    fn name(&self) -> &'static str {
        if self.public_protected {
            "add-public-protected-method-bool-return-type"
        } else {
            "add-private-method-bool-return-type"
        }
    }

    fn needles(&self) -> &'static [&'static str] {
        if self.public_protected {
            &["true", "false"]
        } else {
            &["private"]
        }
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        let mut classify = methodreturn::every_return(classify_boolean_return);
        let mut resolved = false;
        let mut resolve = |returns: &[&StmtReturn<'a>], body: &Node<'a>| {
            let type_name = if self.only_try_catch && !methodreturn::has_try_catch(body) {
                None
            } else {
                classify(returns, body)
            };
            resolved |= type_name.is_some();
            type_name
        };
        if !self.public_protected {
            methodreturn::type_methods(context.arena, root, &mut resolve);
            return resolved;
        }
        let built;
        let class_registry = match &self.class_registry {
            Some(class_registry) => class_registry.as_ref(),
            None => {
                built = methodreturn::file_registry(root);
                &built
            }
        };
        methodreturn::type_public_protected_methods(context.arena, root, class_registry, &mut resolve)
    }

    fn only_rector_rules(&mut self, rector_rules: &[String]) {
        self.only_try_catch = rector_rules == [methodreturn::TRY_CATCH_RECTOR];
    }
}

/// `bool` for a `true` or `false` return.
fn classify_boolean_return(expr: Option<&Node<'_>>) -> Option<&'static str> {
    match expr? {
        Node::ExprConstFetch(node) if is_boolean_constant(node) => Some("bool"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn types_only_a_body_with_a_try_and_a_catch_for_add_return_type_from_try_catch_type() {
        let mut rule = AddPrivateMethodBoolReturnType::new();
        rule.only_rector_rules(&["AddReturnTypeFromTryCatchTypeRector".to_string()]);
        let method = |return_type: &str, body: &str| {
            format!(
                "<?php\nclass Validator\n{{\n    private function isValid(){return_type}\n    {{\n        {body}\n    }}\n}}"
            )
        };
        let catch =
            "try {\n            return true;\n        } catch (\\Exception $e) {\n            return false;\n        }";
        assert_rule(&rule, &method("", catch), &method(": bool", catch));
        assert_rule(&rule, &method("", "return true;"), &method("", "return true;"));
    }

    #[test]
    fn types_a_private_method_returning_true() {
        assert_rule(
            &AddPrivateMethodBoolReturnType::new(),
            r#"<?php
class Validator
{
    private function isValid()
    {
        return true;
    }
}"#,
            r#"<?php
class Validator
{
    private function isValid(): bool
    {
        return true;
    }
}"#,
        );
    }

    #[test]
    fn types_when_every_return_yields_a_boolean_literal() {
        assert_rule(
            &AddPrivateMethodBoolReturnType::new(),
            r#"<?php
class Validator
{
    private function isValid($flag)
    {
        if ($flag) {
            return true;
        }
        return false;
    }
}"#,
            r#"<?php
class Validator
{
    private function isValid($flag): bool
    {
        if ($flag) {
            return true;
        }
        return false;
    }
}"#,
        );
    }

    #[test]
    fn types_a_boolean_literal_in_any_case() {
        assert_rule(
            &AddPrivateMethodBoolReturnType::new(),
            r#"<?php
class Validator
{
    private function isValid()
    {
        return TRUE;
    }
}"#,
            r#"<?php
class Validator
{
    private function isValid(): bool
    {
        return TRUE;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_public_method_untouched() {
        assert_rule(
            &AddPrivateMethodBoolReturnType::new(),
            r#"<?php
class Validator
{
    public function isValid()
    {
        return true;
    }
}"#,
            r#"<?php
class Validator
{
    public function isValid()
    {
        return true;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_protected_method_untouched() {
        assert_rule(
            &AddPrivateMethodBoolReturnType::new(),
            r#"<?php
class Validator
{
    protected function isValid()
    {
        return true;
    }
}"#,
            r#"<?php
class Validator
{
    protected function isValid()
    {
        return true;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_method_that_already_declares_a_return_type_untouched() {
        assert_rule(
            &AddPrivateMethodBoolReturnType::new(),
            r#"<?php
class Validator
{
    private function isValid(): int
    {
        return true;
    }
}"#,
            r#"<?php
class Validator
{
    private function isValid(): int
    {
        return true;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_method_with_a_non_boolean_return_untouched() {
        assert_rule(
            &AddPrivateMethodBoolReturnType::new(),
            r#"<?php
class Validator
{
    private function isValid($flag)
    {
        if ($flag) {
            return true;
        }
        return null;
    }
}"#,
            r#"<?php
class Validator
{
    private function isValid($flag)
    {
        if ($flag) {
            return true;
        }
        return null;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_method_returning_a_comparison_expression_untouched() {
        assert_rule(
            &AddPrivateMethodBoolReturnType::new(),
            r#"<?php
class Validator
{
    private function isValid($count)
    {
        return $count > 0;
    }
}"#,
            r#"<?php
class Validator
{
    private function isValid($count)
    {
        return $count > 0;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_method_with_a_bare_return_untouched() {
        assert_rule(
            &AddPrivateMethodBoolReturnType::new(),
            r#"<?php
class Validator
{
    private function isValid($flag)
    {
        if ($flag) {
            return;
        }
        return true;
    }
}"#,
            r#"<?php
class Validator
{
    private function isValid($flag)
    {
        if ($flag) {
            return;
        }
        return true;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_method_that_falls_through_a_conditional_return_untouched() {
        assert_rule(
            &AddPrivateMethodBoolReturnType::new(),
            r#"<?php
class Validator
{
    private function isValid($flag)
    {
        if ($flag) {
            return true;
        }
    }
}"#,
            r#"<?php
class Validator
{
    private function isValid($flag)
    {
        if ($flag) {
            return true;
        }
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_method_with_no_return_untouched() {
        assert_rule(
            &AddPrivateMethodBoolReturnType::new(),
            r#"<?php
class Validator
{
    private function isValid()
    {
        $noop = true;
    }
}"#,
            r#"<?php
class Validator
{
    private function isValid()
    {
        $noop = true;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_method_returning_another_constant_untouched() {
        assert_rule(
            &AddPrivateMethodBoolReturnType::new(),
            r#"<?php
class Validator
{
    private function isValid()
    {
        return self::ENABLED;
    }
}"#,
            r#"<?php
class Validator
{
    private function isValid()
    {
        return self::ENABLED;
    }
}"#,
        );
    }

    #[test]
    fn ignores_returns_inside_a_nested_closure() {
        assert_rule(
            &AddPrivateMethodBoolReturnType::new(),
            r#"<?php
class Validator
{
    private function isValid()
    {
        $callback = function () {
            return true;
        };
        return $callback;
    }
}"#,
            r#"<?php
class Validator
{
    private function isValid()
    {
        $callback = function () {
            return true;
        };
        return $callback;
    }
}"#,
        );
    }

    #[test]
    fn public_protected_types_a_public_method_of_a_final_class() {
        assert_rule(
            &AddPrivateMethodBoolReturnType::public_protected(None, None),
            r#"<?php
final class Validator
{
    public function isValid($flag)
    {
        if ($flag) {
            return false;
        }
        return true;
    }
}"#,
            r#"<?php
final class Validator
{
    public function isValid($flag): bool
    {
        if ($flag) {
            return false;
        }
        return true;
    }
}"#,
        );
    }

    #[test]
    fn public_protected_leaves_a_method_a_subclass_overrides_untouched() {
        assert_rule(
            &AddPrivateMethodBoolReturnType::public_protected(None, None),
            r#"<?php
class Validator
{
    public function isValid()
    {
        return true;
    }
}
class Child extends Validator
{
    public function isValid()
    {
        return 1;
    }
}"#,
            r#"<?php
class Validator
{
    public function isValid()
    {
        return true;
    }
}
class Child extends Validator
{
    public function isValid()
    {
        return 1;
    }
}"#,
        );
    }

    #[test]
    fn public_protected_leaves_a_private_method_to_the_private_rule() {
        assert_rule(
            &AddPrivateMethodBoolReturnType::public_protected(None, None),
            r#"<?php
final class Validator
{
    private function isValid()
    {
        return true;
    }
}"#,
            r#"<?php
final class Validator
{
    private function isValid()
    {
        return true;
    }
}"#,
        );
    }

    #[test]
    fn skips_below_php70() {
        let source = "<?php\nclass Validator\n{\n    private function isValid()\n    {\n        return true;\n    }\n}";
        assert_rule(
            &AddPrivateMethodBoolReturnType::with_version(Version::new(5, 6)),
            source,
            source,
        );
    }
}
