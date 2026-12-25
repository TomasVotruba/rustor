//! Adds an `array` return type to a public or protected method when every
//! return yields a direct array literal, or the body itself returns one and every other return is an array.
//! Requires PHP 7.0+. A method a subclass
//! overrides, or whose hierarchy cannot be proven, is held back to avoid a fatal
//! incompatible-declaration error.

use std::sync::Arc;

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docclass::ClassHierarchy;
use rustor_base::rule::internal::methodreturn;
use rustor_base::rule::internal::nodeutil::{has_modifier, is_return_type_forbidden};

/// Types public and protected methods returning array literals.
#[derive(Default)]
pub struct AddPublicProtectedMethodArrayLiteralReturnType {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
}

impl AddPublicProtectedMethodArrayLiteralReturnType {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves subclasses against project-wide data, so an override declared
    /// in another file blocks the change.
    pub fn with_registry(php_version: Option<Version>, class_registry: Arc<Registry>) -> Self {
        AddPublicProtectedMethodArrayLiteralReturnType {
            php_version,
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for AddPublicProtectedMethodArrayLiteralReturnType {
    fn name(&self) -> &'static str {
        "add-public-protected-method-array-literal-return-type"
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
        let check = methodreturn::OverrideCheck::new(root, class_registry);
        let is_typable = methodreturn::overridable_gate_excusing(root, class_registry, &check);
        let signatures = ClassHierarchy::signatures(class_registry);
        let flow = context.types(root, signatures);
        let mut resolve = methodreturn::direct_array_return(flow);
        methodreturn::type_methods_checked(
            context.arena,
            root,
            // no visibility modifier means public; the constructor family cannot carry a return type
            &mut |method| !has_modifier(method, "private") && !is_return_type_forbidden(method) && is_typable(method),
            &|method, type_name| check.fits(method, type_name, class_registry),
            &mut resolve,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn types_a_public_method_returning_an_array_literal() {
        assert_rule(
            &AddPublicProtectedMethodArrayLiteralReturnType::new(),
            r#"<?php
class Repository
{
    public function items()
    {
        return [1, 2, 3];
    }
}"#,
            r#"<?php
class Repository
{
    public function items(): array
    {
        return [1, 2, 3];
    }
}"#,
        );
    }

    #[test]
    fn types_a_method_returning_an_array_literal_itself_and_arrays_elsewhere() {
        let method = |return_type: &str| {
            format!(
                r#"<?php
class Repository
{{
    public function items(array $context, $data){return_type}
    {{
        if (isset($context['stream'])) {{
            return $context;
        }}

        if ($data !== false && is_array($data)) {{
            return $data;
        }}

        return ['stream' => $context];
    }}
}}"#
            )
        };
        assert_rule(
            &AddPublicProtectedMethodArrayLiteralReturnType::new(),
            &method(""),
            &method(": array"),
        );
    }

    #[test]
    fn leaves_an_array_literal_next_to_an_unknown_value_untouched() {
        let bodies = [
            "if ($data) { return $data; } return [];",
            "if ($data) { return []; } return $context;",
            "if ($data) { return null; } return [];",
        ];
        for body in bodies {
            let source = format!(
                "<?php\nclass Repository\n{{\n    public function items(array $context, $data)\n    {{\n        {body}\n    }}\n}}"
            );
            assert_rule(&AddPublicProtectedMethodArrayLiteralReturnType::new(), &source, &source);
        }
    }

    #[test]
    fn leaves_a_method_of_an_abstract_class_untouched() {
        let source =
            "<?php\nabstract class Repository\n{\n    public function items()\n    {\n        return [1];\n    }\n}";
        assert_rule(&AddPublicProtectedMethodArrayLiteralReturnType::new(), source, source);
    }

    #[test]
    fn types_a_protected_method_returning_an_array_literal() {
        assert_rule(
            &AddPublicProtectedMethodArrayLiteralReturnType::new(),
            r#"<?php
class Repository
{
    protected function items()
    {
        return array(1, 2);
    }
}"#,
            r#"<?php
class Repository
{
    protected function items(): array
    {
        return array(1, 2);
    }
}"#,
        );
    }

    #[test]
    fn types_a_method_returning_array_literals_from_every_case_of_a_switch_with_a_default() {
        assert_rule(
            &AddPublicProtectedMethodArrayLiteralReturnType::new(),
            r#"<?php
class Currency
{
    public function config()
    {
        switch (strtolower($this->currency)) {
            case 'eur': // fall-through
            case 'euro':
                return ['currency_code' => 'EUR'];

            case 'usd':
                return ['currency_code' => 'USD'];

            default:
                return ['currency_code' => $this->currency];
        }
    }
}"#,
            r#"<?php
class Currency
{
    public function config(): array
    {
        switch (strtolower($this->currency)) {
            case 'eur': // fall-through
            case 'euro':
                return ['currency_code' => 'EUR'];

            case 'usd':
                return ['currency_code' => 'USD'];

            default:
                return ['currency_code' => $this->currency];
        }
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_switch_without_a_default_untouched() {
        assert_rule(
            &AddPublicProtectedMethodArrayLiteralReturnType::new(),
            r#"<?php
class Currency
{
    public function config($code)
    {
        switch ($code) {
            case 'eur':
                return ['currency_code' => 'EUR'];
            case 'usd':
                return ['currency_code' => 'USD'];
        }
    }
}"#,
            r#"<?php
class Currency
{
    public function config($code)
    {
        switch ($code) {
            case 'eur':
                return ['currency_code' => 'EUR'];
            case 'usd':
                return ['currency_code' => 'USD'];
        }
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_switch_with_a_break_untouched() {
        assert_rule(
            &AddPublicProtectedMethodArrayLiteralReturnType::new(),
            r#"<?php
class Currency
{
    public function config($code)
    {
        switch ($code) {
            case 'eur':
                if ($this->legacy) {
                    break;
                }
                return ['currency_code' => 'EUR'];
            default:
                return [];
        }
    }
}"#,
            r#"<?php
class Currency
{
    public function config($code)
    {
        switch ($code) {
            case 'eur':
                if ($this->legacy) {
                    break;
                }
                return ['currency_code' => 'EUR'];
            default:
                return [];
        }
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_switch_whose_last_case_does_not_return_untouched() {
        assert_rule(
            &AddPublicProtectedMethodArrayLiteralReturnType::new(),
            r#"<?php
class Currency
{
    public function config($code)
    {
        switch ($code) {
            default:
                return [];
            case 'eur':
                $this->log();
        }
    }
}"#,
            r#"<?php
class Currency
{
    public function config($code)
    {
        switch ($code) {
            default:
                return [];
            case 'eur':
                $this->log();
        }
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_private_method_to_the_sibling_private_rule() {
        assert_rule(
            &AddPublicProtectedMethodArrayLiteralReturnType::new(),
            r#"<?php
class Repository
{
    private function items()
    {
        return [1];
    }
}"#,
            r#"<?php
class Repository
{
    private function items()
    {
        return [1];
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_public_method_a_same_file_subclass_overrides_untouched() {
        assert_rule(
            &AddPublicProtectedMethodArrayLiteralReturnType::new(),
            r#"<?php
class Repository
{
    public function items()
    {
        return [1];
    }
}

class ChildRepository extends Repository
{
    public function items()
    {
        return null;
    }
}"#,
            r#"<?php
class Repository
{
    public function items()
    {
        return [1];
    }
}

class ChildRepository extends Repository
{
    public function items()
    {
        return null;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_method_with_a_non_array_return_untouched() {
        assert_rule(
            &AddPublicProtectedMethodArrayLiteralReturnType::new(),
            r#"<?php
class Repository
{
    public function items($flag)
    {
        if ($flag) {
            return [1];
        }
        return null;
    }
}"#,
            r#"<?php
class Repository
{
    public function items($flag)
    {
        if ($flag) {
            return [1];
        }
        return null;
    }
}"#,
        );
    }
}
