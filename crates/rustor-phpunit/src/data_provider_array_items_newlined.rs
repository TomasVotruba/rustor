//! Puts each item of an array returned by a test case's data provider on its
//! own line, so every case reads as one row. A provider is any public method of
//! a test case that is not a test.

use std::sync::Arc;

use php_parser::ast::{Arena, ExprArray, Node, StmtClassMethod};
use php_parser::token::TokenId;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{has_attribute, has_modifier, identifier_name};
use rustor_base::rule::internal::nodewalk::{
    comment_text, indentation, inspect_mut, leading_token, set_leading_trivia,
};
use rustor_base::rule::internal::phpunit::TestClasses;
use rustor_base::rule::internal::tokens;

const TEST_ATTRIBUTE: &str = "PHPUnit\\Framework\\Attributes\\Test";

/// Newlines the items of arrays returned by data providers.
#[derive(Default)]
pub struct DataProviderArrayItemsNewlined {
    class_registry: Option<Arc<Registry>>,
}

impl DataProviderArrayItemsNewlined {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for DataProviderArrayItemsNewlined {
    fn name(&self) -> &'static str {
        "data-provider-array-items-newlined"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["testcase"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            if !test_classes.is_test_case(class) {
                return true;
            }
            for statement in class.stmts.iter_mut().flatten() {
                let Node::StmtClassMethod(method) = statement else {
                    continue;
                };
                if !is_provider(method) {
                    continue;
                }
                let Some(body) = &mut method.stmt else {
                    continue;
                };
                inspect_mut(body, &mut |node| {
                    if matches!(node, Node::StmtReturn(_)) {
                        changed |= newline_items(context.arena, node);
                    }
                    true
                });
            }
            true
        });
        changed
    }
}

fn is_provider(method: &StmtClassMethod<'_>) -> bool {
    if has_modifier(method, "private") || has_modifier(method, "protected") {
        return false;
    }
    let Some(name) = identifier_name(method.name.as_ref()) else {
        return false;
    };
    !name.starts_with("test") && !has_attribute(method.attr_groups.as_deref().unwrap_or_default(), TEST_ATTRIBUTE)
}

/// Prints a returned array one item per line, with a trailing comma, when two
/// of its items share a line. Whether it changed the statement.
fn newline_items<'a>(arena: &'a Arena, statement: &mut Node<'a>) -> bool {
    let indent = indentation(statement);
    let Node::StmtReturn(return_statement) = statement else {
        return false;
    };
    let Some(expr) = &mut return_statement.expr else {
        return false;
    };
    if !matches!(expr, Node::ExprArray(_)) {
        return false;
    }
    // a comment would have to move along with its item
    let has_comment = !comment_text(expr).is_empty();
    let Node::ExprArray(array) = expr else {
        return false;
    };
    let Some(all_items) = array.items.as_mut() else {
        return false;
    };
    let has_trailing_comma = matches!(all_items.last(),
        Some(Node::ExprArrayItem(last)) if last.val.is_none() && last.ellipsis_tkn.is_none());
    let count = all_items.len() - usize::from(has_trailing_comma);
    let items = &all_items[..count];
    if items.len() < 2 || !shares_line(items) || has_comment {
        return false;
    }
    // a multi-line item would need its inner lines reindented
    let single_lines = items.iter().all(|item| {
        item.position()
            .is_some_and(|position| position.start_line == position.end_line)
    });
    if !single_lines || indent.is_empty() || items.iter().any(|item| leading_token(item).is_none()) {
        return false;
    }

    all_items.truncate(count);
    for item in all_items.iter_mut() {
        set_leading_trivia(arena, item, tokens::whitespace(arena, &format!("\n{indent}    ")));
    }
    let separators = array
        .separator_tkns
        .get_or_insert_with(|| php_parser::ast::Vec::new_in(arena));
    for separator in separators.iter_mut() {
        *separator = tokens::with_trivia(arena, separator, None);
    }
    if !has_trailing_comma {
        separators.push(tokens::char_token(arena, b','));
    }
    close_on_own_line(arena, array, &indent);
    true
}

