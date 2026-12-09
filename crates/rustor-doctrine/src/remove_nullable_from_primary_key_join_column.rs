//! Drops `nullable:` from the join columns of a primary key or many-to-many
//! association, which ORM 3 rejects.

use php_parser::ast::{Arena, Attribute, Node, Vec as ArenaVec};
use php_parser::token::Token;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::is_name;
use rustor_base::rule::internal::nodeutil::{has_attribute, identifier_name, move_leading_trivia};
use rustor_base::rule::internal::nodewalk::inspect_mut;

const ID_ATTRIBUTE: &str = "Doctrine\\ORM\\Mapping\\Id";
const MANY_TO_MANY_ATTRIBUTE: &str = "Doctrine\\ORM\\Mapping\\ManyToMany";
const JOIN_TABLE_ATTRIBUTE: &str = "Doctrine\\ORM\\Mapping\\JoinTable";
const JOIN_COLUMN_ATTRIBUTE: &str = "Doctrine\\ORM\\Mapping\\JoinColumn";
const INVERSE_JOIN_COLUMN_ATTRIBUTE: &str = "Doctrine\\ORM\\Mapping\\InverseJoinColumn";

/// Removes `nullable:` from the join columns of an id or many-to-many property
/// or promoted parameter.
pub struct RemoveNullableFromPrimaryKeyJoinColumn;

impl Rule for RemoveNullableFromPrimaryKeyJoinColumn {
    fn name(&self) -> &'static str {
        "doctrine-remove-nullable-from-primary-key-join-column"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            match node {
                Node::StmtPropertyList(list) => changed |= refactor(context.arena, list.attr_groups.as_mut()),
                Node::Parameter(parameter) => changed |= refactor(context.arena, parameter.attr_groups.as_mut()),
                _ => {}
            }
            true
        });
        changed
    }
}

/// Returns whether it removed any `nullable:`.
fn refactor<'a>(arena: &'a Arena, attribute_groups: Option<&mut ArenaVec<'a, Node<'a>>>) -> bool {
    let Some(attribute_groups) = attribute_groups else {
        return false;
    };
    let is_primary_key = has_attribute(attribute_groups, ID_ATTRIBUTE);
    let is_many_to_many = has_attribute(attribute_groups, MANY_TO_MANY_ATTRIBUTE);
    if !is_primary_key && !is_many_to_many {
        return false;
    }
    let mut changed = false;
    for group in attribute_groups.iter_mut() {
        let Node::AttributeGroup(group) = group else {
            continue;
        };
        for attribute in group.attrs.iter_mut().flatten() {
            let Node::Attribute(attribute) = attribute else {
                continue;
            };
            if is_join_column(attribute.name.as_ref()) {
                let removed = remove_nullable(arena, &mut attribute.args, &mut attribute.separator_tkns);
                changed |= removed;
                if removed && attribute.args.as_ref().is_none_or(|args| args.is_empty()) {
                    attribute.args = None;
                    attribute.open_parenthesis_tkn = None;
                    attribute.close_parenthesis_tkn = None;
                }
                continue;
            }
            if is_many_to_many && is_name(attribute.name.as_ref(), JOIN_TABLE_ATTRIBUTE) {
                changed |= refactor_join_table(arena, attribute);
            }
        }
    }
    changed
}

/// Removes `nullable:` from each `new JoinColumn()` listed in a JoinTable's
/// joinColumns or inverseJoinColumns; returns whether it removed any.
fn refactor_join_table<'a>(arena: &'a Arena, attribute: &mut Attribute<'a>) -> bool {
    let mut changed = false;
    for argument in attribute.args.iter_mut().flatten() {
        let Node::Argument(argument) = argument else {
            continue;
        };
        if !matches!(
            identifier_name(argument.name.as_ref()),
            Some("joinColumns" | "inverseJoinColumns")
        ) {
            continue;
        }
        let Some(Node::ExprArray(array)) = argument.expr.as_mut() else {
            continue;
        };
        for item in array.items.iter_mut().flatten() {
            let Node::ExprArrayItem(item) = item else {
                continue;
            };
            let Some(Node::ExprNew(new)) = item.val.as_mut() else {
                continue;
            };
            if is_join_column(new.class.as_ref()) {
                changed |= remove_nullable(arena, &mut new.args, &mut new.separator_tkns);
            }
        }
    }
    changed
}

