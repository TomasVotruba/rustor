//! Adds a `string` return type to a private method when every return yields a
//! string literal - quoted, interpolated, heredoc or nowdoc. Requires PHP 7.0+.
//!
//! [`AddPrivateMethodStringReturnType::new_public_protected`] builds the
//! add-public-protected-method-string-return-type sibling, which types public
//! and protected methods unless its hierarchy cannot be proven.

use std::sync::Arc;

use php_parser::ast::{Node, StmtReturn};
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::methodreturn::{self, every_return, file_registry, type_methods};

/// Types methods returning string literals only.
#[derive(Default)]
pub struct AddPrivateMethodStringReturnType {
    pub php_version: Option<Version>,
    public_protected: bool,
    class_registry: Option<Arc<Registry>>,
    /// Only AddReturnTypeFromTryCatchTypeRector is picked: type only a body with a try and a catch.
    only_try_catch: bool,
}

impl AddPrivateMethodStringReturnType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddPrivateMethodStringReturnType {
            php_version,
            public_protected: false,
            ..Self::default()
        }
    }

    /// Types public and protected methods, resolving parents and subclasses
    /// against the registry. Without one only the current file is visible.
    pub fn new_public_protected(php_version: Option<Version>, class_registry: Option<Arc<Registry>>) -> Self {
        AddPrivateMethodStringReturnType {
            php_version,
            public_protected: true,
            class_registry,
            only_try_catch: false,
        }
    }
}

impl Rule for AddPrivateMethodStringReturnType {
    fn name(&self) -> &'static str {
        if self.public_protected {
            return "add-public-protected-method-string-return-type";
        }
        "add-private-method-string-return-type"
    }

    fn needles(&self) -> &'static [&'static str] {
        if self.public_protected { &[] } else { &["private"] }
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .as_ref()
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        let mut every = every_return(classify_string_return);
        let mut changed = false;
        let mut resolve = |returns: &[&StmtReturn<'a>], body: &Node<'a>| -> Option<String> {
            let type_name = if self.only_try_catch && !methodreturn::has_try_catch(body) {
                None
            } else {
                every(returns, body)
            };
            changed |= type_name.is_some();
            type_name
        };
        if !self.public_protected {
            type_methods(context.arena, root, &mut resolve);
            return changed;
        }
        let built;
        let class_registry = match &self.class_registry {
            Some(class_registry) => class_registry.as_ref(),
            None => {
                built = file_registry(root);
                &built
            }
        };
        methodreturn::type_public_protected_methods(context.arena, root, class_registry, &mut resolve)
    }

    fn only_rector_rules(&mut self, rector_rules: &[String]) {
        self.only_try_catch = rector_rules == [methodreturn::TRY_CATCH_RECTOR];
    }
}

