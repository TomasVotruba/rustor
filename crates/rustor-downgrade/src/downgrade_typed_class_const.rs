//! Drops the PHP 8.3 type of a class constant, keeping it as a `@var` docblock tag.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::document_var;
use rustor_base::rule::internal::nodewalk::inspect_mut;

/// Moves a class constant type into its docblock.
pub struct DowngradeTypedClassConst;

impl Rule for DowngradeTypedClassConst {
    fn name(&self) -> &'static str {
        "downgrade-typed-class-const"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["const"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClassConstList(list) = node else {
                return true;
            };
            if list.attr_groups.as_ref().is_some_and(|groups| !groups.is_empty()) {
                return true;
            }
            let Some(type_node) = &list.r#type else {
                return true;
            };
            let carrier = match list.modifiers.as_deref_mut() {
                Some([first, ..]) => {
                    let Node::Identifier(modifier) = first else {
                        return true;
                    };
                    modifier.identifier_tkn.as_mut()
                }
                _ => list.const_tkn.as_mut(),
            };
            if document_var(arena, carrier, type_node) {
                list.r#type = None;
                changed = true;
            }
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::DowngradeTypedClassConst;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&DowngradeTypedClassConst, source, expected);
    }

    #[test]
    fn moves_a_scalar_type_into_a_new_docblock() {
        check(
            "<?php
class SomeClass
{
    public const string FOO = 'foo';
}",
            "<?php
class SomeClass
{
    /**
     * @var string
     */
    public const FOO = 'foo';
}",
        );
    }

    #[test]
    fn writes_a_nullable_class_type_fully_qualified() {
        check(
            "<?php
namespace App;

class SomeClass
{
    const ?Item ITEM = null;
}",
            "<?php
namespace App;

class SomeClass
{
    /**
     * @var \\App\\Item|null
     */
    const ITEM = null;
}",
        );
    }

    #[test]
    fn keeps_an_existing_var_tag() {
        check(
            "<?php
class SomeClass
{
    /**
     * @var non-empty-string
     */
    public const string FOO = 'foo';
}",
            "<?php
class SomeClass
{
    /**
     * @var non-empty-string
     */
    public const FOO = 'foo';
}",
        );
    }

    #[test]
    fn skips_a_self_type() {
        check(
            "<?php class SomeClass { public const self FOO = null; }",
            "<?php class SomeClass { public const self FOO = null; }",
        );
    }

    #[test]
    fn skips_an_untyped_constant() {
        check(
            "<?php class SomeClass { public const FOO = 'foo'; }",
            "<?php class SomeClass { public const FOO = 'foo'; }",
        );
    }
}
