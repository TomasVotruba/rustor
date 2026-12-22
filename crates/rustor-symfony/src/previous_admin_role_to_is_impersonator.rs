//! Replaces the "ROLE_PREVIOUS_ADMIN" role Symfony 5.1 deprecated with the "IS_IMPERSONATOR" attribute.

use php_parser::ast::{Arena, Node, Vec};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::phpstring;
use rustor_base::rule::internal::tokens;

/// Rewrites a 'ROLE_PREVIOUS_ADMIN' argument or array value to 'IS_IMPERSONATOR', keeping its quotes; a call, array
/// or attribute that also lists 'IS_IMPERSONATOR' accepts both roles on purpose and is left as it is.
pub struct PreviousAdminRoleToIsImpersonator;

impl Rule for PreviousAdminRoleToIsImpersonator {
    fn name(&self) -> &'static str {
        "previous-admin-role-to-is-impersonator"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let items = match node {
                Node::ExprArray(array) => array.items.as_mut(),
                Node::Attribute(attribute) => attribute.args.as_mut(),
                Node::ExprFunctionCall(call) => call.args.as_mut(),
                Node::ExprMethodCall(call) => call.args.as_mut(),
                Node::ExprNullsafeMethodCall(call) => call.args.as_mut(),
                Node::ExprStaticCall(call) => call.args.as_mut(),
                Node::ExprNew(new) => new.args.as_mut(),
                _ => None,
            };
            if let Some(items) = items {
                changed |= rename_roles(arena, items);
            }
            true
        });
        changed
    }
}

fn rename_roles<'a>(arena: &'a Arena, items: &mut Vec<'a, Node<'a>>) -> bool {
    if items
        .iter()
        .any(|item| value(item).is_some_and(|role| role == b"IS_IMPERSONATOR"))
    {
        return false;
    }
    let mut changed = false;
    for item in items.iter_mut() {
        if value(item).is_none_or(|role| role != b"ROLE_PREVIOUS_ADMIN") {
            continue;
        }
        let slot = match item {
            Node::Argument(argument) => argument.expr.as_mut(),
            Node::ExprArrayItem(array_item) => array_item.val.as_mut(),
            _ => None,
        };
        let Some(Node::ScalarString(literal)) = slot else {
            continue;
        };
        let (Some(token), Some((_, quote))) =
            (literal.string_tkn, phpstring::decode(literal.value.unwrap_or_default()))
        else {
            continue;
        };
        let quote = char::from(quote);
        let replaced = format!("{quote}IS_IMPERSONATOR{quote}");
        literal.value = Some(arena.alloc_str(&replaced).as_bytes());
        literal.string_tkn = Some(tokens::with_value(arena, token, &replaced));
        changed = true;
    }
    changed
}

/// The decoded string an argument or array item holds as its value.
fn value(item: &Node<'_>) -> Option<std::vec::Vec<u8>> {
    let slot = match item {
        Node::Argument(argument) => argument.expr.as_ref(),
        Node::ExprArrayItem(array_item) => array_item.val.as_ref(),
        _ => None,
    };
    let Some(Node::ScalarString(literal)) = slot else {
        return None;
    };
    literal.string_tkn?;
    phpstring::decode(literal.value.unwrap_or_default()).map(|(value, _)| value)
}

#[cfg(test)]
mod tests {
    use super::PreviousAdminRoleToIsImpersonator;
    use rustor_base::testing::assert_rule;

    #[test]
    fn renames_the_role() {
        assert_rule(
            &PreviousAdminRoleToIsImpersonator,
            "<?php
$granted = $this->isGranted('ROLE_PREVIOUS_ADMIN') || $this->isGranted(\"ROLE_PREVIOUS_ADMIN\");",
            "<?php
$granted = $this->isGranted('IS_IMPERSONATOR') || $this->isGranted(\"IS_IMPERSONATOR\");",
        );
    }

    #[test]
    fn renames_the_role_in_an_array_and_an_attribute() {
        assert_rule(
            &PreviousAdminRoleToIsImpersonator,
            "<?php
#[IsGranted('ROLE_PREVIOUS_ADMIN')]
function run() { return ['ROLE_ADMIN', 'ROLE_PREVIOUS_ADMIN']; }",
            "<?php
#[IsGranted('IS_IMPERSONATOR')]
function run() { return ['ROLE_ADMIN', 'IS_IMPERSONATOR']; }",
        );
    }

    #[test]
    fn leaves_the_role_next_to_is_impersonator() {
        let source = "<?php
$constraint = $this->logicalOr('IS_IMPERSONATOR', 'ROLE_PREVIOUS_ADMIN');
$roles = ['IS_IMPERSONATOR', 'ROLE_PREVIOUS_ADMIN'];";
        assert_rule(&PreviousAdminRoleToIsImpersonator, source, source);
    }

    #[test]
    fn leaves_other_roles_and_other_slots_untouched() {
        let source = "<?php
$granted = $this->isGranted('ROLE_ADMIN') || $this->isGranted('ROLE_PREVIOUS_ADMIN_EXTRA');
$previous = $role === 'ROLE_PREVIOUS_ADMIN';";
        assert_rule(&PreviousAdminRoleToIsImpersonator, source, source);
    }
}