/// Writes `array(...)` as `[...]` and puts the closing bracket on its own line.
fn close_on_own_line<'a>(arena: &'a Arena, array: &mut ExprArray<'a>, indent: &str) {
    if let Some(array_token) = array.array_tkn.take() {
        let open = tokens::token(arena, TokenId::char(b'['), "[");
        array.open_bracket_tkn = Some(tokens::with_trivia(arena, open, array_token.free_floating));
        array.close_bracket_tkn = Some(tokens::token(arena, TokenId::char(b']'), "]"));
    }
    if let Some(closing) = array.close_bracket_tkn {
        array.close_bracket_tkn = Some(tokens::with_trivia(
            arena,
            closing,
            tokens::whitespace(arena, &format!("\n{indent}")),
        ));
    }
}

/// Whether some item starts on the line the previous ends.
fn shares_line(items: &[Node<'_>]) -> bool {
    items.windows(2).any(|pair| {
        matches!((pair[0].position(), pair[1].position()),
            (Some(previous), Some(current)) if previous.end_line == current.start_line)
    })
}

#[cfg(test)]
mod tests {
    use super::DataProviderArrayItemsNewlined;
    use rustor_base::testing::assert_rule;

    fn rule() -> DataProviderArrayItemsNewlined {
        DataProviderArrayItemsNewlined::default()
    }

    #[test]
    fn newlines_the_items_of_a_provider_array() {
        assert_rule(
            &rule(),
            r#"<?php
use PHPUnit\Framework\TestCase;

final class ImageBinaryTest extends TestCase
{
    public static function provideData(): array
    {
        return [['content', 8], ['content123', 11]];
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;

final class ImageBinaryTest extends TestCase
{
    public static function provideData(): array
    {
        return [
            ['content', 8],
            ['content123', 11],
        ];
    }
}"#,
        );
    }

    #[test]
    fn rewrites_a_long_array_with_a_trailing_comma() {
        assert_rule(
            &rule(),
            r#"<?php
final class ImageBinaryTest extends TestCase
{
    public function provideData(): array
    {
        return array('first' => [1], 'second' => [2],);
    }
}"#,
            r#"<?php
final class ImageBinaryTest extends TestCase
{
    public function provideData(): array
    {
        return [
            'first' => [1],
            'second' => [2],
        ];
    }
}"#,
        );
    }

    #[test]
    fn skips_items_already_on_their_own_lines_with_inline_comments() {
        assert_rule(
            &rule(),
            r#"<?php
final class SkipCommentInline extends TestCase
{
    public function provideData(): array
    {
        return [
            ['content123', 11], // a comment inline
            ['content123', 12],
        ];
    }
}"#,
            r#"<?php
final class SkipCommentInline extends TestCase
{
    public function provideData(): array
    {
        return [
            ['content123', 11], // a comment inline
            ['content123', 12],
        ];
    }
}"#,
        );
    }

    #[test]
    fn skips_test_methods_and_private_methods() {
        assert_rule(
            &rule(),
            r#"<?php
use PHPUnit\Framework\Attributes\Test;

final class SkipTestMethod extends TestCase
{
    public function test(): array
    {
        return [['content', 8], ['content123', 11]];
    }

    #[Test]
    public function run(): array
    {
        return [['content', 8], ['content123', 11]];
    }

    private function data(): array
    {
        return [['content', 8], ['content123', 11]];
    }
}"#,
            r#"<?php
use PHPUnit\Framework\Attributes\Test;

final class SkipTestMethod extends TestCase
{
    public function test(): array
    {
        return [['content', 8], ['content123', 11]];
    }

    #[Test]
    public function run(): array
    {
        return [['content', 8], ['content123', 11]];
    }

    private function data(): array
    {
        return [['content', 8], ['content123', 11]];
    }
}"#,
        );
    }

    #[test]
    fn skips_a_class_that_is_not_a_test_case() {
        assert_rule(
            &rule(),
            r#"<?php
final class SkipNonPhpUnit
{
    public function provideData(): array
    {
        return [['content', 8], ['content123', 11]];
    }
}"#,
            r#"<?php
final class SkipNonPhpUnit
{
    public function provideData(): array
    {
        return [['content', 8], ['content123', 11]];
    }
}"#,
        );
    }
}