/// Maps a string literal return to `string`.
fn classify_string_return(expr: Option<&Node<'_>>) -> Option<&'static str> {
    match expr? {
        Node::ScalarString(_) | Node::ScalarEncapsed(_) | Node::ScalarHeredoc(_) => Some("string"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{assert_rule, with_root};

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
        let mut rule = AddPrivateMethodStringReturnType::default();
        rule.only_rector_rules(&["AddReturnTypeFromTryCatchTypeRector".to_string()]);
        let catch =
            "try {\n            return 'a';\n        } catch (\\Exception $e) {\n            return 'b';\n        }";
        assert_rule(&rule, &returns(catch), &returns_typed(catch, ": string"));
        assert_rule(&rule, &returns("return 'a';"), &returns("return 'a';"));
    }

    fn check(source: &str, expected: &str) {
        assert_rule(&AddPrivateMethodStringReturnType::default(), source, expected);
    }

    fn check_public_protected(source: &str, expected: &str) {
        assert_rule(
            &AddPrivateMethodStringReturnType::new_public_protected(None, None),
            source,
            expected,
        );
    }

    #[test]
    fn types_a_string_return_from_a_string_literal() {
        check(
            &returns("return 'total';"),
            &returns_typed("return 'total';", ": string"),
        );
    }

    #[test]
    fn types_string_from_two_string_returns() {
        check(
            &returns("if ($x) { return 'a'; }\n        return 'b';"),
            &returns_typed("if ($x) { return 'a'; }\n        return 'b';", ": string"),
        );
    }

    #[test]
    fn types_a_string_return_from_an_interpolated_string() {
        check(
            &returns("return \"id $x\";"),
            &returns_typed("return \"id $x\";", ": string"),
        );
    }

    #[test]
    fn types_a_string_return_from_a_heredoc() {
        check(
            &returns("return <<<SQL\nSELECT * FROM $x\nSQL;"),
            &returns_typed("return <<<SQL\nSELECT * FROM $x\nSQL;", ": string"),
        );
    }

    #[test]
    fn types_a_string_return_from_a_nowdoc() {
        check(
            &returns("return <<<'SQL'\nSELECT 1\nSQL;"),
            &returns_typed("return <<<'SQL'\nSELECT 1\nSQL;", ": string"),
        );
    }

    #[test]
    fn leaves_a_concatenation_to_the_strict_string_rule() {
        check(&returns("return 'a' . $x;"), &returns("return 'a' . $x;"));
    }

    #[test]
    fn leaves_a_public_method_to_the_public_protected_sibling() {
        let source =
            "<?php\nclass Repository\n{\n    public function handle()\n    {\n        return 'total';\n    }\n}";
        check(source, source);
    }

    #[test]
    fn leaves_an_int_return_to_the_numeric_rule() {
        check(&returns("return 5;"), &returns("return 5;"));
    }

    #[test]
    fn leaves_untyped_when_a_path_falls_through() {
        check(&returns("if ($x) { return 'a'; }"), &returns("if ($x) { return 'a'; }"));
    }

    #[test]
    fn types_a_public_method_of_a_final_class() {
        check_public_protected(
            "<?php\nfinal class Repository\n{\n    public function name()\n    {\n        return 'total';\n    }\n}",
            "<?php\nfinal class Repository\n{\n    public function name(): string\n    {\n        return 'total';\n    }\n}",
        );
    }

    #[test]
    fn types_a_protected_method() {
        check_public_protected(
            "<?php\nclass Repository\n{\n    protected function name()\n    {\n        return \"total\";\n    }\n}",
            "<?php\nclass Repository\n{\n    protected function name(): string\n    {\n        return \"total\";\n    }\n}",
        );
    }

    #[test]
    fn types_a_method_a_subclass_overrides() {
        let source = "<?php\nclass Repository\n{\n    public function name()\n    {\n        return 'total';\n    }\n}\n\nfinal class ChildRepository extends Repository\n{\n    public function name()\n    {\n        return 5;\n    }\n}";
        check_public_protected(source, &source.replacen("name()", "name(): string", 1));
    }

    #[test]
    fn leaves_a_method_of_a_class_with_an_unknown_parent_untouched() {
        let source = "<?php\nfinal class Repository extends VendorRepository\n{\n    public function name()\n    {\n        return 'total';\n    }\n}";
        check_public_protected(source, source);
    }

    fn check_with_other_file(other: &str, source: &str, expected: &str) {
        let mut registry = Registry::new();
        for file in [other, source] {
            with_root(file, |_, root| registry.collect(root));
        }
        assert_rule(
            &AddPrivateMethodStringReturnType::new_public_protected(None, Some(Arc::new(registry))),
            source,
            expected,
        );
    }

    #[test]
    fn types_a_method_of_a_class_with_a_parent_in_another_file() {
        check_with_other_file(
            "<?php\nabstract class Facade\n{\n    protected static function getFacadeAccessor()\n    {\n        throw new RuntimeException();\n    }\n}",
            "<?php\nclass App extends Facade\n{\n    protected static function getFacadeAccessor()\n    {\n        return 'app';\n    }\n}",
            "<?php\nclass App extends Facade\n{\n    protected static function getFacadeAccessor(): string\n    {\n        return 'app';\n    }\n}",
        );
    }

    #[test]
    fn types_a_method_a_subclass_in_another_file_overrides() {
        let source = "<?php\nclass Repository\n{\n    public function name()\n    {\n        return 'total';\n    }\n}";
        check_with_other_file(
            "<?php\nclass ChildRepository extends Repository\n{\n    public function name()\n    {\n        return 5;\n    }\n}",
            source,
            &source.replacen("name()", "name(): string", 1),
        );
    }

    #[test]
    fn leaves_a_magic_method_untouched() {
        let source = "<?php\nfinal class Repository\n{\n    public function __toString()\n    {\n        return 'total';\n    }\n}";
        check_public_protected(source, source);
    }

    #[test]
    fn leaves_a_private_method_to_the_private_sibling() {
        let source =
            "<?php\nfinal class Repository\n{\n    private function name()\n    {\n        return 'total';\n    }\n}";
        check_public_protected(source, source);
    }

    #[test]
    fn skips_below_php_70() {
        let source = returns("return 'total';");
        assert_rule(
            &AddPrivateMethodStringReturnType::new(Some(Version::new(5, 6))),
            &source,
            &source,
        );
    }
}
