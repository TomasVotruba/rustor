//! Drops the ODM `InheritanceType('COLLECTION_PER_CLASS')` attribute, which
//! MongoDB ODM never supported.

use php_parser::ast::{Arena, Attribute, Node, StmtClass};
use php_parser::token::{Token, TokenId};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::string_value;
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodewalk::{inspect_mut, set_leading_trivia};
use rustor_base::rule::internal::tokens::Trivia;

const INHERITANCE_TYPE_ATTRIBUTES: &[&str] = &[
    "Doctrine\\ODM\\MongoDB\\Mapping\\Annotations\\InheritanceType",
    "Doctrine\\ODM\\MongoDB\\Mapping\\Attribute\\InheritanceType",
];

/// Removes a class's COLLECTION_PER_CLASS InheritanceType attribute, and its
/// attribute group when nothing else is left in it.
pub struct RemoveCollectionPerClassInheritanceType;

impl Rule for RemoveCollectionPerClassInheritanceType {
    fn name(&self) -> &'static str {
        "doctrine-remove-collection-per-class-inheritance-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            let removed: Vec<(usize, usize)> = class
                .attr_groups
                .iter()
                .flatten()
                .flat_map(|group| {
                    let attributes = match group {
                        Node::AttributeGroup(typed) => typed.attrs.as_deref().unwrap_or_default(),
                        _ => &[],
                    };
                    attributes
                        .iter()
                        .filter(|attribute| {
                            matches!(attribute, Node::Attribute(attribute)
                                if is_inheritance_type(attribute) && is_collection_per_class(attribute))
                        })
                        .map(move |attribute| (node_address(group), node_address(attribute)))
                })
                .collect();
            for (group, attribute) in removed {
                let Node::StmtClass(class) = node else {
                    return true;
                };
                changed = true;
                if let Some(trivia) = remove_attribute(context.arena, class, group, attribute) {
                    set_leading_trivia(context.arena, node, trivia);
                }
            }
            true
        });
        changed
    }
}

fn is_inheritance_type(attribute: &Attribute<'_>) -> bool {
    let name = attribute.name.as_ref().and_then(resolved_name).unwrap_or_default();
    let name = name.strip_prefix('\\').unwrap_or(name);
    INHERITANCE_TYPE_ATTRIBUTES
        .iter()
        .any(|class| class.eq_ignore_ascii_case(name))
}

fn is_collection_per_class(attribute: &Attribute<'_>) -> bool {
    let [Node::Argument(argument)] = attribute.args.as_deref().unwrap_or_default() else {
        return false;
    };
    argument.variadic_tkn.is_none()
        && argument
            .expr
            .as_ref()
            .and_then(string_value)
            .is_some_and(|value| value == b"COLLECTION_PER_CLASS")
}

/// Drops the attribute, and its group when it was alone there. Returns the
/// leading trivia the class takes over when its first group went.
fn remove_attribute<'a>(
    arena: &'a Arena,
    class: &mut StmtClass<'a>,
    group_address: usize,
    attribute_address: usize,
) -> Option<Trivia<'a>> {
    let groups = class.attr_groups.as_mut()?;
    let group_index = groups.iter().position(|group| node_address(group) == group_address)?;
    let Node::AttributeGroup(group) = &mut groups[group_index] else {
        return None;
    };
    let attributes = group.attrs.as_mut()?;
    if attributes.len() > 1 {
        let index = attributes
            .iter()
            .position(|attribute| node_address(attribute) == attribute_address)?;
        attributes.remove(index);
        if let Some(separators) = group.separator_tkns.as_mut()
            && !separators.is_empty()
        {
            separators.remove(index.min(separators.len() - 1));
        }
        if index == 0 {
            set_leading_trivia(arena, &mut attributes[0], None);
        }
        return None;
    }
    let trivia = group.open_attribute_tkn.and_then(|token| token.free_floating);
    // a comment before a later group has nowhere to go
    if group_index > 0 && has_comment(trivia) {
        return None;
    }
    groups.remove(group_index);
    (group_index == 0).then_some(trivia)
}

fn has_comment(trivia: Option<&[Token<'_>]>) -> bool {
    trivia
        .unwrap_or_default()
        .iter()
        .any(|free_floating| free_floating.id != TokenId::T_WHITESPACE)
}

#[cfg(test)]
mod tests {
    use super::RemoveCollectionPerClassInheritanceType;
    use rustor_base::testing::assert_rule;

    #[test]
    fn removes_the_attribute_group() {
        assert_rule(
            &RemoveCollectionPerClassInheritanceType,
            "<?php\nuse Doctrine\\ODM\\MongoDB\\Mapping\\Attribute as ODM;\n\n#[ODM\\Document]\n#[ODM\\InheritanceType('COLLECTION_PER_CLASS')]\nclass Section\n{\n}\n",
            "<?php\nuse Doctrine\\ODM\\MongoDB\\Mapping\\Attribute as ODM;\n\n#[ODM\\Document]\nclass Section\n{\n}\n",
        );
    }

    #[test]
    fn removes_the_first_attribute_group_keeping_its_leading_lines() {
        assert_rule(
            &RemoveCollectionPerClassInheritanceType,
            "<?php\nuse Doctrine\\ODM\\MongoDB\\Mapping\\Annotations as ODM;\n\n#[ODM\\InheritanceType(\"COLLECTION_PER_CLASS\")]\n#[ODM\\Document]\nclass Section\n{\n}\n",
            "<?php\nuse Doctrine\\ODM\\MongoDB\\Mapping\\Annotations as ODM;\n\n#[ODM\\Document]\nclass Section\n{\n}\n",
        );
    }

    #[test]
    fn removes_the_attribute_from_a_shared_group() {
        assert_rule(
            &RemoveCollectionPerClassInheritanceType,
            "<?php\nuse Doctrine\\ODM\\MongoDB\\Mapping\\Attribute as ODM;\n\n#[ODM\\InheritanceType(value: 'COLLECTION_PER_CLASS'), ODM\\Document]\nclass Section\n{\n}\n",
            "<?php\nuse Doctrine\\ODM\\MongoDB\\Mapping\\Attribute as ODM;\n\n#[ODM\\Document]\nclass Section\n{\n}\n",
        );
    }

    #[test]
    fn skips_another_inheritance_type_and_the_orm_attribute() {
        assert_rule(
            &RemoveCollectionPerClassInheritanceType,
            "<?php\nuse Doctrine\\ODM\\MongoDB\\Mapping\\Attribute as ODM;\n\n#[ODM\\InheritanceType('SINGLE_COLLECTION')]\n#[\\Doctrine\\ORM\\Mapping\\InheritanceType('COLLECTION_PER_CLASS')]\nclass Section\n{\n}\n",
            "<?php\nuse Doctrine\\ODM\\MongoDB\\Mapping\\Attribute as ODM;\n\n#[ODM\\InheritanceType('SINGLE_COLLECTION')]\n#[\\Doctrine\\ORM\\Mapping\\InheritanceType('COLLECTION_PER_CLASS')]\nclass Section\n{\n}\n",
        );
    }
}
