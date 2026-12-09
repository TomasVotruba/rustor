//! Replaces the empty AbstractIdGenerator parent Doctrine MongoDB ODM 2.1
//! deprecated with the IdGenerator interface it implements - port of Rector's
//! IdGeneratorParentToInterfaceRector.

use php_parser::ast::{Arena, Node, StmtClass, Vec};
use php_parser::token::TokenId;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::fully_qualified_name;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::tokens;

const ABSTRACT_ID_GENERATOR_CLASS: &str = "Doctrine\\ODM\\MongoDB\\Id\\AbstractIdGenerator";
const ID_GENERATOR_INTERFACE: &str = "Doctrine\\ODM\\MongoDB\\Id\\IdGenerator";

/// Turns `class X extends AbstractIdGenerator` into `class X implements
/// \Doctrine\ODM\MongoDB\Id\IdGenerator`, keeping an IdGenerator already listed.
pub struct IdGeneratorParentToInterface;

impl Rule for IdGeneratorParentToInterface {
    fn name(&self) -> &'static str {
        "doctrine-id-generator-parent-to-interface"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            if !class
                .extends
                .as_ref()
                .is_some_and(|extends| is_name(extends, ABSTRACT_ID_GENERATOR_CLASS))
            {
                return true;
            }
            class.extends = None;
            class.extends_tkn = None;
            changed = true;
            if !class
                .implements
                .iter()
                .flatten()
                .any(|implemented| is_name(implemented, ID_GENERATOR_INTERFACE))
            {
                add_interface(arena, class);
            }
            true
        });
        changed
    }
}

fn add_interface<'a>(arena: &'a Arena, class: &mut StmtClass<'a>) {
    let name = fully_qualified_name(arena, ID_GENERATOR_INTERFACE, tokens::whitespace(arena, " "));
    match class.implements.as_mut() {
        Some(implements) if !implements.is_empty() => {
            class
                .implements_separator_tkns
                .get_or_insert_with(|| Vec::new_in(arena))
                .push(tokens::char_token(arena, b','));
            implements.push(name);
        }
        _ => {
            let implements_tkn = tokens::token(arena, TokenId::T_IMPLEMENTS, "implements");
            class.implements_tkn = Some(tokens::with_trivia(
                arena,
                implements_tkn,
                tokens::whitespace(arena, " "),
            ));
            let mut implements = Vec::new_in(arena);
            implements.push(name);
            class.implements = Some(implements);
            class.implements_separator_tkns = None;
        }
    }
}

fn is_name(name: &Node<'_>, target: &str) -> bool {
    let name = resolved_name(name).unwrap_or_default();
    name.strip_prefix('\\').unwrap_or(name).eq_ignore_ascii_case(target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&IdGeneratorParentToInterface, source, expected);
    }

    #[test]
    fn replaces_the_parent_with_the_interface() {
        check(
            r#"<?php
use Doctrine\ODM\MongoDB\Id\AbstractIdGenerator;

final class SomeGenerator extends AbstractIdGenerator
{
}
"#,
            r#"<?php
use Doctrine\ODM\MongoDB\Id\AbstractIdGenerator;

final class SomeGenerator implements \Doctrine\ODM\MongoDB\Id\IdGenerator
{
}
"#,
        );
    }

    #[test]
    fn appends_the_interface_to_other_interfaces() {
        check(
            r#"<?php
final class SomeGenerator extends \Doctrine\ODM\MongoDB\Id\AbstractIdGenerator implements \Countable
{
}
"#,
            r#"<?php
final class SomeGenerator implements \Countable, \Doctrine\ODM\MongoDB\Id\IdGenerator
{
}
"#,
        );
    }

    #[test]
    fn keeps_an_interface_already_implemented() {
        check(
            r#"<?php
use Doctrine\ODM\MongoDB\Id\AbstractIdGenerator;
use Doctrine\ODM\MongoDB\Id\IdGenerator;

final class SomeGenerator extends AbstractIdGenerator implements IdGenerator
{
}
"#,
            r#"<?php
use Doctrine\ODM\MongoDB\Id\AbstractIdGenerator;
use Doctrine\ODM\MongoDB\Id\IdGenerator;

final class SomeGenerator implements IdGenerator
{
}
"#,
        );
    }

    #[test]
    fn skips_another_parent() {
        check(
            r#"<?php
namespace App;

final class SomeGenerator extends AbstractIdGenerator
{
}
"#,
            r#"<?php
namespace App;

final class SomeGenerator extends AbstractIdGenerator
{
}
"#,
        );
    }
}
