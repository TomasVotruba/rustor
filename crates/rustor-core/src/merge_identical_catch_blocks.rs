//! Folds adjacent `catch` blocks with identical bodies into one `A|B`
//! multi-catch, keeping the first block's exception variable, a port of
//! Rector's MultiExceptionCatchRector. Requires PHP 7.1+.

use php_parser::ast::{Arena, Node, StmtCatch, Vec};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::{
    comment_text, inspect_mut, leading_token, set_leading_trivia, token_comments, token_text,
};
use rustor_base::rule::internal::tokens::{self, whitespace_only};

/// Folds neighbouring catch blocks with identical bodies into one multi-catch.
#[derive(Default)]
pub struct MergeIdenticalCatchBlocks {
    php_version: Option<Version>,
}

impl MergeIdenticalCatchBlocks {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_version(php_version: Version) -> Self {
        MergeIdenticalCatchBlocks {
            php_version: Some(php_version),
        }
    }
}

impl Rule for MergeIdenticalCatchBlocks {
    fn name(&self) -> &'static str {
        "merge-identical-catch-blocks"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["catch"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 1)))
        {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtTry(node) = node
                && let Some(catches) = &mut node.catches
                && catches.len() >= 2
            {
                changed |= merge_catches(arena, catches);
            }
            true
        });
        changed
    }
}

/// Returns whether any catch was folded into the one before.
fn merge_catches<'a>(arena: &'a Arena, catches: &mut Vec<'a, Node<'a>>) -> bool {
    let mut changed = false;
    let all = std::mem::replace(catches, Vec::new_in(arena));
    for mut catch_node in all {
        if let Node::StmtCatch(current) = &mut catch_node
            && let Some(Node::StmtCatch(previous)) = catches.last_mut()
            && is_mergeable(previous, current)
        {
            append_types(arena, previous, current);
            changed = true;
            continue;
        }
        catches.push(catch_node);
    }
    changed
}

/// Whether current's body prints exactly as previous's does, as Rector
/// compares them.
fn is_mergeable(previous: &StmtCatch<'_>, current: &StmtCatch<'_>) -> bool {
    if previous.types.as_deref().unwrap_or_default().is_empty()
        || current.types.as_deref().unwrap_or_default().is_empty()
    {
        return false;
    }
    same_body(
        previous.stmts.as_deref().unwrap_or_default(),
        current.stmts.as_deref().unwrap_or_default(),
    ) && block_comments(previous) == block_comments(current)
}

/// Whether two statement lists are written identically, compared on token
/// text, which carries no whitespace.
fn same_body(left: &[Node<'_>], right: &[Node<'_>]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .all(|(left, right)| token_text(left) == token_text(right))
}

/// The comments written inside one catch: those hanging off its statements,
/// plus any sitting before the closing brace.
fn block_comments(catch_node: &StmtCatch<'_>) -> String {
    let mut comments: String = catch_node.stmts.iter().flatten().map(comment_text).collect();
    comments.push_str(&token_comments(catch_node.close_curly_bracket_tkn));
    comments
}

/// Moves source's caught types onto target, each behind a `|` separator.
fn append_types<'a>(arena: &'a Arena, target: &mut StmtCatch<'a>, source: &mut StmtCatch<'a>) {
    for mut type_node in source.types.take().into_iter().flatten() {
        target
            .separator_tkns
            .get_or_insert_with(|| Vec::new_in(arena))
            .push(tokens::token(arena, TokenId::char(b'|'), "|"));
        join_to_pipe(arena, &mut type_node);
        target.types.get_or_insert_with(|| Vec::new_in(arena)).push(type_node);
    }
}

