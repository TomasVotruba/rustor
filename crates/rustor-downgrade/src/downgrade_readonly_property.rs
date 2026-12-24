//! Drops the PHP 8.1 `readonly` modifier of a property or promoted constructor parameter, keeping the intent as a
//! `@readonly` docblock tag.

use php_parser::ast::{Arena, Node};
use php_parser::token::{Token, TokenId};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::{
    add_tags, count_tags, doc_comment, parameter_leading_token_mut, property_leading_token_mut,
};
use rustor_base::rule::internal::nodewalk::{indentation, inspect_mut};
use rustor_base::rule::internal::readonlymembers::{has_modifier, is_constructor, remove_readonly};
use rustor_base::rule::internal::tokens;

/// Replaces `readonly` with a `@readonly` tag.
#[derive(Default)]
pub struct DowngradeReadonlyProperty;

impl Rule for DowngradeReadonlyProperty {
    fn name(&self) -> &'static str {
        "downgrade-readonly-property"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["readonly"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let indent = match node {
                Node::StmtClassMethod(_) | Node::StmtPropertyList(_) => indentation(node),
                _ => String::new(),
            };
            match node {
                Node::StmtPropertyList(property) => {
                    if has_modifier(property.modifiers.as_deref(), "readonly")
                        && tag_readonly(arena, property_leading_token_mut(property), &indent)
                    {
                        changed = true;
                        if let Some(modifiers) = property.modifiers.as_mut() {
                            remove_readonly(arena, modifiers);
                        }
                    }
                }
                Node::StmtClassMethod(method) if is_constructor(method) => {
                    for parameter_node in method.params.iter_mut().flatten() {
                        let Node::Parameter(parameter) = parameter_node else {
                            continue;
                        };
                        if !has_modifier(parameter.modifiers.as_deref(), "readonly")
                            || !tag_readonly(arena, parameter_leading_token_mut(parameter), &indent)
                        {
                            continue;
                        }
                        changed = true;
                        if let Some(modifiers) = parameter.modifiers.as_mut() {
                            remove_readonly(arena, modifiers);
                        }
                    }
                }
                _ => {}
            }
            true
        });
        changed
    }
}

/// Adds `@readonly` to the docblock on the carrier unless it has one, false when the docblock cannot be written.
/// A carrier right after the opening parenthesis, as in `__construct(public readonly $a)`, gets the docblock
/// there, its lines indented as the line of the node around, as Rector prints it.
fn tag_readonly<'a>(arena: &'a Arena, carrier: Option<&mut &'a Token<'a>>, indent: &str) -> bool {
    let Some(carrier) = carrier else {
        return false;
    };
    if doc_comment(Some(carrier)).is_some_and(|(_, comment)| count_tags(comment, "@readonly") > 0) {
        return true;
    }
    if carrier.free_floating.is_none_or(<[Token<'_>]>::is_empty) {
        let comment = format!("/**\n{indent} * @readonly\n{indent} */");
        let trivia = [
            *tokens::token(arena, TokenId::T_DOC_COMMENT, &comment),
            *tokens::token(arena, TokenId::T_WHITESPACE, &format!("\n{indent}")),
        ];
        *carrier = tokens::with_trivia(arena, carrier, Some(arena.alloc_slice_copy(&trivia)));
        return true;
    }
    add_tags(arena, Some(carrier), &["@readonly"])
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeReadonlyProperty;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradeReadonlyProperty, Version::new(8, 1), source, expected);
    }

    #[test]
    fn replaces_readonly_on_a_property_with_a_new_docblock() {
        check(
            "<?php
class SomeClass
{
    public readonly string $foo;
}",
            "<?php
class SomeClass
{
    /**
     * @readonly
     */
    public string $foo;
}",
        );
    }

    #[test]
    fn keeps_an_existing_readonly_tag() {
        check(
            "<?php
class SomeClass
{
    /**
     * @readonly
     */
    public readonly string $foo;
}",
            "<?php
class SomeClass
{
    /**
     * @readonly
     */
    public string $foo;
}",
        );
    }

    #[test]
    fn turns_an_implicitly_public_promoted_parameter_public() {
        check(
            "<?php
class SomeClass
{
    public function __construct(
        readonly string $foo = 'foo'
    ) {
    }
}",
            "<?php
class SomeClass
{
    public function __construct(
        /**
         * @readonly
         */
        public string $foo = 'foo'
    ) {
    }
}",
        );
    }

    #[test]
    fn writes_the_docblock_of_a_parameter_right_after_the_parenthesis() {
        check(
            "<?php
final class Fixture
{
    public function __construct(public readonly array $property)
    {
    }
}",
            "<?php
final class Fixture
{
    public function __construct(/**
     * @readonly
     */
    public array $property)
    {
    }
}",
        );
    }

    #[test]
    fn leaves_a_plain_property_untouched() {
        let source = "<?php class SomeClass { public string $foo; }";
        check(source, source);
    }
}
