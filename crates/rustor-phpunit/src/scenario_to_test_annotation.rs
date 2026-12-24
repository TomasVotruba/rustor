//! Turns the `@scenario` annotation of a PHPUnit test method into `@test`,
//! which PHPUnit 7 reads in its place. As in Rector, `@test` goes last.

use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::{doc_comment, method_leading_token_mut, tidy, update};
use rustor_base::rule::internal::phpunit::TestClasses;

/// Replaces `@scenario` with `@test` on test case methods.
#[derive(Default)]
pub struct ScenarioToTestAnnotation {
    class_registry: Option<Arc<Registry>>,
}

impl ScenarioToTestAnnotation {
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for ScenarioToTestAnnotation {
    fn name(&self) -> &'static str {
        "scenario-to-test-annotation"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        test_classes.each_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return;
            };
            for statement in class.stmts.iter_mut().flatten() {
                let Node::StmtClassMethod(method) = statement else {
                    continue;
                };
                let Some(carrier) = method_leading_token_mut(method) else {
                    continue;
                };
                let Some((doc_index, comment)) = doc_comment(Some(*carrier)) else {
                    continue;
                };
                if let Some(rewritten) = replace_scenario(comment) {
                    update(context.arena, carrier, doc_index, &rewritten);
                    changed = true;
                }
            }
        });
        changed
    }
}

/// Drops the `@scenario` lines of a multi-line docblock and adds a `@test`
/// line before its closer.
fn replace_scenario(comment: &str) -> Option<String> {
    let lines: Vec<&str> = comment.split('\n').collect();
    let (closer, body) = lines.split_last()?;
    if lines.len() < 3 || closer.trim() != "*/" {
        return None;
    }
    let mut kept = Vec::with_capacity(lines.len());
    let mut prefix = None;
    for line in body {
        if let Some(matched) = scenario_prefix(line) {
            prefix = Some(matched);
            continue;
        }
        kept.push(*line);
    }
    let prefix = prefix.filter(|prefix| !prefix.is_empty())?;
    let test_line = format!("{prefix}@test");
    kept.push(&test_line);
    kept.push(closer);
    Some(tidy(&kept.join("\n")))
}

/// The `   * ` before `@scenario` on a line holding that tag alone.
fn scenario_prefix(line: &str) -> Option<&str> {
    let is_blank = |character: char| character == ' ' || character == '\t';
    let rest = line.trim_start_matches(is_blank).strip_prefix('*')?;
    let tag = rest.trim_start_matches(is_blank);
    let prefix = &line[..line.len() - tag.len()];
    let after = tag.strip_prefix("@scenario")?;
    after.chars().all(is_blank).then_some(prefix)
}

#[cfg(test)]
mod tests {
    use super::ScenarioToTestAnnotation;
    use rustor_base::testing::assert_rule;

    #[test]
    fn fixture() {
        assert_rule(
            &ScenarioToTestAnnotation::default(),
            r#"<?php

use PHPUnit\Framework\TestCase;

final class SomeScenarioTest extends TestCase
{
    /**
     * @scenario
     */
    public function someMethod()
    {
    }
}"#,
            r#"<?php

use PHPUnit\Framework\TestCase;

final class SomeScenarioTest extends TestCase
{
    /**
     * @test
     */
    public function someMethod()
    {
    }
}"#,
        );
    }

    #[test]
    fn skip_outside_test_class() {
        assert_rule(
            &ScenarioToTestAnnotation::default(),
            r#"<?php

final class SomeRegularClass
{
    /**
     * @scenario
     */
    public function someMethod()
    {
    }
}"#,
            r#"<?php

final class SomeRegularClass
{
    /**
     * @scenario
     */
    public function someMethod()
    {
    }
}"#,
        );
    }

    #[test]
    fn moves_the_test_tag_last() {
        assert_rule(
            &ScenarioToTestAnnotation::default(),
            r#"<?php

final class SomeScenarioTest extends TestCase
{
    /**
     * @scenario
     * @group slow
     */
    public function someMethod()
    {
    }
}"#,
            r#"<?php

final class SomeScenarioTest extends TestCase
{
    /**
     * @group slow
     * @test
     */
    public function someMethod()
    {
    }
}"#,
        );
    }
}
