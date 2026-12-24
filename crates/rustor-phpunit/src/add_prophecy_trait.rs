//! Adds the ProphecyTrait a test case needs from PHPUnit 10 on to keep calling
//! prophesize().

use std::sync::Arc;

use php_parser::ast::{Arena, IntoNode, Node, StmtClass, StmtTraitUse, Vec};
use php_parser::token::TokenId;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::fully_qualified_name;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, leading_token};
use rustor_base::rule::internal::phpunit::{CallSet, TestClasses, call_name};
use rustor_base::rule::internal::tokens;

const PROPHECY_TRAIT: &str = "Prophecy\\PhpUnit\\ProphecyTrait";

/// Adds `use \Prophecy\PhpUnit\ProphecyTrait;` to a test case calling
/// `$this->prophesize()`. Only a class extending PHPUnit's TestCase itself
/// changes: a project parent may already use the trait.
#[derive(Default)]
pub struct AddProphecyTrait {
    class_registry: Option<Arc<Registry>>,
}

impl AddProphecyTrait {
    /// Judges test cases by the project-wide class hierarchy.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for AddProphecyTrait {
    fn name(&self) -> &'static str {
        "add-prophecy-trait"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let calls = TestClasses::with_class_registry(root, self.class_registry.as_deref()).calls(root);
        if calls.is_empty() {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            let extends_test_case = class
                .extends
                .as_ref()
                .and_then(resolved_name)
                .is_some_and(|resolved| is_name(resolved, "PHPUnit\\Framework\\TestCase"));
            if !extends_test_case || uses_prophecy_trait(class) || !calls_prophesize(class, &calls) {
                return true;
            }
            let trait_use = trait_use(arena, class);
            class
                .stmts
                .get_or_insert_with(|| Vec::new_in(arena))
                .insert(0, trait_use);
            changed = true;
            true
        });
        changed
    }
}

fn is_name(resolved: &str, expected: &str) -> bool {
    resolved
        .strip_prefix('\\')
        .unwrap_or(resolved)
        .eq_ignore_ascii_case(expected)
}

fn uses_prophecy_trait(class: &StmtClass<'_>) -> bool {
    class.stmts.iter().flatten().any(|statement| {
        let Node::StmtTraitUse(trait_use) = statement else {
            return false;
        };
        trait_use
            .traits
            .iter()
            .flatten()
            .any(|name| resolved_name(name).is_some_and(|resolved| is_name(resolved, PROPHECY_TRAIT)))
    })
}

fn calls_prophesize(class: &StmtClass<'_>, calls: &CallSet) -> bool {
    let mut found = false;
    for statement in class.stmts.iter().flatten() {
        inspect(statement, &mut |node| {
            if calls.contains(node) && call_name(node).is_some_and(|name| name.eq_ignore_ascii_case("prophesize")) {
                found = true;
            }
            !found
        });
    }
    found
}

/// Builds the trait use, indented like the first member of the class.
fn trait_use<'a>(arena: &'a Arena, class: &StmtClass<'a>) -> Node<'a> {
    let mut indentation = "\n    ".to_string();
    if let Some(leading) = class
        .stmts
        .as_deref()
        .and_then(<[Node<'a>]>::first)
        .and_then(leading_token)
        && let Some(whitespace) = leading
            .free_floating
            .unwrap_or_default()
            .iter()
            .find(|t| t.id == TokenId::T_WHITESPACE)
    {
        let value = String::from_utf8_lossy(whitespace.bytes());
        if let Some(index) = value.rfind('\n') {
            indentation = format!("\n{}", &value[index + 1..]);
        }
    }
    let mut traits = Vec::new_in(arena);
    traits.push(fully_qualified_name(
        arena,
        PROPHECY_TRAIT,
        tokens::whitespace(arena, " "),
    ));
    let use_token = tokens::token(arena, TokenId::T_USE, "use");
    StmtTraitUse {
        use_tkn: Some(tokens::with_trivia(
            arena,
            use_token,
            tokens::whitespace(arena, &indentation),
        )),
        traits: Some(traits),
        semi_colon_tkn: Some(tokens::char_token(arena, b';')),
        ..Default::default()
    }
    .node(arena)
}

#[cfg(test)]
mod tests {
    use super::AddProphecyTrait;
    use rustor_base::testing::assert_rule;

    #[test]
    fn adds_the_trait_to_a_test_calling_prophesize() {
        assert_rule(
            &AddProphecyTrait::default(),
            r"<?php
use PHPUnit\Framework\TestCase;
final class ExampleTest extends TestCase
{
    public function testOne(): void
    {
        $prophecy = $this->prophesize(\AnInterface::class);
    }
}",
            r"<?php
use PHPUnit\Framework\TestCase;
final class ExampleTest extends TestCase
{
    use \Prophecy\PhpUnit\ProphecyTrait;
    public function testOne(): void
    {
        $prophecy = $this->prophesize(\AnInterface::class);
    }
}",
        );
    }

    #[test]
    fn leaves_a_test_already_using_the_trait_untouched() {
        let source = r"<?php
use PHPUnit\Framework\TestCase;
use Prophecy\PhpUnit\ProphecyTrait;
final class ExampleTest extends TestCase
{
    use ProphecyTrait;
    public function testOne(): void
    {
        $prophecy = $this->prophesize(\AnInterface::class);
    }
}";
        assert_rule(&AddProphecyTrait::default(), source, source);
    }

    #[test]
    fn leaves_a_test_with_a_project_parent_untouched() {
        let source = r"<?php
final class ExampleTest extends AbstractTestCase
{
    public function testOne(): void
    {
        $prophecy = $this->prophesize(\AnInterface::class);
    }
}";
        assert_rule(&AddProphecyTrait::default(), source, source);
    }

    #[test]
    fn leaves_prophesize_on_another_object_untouched() {
        let source = r"<?php
use PHPUnit\Framework\TestCase;
final class ExampleTest extends TestCase
{
    public function testOne($that): void
    {
        $prophecy = $that->prophesize(\AnInterface::class);
    }
}";
        assert_rule(&AddProphecyTrait::default(), source, source);
    }
}
