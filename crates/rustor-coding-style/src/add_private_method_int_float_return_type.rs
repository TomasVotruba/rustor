//! Adds an `int` or `float` return type to a private method when every return
//! yields a numeric literal of the same kind, optionally negated. Requires PHP
//! 7.0+. [`AddPrivateMethodIntFloatReturnType::public_protected`] builds the
//! sibling typing public and protected methods, held back when they may be
//! overridden.

use std::sync::Arc;

use php_parser::ast::{Node, StmtReturn};
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::methodreturn;

/// Types methods returning only int or only float literals.
#[derive(Default)]
pub struct AddPrivateMethodIntFloatReturnType {
    php_version: Option<Version>,
    public_protected: bool,
    class_registry: Option<Arc<Registry>>,
    /// Only AddReturnTypeFromTryCatchTypeRector is picked: type only a body with a try and a catch.
    only_try_catch: bool,
}

impl AddPrivateMethodIntFloatReturnType {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_version(php_version: Version) -> Self {
        AddPrivateMethodIntFloatReturnType {
            php_version: Some(php_version),
            ..Self::default()
        }
    }

    /// Types public and protected methods, resolving subclasses against the
    /// registry. Without one only same-file subclasses are visible.
    pub fn public_protected(php_version: Option<Version>, class_registry: Option<Arc<Registry>>) -> Self {
        AddPrivateMethodIntFloatReturnType {
            php_version,
            public_protected: true,
            class_registry,
            only_try_catch: false,
        }
    }
}