/// Drops the whitespace before a moved type so it sits right after the `|`.
/// A comment there is kept.
fn join_to_pipe<'a>(arena: &'a Arena, type_node: &mut Node<'a>) {
    if leading_token(type_node).is_some_and(|leading| whitespace_only(leading.free_floating)) {
        set_leading_trivia(arena, type_node, None);
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::MergeIdenticalCatchBlocks;
    use rustor_base::testing::assert_rule;

    #[test]
    fn applies() {
        let cases = [
            // merges two catches with the same body
            (
                r#"<?php
try {
    $this->send($message);
} catch (LogicException $exception) {
    $this->logger->error($exception);
} catch (RuntimeException $exception) {
    $this->logger->error($exception);
}"#,
                r#"<?php
try {
    $this->send($message);
} catch (LogicException|RuntimeException $exception) {
    $this->logger->error($exception);
}"#,
            ),
            // merges three catches into one list
            (
                r#"<?php
try {
    $this->send($message);
} catch (LogicException $exception) {
    return null;
} catch (RuntimeException $exception) {
    return null;
} catch (DomainException $exception) {
    return null;
}"#,
                r#"<?php
try {
    $this->send($message);
} catch (LogicException|RuntimeException|DomainException $exception) {
    return null;
}"#,
            ),
            // merges catches that already list several types
            (
                r#"<?php
try {
    $this->send($message);
} catch (LogicException|RuntimeException $exception) {
    return null;
} catch (DomainException $exception) {
    return null;
}"#,
                r#"<?php
try {
    $this->send($message);
} catch (LogicException|RuntimeException|DomainException $exception) {
    return null;
}"#,
            ),
            // merges catches with empty bodies
            (
                r#"<?php
try {
    $this->send($message);
} catch (LogicException $exception) {
} catch (RuntimeException $exception) {
}"#,
                r#"<?php
try {
    $this->send($message);
} catch (LogicException|RuntimeException $exception) {
}"#,
            ),
            // merges catches declaring no variable
            (
                r#"<?php
try {
    $this->send($message);
} catch (LogicException) {
    return null;
} catch (RuntimeException) {
    return null;
}"#,
                r#"<?php
try {
    $this->send($message);
} catch (LogicException|RuntimeException) {
    return null;
}"#,
            ),
            // merges only the neighbours that match
            (
                r#"<?php
try {
    $this->send($message);
} catch (LogicException $exception) {
    return null;
} catch (RuntimeException $exception) {
    return null;
} catch (DomainException $exception) {
    return false;
}"#,
                r#"<?php
try {
    $this->send($message);
} catch (LogicException|RuntimeException $exception) {
    return null;
} catch (DomainException $exception) {
    return false;
}"#,
            ),
            // leaves catches with different bodies untouched
            (
                r#"<?php
try {
    $this->send($message);
} catch (LogicException $exception) {
    return null;
} catch (RuntimeException $exception) {
    return false;
}"#,
                r#"<?php
try {
    $this->send($message);
} catch (LogicException $exception) {
    return null;
} catch (RuntimeException $exception) {
    return false;
}"#,
            ),
            // merges catches naming the exception differently, keeping the first variable
            (
                r#"<?php
try {
    $this->send($message);
} catch (LogicException $exception) {
    return null;
} catch (RuntimeException $error) {
    return null;
}"#,
                r#"<?php
try {
    $this->send($message);
} catch (LogicException|RuntimeException $exception) {
    return null;
}"#,
            ),
            // leaves non-adjacent matches untouched
            (
                r#"<?php
try {
    $this->send($message);
} catch (LogicException $exception) {
    return null;
} catch (RuntimeException $exception) {
    return false;
} catch (DomainException $exception) {
    return null;
}"#,
                r#"<?php
try {
    $this->send($message);
} catch (LogicException $exception) {
    return null;
} catch (RuntimeException $exception) {
    return false;
} catch (DomainException $exception) {
    return null;
}"#,
            ),
            // merges a repeated type as Rector does
            (
                r#"<?php
try {
    $this->send($message);
} catch (LogicException|RuntimeException $exception) {
    return null;
} catch (RuntimeException $exception) {
    return null;
}"#,
                r#"<?php
try {
    $this->send($message);
} catch (LogicException|RuntimeException|RuntimeException $exception) {
    return null;
}"#,
            ),
            // leaves a body differing only in a string quote untouched
            (
                r#"<?php
try {
    $this->send($message);
} catch (LogicException $exception) {
    return 'failed';
} catch (RuntimeException $exception) {
    return "failed";
}"#,
                r#"<?php
try {
    $this->send($message);
} catch (LogicException $exception) {
    return 'failed';
} catch (RuntimeException $exception) {
    return "failed";
}"#,
            ),
            // leaves bodies explained by different comments untouched
            (
                r#"<?php
try {
    $this->rebuild($segment);
} catch (FieldNotFoundException) {
    // A field from filter does not exist anymore. Do not rebuild.
    return 0;
} catch (SegmentNotFoundException) {
    // A segment from filter does not exist anymore. Do not rebuild.
    return 0;
}"#,
                r#"<?php
try {
    $this->rebuild($segment);
} catch (FieldNotFoundException) {
    // A field from filter does not exist anymore. Do not rebuild.
    return 0;
} catch (SegmentNotFoundException) {
    // A segment from filter does not exist anymore. Do not rebuild.
    return 0;
}"#,
            ),
            // leaves a body commented on only one side untouched
            (
                r#"<?php
try {
    $this->send($message);
} catch (LogicException $exception) {
    return null;
} catch (RuntimeException $exception) {
    // Nothing to do here.
    return null;
}"#,
                r#"<?php
try {
    $this->send($message);
} catch (LogicException $exception) {
    return null;
} catch (RuntimeException $exception) {
    // Nothing to do here.
    return null;
}"#,
            ),
            // merges bodies carrying the same comment
            (
                r#"<?php
try {
    $this->send($message);
} catch (LogicException $exception) {
    // Nothing to do here.
    return null;
} catch (RuntimeException $exception) {
    // Nothing to do here.
    return null;
}"#,
                r#"<?php
try {
    $this->send($message);
} catch (LogicException|RuntimeException $exception) {
    // Nothing to do here.
    return null;
}"#,
            ),
            // merges bodies indented differently
            (
                r#"<?php
try {
    $this->send($message);
} catch (LogicException $exception) {
    return null;
} catch (RuntimeException $exception) {
        return null;
}"#,
                r#"<?php
try {
    $this->send($message);
} catch (LogicException|RuntimeException $exception) {
    return null;
}"#,
            ),
            // merges the catches of a nested try
            (
                r#"<?php
try {
    try {
        $this->send($message);
    } catch (LogicException $exception) {
        return null;
    } catch (RuntimeException $exception) {
        return null;
    }
} catch (Throwable $throwable) {
    return false;
}"#,
                r#"<?php
try {
    try {
        $this->send($message);
    } catch (LogicException|RuntimeException $exception) {
        return null;
    }
} catch (Throwable $throwable) {
    return false;
}"#,
            ),
            // leaves a single catch untouched
            (
                r#"<?php
try {
    $this->send($message);
} catch (LogicException $exception) {
    return null;
}"#,
                r#"<?php
try {
    $this->send($message);
} catch (LogicException $exception) {
    return null;
}"#,
            ),
            // keeps the finally block
            (
                r#"<?php
try {
    $this->send($message);
} catch (LogicException $exception) {
    return null;
} catch (RuntimeException $exception) {
    return null;
} finally {
    $this->close();
}"#,
                r#"<?php
try {
    $this->send($message);
} catch (LogicException|RuntimeException $exception) {
    return null;
} finally {
    $this->close();
}"#,
            ),
        ];
        for (source, expected) in cases {
            assert_rule(&MergeIdenticalCatchBlocks::new(), source, expected);
        }
    }

    #[test]
    fn skips_older_php() {
        let source = r#"<?php
try {
    $this->send($message);
} catch (LogicException $exception) {
    return null;
} catch (RuntimeException $exception) {
    return null;
}"#;
        assert_rule(
            &MergeIdenticalCatchBlocks::with_version(Version::new(7, 0)),
            source,
            source,
        );
    }
}
