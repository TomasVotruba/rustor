//! Turns `$this->assertInternalType('string', $value)` into
//! `$this->assertIsString($value)`, and assertNotInternalType() into
//! assertIsNotString().

use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::paramremove::remove_items;
use rustor_base::rule::internal::phpunit::{TestClasses, call_of};

/// Each internal type with its positive and negated assertion.
const TYPE_TO_METHODS: [(&str, &str, &str); 14] = [
    ("array", "assertIsArray", "assertIsNotArray"),
    ("bool", "assertIsBool", "assertIsNotBool"),
    ("boolean", "assertIsBool", "assertIsNotBool"),
    ("float", "assertIsFloat", "assertIsNotFloat"),
    ("int", "assertIsInt", "assertIsNotInt"),
    ("integer", "assertIsInt", "assertIsNotInt"),
    ("numeric", "assertIsNumeric", "assertIsNotNumeric"),
    ("object", "assertIsObject", "assertIsNotObject"),
    ("resource", "assertIsResource", "assertIsNotResource"),
    ("string", "assertIsString", "assertIsNotString"),
    ("scalar", "assertIsScalar", "assertIsNotScalar"),
    ("callable", "assertIsCallable", "assertIsNotCallable"),
    ("iterable", "assertIsIterable", "assertIsNotIterable"),
    ("null", "assertNull", "assertNotNull"),
];

/// Replaces assertInternalType() with the type-specific assertion.
#[derive(Default)]
pub struct SpecificAssertInternalType {
    class_registry: Option<Arc<Registry>>,
}

impl SpecificAssertInternalType {
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for SpecificAssertInternalType {
    fn name(&self) -> &'static str {
        "specific-assert-internal-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        test_classes.inspect_assert_calls(arena, root, &mut |call| {
            let negated = call.is_name(&["assertNotInternalType"]);
            if !negated && !call.is_name(&["assertInternalType"]) {
                return;
            }
            let Some(arguments) = call.arguments() else {
                return;
            };
            if arguments.len() < 2 {
                return;
            }
            let Some(type_name) = funccall::plain_string(arguments[0]) else {
                return;
            };
            let Some((_, positive, negative)) = TYPE_TO_METHODS
                .iter()
                .find(|(internal_type, _, _)| *internal_type == type_name)
            else {
                return;
            };
            call.rename(if negated { negative } else { positive });
            changed = true;
            if let Some(parts) = call_of(call.node) {
                remove_items(
                    arena,
                    parts.args,
                    parts.separator_tkns,
                    parts.close_parenthesis_tkn,
                    &[0],
                );
            }
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn replaces_with_type_specific_assertions() {
        assert_rule(
            &SpecificAssertInternalType::default(),
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($value)
    {
        $this->assertInternalType('string', $value);
        $this->assertNotInternalType('boolean', $value, 'message');
        self::assertInternalType('null', $value);
    }
}"#,
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($value)
    {
        $this->assertIsString($value);
        $this->assertIsNotBool($value, 'message');
        self::assertNull($value);
    }
}"#,
        );
    }

    #[test]
    fn leaves_an_unknown_or_dynamic_type_untouched() {
        assert_rule(
            &SpecificAssertInternalType::default(),
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($value, $type)
    {
        $this->assertInternalType('mixed', $value);
        $this->assertInternalType($type, $value);
    }
}"#,
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($value, $type)
    {
        $this->assertInternalType('mixed', $value);
        $this->assertInternalType($type, $value);
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_call_outside_a_test_case_untouched() {
        assert_rule(
            &SpecificAssertInternalType::default(),
            r#"<?php
class Some
{
    public function test($value)
    {
        $this->assertInternalType('string', $value);
    }
}"#,
            r#"<?php
class Some
{
    public function test($value)
    {
        $this->assertInternalType('string', $value);
    }
}"#,
        );
    }

    #[test]
    fn applies_to_test_case_of_project_base_class() {
        let base = r"<?php
abstract class Base_Test extends \PHPUnit\Framework\TestCase
{
}";
        let source = r#"<?php
class SomeTest extends Base_Test
{
    public function test($value)
    {
        $this->assertInternalType('string', $value);
    }
}"#;
        let mut registry = Registry::new();
        rustor_base::testing::with_root(base, |_, root| registry.collect(root));
        rustor_base::testing::with_root(source, |_, root| registry.collect(root));
        assert_rule(
            &SpecificAssertInternalType::default().with_class_registry(Arc::new(registry)),
            source,
            r#"<?php
class SomeTest extends Base_Test
{
    public function test($value)
    {
        $this->assertIsString($value);
    }
}"#,
        );
    }
}
