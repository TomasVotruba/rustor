//! Drops `static` from a closure calling an invocation matcher, e.g. `self::once()`, and calls it on `$this`: the
//! matcher methods are not static since PHPUnit 11.0.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Arena, Node, StmtClass};
use php_parser::token::Token;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::is_first_class_callable;
use rustor_base::rule::internal::classmember::methods;
use rustor_base::rule::internal::nodeutil::has_modifier;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, replace};
use rustor_base::rule::internal::phpunit::{TestClasses, call_name, is_test_case_call, method_statements};
use rustor_base::rule::internal::tokens;

use crate::prefer_phpunit_this_call::this_call;

const MATCHER_METHODS: [&str; 7] = ["any", "never", "atLeast", "atLeastOnce", "once", "exactly", "atMost"];

/// Ports Rector's NonStaticClosureForInvocationMatcherRector.
#[derive(Default)]
pub struct NonStaticClosureForInvocationMatcher {
    class_registry: Option<Arc<Registry>>,
}

impl NonStaticClosureForInvocationMatcher {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for NonStaticClosureForInvocationMatcher {
    fn name(&self) -> &'static str {
        "non-static-closure-for-invocation-matcher"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["any", "never", "atleast", "once", "exactly", "atmost"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let mut closures = HashSet::new();
        let mut calls = HashSet::new();
        test_classes.each(root, &mut |class| collect_class(class, &mut closures, &mut calls));
        if closures.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            match node {
                Node::ExprClosure(closure) if closures.contains(&(&**closure as *const _ as usize)) => {
                    drop_static(arena, &mut closure.static_tkn, &mut closure.function_tkn);
                }
                Node::ExprArrowFunction(function) if closures.contains(&(&**function as *const _ as usize)) => {
                    drop_static(arena, &mut function.static_tkn, &mut function.fn_tkn);
                }
                _ => {}
            }
            true
        });
        replace(root, &mut |node| match node {
            Node::ExprStaticCall(call) if calls.contains(&(&**call as *const _ as usize)) => {
                Some(this_call(arena, call))
            }
            _ => None,
        });
        true
    }
}

/// Collects the static closures of the non-static methods that call a matcher, nested closures included, as they take
/// `$this` from the outer one, and those calls.
fn collect_class(class: &StmtClass<'_>, closures: &mut HashSet<usize>, calls: &mut HashSet<usize>) {
    for method in methods(class) {
        if has_modifier(method, "static") {
            continue;
        }
        for statement in method_statements(method) {
            inspect(statement, &mut |node| {
                let key = match node {
                    Node::ExprClosure(closure) if closure.static_tkn.is_some() => &**closure as *const _ as usize,
                    Node::ExprArrowFunction(function) if function.static_tkn.is_some() => {
                        &**function as *const _ as usize
                    }
                    _ => return !is_own_scope(node),
                };
                let matcher_calls = matcher_static_calls(node);
                if !matcher_calls.is_empty() {
                    closures.insert(key);
                    calls.extend(matcher_calls);
                }
                true
            });
        }
    }
}

fn matcher_static_calls(closure: &Node<'_>) -> Vec<usize> {
    let mut calls = Vec::new();
    inspect(closure, &mut |node| {
        if let Node::ExprStaticCall(call) = node
            && is_test_case_call(node, true)
            && !is_first_class_callable(call.args.as_deref().unwrap_or_default())
            && call_name(node)
                .is_some_and(|name| MATCHER_METHODS.iter().any(|matcher| matcher.eq_ignore_ascii_case(name)))
        {
            calls.push(&**call as *const _ as usize);
        }
        !is_own_scope(node)
    });
    calls
}

/// Whether `$this` is another object there, or none.
fn is_own_scope(node: &Node<'_>) -> bool {
    matches!(node, Node::StmtClass(_) | Node::StmtFunction(_))
}

/// Removes the `static` keyword, the `function` or `fn` one taking over its leading trivia.
fn drop_static<'a>(arena: &'a Arena, static_token: &mut Option<&'a Token<'a>>, keyword: &mut Option<&'a Token<'a>>) {
    let trivia = static_token.take().and_then(|token| token.free_floating);
    *keyword = keyword.map(|token| tokens::with_trivia(arena, token, trivia));
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn test_case(body: &str) -> String {
        format!("<?php\nuse PHPUnit\\Framework\\TestCase;\n\nfinal class SomeTest extends TestCase\n{{\n{body}}}\n")
    }

    fn assert_changed(source: &str, expected: &str) {
        assert_rule(&NonStaticClosureForInvocationMatcher::default(), source, expected);
    }

    #[test]
    fn changes_a_closure() {
        let source = test_case(
            r#"    public function test()
    {
        $configure = static function (MockObject $someMock) use (&$calls): void {
            $someMock->expects(self::exactly(2))
                ->method('run');
            $someMock->expects(static::once())->method('stop');
        };
    }
"#,
        );
        let expected = source
            .replace("static function", "function")
            .replace("self::", "$this->")
            .replace("static::", "$this->");
        assert_changed(&source, &expected);
    }

    #[test]
    fn changes_nested_closures() {
        let source = test_case(
            r#"    public function test()
    {
        $create = static function (): array {
            return array_map(static fn (int $count) => self::atLeast($count), [1, 2]);
        };

        $another = static function () {
            return function () {
                return parent::never();
            };
        };
    }
"#,
        );
        let expected = source
            .replace("static f", "f")
            .replace("self::", "$this->")
            .replace("parent::", "$this->");
        assert_changed(&source, &expected);
    }

    #[test]
    fn keeps_other_static_closures() {
        let source = test_case(
            r#"    public function test()
    {
        $first = static fn () => self::assertSame(1, 1);
        $second = static fn () => SomeCounter::once();
        $third = static fn () => self::once();
        $fourth = static fn () => new class {
            public function run()
            {
                return self::once();
            }
        };
    }
"#,
        );
        assert_changed(
            &source,
            &source.replace("static fn () => self::once()", "fn () => $this->once()"),
        );
    }

    #[test]
    fn skips_a_non_static_closure_and_a_static_method() {
        let source = test_case(
            r#"    public function test()
    {
        $configure = function (MockObject $someMock): void {
            $someMock->expects(self::exactly(2))->method('run');
        };
    }

    public static function provideData(): iterable
    {
        yield [static fn () => self::once()];
    }
"#,
        );
        assert_changed(&source, &source);
    }
}
