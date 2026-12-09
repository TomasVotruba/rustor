//! Splits a grouped class constant declaration into one declaration per constant, so
//! `const A = 1, B = 2;` becomes two statements, each repeating the attributes, modifiers and type.

use php_parser::ast::{Arena, Node, StmtClassConstList, Vec};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::groupsplit;
use rustor_base::rule::internal::nodewalk::{self, leading_token, token_comments};

/// Splits every grouped class constant declaration.
#[derive(Default)]
pub struct SplitGroupedClassConstants;

impl Rule for SplitGroupedClassConstants {
    fn name(&self) -> &'static str {
        "split-grouped-class-constants"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        nodewalk::rewrite_statements(root, &mut |statements| {
            let splittable = |statement: &Node<'_>| matches!(statement, Node::StmtClassConstList(constant_list) if is_splittable(constant_list));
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

/// A declaration of two or more constants whose commas and constants carry no comment, which a split
/// could not place.
fn is_splittable(constant_list: &StmtClassConstList<'_>) -> bool {
    let constants = constant_list.consts.as_deref().unwrap_or_default();
    if constants.len() < 2 {
        return false;
    }
    let separators = constant_list.separator_tkns.as_deref().unwrap_or_default();
    if separators
        .iter()
        .any(|separator| !token_comments(Some(separator)).is_empty())
    {
        return false;
    }
    constants
        .iter()
        .all(|constant| token_comments(leading_token(constant)).is_empty())
}

/// Cuts the declaration down to its first constant and returns a copy of its header for each further
/// constant.
fn split<'a>(arena: &'a Arena, statement: &mut Node<'a>) -> std::vec::Vec<Node<'a>> {
    let Node::StmtClassConstList(constant_list) = statement else {
        return std::vec::Vec::new();
    };
    let Some(mut constants) = constant_list.consts.take() else {
        return std::vec::Vec::new();
    };
    constant_list.separator_tkns = None;
    let rest: std::vec::Vec<Node<'a>> = constants.drain(1..).collect();
    let item_trivia = constants
        .first()
        .and_then(leading_token)
        .and_then(|leading| groupsplit::item_trivia(arena, leading.free_floating));
    if let Some(first) = constants.first_mut() {
        nodewalk::set_leading_trivia(arena, first, item_trivia);
    }

    let mut siblings = std::vec::Vec::with_capacity(rest.len());
    for mut constant in rest {
        let mut sibling = nodewalk::clone(arena, statement);
        let leading = leading_token(&sibling).and_then(|leading| leading.free_floating);
        nodewalk::set_leading_trivia(arena, &mut sibling, groupsplit::sibling_trivia(arena, leading));
        nodewalk::set_leading_trivia(arena, &mut constant, item_trivia);
        if let Node::StmtClassConstList(sibling_list) = &mut sibling {
            let mut consts = Vec::new_in(arena);
            consts.push(constant);
            sibling_list.consts = Some(consts);
            sibling_list.semi_colon_tkn = Some(groupsplit::semicolon(arena));
        }
        siblings.push(sibling);
    }
    if let Node::StmtClassConstList(constant_list) = statement {
        constant_list.consts = Some(constants);
    }
    siblings
}

#[cfg(test)]
mod tests {
    use super::SplitGroupedClassConstants;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&SplitGroupedClassConstants, source, expected);
    }

    #[test]
    fn splits_two_constants_onto_their_own_lines() {
        check(
            "<?php
class Fixture
{
    const HI = true, AHOJ = 'true';
}
",
            "<?php
class Fixture
{
    const HI = true;
    const AHOJ = 'true';
}
",
        );
    }

    #[test]
    fn repeats_the_modifiers_and_type_on_each_constant() {
        check(
            "<?php
class Fixture
{
    public const int B = 2, C = 3, D = 4;
}
",
            "<?php
class Fixture
{
    public const int B = 2;
    public const int C = 3;
    public const int D = 4;
}
",
        );
    }

    #[test]
    fn repeats_the_attribute_and_docblock_without_the_blank_line_above() {
        check(
            "<?php
class Fixture
{
    const A = 1;

    /** @internal */
    #[ConstantMetadata]
    private const D = 4, E = 5;
}
",
            "<?php
class Fixture
{
    const A = 1;

    /** @internal */
    #[ConstantMetadata]
    private const D = 4;
    /** @internal */
    #[ConstantMetadata]
    private const E = 5;
}
",
        );
    }

    #[test]
    fn keeps_tab_indentation_and_puts_a_multi_line_item_after_the_keyword() {
        check(
            "<?php\nclass Fixture\n{\n\tconst A = 1,\n\t\tB = 2;\n}\n",
            "<?php\nclass Fixture\n{\n\tconst A = 1;\n\tconst B = 2;\n}\n",
        );
    }

    #[test]
    fn splits_inside_an_interface_and_keeps_the_trailing_comment_last() {
        check(
            "<?php
interface Fixture
{
    const A = 1, B = 2; // numbers
}
",
            "<?php
interface Fixture
{
    const A = 1;
    const B = 2; // numbers
}
",
        );
    }

    #[test]
    fn pulls_items_listed_on_lines_of_their_own_up_behind_the_keyword() {
        check(
            "<?php\nclass Fixture\n{\n\tpublic const\n\t\tDevelopment = false,\n\t\tProduction = true;\n}\n",
            "<?php\nclass Fixture\n{\n\tpublic const Development = false;\n\tpublic const Production = true;\n}\n",
        );
    }

    #[test]
    fn skips_a_group_with_a_comment_before_its_first_constant() {
        let source = "<?php
class Fixture
{
    const /* first */ A = 1, B = 2;
}
";
        check(source, source);
    }

    #[test]
    fn skips_a_single_constant() {
        let source = "<?php
class Fixture
{
    const HI = true;
}
";
        check(source, source);
    }

    #[test]
    fn skips_a_group_with_a_comment_between_its_constants() {
        let source = "<?php
class Fixture
{
    const A = 1, // first
        B = 2;
}
";
        check(source, source);
    }
}
