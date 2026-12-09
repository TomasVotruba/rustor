//! Splits a Sensio `#[Security("is_granted('A') and is_granted('B')")]` into one `#[IsGranted('A')]` per role - port
//! of Rector's SplitAndSecurityAttributeToIsGrantedRector. An expression with an `or`, or with any part that is not
//! a plain role check, is left alone.

use php_parser::ast::{Arena, Node, Vec};
use php_parser::visitor::leading::leading_token_mut;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::blankline::collapse_tree;
use rustor_base::rule::internal::doctrineannotation::append_groups;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::symfony::{access_right, is_granted, security_expression};
use rustor_base::rule::internal::tokens;

/// Splits the attributes.
pub struct SplitAndSecurityAttributeToIsGranted;

impl Rule for SplitAndSecurityAttributeToIsGranted {
    fn name(&self) -> &'static str {
        "split-and-security-attribute-to-is-granted"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if matches!(node, Node::StmtClass(_) | Node::StmtClassMethod(_)) {
                changed |= refactor(arena, node);
            }
            true
        });
        changed
    }
}

fn attribute_groups<'t, 'a>(node: &'t mut Node<'a>) -> Option<&'t mut Option<Vec<'a, Node<'a>>>> {
    match node {
        Node::StmtClass(typed) => Some(&mut typed.attr_groups),
        Node::StmtClassMethod(typed) => Some(&mut typed.attr_groups),
        _ => None,
    }
}

fn refactor<'a>(arena: &'a Arena, node: &mut Node<'a>) -> bool {
    let Some(groups) = attribute_groups(node) else {
        return false;
    };
    let mut matched_groups: std::vec::Vec<bool> = std::vec::Vec::new();
    let mut added: std::vec::Vec<Node<'a>> = std::vec::Vec::new();
    for group in groups.iter().flatten() {
        let Node::AttributeGroup(group) = group else {
            matched_groups.push(false);
            continue;
        };
        let Some((access_rights, matched)) = split_group(group) else {
            return false;
        };
        matched_groups.push(matched);
        if !matched {
            continue;
        }
        for access_right in access_rights {
            let Some(granted) = is_granted(arena, &access_right) else {
                return false;
            };
            added.push(granted);
        }
    }
    if added.is_empty() {
        return false;
    }
    let mut kept = Vec::new_in(arena);
    let mut removed_leading = None;
    for (group, matched) in groups.take().into_iter().flatten().zip(matched_groups) {
        if !matched {
            kept.push(group);
            continue;
        }
        if kept.is_empty()
            && removed_leading.is_none()
            && let Node::AttributeGroup(typed) = &group
        {
            removed_leading = Some(typed.open_attribute_tkn.and_then(|token| token.free_floating));
        }
    }
    *groups = (!kept.is_empty()).then_some(kept);
    // the removed first group hands its leading whitespace on
    if let Some(trivia) = removed_leading
        && let Some(leading) = leading_token_mut(node)
    {
        *leading = tokens::with_trivia(arena, leading, trivia);
    }
    append_groups(arena, node, added);
    // Rector reprints the changed class or method without its blank lines
    collapse_tree(arena, node);
    true
}

/// The roles of the group's `and`-joined Security attribute, and whether the group matched; none when the node must
/// be left alone, a split expression holding something other than role checks.
fn split_group(group: &php_parser::ast::AttributeGroup<'_>) -> Option<(std::vec::Vec<String>, bool)> {
    let mut access_rights = std::vec::Vec::new();
    let mut matched = false;
    for attribute in group.attrs.iter().flatten() {
        let Node::Attribute(attribute) = attribute else {
            continue;
        };
        let Some(expression) = security_expression(attribute) else {
            continue;
        };
        if expression.contains(" or ") {
            continue;
        }
        let separator = if expression.contains(" && ") {
            " && "
        } else if expression.contains(" and ") {
            " and "
        } else {
            continue;
        };
        for part in expression.split(separator) {
            access_rights.push(access_right(part)?);
        }
        matched = true;
    }
    Some((access_rights, matched))
}

#[cfg(test)]
mod tests {
    use super::SplitAndSecurityAttributeToIsGranted;
    use rustor_base::testing::assert_rule;

    #[test]
    fn skip_single_or() {
        let source = r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\Class_\SplitAndSecurityAttributeToIsGrantedRector\Fixture;

use Sensio\Bundle\FrameworkExtraBundle\Configuration\Security;

#[Security("(is_granted('ROLE_USER') and is_granted('ROLE_ADMIN')) or is_granted('ROLE_SUDO')")]
final class TwoSecurityAttributes
{

}"#;
        assert_rule(&SplitAndSecurityAttributeToIsGranted, source, source);
    }

    #[test]
    fn with_ampersand_attributes() {
        assert_rule(
            &SplitAndSecurityAttributeToIsGranted,
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\Class_\SplitAndSecurityAttributeToIsGrantedRector\Fixture;

use Sensio\Bundle\FrameworkExtraBundle\Configuration\Security;

#[Security("is_granted('ROLE_USER') && is_granted('ROLE_ADMIN')")]
final class WithAmpersandAttributes
{
}"#,
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\Class_\SplitAndSecurityAttributeToIsGrantedRector\Fixture;

use Sensio\Bundle\FrameworkExtraBundle\Configuration\Security;

#[\Sensio\Bundle\FrameworkExtraBundle\Configuration\IsGranted('ROLE_USER')]
#[\Sensio\Bundle\FrameworkExtraBundle\Configuration\IsGranted('ROLE_ADMIN')]
final class WithAmpersandAttributes
{
}"#,
        );
    }

    #[test]
    fn method() {
        assert_rule(
            &SplitAndSecurityAttributeToIsGranted,
            r#"<?php

use Sensio\Bundle\FrameworkExtraBundle\Configuration\Security;

final class SomeController
{
    #[Security("is_granted('ROLE_USER') and has_role('ROLE_ADMIN')")]
    public function index()
    {
    }
}"#,
            r#"<?php

use Sensio\Bundle\FrameworkExtraBundle\Configuration\Security;

final class SomeController
{
    #[\Sensio\Bundle\FrameworkExtraBundle\Configuration\IsGranted('ROLE_USER')]
    #[\Sensio\Bundle\FrameworkExtraBundle\Configuration\IsGranted('ROLE_ADMIN')]
    public function index()
    {
    }
}"#,
        );
    }

    #[test]
    fn method_with_non_role_part() {
        let source = r#"<?php

use Sensio\Bundle\FrameworkExtraBundle\Configuration\Security;

final class SomeController
{
    #[Security("is_granted('ROLE_USER') and user.isActive()")]
    public function index()
    {
    }
}"#;
        assert_rule(&SplitAndSecurityAttributeToIsGranted, source, source);
    }
}
