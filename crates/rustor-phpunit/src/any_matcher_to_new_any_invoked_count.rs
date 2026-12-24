//! Replaces the deprecated `$this->any()` matcher a test assigns to a variable
//! with `new AnyInvokedCount()`.

use std::sync::Arc;

use php_parser::ast::{Arena, ExprNew, IntoNode, Node};
use php_parser::token::TokenId;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classscope::{self, Kind};
use rustor_base::rule::internal::nodeutil::fully_qualified_name;
use rustor_base::rule::internal::nodewalk::leading_token;
use rustor_base::rule::internal::phpunit::{TestClasses, call_name, is_test_case_call};
use rustor_base::rule::internal::tokens;

const ANY_INVOKED_COUNT_CLASS: &str = "PHPUnit\\Framework\\MockObject\\Rule\\AnyInvokedCount";

/// Turns `$matcher = $this->any()` into
/// `$matcher = new \PHPUnit\Framework\MockObject\Rule\AnyInvokedCount()`.
#[derive(Default)]
pub struct AnyMatcherToNewAnyInvokedCount {
    class_registry: Option<Arc<Registry>>,
}

impl AnyMatcherToNewAnyInvokedCount {
    /// Judges test cases by the project-wide class hierarchy.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for AnyMatcherToNewAnyInvokedCount {
    fn name(&self) -> &'static str {
        "any-matcher-to-new-any-invoked-count"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        classscope::walk_mut(root, &|class| test_classes.is_test_case(class), &mut |node, scope| {
            let Node::ExprAssign(assign) = node else {
                return true;
            };
            let Some(call @ Node::ExprMethodCall(typed)) = &assign.expr else {
                return true;
            };
            if !typed.args.as_deref().unwrap_or_default().is_empty() {
                return true;
            }
            if !call_name(call).is_some_and(|name| name.eq_ignore_ascii_case("any")) {
                return true;
            }
            let in_test_case = scope.kind == Kind::Class && scope.class == Some(true);
            if !is_test_case_call(call, in_test_case) {
                return true;
            }
            let replacement = new_any_invoked_count(arena, call);
            assign.expr = Some(replacement);
            changed = true;
            true
        });
        changed
    }
}

fn new_any_invoked_count<'a>(arena: &'a Arena, replaced: &Node<'a>) -> Node<'a> {
    let leading = leading_token(replaced).and_then(|token| token.free_floating);
    ExprNew {
        new_tkn: Some(tokens::with_trivia(
            arena,
            tokens::token(arena, TokenId::T_NEW, "new"),
            leading,
        )),
        class: Some(fully_qualified_name(
            arena,
            ANY_INVOKED_COUNT_CLASS,
            tokens::whitespace(arena, " "),
        )),
        open_parenthesis_tkn: Some(tokens::char_token(arena, b'(')),
        close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
        ..Default::default()
    }
    .node(arena)
}

#[cfg(test)]
mod tests {
    use super::AnyMatcherToNewAnyInvokedCount;
    use rustor_base::testing::assert_rule;

    fn test_case(body: &str) -> String {
        format!(
            r"<?php

use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{{
    public function testMethod(): void
    {{
        {body}
    }}
}}
"
        )
    }

    #[test]
    fn replaces_an_assigned_any_matcher() {
        assert_rule(
            &AnyMatcherToNewAnyInvokedCount::default(),
            &test_case("$matcher = $this->any();"),
            &test_case(r"$matcher = new \PHPUnit\Framework\MockObject\Rule\AnyInvokedCount();"),
        );
    }

    #[test]
    fn skips_other_cases() {
        for body in [
            "$mock->expects($this->any());",
            "$matcher = $this->any(1);",
            "$matcher = $other->any();",
        ] {
            assert_rule(
                &AnyMatcherToNewAnyInvokedCount::default(),
                &test_case(body),
                &test_case(body),
            );
        }
    }

    #[test]
    fn skips_a_class_that_is_no_test_case() {
        let source = "<?php final class Service { public function run(): void { $matcher = $this->any(); } }";
        assert_rule(&AnyMatcherToNewAnyInvokedCount::default(), source, source);
    }
}