impl Rule for AddPrivateMethodIntFloatReturnType {
    fn name(&self) -> &'static str {
        if self.public_protected {
            "add-public-protected-method-int-float-return-type"
        } else {
            "add-private-method-int-float-return-type"
        }
    }

    fn needles(&self) -> &'static [&'static str] {
        if self.public_protected { &[] } else { &["private"] }
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        let mut resolved = false;
        let mut every_return = methodreturn::every_return(classify_numeric_return);
        let mut resolve = |returns: &[&StmtReturn<'a>], body: &Node<'a>| {
            let type_name = if self.only_try_catch && !methodreturn::has_try_catch(body) {
                None
            } else {
                every_return(returns, body)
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

/// `int` for an int literal, `float` for a float literal, either negated.
fn classify_numeric_return(expr: Option<&Node<'_>>) -> Option<&'static str> {
    let expr = match expr? {
        Node::ExprUnaryMinus(negated) => negated.expr.as_ref()?,
        expr => expr,
    };
    match expr {
        Node::ScalarLnumber(_) => Some("int"),
        Node::ScalarDnumber(_) => Some("float"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn returns(body: &str) -> String {
        format!("<?php\nclass Repository\n{{\n    private function handle($x)\n    {{\n        {body}\n    }}\n}}")
    }

    fn returns_typed(body: &str, return_type: &str) -> String {
        format!(
            "<?php\nclass Repository\n{{\n    private function handle($x){return_type}\n    {{\n        {body}\n    }}\n}}"
        )
    }

    #[test]
    fn types_only_a_body_with_a_try_and_a_catch_for_add_return_type_from_try_catch_type() {
        let mut rule = AddPrivateMethodIntFloatReturnType::new();
        rule.only_rector_rules(&["AddReturnTypeFromTryCatchTypeRector".to_string()]);
        let finally = "try {\n            return 1;\n        } finally {\n            return 5;\n        }";
        assert_rule(&rule, &returns(finally), &returns(finally));
        let catch =
            "try {\n            return 1;\n        } catch (\\Exception $e) {\n            return 2;\n        }";
        assert_rule(&rule, &returns(catch), &returns_typed(catch, ": int"));
        assert_rule(&rule, &returns("return 5;"), &returns("return 5;"));
    }

    #[test]
    fn types_an_int_return_from_an_int_literal() {
        assert_rule(
            &AddPrivateMethodIntFloatReturnType::new(),
            &returns("return 5;"),
            &returns_typed("return 5;", ": int"),
        );
    }

    #[test]
    fn leaves_a_generator_untouched() {
        let body = "yield 1;\n        return 5;";
        assert_rule(
            &AddPrivateMethodIntFloatReturnType::new(),
            &returns(body),
            &returns(body),
        );
        assert_rule(
            &AddPrivateMethodIntFloatReturnType::public_protected(None, None),
            &returns(body).replace("private function", "public function"),
            &returns(body).replace("private function", "public function"),
        );
    }

    #[test]
    fn types_a_float_return_from_a_float_literal() {
        assert_rule(
            &AddPrivateMethodIntFloatReturnType::new(),
            &returns("return 3.14;"),
            &returns_typed("return 3.14;", ": float"),
        );
    }

    #[test]
    fn types_int_from_two_int_returns() {
        assert_rule(
            &AddPrivateMethodIntFloatReturnType::new(),
            &returns("if ($x) { return 1; }\n        return 2;"),
            &returns_typed("if ($x) { return 1; }\n        return 2;", ": int"),
        );
    }

    #[test]
    fn leaves_untyped_when_int_and_float_mix() {
        assert_rule(
            &AddPrivateMethodIntFloatReturnType::new(),
            &returns("if ($x) { return 1; }\n        return 2.5;"),
            &returns("if ($x) { return 1; }\n        return 2.5;"),
        );
    }

    #[test]
    fn types_a_negated_int_literal_as_int() {
        assert_rule(
            &AddPrivateMethodIntFloatReturnType::new(),
            &returns("return -1;"),
            &returns_typed("return -1;", ": int"),
        );
    }

    #[test]
    fn types_a_negated_float_literal_as_float() {
        assert_rule(
            &AddPrivateMethodIntFloatReturnType::new(),
            &returns("return -1.5;"),
            &returns_typed("return -1.5;", ": float"),
        );
    }

    #[test]
    fn leaves_a_negated_variable_untouched() {
        assert_rule(
            &AddPrivateMethodIntFloatReturnType::new(),
            &returns("return -$x;"),
            &returns("return -$x;"),
        );
    }

    #[test]
    fn leaves_a_public_method_to_the_public_protected_sibling() {
        assert_rule(
            &AddPrivateMethodIntFloatReturnType::new(),
            "<?php\nclass Repository\n{\n    public function handle()\n    {\n        return 5;\n    }\n}",
            "<?php\nclass Repository\n{\n    public function handle()\n    {\n        return 5;\n    }\n}",
        );
    }

    #[test]
    fn leaves_a_string_return_to_the_string_rule() {
        assert_rule(
            &AddPrivateMethodIntFloatReturnType::new(),
            &returns("return 'yes';"),
            &returns("return 'yes';"),
        );
    }

    #[test]
    fn leaves_untyped_when_a_path_falls_through() {
        assert_rule(
            &AddPrivateMethodIntFloatReturnType::new(),
            &returns("if ($x) { return 1; }"),
            &returns("if ($x) { return 1; }"),
        );
    }

    #[test]
    fn types_int_when_try_and_every_catch_return_an_int() {
        assert_rule(
            &AddPrivateMethodIntFloatReturnType::new(),
            &returns(
                "try {\n            return 1;\n        } catch (\\Exception $e) {\n            return 2;\n        }",
            ),
            &returns_typed(
                "try {\n            return 1;\n        } catch (\\Exception $e) {\n            return 2;\n        }",
                ": int",
            ),
        );
    }

    #[test]
    fn leaves_untyped_when_a_catch_falls_through() {
        assert_rule(
            &AddPrivateMethodIntFloatReturnType::new(),
            &returns("try {\n            return 1;\n        } catch (\\Exception $e) {\n        }"),
            &returns("try {\n            return 1;\n        } catch (\\Exception $e) {\n        }"),
        );
    }

    #[test]
    fn leaves_untyped_when_finally_returns_another_type() {
        assert_rule(
            &AddPrivateMethodIntFloatReturnType::new(),
            &returns(
                "try {\n            return 1;\n        } catch (\\Exception $e) {\n            return 2;\n        } finally {\n            return 'A';\n        }",
            ),
            &returns(
                "try {\n            return 1;\n        } catch (\\Exception $e) {\n            return 2;\n        } finally {\n            return 'A';\n        }",
            ),
        );
    }

    #[test]
    fn public_protected_types_a_public_method_of_a_final_class() {
        assert_rule(
            &AddPrivateMethodIntFloatReturnType::public_protected(None, None),
            r#"<?php
final class Limits
{
    public function resolve()
    {
        return -1000;
    }
}"#,
            r#"<?php
final class Limits
{
    public function resolve(): int
    {
        return -1000;
    }
}"#,
        );
    }

    #[test]
    fn public_protected_types_a_protected_method() {
        assert_rule(
            &AddPrivateMethodIntFloatReturnType::public_protected(None, None),
            r#"<?php
class Limits
{
    protected function ratio()
    {
        return 0.5;
    }
}"#,
            r#"<?php
class Limits
{
    protected function ratio(): float
    {
        return 0.5;
    }
}"#,
        );
    }

    #[test]
    fn public_protected_leaves_a_method_a_subclass_overrides_untouched() {
        assert_rule(
            &AddPrivateMethodIntFloatReturnType::public_protected(None, None),
            r#"<?php
class Limits
{
    public function resolve()
    {
        return 5;
    }
}

final class ChildLimits extends Limits
{
    public function resolve()
    {
        return 'unlimited';
    }
}"#,
            r#"<?php
class Limits
{
    public function resolve()
    {
        return 5;
    }
}

final class ChildLimits extends Limits
{
    public function resolve()
    {
        return 'unlimited';
    }
}"#,
        );
    }

    #[test]
    fn public_protected_types_a_method_of_a_class_with_an_interface() {
        assert_rule(
            &AddPrivateMethodIntFloatReturnType::public_protected(None, None),
            r#"<?php
final class Limits implements \Countable
{
    public function count()
    {
        return 5;
    }
}"#,
            r#"<?php
final class Limits implements \Countable
{
    public function count(): int
    {
        return 5;
    }
}"#,
        );
    }

    #[test]
    fn public_protected_leaves_a_private_method_to_the_private_sibling() {
        assert_rule(
            &AddPrivateMethodIntFloatReturnType::public_protected(None, None),
            r#"<?php
final class Limits
{
    private function resolve()
    {
        return 5;
    }
}"#,
            r#"<?php
final class Limits
{
    private function resolve()
    {
        return 5;
    }
}"#,
        );
    }

    #[test]
    fn skips_below_php70() {
        let source = returns("return 5;");
        assert_rule(
            &AddPrivateMethodIntFloatReturnType::with_version(Version::new(5, 6)),
            &source,
            &source,
        );
    }
}
