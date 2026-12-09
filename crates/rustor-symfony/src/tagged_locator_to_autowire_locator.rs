//! Replaces the #[TaggedLocator] attribute, deprecated in Symfony 7.1, with #[AutowireLocator].

use php_parser::ast::Node;
use php_parser::token::TokenId;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, identifier, identifier_name, move_leading_trivia};
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token};
use rustor_base::rule::internal::symfony::is_name;

const TAGGED_LOCATOR_CLASS: &str = "Symfony\\Component\\DependencyInjection\\Attribute\\TaggedLocator";
const AUTOWIRE_LOCATOR_CLASS: &str = "Symfony\\Component\\DependencyInjection\\Attribute\\AutowireLocator";

/// Turns `#[TaggedLocator(tag: 'app.handler')]` into `#[\...\AutowireLocator(services: 'app.handler')]`; the other
/// arguments keep their names, which AutowireLocator shares.
pub struct TaggedLocatorToAutowireLocator;

impl Rule for TaggedLocatorToAutowireLocator {
    fn name(&self) -> &'static str {
        "tagged-locator-to-autowire-locator"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::Attribute(attribute) = node else {
                return true;
            };
            let Some(name) = attribute.name.as_mut() else {
                return true;
            };
            if !is_name(resolved_name(name).unwrap_or_default(), TAGGED_LOCATOR_CLASS) {
                return true;
            }
            let trivia = leading_token(name).and_then(|token| token.free_floating);
            *name = fully_qualified_name(arena, AUTOWIRE_LOCATOR_CLASS, trivia);
            changed = true;
            for argument in attribute.args.iter_mut().flatten() {
                let Node::Argument(argument) = argument else {
                    continue;
                };
                if identifier_name(argument.name.as_ref()) != Some("tag") {
                    continue;
                }
                let mut renamed = identifier(arena, TokenId::T_STRING, "services");
                if let Some(old) = argument.name.as_ref() {
                    move_leading_trivia(arena, old, &mut renamed);
                }
                argument.name = Some(renamed);
            }
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::TaggedLocatorToAutowireLocator;
    use rustor_base::testing::assert_rule;

    #[test]
    fn renames_the_attribute_and_its_tag_argument() {
        assert_rule(
            &TaggedLocatorToAutowireLocator,
            r#"<?php
use Symfony\Component\DependencyInjection\Attribute\TaggedLocator;
use Symfony\Component\DependencyInjection\ServiceLocator;
final class SomeService
{
    public function __construct(
        #[TaggedLocator(tag: 'app.handler', indexAttribute: 'key')]
        private ServiceLocator $handlers
    ) {
    }
}"#,
            r#"<?php
use Symfony\Component\DependencyInjection\Attribute\TaggedLocator;
use Symfony\Component\DependencyInjection\ServiceLocator;
final class SomeService
{
    public function __construct(
        #[\Symfony\Component\DependencyInjection\Attribute\AutowireLocator(services: 'app.handler', indexAttribute: 'key')]
        private ServiceLocator $handlers
    ) {
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_positional_argument() {
        assert_rule(
            &TaggedLocatorToAutowireLocator,
            r#"<?php
use Symfony\Component\DependencyInjection\Attribute\TaggedLocator;
final class SomeService
{
    public function __construct(#[TaggedLocator('app.handler')] private $handlers)
    {
    }
}"#,
            r#"<?php
use Symfony\Component\DependencyInjection\Attribute\TaggedLocator;
final class SomeService
{
    public function __construct(#[\Symfony\Component\DependencyInjection\Attribute\AutowireLocator('app.handler')] private $handlers)
    {
    }
}"#,
        );
    }

    #[test]
    fn leaves_another_attribute_untouched() {
        assert_rule(
            &TaggedLocatorToAutowireLocator,
            r#"<?php
final class SomeService
{
    public function __construct(#[TaggedIterator(tag: 'app.handler')] private $handlers)
    {
    }
}"#,
            r#"<?php
final class SomeService
{
    public function __construct(#[TaggedIterator(tag: 'app.handler')] private $handlers)
    {
    }
}"#,
        );
    }
}
