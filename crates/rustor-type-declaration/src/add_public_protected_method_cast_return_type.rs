//! Adds a scalar return type to a public or protected method when every return
//! is a cast of the same kind: a cast forces its result's type, whatever the
//! operand. Requires PHP 7.0+. A method whose hierarchy cannot be proven is
//! held back; unlike in Rector, also when a child class override would not fit the type.

use std::sync::Arc;

use php_parser::ast::{Node, StmtClassMethod};
use php_parser::version::Version;

use crate::add_private_method_cast_return_type::{classify_cast_return, type_object_casts};
use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::methodreturn;
use rustor_base::rule::internal::nodeutil::{has_modifier, is_return_type_forbidden};

/// Types public and protected methods returning casts.
#[derive(Default)]
pub struct AddPublicProtectedMethodCastReturnType {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
}

impl AddPublicProtectedMethodCastReturnType {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_version(php_version: Version) -> Self {
        AddPublicProtectedMethodCastReturnType {
            php_version: Some(php_version),
            ..Self::default()
        }
    }

    /// Resolves the hierarchy against project-wide data, so a parent declared
    /// in another file is read.
    pub fn with_registry(php_version: Option<Version>, class_registry: Arc<Registry>) -> Self {
        AddPublicProtectedMethodCastReturnType {
            php_version,
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for AddPublicProtectedMethodCastReturnType {
    fn name(&self) -> &'static str {
        "add-public-protected-method-cast-return-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        let object_type_allowed = self
            .php_version
            .is_none_or(|version| !version.less(&Version::new(7, 2)));
        let built;
        let class_registry = match &self.class_registry {
            Some(class_registry) => class_registry.as_ref(),
            None => {
                built = methodreturn::file_registry(root);
                &built
            }
        };
        let is_typable = methodreturn::overridable_gate(root, class_registry);
        let check = methodreturn::OverrideCheck::new(root, class_registry);
        // no visibility modifier means public; the constructor family cannot carry a return type
        let mut accept = |method: &StmtClassMethod<'a>| {
            !has_modifier(method, "private") && !is_return_type_forbidden(method) && is_typable(method)
        };
        let typed_objects = object_type_allowed
            && type_object_casts(context.arena, root, &mut |method| {
                accept(method) && check.fits(method, "object")
            });
        let mut resolve = methodreturn::every_return(|expr| classify_cast_return(expr?, object_type_allowed));
        methodreturn::type_methods_checked(context.arena, root, &mut accept, &check, &mut resolve) || typed_objects
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn public_method(body: &str) -> String {
        method("public ", "", body)
    }

    fn public_method_typed(body: &str, return_type: &str) -> String {
        method("public ", return_type, body)
    }

    fn protected_method(body: &str) -> String {
        method("protected ", "", body)
    }

    fn protected_method_typed(body: &str, return_type: &str) -> String {
        method("protected ", return_type, body)
    }

    fn private_method(body: &str) -> String {
        method("private ", "", body)
    }

    fn no_modifier_method(body: &str) -> String {
        method("", "", body)
    }

    fn no_modifier_method_typed(body: &str, return_type: &str) -> String {
        method("", return_type, body)
    }

    fn method(visibility: &str, return_type: &str, body: &str) -> String {
        format!(
            "<?php\nclass Repository\n{{\n    {visibility}function handle($field){return_type}\n    {{\n        {body}\n    }}\n}}"
        )
    }

    #[test]
    fn types_int_from_an_int_cast_on_a_public_method() {
        assert_rule(
            &AddPublicProtectedMethodCastReturnType::new(),
            &public_method("return (int) $result[0][$field];"),
            &public_method_typed("return (int) $result[0][$field];", ": int"),
        );
    }

    #[test]
    fn types_string_from_a_string_cast_on_a_public_method() {
        assert_rule(
            &AddPublicProtectedMethodCastReturnType::new(),
            &public_method("return (string) $x;"),
            &public_method_typed("return (string) $x;", ": string"),
        );
    }

    #[test]
    fn types_array_from_an_array_cast_on_a_protected_method() {
        assert_rule(
            &AddPublicProtectedMethodCastReturnType::new(),
            &protected_method("return (array) $x;"),
            &protected_method_typed("return (array) $x;", ": array"),
        );
    }

    #[test]
    fn types_float_from_a_double_cast() {
        assert_rule(
            &AddPublicProtectedMethodCastReturnType::new(),
            &public_method("return (float) $x;"),
            &public_method_typed("return (float) $x;", ": float"),
        );
    }

    #[test]
    fn types_bool_from_a_bool_cast() {
        assert_rule(
            &AddPublicProtectedMethodCastReturnType::new(),
            &public_method("return (bool) $x;"),
            &public_method_typed("return (bool) $x;", ": bool"),
        );
    }

    #[test]
    fn types_object_from_an_object_cast_which_passes_an_object_operand_through() {
        assert_rule(
            &AddPublicProtectedMethodCastReturnType::new(),
            &public_method("return (object) $x;"),
            &public_method_typed("return (object) $x;", ": object"),
        );
    }

    #[test]
    fn types_a_method_with_no_visibility_modifier_which_is_public_in_php() {
        assert_rule(
            &AddPublicProtectedMethodCastReturnType::new(),
            &no_modifier_method("return (int) $x;"),
            &no_modifier_method_typed("return (int) $x;", ": int"),
        );
    }

    #[test]
    fn types_int_when_every_return_is_an_int_cast() {
        assert_rule(
            &AddPublicProtectedMethodCastReturnType::new(),
            &public_method("if ($x) { return (int) $a; }\n        return (int) $b;"),
            &public_method_typed("if ($x) { return (int) $a; }\n        return (int) $b;", ": int"),
        );
    }

    #[test]
    fn leaves_untyped_when_casts_disagree() {
        assert_rule(
            &AddPublicProtectedMethodCastReturnType::new(),
            &public_method("if ($x) { return (int) $a; }\n        return (string) $b;"),
            &public_method("if ($x) { return (int) $a; }\n        return (string) $b;"),
        );
    }

    #[test]
    fn leaves_a_non_cast_return_untouched() {
        assert_rule(
            &AddPublicProtectedMethodCastReturnType::new(),
            &public_method("return $x;"),
            &public_method("return $x;"),
        );
    }

    #[test]
    fn leaves_untyped_when_a_path_falls_through() {
        assert_rule(
            &AddPublicProtectedMethodCastReturnType::new(),
            &public_method("if ($x) { return (int) $a; }"),
            &public_method("if ($x) { return (int) $a; }"),
        );
    }

    #[test]
    fn types_object_when_a_path_falls_through() {
        assert_rule(
            &AddPublicProtectedMethodCastReturnType::new(),
            &public_method("if ($x) { return (object) $x; }"),
            &public_method_typed("if ($x) { return (object) $x; }", ": object"),
        );
    }

    #[test]
    fn leaves_a_private_object_cast_to_the_sibling_private_rule() {
        assert_rule(
            &AddPublicProtectedMethodCastReturnType::new(),
            &private_method("return (object) $x;"),
            &private_method("return (object) $x;"),
        );
    }

    #[test]
    fn leaves_a_private_method_to_the_sibling_private_rule() {
        assert_rule(
            &AddPublicProtectedMethodCastReturnType::new(),
            &private_method("return (int) $x;"),
            &private_method("return (int) $x;"),
        );
    }

    #[test]
    fn skips_a_public_method_a_same_file_subclass_overrides() {
        assert_rule(
            &AddPublicProtectedMethodCastReturnType::new(),
            r#"<?php
class Repository
{
    public function number()
    {
        return (int) $x;
    }
}
class SpecialRepository extends Repository
{
    public function number()
    {
        return 'not an int';
    }
}"#,
            r#"<?php
class Repository
{
    public function number()
    {
        return (int) $x;
    }
}
class SpecialRepository extends Repository
{
    public function number()
    {
        return 'not an int';
    }
}"#,
        );
    }

    #[test]
    fn types_a_protected_method_a_trait_declares() {
        assert_rule(
            &AddPublicProtectedMethodCastReturnType::new(),
            r#"<?php
trait NumberTrait
{
    protected function number()
    {
        return (int) $x;
    }
}"#,
            r#"<?php
trait NumberTrait
{
    protected function number(): int
    {
        return (int) $x;
    }
}"#,
        );
    }

    #[test]
    fn skips_object_cast_below_php72() {
        let source = public_method("return (object) $x;");
        assert_rule(
            &AddPublicProtectedMethodCastReturnType::with_version(Version::new(7, 1)),
            &source,
            &source,
        );
    }

    #[test]
    fn skips_below_php70() {
        let source = public_method("return (array) $x;");
        assert_rule(
            &AddPublicProtectedMethodCastReturnType::with_version(Version::new(5, 6)),
            &source,
            &source,
        );
    }
}
