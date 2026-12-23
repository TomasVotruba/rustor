//! Moves the `object` type declaration, which PHP 7.2 added, from parameters and returns into the docblock.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::move_type_to_doc;
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::inspect_mut;

/// Downgrades object type declarations.
#[derive(Default)]
pub struct DowngradeObjectTypeDeclaration;

impl Rule for DowngradeObjectTypeDeclaration {
    fn name(&self) -> &'static str {
        "downgrade-object-type-declaration"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["object"]
    }

    /// An `offsetGet()` or `getIterator()` method is left alone: dropping its return type would need
    /// `#[\ReturnTypeWillChange]` when it implements ArrayAccess or IteratorAggregate.
    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClassMethod(method) = &*node
                && let Some(Node::Identifier(identifier)) = &method.name
            {
                let name = text(identifier.value).to_ascii_lowercase();
                if name == "offsetget" || name == "getiterator" {
                    return true;
                }
            }
            changed |= move_type_to_doc(context.arena, node, "object");
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeObjectTypeDeclaration;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradeObjectTypeDeclaration, Version::new(8, 4), source, expected);
    }

    #[test]
    fn moves_a_return_type() {
        check(
            "<?php
class ReturnFixture
{
    public function getSomeObject(): object
    {
        return new SomeObject();
    }
}",
            "<?php
class ReturnFixture
{
    /**
     * @return object
     */
    public function getSomeObject()
    {
        return new SomeObject();
    }
}",
        );
    }

    #[test]
    fn moves_parameter_types_nullable_too() {
        check(
            "<?php
class Params
{
    public function run(object $someObject, string $name, ?object $nullableObject)
    {
    }
}",
            "<?php
class Params
{
    /**
     * @param object $someObject
     * @param object|null $nullableObject
     */
    public function run($someObject, string $name, $nullableObject)
    {
    }
}",
        );
    }

    #[test]
    fn keeps_an_existing_param_tag() {
        check(
            "<?php
class KeepBetterType
{
    /**
     * @param MethodCall|StaticCall $node
     */
    public function run(object $node)
    {
    }
}",
            "<?php
class KeepBetterType
{
    /**
     * @param MethodCall|StaticCall $node
     */
    public function run($node)
    {
    }
}",
        );
    }

    #[test]
    fn adds_no_docblock_to_a_closure() {
        check(
            "<?php
$callable = function (object $someObject): object {
    return $someObject;
};",
            "<?php
$callable = function ($someObject) {
    return $someObject;
};",
        );
    }

    #[test]
    fn leaves_other_types_alone() {
        let source = "<?php
function run(stdClass $object, object|string $value): array
{
}";
        check(source, source);
    }
}
