//! Replaces the "ROLE_PREVIOUS_ADMIN" role Symfony 5.1 deprecated with the "IS_IMPERSONATOR" attribute.

use php_parser::ast::{Arena, Node, Vec};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::phpstring;
use rustor_base::rule::internal::tokens;

/// Rewrites a 'ROLE_PREVIOUS_ADMIN' string passed to a call or attribute, or listed in an array, to
/// 'IS_IMPERSONATOR', keeping its quotes. As Rector does, a list that already names 'IS_IMPERSONATOR' keeps
/// both on purpose, e.g. for older Symfony.
pub struct PreviousAdminRoleToIsImpersonator;

impl Rule for PreviousAdminRoleToIsImpersonator {
    fn name(&self) -> &'static str {
        "previous-admin-role-to-is-impersonator"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Some(items) = items(node) {
                changed |= rename_roles(arena, items);
            }
            true
        });
        changed
    }
}

/// The arguments of a call or attribute, or the items of an array.
fn items<'n, 'a>(node: &'n mut Node<'a>) -> Option<&'n mut Vec<'a, Node<'a>>> {
    match node {
        Node::ExprFunctionCall(call) => call.args.as_mut(),
        Node::ExprMethodCall(call) => call.args.as_mut(),
        Node::ExprNullsafeMethodCall(call) => call.args.as_mut(),
        Node::ExprStaticCall(call) => call.args.as_mut(),
        Node::ExprNew(call) => call.args.as_mut(),
        Node::Attribute(attribute) => attribute.args.as_mut(),
        Node::ExprArray(array) => array.items.as_mut(),
        _ => None,
    }
}

fn value<'n, 'a>(item: &'n mut Node<'a>) -> Option<&'n mut Node<'a>> {
    match item {
        Node::Argument(argument) => argument.expr.as_mut(),
        Node::ExprArrayItem(item) => item.val.as_mut(),
        _ => None,
    }
}

fn role(node: &Node<'_>) -> Option<std::vec::Vec<u8>> {
    let Node::ScalarString(literal) = node else {
        return None;
    };
    literal.string_tkn?;
    phpstring::decode(literal.value.unwrap_or_default()).map(|(value, _)| value.to_vec())
}

fn rename_roles<'a>(arena: &'a Arena, items: &mut Vec<'a, Node<'a>>) -> bool {
    let roles: std::vec::Vec<std::vec::Vec<u8>> = items
        .iter_mut()
        .filter_map(|item| value(item).and_then(|value| role(value)))
        .collect();
    if roles.iter().any(|role| role == b"IS_IMPERSONATOR") || !roles.iter().any(|role| role == b"ROLE_PREVIOUS_ADMIN") {
        return false;
    }
    for item in items.iter_mut() {
        if let Some(Node::ScalarString(literal)) = value(item)
            && let Some(token) = literal.string_tkn
            && let Some((role, quote)) = phpstring::decode(literal.value.unwrap_or_default())
            && role == b"ROLE_PREVIOUS_ADMIN"
        {
            let quote = char::from(quote);
            let replaced = format!("{quote}IS_IMPERSONATOR{quote}");
            literal.value = Some(arena.alloc_str(&replaced).as_bytes());
            literal.string_tkn = Some(tokens::with_value(arena, token, &replaced));
        }
    }
    true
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
    fn keeps_the_role_next_to_is_impersonator() {
        let source = "<?php
$constraint = $this->logicalOr('IS_IMPERSONATOR', 'ROLE_PREVIOUS_ADMIN');
return ['IS_IMPERSONATOR', 'ROLE_PREVIOUS_ADMIN'];";
        assert_rule(&PreviousAdminRoleToIsImpersonator, source, source);
    }

    #[test]
    fn keeps_a_role_outside_a_call_or_an_array() {
        let source = "<?php
$role = 'ROLE_PREVIOUS_ADMIN';";
        assert_rule(&PreviousAdminRoleToIsImpersonator, source, source);
    }

    #[test]
    fn leaves_other_roles_untouched() {
        let source = "<?php
$granted = $this->isGranted('ROLE_ADMIN') || $this->isGranted('ROLE_PREVIOUS_ADMIN_EXTRA');";
        assert_rule(&PreviousAdminRoleToIsImpersonator, source, source);
    }
}
