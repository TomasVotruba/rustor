//! Splits a grouped property declaration into one declaration per property, so
//! `public $a, $b;` becomes two statements, each repeating the attributes, modifiers and type.

use php_parser::ast::{Arena, Node, StmtPropertyList, Vec};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::groupsplit;
use rustor_base::rule::internal::nodewalk::{self, leading_token, token_comments};

/// Splits every grouped property declaration.
#[derive(Default)]
pub struct SplitGroupedProperties;

impl Rule for SplitGroupedProperties {
    fn name(&self) -> &'static str {
        "split-grouped-properties"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        nodewalk::rewrite_statements(root, &mut |statements| {
            let splittable = |statement: &Node<'_>| matches!(statement, Node::StmtPropertyList(property_list) if is_splittable(property_list));
            if !statements.iter().any(splittable) {
                return;
            }
            changed = true;
            let all = std::mem::replace(statements, Vec::new_in(arena));
            for mut statement in all {
                if splittable(&statement) {
                    let siblings = split(arena, &mut statement);
                    statements.push(statement);
                    statements.extend(siblings);
                } else {
                    statements.push(statement);
                }
            }
        });
        changed
    }
}

/// A declaration of two or more properties whose commas and properties carry no comment, which a split
/// could not place. A hooked property declares a single property, so it never qualifies.
fn is_splittable(property_list: &StmtPropertyList<'_>) -> bool {
    let properties = property_list.props.as_deref().unwrap_or_default();
    if properties.len() < 2 || property_list.hooks.is_some() {
        return false;
    }
    let separators = property_list.separator_tkns.as_deref().unwrap_or_default();
    if separators
        .iter()
        .any(|separator| !token_comments(Some(separator)).is_empty())
    {
        return false;
    }
    properties
        .iter()
        .all(|property| token_comments(leading_token(property)).is_empty())
}

/// Cuts the declaration down to its first property and returns a copy of its header for each further
/// property.
fn split<'a>(arena: &'a Arena, statement: &mut Node<'a>) -> std::vec::Vec<Node<'a>> {
    let Node::StmtPropertyList(property_list) = statement else {
        return std::vec::Vec::new();
    };
    let Some(mut properties) = property_list.props.take() else {
        return std::vec::Vec::new();
    };
    property_list.separator_tkns = None;
    let rest: std::vec::Vec<Node<'a>> = properties.drain(1..).collect();
    let item_trivia = properties
        .first()
        .and_then(leading_token)
        .and_then(|leading| groupsplit::item_trivia(arena, leading.free_floating));
    if let Some(first) = properties.first_mut() {
        nodewalk::set_leading_trivia(arena, first, item_trivia);
    }

    let mut siblings = std::vec::Vec::with_capacity(rest.len());
    for mut property in rest {
        let mut sibling = nodewalk::clone(arena, statement);
        let leading = leading_token(&sibling).and_then(|leading| leading.free_floating);
        nodewalk::set_leading_trivia(arena, &mut sibling, groupsplit::sibling_trivia(arena, leading));
        nodewalk::set_leading_trivia(arena, &mut property, item_trivia);
        if let Node::StmtPropertyList(sibling_list) = &mut sibling {
            let mut props = Vec::new_in(arena);
            props.push(property);
            sibling_list.props = Some(props);
            sibling_list.semi_colon_tkn = Some(groupsplit::semicolon(arena));
        }
        siblings.push(sibling);
    }
    if let Node::StmtPropertyList(property_list) = statement {
        property_list.props = Some(properties);
    }
    siblings
}

#[cfg(test)]
mod tests {
    use super::SplitGroupedProperties;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&SplitGroupedProperties, source, expected);
    }

    #[test]
    fn splits_two_properties_and_repeats_the_docblock() {
        check(
            "<?php
class Fixture
{
    /**
     * @var string
     */
    public $isIt, $isIsThough;
}
",
            "<?php
class Fixture
{
    /**
     * @var string
     */
    public $isIt;
    /**
     * @var string
     */
    public $isIsThough;
}
",
        );
    }

    #[test]
    fn keeps_each_default_value_with_its_property() {
        check(
            "<?php
final class Fixture
{
    public $items, $moreItems = [];
}
",
            "<?php
final class Fixture
{
    public $items;
    public $moreItems = [];
}
",
        );
    }

    #[test]
    fn repeats_the_type_readonly_modifier_and_attribute() {
        check(
            "<?php
final class Fixture
{
    public function run() {}

    #[Inject]
    private readonly int $first, $second;
}
",
            "<?php
final class Fixture
{
    public function run() {}

    #[Inject]
    private readonly int $first;
    #[Inject]
    private readonly int $second;
}
",
        );
    }

    #[test]
    fn keeps_tab_indentation_inside_a_trait() {
        check(
            "<?php\ntrait Fixture\n{\n\tvar $a,\n\t\t$b;\n}\n",
            "<?php\ntrait Fixture\n{\n\tvar $a;\n\tvar $b;\n}\n",
        );
    }

    #[test]
    fn pulls_properties_listed_on_lines_of_their_own_up_behind_the_modifier() {
        check(
            "<?php\nclass Fixture\n{\n\tprivate\n\t\t$first,\n\t\t$second = 2;\n}\n",
            "<?php\nclass Fixture\n{\n\tprivate $first;\n\tprivate $second = 2;\n}\n",
        );
    }

    #[test]
    fn skips_a_single_property() {
        let source = "<?php
class Fixture
{
    public $isIt;
}
";
        check(source, source);
    }

    #[test]
    fn skips_a_group_with_a_comment_before_a_later_property() {
        let source = "<?php
class Fixture
{
    public $a,
        /** second */
        $b;
}
";
        check(source, source);
    }
}
