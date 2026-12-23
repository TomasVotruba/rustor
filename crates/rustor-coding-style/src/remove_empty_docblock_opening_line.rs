//! Drops the empty ` *` lines a multi line doc comment carries right after its
//! `/**` opener, so the text starts on the first line of the body.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::commentwalk::{self, Edit};

/// Removes empty lines that open a doc comment body.
pub struct RemoveEmptyDocblockOpeningLine;

impl Rule for RemoveEmptyDocblockOpeningLine {
    fn name(&self) -> &'static str {
        "remove-empty-docblock-opening-line"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        commentwalk::edit(
            context.arena,
            root,
            &mut |comment| match remove_opening_empty_lines(comment) {
                Some(trimmed) => {
                    changed = true;
                    Edit::Rewrite(trimmed)
                }
                None => Edit::Keep,
            },
        );
        changed
    }
}

/// The comment without the empty ` *` lines between the `/**` opener and the
/// first line with content, or none when it is not a multi line doc block, has
/// no such line, or holds nothing but empty lines.
fn remove_opening_empty_lines(comment: &str) -> Option<String> {
    if !comment.starts_with("/**") || !comment.ends_with("*/") {
        return None;
    }

    let lines: Vec<&str> = comment.split('\n').collect();
    if lines.len() < 3 || lines[0].trim() != "/**" {
        return None;
    }

    let mut first_content = 1;
    while first_content < lines.len() - 1 && lines[first_content].trim() == "*" {
        first_content += 1;
    }
    if first_content == 1 || first_content == lines.len() - 1 {
        return None;
    }

    let mut kept = vec![lines[0]];
    kept.extend_from_slice(&lines[first_content..]);
    Some(kept.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::RemoveEmptyDocblockOpeningLine;
    use rustor_base::testing::assert_rule;

    #[test]
    fn removes_an_empty_line_after_the_opener() {
        assert_rule(
            &RemoveEmptyDocblockOpeningLine,
            "<?php\nclass Foo {\n    /**\n     *\n     * Runs the job\n     * @param int $id\n     */\n    public function run($id) {}\n}",
            "<?php\nclass Foo {\n    /**\n     * Runs the job\n     * @param int $id\n     */\n    public function run($id) {}\n}",
        );
    }

    #[test]
    fn removes_several_empty_lines_after_the_opener() {
        assert_rule(
            &RemoveEmptyDocblockOpeningLine,
            "<?php\n/**\n *\n *\n * @var Foo $item\n */\n$item = get();",
            "<?php\n/**\n * @var Foo $item\n */\n$item = get();",
        );
    }

    #[test]
    fn removes_an_empty_line_with_trailing_space_and_windows_line_ending() {
        assert_rule(
            &RemoveEmptyDocblockOpeningLine,
            "<?php\n/**\r\n * \r\n * @var Foo $item\r\n */\n$item = get();",
            "<?php\n/**\r\n * @var Foo $item\r\n */\n$item = get();",
        );
    }

    #[test]
    fn keeps_an_empty_line_between_description_and_tags() {
        assert_rule(
            &RemoveEmptyDocblockOpeningLine,
            "<?php\n/**\n * Runs the job\n *\n * @var Foo $item\n */\n$item = get();",
            "<?php\n/**\n * Runs the job\n *\n * @var Foo $item\n */\n$item = get();",
        );
    }

    #[test]
    fn leaves_a_docblock_holding_only_empty_lines_alone() {
        assert_rule(
            &RemoveEmptyDocblockOpeningLine,
            "<?php\n/**\n *\n */\n$x = 1;",
            "<?php\n/**\n *\n */\n$x = 1;",
        );
    }

    #[test]
    fn leaves_an_inline_docblock_alone() {
        assert_rule(
            &RemoveEmptyDocblockOpeningLine,
            "<?php\n/** @var Foo $item */\n$item = get();",
            "<?php\n/** @var Foo $item */\n$item = get();",
        );
    }

    #[test]
    fn leaves_a_plain_block_comment_alone() {
        assert_rule(
            &RemoveEmptyDocblockOpeningLine,
            "<?php\n/*\n *\n * header\n */\n$x = 1;",
            "<?php\n/*\n *\n * header\n */\n$x = 1;",
        );
    }
}