fn is_join_column(name: Option<&Node<'_>>) -> bool {
    is_name(name, JOIN_COLUMN_ATTRIBUTE) || is_name(name, INVERSE_JOIN_COLUMN_ATTRIBUTE)
}

/// Drops the first named `nullable:` argument with the separator joining it to
/// its neighbour. A first-class callable is left alone.
fn remove_nullable<'a>(
    arena: &'a Arena,
    arguments: &mut Option<ArenaVec<'a, Node<'a>>>,
    separators: &mut Option<ArenaVec<'a, &'a Token<'a>>>,
) -> bool {
    let Some(list) = arguments.as_mut() else {
        return false;
    };
    let mut found = None;
    for (index, argument) in list.iter().enumerate() {
        let Node::Argument(typed) = argument else {
            return false;
        };
        if typed.expr.is_none() {
            return false;
        }
        if typed.name.is_some() && identifier_name(typed.name.as_ref()) == Some("nullable") {
            found = Some(index);
            break;
        }
    }
    let Some(index) = found else {
        return false;
    };
    let removed = list.remove(index);
    if let Some(separator_list) = separators.as_mut() {
        if index > 0 {
            if index - 1 < separator_list.len() {
                separator_list.remove(index - 1);
            }
        } else if !separator_list.is_empty() {
            separator_list.remove(0);
            if let Some(first) = list.first_mut() {
                move_leading_trivia(arena, &removed, first);
            }
        }
    }
    if list.is_empty() {
        *separators = None;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::RemoveNullableFromPrimaryKeyJoinColumn;
    use rustor_base::testing::assert_rule;

    #[test]
    fn removes_nullable_from_an_id_join_column() {
        assert_rule(
            &RemoveNullableFromPrimaryKeyJoinColumn,
            "<?php
use Doctrine\\ORM\\Mapping as ORM;
#[ORM\\Entity]
class User
{
    #[ORM\\Id]
    #[ORM\\ManyToOne(targetEntity: Family::class)]
    #[ORM\\JoinColumn(name: 'family_id', nullable: true)]
    private ?Family $family;

    #[ORM\\Id]
    #[ORM\\OneToOne(targetEntity: Account::class)]
    #[ORM\\JoinColumn(nullable: false)]
    private Account $account;
}",
            "<?php
use Doctrine\\ORM\\Mapping as ORM;
#[ORM\\Entity]
class User
{
    #[ORM\\Id]
    #[ORM\\ManyToOne(targetEntity: Family::class)]
    #[ORM\\JoinColumn(name: 'family_id')]
    private ?Family $family;

    #[ORM\\Id]
    #[ORM\\OneToOne(targetEntity: Account::class)]
    #[ORM\\JoinColumn]
    private Account $account;
}",
        );
    }

    #[test]
    fn removes_nullable_from_the_join_table_columns_of_a_many_to_many() {
        assert_rule(
            &RemoveNullableFromPrimaryKeyJoinColumn,
            "<?php
use Doctrine\\ORM\\Mapping as ORM;
class User
{
    #[ORM\\ManyToMany(targetEntity: Tag::class)]
    #[ORM\\JoinTable(name: 'user_tag', joinColumns: [new ORM\\JoinColumn(nullable: true, name: 'user_id')])]
    private $tags;
}",
            "<?php
use Doctrine\\ORM\\Mapping as ORM;
class User
{
    #[ORM\\ManyToMany(targetEntity: Tag::class)]
    #[ORM\\JoinTable(name: 'user_tag', joinColumns: [new ORM\\JoinColumn(name: 'user_id')])]
    private $tags;
}",
        );
    }

    #[test]
    fn leaves_a_non_key_join_column_and_a_positional_nullable() {
        let source = "<?php
use Doctrine\\ORM\\Mapping as ORM;
class User
{
    #[ORM\\ManyToOne(targetEntity: Family::class)]
    #[ORM\\JoinColumn(name: 'family_id', nullable: true)]
    private ?Family $family;

    #[ORM\\Id]
    #[ORM\\ManyToOne(targetEntity: Owner::class)]
    #[ORM\\JoinColumn('owner_id', 'id', false, false, true)]
    private Owner $owner;
}";
        assert_rule(&RemoveNullableFromPrimaryKeyJoinColumn, source, source);
    }
}
