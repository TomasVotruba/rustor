//! Adds DependentFixtureInterface to a fixture declaring getDependencies(), as the doctrine-fixtures-bundle 3.0
//! base Fixture class no longer implements it.

use std::sync::Arc;

use php_parser::ast::{Arena, Node, StmtClass, Vec as ArenaVec};
use php_parser::token::TokenId;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::localcallee;
use rustor_base::rule::internal::nodeutil::fully_qualified_name;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::objecttype::Resolver;
use rustor_base::rule::internal::tokens;

const FIXTURE_CLASS: &str = "Doctrine\\Bundle\\FixturesBundle\\Fixture";
const DEPENDENT_FIXTURE_INTERFACE: &str = "Doctrine\\Common\\DataFixtures\\DependentFixtureInterface";

/// Appends `\Doctrine\Common\DataFixtures\DependentFixtureInterface` to the implements of a class proven to extend
/// the bundle's Fixture that declares getDependencies() and does not implement the interface yet.
#[derive(Default)]
pub struct AddDependentFixtureInterface {
    class_registry: Option<Arc<Registry>>,
}

impl AddDependentFixtureInterface {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        AddDependentFixtureInterface {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for AddDependentFixtureInterface {
    fn name(&self) -> &'static str {
        "doctrine-add-dependent-fixture-interface"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut classes = Vec::new();
        {
            let resolver = Resolver::with_class_registry(root, self.class_registry.as_deref());
            inspect(root, &mut |node| {
                if let Node::StmtClass(class) = node
                    && needs_interface(class, &resolver)
                {
                    classes.push(&**class as *const StmtClass<'_> as usize);
                }
                true
            });
        }
        if classes.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            if let Node::StmtClass(class) = node
                && classes.contains(&(&**class as *const StmtClass<'_> as usize))
            {
                add_implements(context.arena, class);
            }
            true
        });
        true
    }
}

fn needs_interface(class: &StmtClass<'_>, resolver: &Resolver<'_, '_, '_>) -> bool {
    let Some(extends) = class.extends.as_ref() else {
        return false;
    };
    if localcallee::method(class, "getDependencies").is_none() {
        return false;
    }
    let Some(parent_name) = resolved_name(extends) else {
        return false;
    };
    if !resolver.is_subtype(parent_name, FIXTURE_CLASS) || resolver.is_subtype(parent_name, DEPENDENT_FIXTURE_INTERFACE)
    {
        return false;
    }
    !class.implements.iter().flatten().any(|implemented| {
        resolved_name(implemented).is_some_and(|name| resolver.is_subtype(name, DEPENDENT_FIXTURE_INTERFACE))
    })
}

/// Lists the interface last in the implements clause, opening the clause when the class has none.
fn add_implements<'a>(arena: &'a Arena, class: &mut StmtClass<'a>) {
    let name = fully_qualified_name(arena, DEPENDENT_FIXTURE_INTERFACE, tokens::whitespace(arena, " "));
    match class.implements.as_mut().filter(|implements| !implements.is_empty()) {
        None => {
            let keyword = tokens::token(arena, TokenId::T_IMPLEMENTS, "implements");
            class.implements_tkn = Some(tokens::with_trivia(arena, keyword, tokens::whitespace(arena, " ")));
            let mut implements = ArenaVec::new_in(arena);
            implements.push(name);
            class.implements = Some(implements);
            class.implements_separator_tkns = None;
        }
        Some(implements) => {
            implements.push(name);
            class
                .implements_separator_tkns
                .get_or_insert_with(|| ArenaVec::new_in(arena))
                .push(tokens::char_token(arena, b','));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::AddDependentFixtureInterface;
    use rustor_base::classresolver::Registry;
    use rustor_base::testing::{assert_rule, with_root};

    fn check(source: &str, expected: &str) {
        let mut registry = Registry::new();
        with_root(source, |_, root| registry.collect(root));
        assert_rule(
            &AddDependentFixtureInterface::with_registry(Arc::new(registry)),
            source,
            expected,
        );
    }

    #[test]
    fn adds_the_interface_to_a_fixture_with_dependencies() {
        check(
            r#"<?php
use Doctrine\Bundle\FixturesBundle\Fixture;

final class UserFixture extends Fixture
{
    public function getDependencies(): array
    {
        return [GroupFixture::class];
    }
}"#,
            r#"<?php
use Doctrine\Bundle\FixturesBundle\Fixture;

final class UserFixture extends Fixture implements \Doctrine\Common\DataFixtures\DependentFixtureInterface
{
    public function getDependencies(): array
    {
        return [GroupFixture::class];
    }
}"#,
        );
    }

    #[test]
    fn appends_the_interface_after_existing_ones() {
        check(
            r#"<?php
final class UserFixture extends \Doctrine\Bundle\FixturesBundle\Fixture implements \Countable
{
    public function getDependencies(): array
    {
        return [];
    }
}"#,
            r#"<?php
final class UserFixture extends \Doctrine\Bundle\FixturesBundle\Fixture implements \Countable, \Doctrine\Common\DataFixtures\DependentFixtureInterface
{
    public function getDependencies(): array
    {
        return [];
    }
}"#,
        );
    }

    #[test]
    fn skips_an_implementing_fixture_one_without_dependencies_and_a_non_fixture() {
        check(
            r#"<?php
use Doctrine\Bundle\FixturesBundle\Fixture;
use Doctrine\Common\DataFixtures\DependentFixtureInterface;

final class Implementing extends Fixture implements DependentFixtureInterface
{
    public function getDependencies(): array
    {
        return [];
    }
}

final class NoDependencies extends Fixture
{
}

final class NotFixture extends Other
{
    public function getDependencies(): array
    {
        return [];
    }
}"#,
            r#"<?php
use Doctrine\Bundle\FixturesBundle\Fixture;
use Doctrine\Common\DataFixtures\DependentFixtureInterface;

final class Implementing extends Fixture implements DependentFixtureInterface
{
    public function getDependencies(): array
    {
        return [];
    }
}

final class NoDependencies extends Fixture
{
}

final class NotFixture extends Other
{
    public function getDependencies(): array
    {
        return [];
    }
}"#,
        );
    }
}
