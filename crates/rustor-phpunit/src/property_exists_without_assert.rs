//! Replaces the class attribute assertions PHPUnit 10 removed with
//! assertTrue() or assertFalse() over property_exists().

use std::sync::Arc;

use php_parser::ast::{Arena, Node};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token, set_leading_trivia};
use rustor_base::rule::internal::paramremove::remove_items;
use rustor_base::rule::internal::phpunit::{TestClasses, call_name, call_of, call_positional_arguments, rename_call};

/// The replacement of a removed assertion.
fn assertion(name: &str) -> Option<&'static str> {
    match name.to_ascii_lowercase().as_str() {
        "assertclasshasattribute" | "assertclasshasstaticattribute" => Some("assertTrue"),
        "assertclassnothasstaticattribute" | "assertclassnothasattribute" => Some("assertFalse"),
        _ => None,
    }
}

/// Whether the name is a removed constraint factory. Each returns a constraint
/// rather than asserting, so it is only replaced as a statement of its own.
fn is_constraint(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "objecthasattribute" | "classhasattribute" | "classhasstaticattribute"
    )
}

/// Rewrites `$this->assertClassHasAttribute('property', Foo::class)` to
/// `$this->assertTrue(property_exists(Foo::class, 'property'))`.
#[derive(Default)]
pub struct PropertyExistsWithoutAssert {
    class_registry: Option<Arc<Registry>>,
}

impl PropertyExistsWithoutAssert {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for PropertyExistsWithoutAssert {
    fn name(&self) -> &'static str {
        "property-exists-without-assert"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let arena = context.arena;
        let calls = test_classes.calls(root);
        if calls.is_empty() {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtExpression(statement) = node
                && let Some(expr) = statement.expr.as_mut()
                && calls.contains(expr)
                && call_name(expr).is_some_and(is_constraint)
            {
                changed |= refactor(arena, expr, "assertTrue");
            }
            if calls.contains(node)
                && let Some(new_name) = call_name(node).and_then(assertion)
            {
                changed |= refactor(arena, node, new_name);
            }
            true
        });
        changed
    }
}

/// Rewrites one call, telling whether it did.
fn refactor<'a>(arena: &'a Arena, call: &mut Node<'a>, new_name: &str) -> bool {
    if call_positional_arguments(call).is_none_or(|arguments| arguments.len() < 2) {
        return false;
    }
    {
        let Some(parts) = call_of(call) else {
            return false;
        };
        let Some([Node::Argument(property_argument), Node::Argument(class_argument), ..]) = parts.args.as_deref_mut()
        else {
            return false;
        };
        let (Some(property_expr), Some(class_expr)) = (&property_argument.expr, &class_argument.expr) else {
            return false;
        };
        let Some(property_leading) = leading_token(property_expr) else {
            return false;
        };
        if leading_token(class_expr).is_none() {
            return false;
        }
        let trivia = property_leading.free_floating;
        let (Some(property), Some(mut class)) = (property_argument.expr.take(), class_argument.expr.take()) else {
            return false;
        };
        set_leading_trivia(arena, &mut class, None);
        let mut property_exists = funccall::new(arena, "property_exists", vec![class, property]);
        set_leading_trivia(arena, &mut property_exists, trivia);
        property_argument.expr = Some(property_exists);
    }
    rename_call(arena, call, new_name);
    if let Some(parts) = call_of(call) {
        remove_items(
            arena,
            parts.args,
            parts.separator_tkns,
            parts.close_parenthesis_tkn,
            &[1],
        );
    }
    true
}

#[cfg(test)]
mod tests {
    use super::PropertyExistsWithoutAssert;
    use rustor_base::testing::assert_rule;

    #[test]
    fn replaces_the_class_attribute_assertions() {
        assert_rule(
            &PropertyExistsWithoutAssert::default(),
            r"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $this->assertClassHasAttribute('property', 'stdClass');
        $this->assertClassHasStaticAttribute('property', \stdClass::class);
        $this->assertClassNotHasStaticAttribute('property', 'Namespaced\stdClass', 'message');
    }
}",
            r"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $this->assertTrue(property_exists('stdClass', 'property'));
        $this->assertTrue(property_exists(\stdClass::class, 'property'));
        $this->assertFalse(property_exists('Namespaced\stdClass', 'property'), 'message');
    }
}",
        );
    }

    #[test]
    fn replaces_a_constraint_factory_standing_as_a_statement() {
        assert_rule(
            &PropertyExistsWithoutAssert::default(),
            r"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $this->classHasStaticAttribute('property', \stdClass::class, 'message');
    }
}",
            r"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $this->assertTrue(property_exists(\stdClass::class, 'property'), 'message');
    }
}",
        );
    }

    #[test]
    fn leaves_a_constraint_factory_used_as_a_value_untouched() {
        let source = r"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($value)
    {
        $this->assertThat($value, $this->classHasAttribute('property'));
    }
}";
        assert_rule(&PropertyExistsWithoutAssert::default(), source, source);
    }

    #[test]
    fn leaves_the_object_attribute_assertions_untouched() {
        let source = r"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test(object $someObject)
    {
        $this->assertObjectHasAttribute('property', $someObject);
    }
}";
        assert_rule(&PropertyExistsWithoutAssert::default(), source, source);
    }
}
