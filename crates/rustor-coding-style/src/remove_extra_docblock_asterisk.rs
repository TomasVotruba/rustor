//! Collapses a doc comment closing with `**/` to the canonical `*/`. A
//! decorative banner (`/****/`) and an empty `/**/` are left alone.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::commentwalk::{self, Edit};

/// Collapses a `**/` doc-comment close to `*/`.
pub struct RemoveExtraDocblockAsterisk;

impl Rule for RemoveExtraDocblockAsterisk {
    fn name(&self) -> &'static str {
        "remove-extra-docblock-asterisk"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        commentwalk::edit(context.arena, root, &mut |comment| match collapse_close(comment) {
            Some(fixed) => {
                changed = true;
                Edit::Rewrite(fixed)
            }
            None => Edit::Keep,
        });
        changed
    }
}

/// The comment with its closing `**/` reduced to `*/`, or none when it is not a
/// `/** … **/` doc block, too short for opener and closer to stand apart, or
/// when no whitespace precedes the `**/`: a decorative banner such as `/****/`,
/// or a marker such as Blade's compiled `/**PATH … ENDPATH**/`.
fn collapse_close(comment: &str) -> Option<String> {
    const OPENER: &str = "/**";
    const CLOSER: &str = "**/";

    if !comment.starts_with(OPENER) || !comment.ends_with(CLOSER) {
        return None;
    }
    if comment.len() < OPENER.len() + CLOSER.len() {
        return None;
    }
    if !comment.as_bytes()[comment.len() - CLOSER.len() - 1].is_ascii_whitespace() {
        return None;
    }
    Some(format!("{}*/", &comment[..comment.len() - CLOSER.len()]))
}

#[cfg(test)]
mod tests {
    use super::RemoveExtraDocblockAsterisk;
    use rustor_base::testing::assert_rule;

    #[test]
    fn trims_the_extra_asterisk_from_a_multi_line_docblock_close() {
        assert_rule(
            &RemoveExtraDocblockAsterisk,
            "<?php\n/**\n * Sums the values\n * @param array\n * @return array\n **/\nfunction run($rows) {}",
            "<?php\n/**\n * Sums the values\n * @param array\n * @return array\n */\nfunction run($rows) {}",
        );
    }

    #[test]
    fn trims_the_extra_asterisk_from_an_inline_docblock_close() {
        assert_rule(
            &RemoveExtraDocblockAsterisk,
            "<?php\n/** @var Foo $item **/\n$item = get();",
            "<?php\n/** @var Foo $item */\n$item = get();",
        );
    }

    #[test]
    fn leaves_an_already_canonical_docblock_untouched() {
        assert_rule(
            &RemoveExtraDocblockAsterisk,
            "<?php\n/**\n * @var Foo $item\n */\n$item = get();",
            "<?php\n/**\n * @var Foo $item\n */\n$item = get();",
        );
    }

    #[test]
    fn leaves_a_decorative_asterisk_banner_alone() {
        assert_rule(
            &RemoveExtraDocblockAsterisk,
            "<?php\n/****/\n$x = 1;",
            "<?php\n/****/\n$x = 1;",
        );
    }

    #[test]
    fn leaves_an_empty_doc_comment_alone() {
        assert_rule(
            &RemoveExtraDocblockAsterisk,
            "<?php\n/**/\n$x = 1;",
            "<?php\n/**/\n$x = 1;",
        );
    }

    #[test]
    fn leaves_a_plain_block_comment_closing_with_alone() {
        assert_rule(
            &RemoveExtraDocblockAsterisk,
            "<?php\n/* header\n **/\n$x = 1;",
            "<?php\n/* header\n **/\n$x = 1;",
        );
    }

    #[test]
    fn leaves_a_line_comment_alone() {
        assert_rule(
            &RemoveExtraDocblockAsterisk,
            "<?php\n// @var Foo **/\n$x = 1;",
            "<?php\n// @var Foo **/\n$x = 1;",
        );
    }

    #[test]
    fn leaves_a_blade_compiled_path_marker_alone() {
        let source = "<?php /**PATH /app/resources/views/welcome.blade.php ENDPATH**/ ?>";
        assert_rule(&RemoveExtraDocblockAsterisk, source, source);
    }
}
