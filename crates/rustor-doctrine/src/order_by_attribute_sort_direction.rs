//! Replaces the direction strings of the `OrderBy` mapping attribute with
//! `SortDirection` cases.

use php_parser::ast::Node;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::{sort_direction_case, sort_direction_fetch};
use rustor_base::rule::internal::nodewalk::inspect_mut;

const ORDER_BY_ATTRIBUTE: &str = "Doctrine\\ORM\\Mapping\\OrderBy";

/// Replaces OrderBy attribute direction strings with SortDirection cases.
pub struct OrderByAttributeSortDirection;

impl Rule for OrderByAttributeSortDirection {
    fn name(&self) -> &'static str {
        "doctrine-order-by-attribute-sort-direction"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::Attribute(attribute) = node else {
                return true;
            };
            let name = attribute.name.as_ref().and_then(resolved_name).unwrap_or_default();
            if !name
                .strip_prefix('\\')
                .unwrap_or(name)
                .eq_ignore_ascii_case(ORDER_BY_ATTRIBUTE)
            {
                return true;
            }
            let Some(Node::Argument(argument)) = attribute.args.as_mut().and_then(|args| args.first_mut()) else {
                return true;
            };
            let Some(Node::ExprArray(array)) = argument.expr.as_mut() else {
                return true;
            };
            for item in array.items.iter_mut().flatten() {
                let Node::ExprArrayItem(item) = item else {
                    continue;
                };
                let Some(value) = item.val.as_ref() else {
                    continue;
                };
                let Some(direction_case) = sort_direction_case(value) else {
                    continue;
                };
                if let Some(fetch) = sort_direction_fetch(context.arena, direction_case, value) {
                    item.val = Some(fetch);
                    changed = true;
                }
            }
            false
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::OrderByAttributeSortDirection;
    use rustor_base::testing::assert_rule;

    #[test]
    fn replaces_strings_and_order_cases() {
        assert_rule(
            &OrderByAttributeSortDirection,
            "<?php\nuse Doctrine\\ORM\\Mapping as ORM;\nuse Doctrine\\Common\\Collections\\Order;\nclass Replace\n{\n    #[ORM\\OrderBy(['updatedAt' => 'desc', 'id' => Order::Ascending])]\n    protected $logs;\n}",
            "<?php\nuse Doctrine\\ORM\\Mapping as ORM;\nuse Doctrine\\Common\\Collections\\Order;\nclass Replace\n{\n    #[ORM\\OrderBy(['updatedAt' => \\SortDirection::Descending, 'id' => \\SortDirection::Ascending])]\n    protected $logs;\n}",
        );
    }

    #[test]
    fn skips_existing_sort_direction_cases() {
        assert_rule(
            &OrderByAttributeSortDirection,
            "<?php\nuse Doctrine\\ORM\\Mapping as ORM;\nuse SortDirection as Direction;\nclass Skip\n{\n    #[ORM\\OrderBy(['ordering' => Direction::Ascending])]\n    protected $aliased;\n}",
            "<?php\nuse Doctrine\\ORM\\Mapping as ORM;\nuse SortDirection as Direction;\nclass Skip\n{\n    #[ORM\\OrderBy(['ordering' => Direction::Ascending])]\n    protected $aliased;\n}",
        );
    }
}
