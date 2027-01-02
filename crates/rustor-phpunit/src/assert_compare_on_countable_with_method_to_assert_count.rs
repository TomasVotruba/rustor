//! Turns `assertSame(5, count($items))` and `assertSame(5, $countable->count())`
//! into `assertCount(5, $items)`, and the Not and Equals variants alike.
//!
//! count() and sizeof() take what assertCount() takes. iterator_count() also
//! takes a Generator, which assertCount() rejects, so it is only unwrapped when
//! the argument is proven an object of another class; `->count()` only when the
//! receiver is proven Countable.
//!
//! Comparing two counts, `assertSame(count($a), count($b))`, is kept, as it reads better.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::positional_arguments;
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{
    comment_text, inspect_mut, leading_token, set_leading_trivia, token_comments,
};
use rustor_base::rule::internal::phpunit::{TestClasses, call_name, call_of, is_test_case_call, rename_call};
use rustor_base::rule::internal::scope::{Scope, walk};
use rustor_base::rule::internal::types::Types;

const COUNT_ASSERTS: [(&str, &str); 4] = [
    ("assertsame", "assertCount"),
    ("assertequals", "assertCount"),
    ("assertnotsame", "assertNotCount"),
    ("assertnotequals", "assertNotCount"),
];

/// Where the counted expression sits in the count expression.
#[derive(Clone, Copy)]
enum Counted {
    /// The sole argument of `count()`, `sizeof()` or `iterator_count()`.
    FunctionArgument,
    /// The receiver of `->count()`.
    MethodReceiver,
}

/// Replaces a compared count with assertCount() or assertNotCount().
#[derive(Default)]
pub struct AssertCompareOnCountableWithMethodToAssertCount {
    signatures: Option<Arc<Collector>>,
    class_registry: Option<Arc<Registry>>,
}

impl AssertCompareOnCountableWithMethodToAssertCount {
    pub fn new() -> Self {
        Self::default()
    }

    /// Also reads the classes of the project, for a receiver declared in another file.
    pub fn with_signatures(signatures: Arc<Collector>) -> Self {
        AssertCompareOnCountableWithMethodToAssertCount {
            signatures: Some(signatures),
            class_registry: None,
        }
    }

    /// Judges test cases by the project-wide class hierarchy.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for AssertCompareOnCountableWithMethodToAssertCount {
    fn name(&self) -> &'static str {
        "assert-compare-on-countable-with-method-to-assert-count"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["assertsame", "assertequals", "assertnotsame", "assertnotequals"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let decisions = match self.signatures.as_deref() {
            Some(signatures) => decide(root, &context.object_types(root, Some(signatures)), &test_classes),
            None => decide(root, &context.file_object_types(root), &test_classes),
        };
        if decisions.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Some(&(renamed, counted)) = call_key(node).and_then(|key| decisions.get(&key)) else {
                return true;
            };
            if let Some(parts) = call_of(node)
                && let Some(Node::Argument(argument)) = parts.args.as_mut().and_then(|args| args.get_mut(1))
                && let Some(count_expression) = argument.expr.take()
            {
                let trivia = leading_token(&count_expression).and_then(|leading| leading.free_floating);
                let (inner, count_expression) = take_counted(count_expression, counted);
                let Some(mut inner) = inner else {
                    argument.expr = Some(count_expression);
                    return true;
                };
                set_leading_trivia(arena, &mut inner, trivia);
                argument.expr = Some(inner);
                rename_call(arena, node, renamed);
                changed = true;
            }
            true
        });
        changed
    }
}

/// Takes the counted expression out of the count expression, handing back both.
fn take_counted<'a>(mut expression: Node<'a>, counted: Counted) -> (Option<Node<'a>>, Node<'a>) {
    let inner = match (&mut expression, counted) {
        (Node::ExprFunctionCall(call), Counted::FunctionArgument) => funccall::take_argument_expressions(call).pop(),
        (Node::ExprMethodCall(call), Counted::MethodReceiver) => call.var.take(),
        _ => None,
    };
    (inner, expression)
}

/// The new name and the counted part of every call to rewrite, keyed by the call's address.
fn decide(
    root: &Node<'_>,
    resolver: &Types<'_>,
    test_classes: &TestClasses,
) -> HashMap<usize, (&'static str, Counted)> {
    let mut decisions = HashMap::new();
    walk(root, &mut |node, scope| {
        let in_test_case = matches!(scope.class_like, Some(Node::StmtClass(class)) if test_classes.is_test_case(class));
        if !matches!(node, Node::ExprMethodCall(_) | Node::ExprStaticCall(_)) || !is_test_case_call(node, in_test_case)
        {
            return;
        }
        let Some(name) = call_name(node) else {
            return;
        };
        let Some(&(_, renamed)) = COUNT_ASSERTS
            .iter()
            .find(|(assert, _)| name.eq_ignore_ascii_case(assert))
        else {
            return;
        };
        let arguments = match node {
            Node::ExprMethodCall(call) => call.args.as_deref(),
            Node::ExprStaticCall(call) => call.args.as_deref(),
            _ => None,
        }
        .unwrap_or_default();
        let Some(positional) = positional_arguments(arguments) else {
            return;
        };
        if positional.len() < 2 || positional[0].expr.as_ref().is_some_and(|expr| is_count_call(expr)) {
            return;
        }
        let Some(counted) = positional[1]
            .expr
            .as_ref()
            .and_then(|expr| counted_expr(expr, resolver, scope))
        else {
            return;
        };
        if comment_text(&arguments[1]) != token_comments(leading_token(&arguments[1])) {
            return;
        }
        if let Some(key) = call_key(node) {
            decisions.insert(key, (renamed, counted));
        }
    });
    decisions
}

/// Whether an expression is a call of `count()`, `sizeof()`, `iterator_count()` or `->count()`.
fn is_count_call(expr: &Node<'_>) -> bool {
    match expr {
        Node::ExprFunctionCall(call) => funccall::single_name_part(call.function.as_ref()).is_some_and(|part| {
            ["count", "sizeof", "iterator_count"]
                .iter()
                .any(|name| text(part.value).eq_ignore_ascii_case(name))
        }),
        Node::ExprMethodCall(call) => {
            identifier_name(call.method.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("count"))
        }
        _ => false,
    }
}

/// What a count expression counts, when assertCount() counts it the same way.
fn counted_expr<'t, 'a>(expr: &Node<'_>, resolver: &Types<'_>, scope: &Scope<'t, 'a>) -> Option<Counted> {
    for function in ["count", "sizeof", "iterator_count"] {
        let Some(call) = funccall::named(expr, function, 1) else {
            continue;
        };
        if function == "iterator_count" {
            let counted = call.args.as_deref().and_then(|args| match args.first() {
                Some(Node::Argument(argument)) => argument.expr.as_ref(),
                _ => None,
            })?;
            if !is_non_generator(counted, resolver, scope) {
                return None;
            }
        }
        return Some(Counted::FunctionArgument);
    }

    let Node::ExprMethodCall(call) = expr else {
        return None;
    };
    if !call.args.as_deref().unwrap_or_default().is_empty()
        || !identifier_name(call.method.as_ref()).is_some_and(|method| method.eq_ignore_ascii_case("count"))
    {
        return None;
    }
    let types = resolver.documented_object_types(call.var.as_ref()?, scope)?;
    resolver
        .all_subtypes(&types, "Countable")
        .then_some(Counted::MethodReceiver)
}

/// Whether an object is proven to be no Generator: none of its possible classes
/// is Generator or an interface Generator implements.
fn is_non_generator<'t, 'a>(expr: &Node<'_>, resolver: &Types<'_>, scope: &Scope<'t, 'a>) -> bool {
    let Some(types) = resolver.documented_object_types(expr, scope) else {
        return false;
    };
    !types.is_empty()
        && types.iter().all(|name| {
            let name = name.strip_prefix('\\').unwrap_or(name).to_lowercase();
            !matches!(name.as_str(), "generator" | "iterator" | "traversable")
        })
}

fn call_key(node: &Node<'_>) -> Option<usize> {
    match node {
        Node::ExprMethodCall(call) => Some(&**call as *const _ as usize),
        Node::ExprStaticCall(call) => Some(&**call as *const _ as usize),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::AssertCompareOnCountableWithMethodToAssertCount;
    use rustor_base::classsignature::Collector;
    use rustor_base::testing::{assert_rule, with_root};

    #[test]
    fn unwraps_a_countable_declared_in_another_file() {
        let mut collector = Collector::new();
        with_root(
            "<?php\nnamespace App;\nclass Collection implements \\Countable\n{\n    public function count(): int\n    {\n        return 0;\n    }\n}",
            |_, root| collector.collect(root),
        );
        assert_rule(
            &AssertCompareOnCountableWithMethodToAssertCount::with_signatures(Arc::new(collector)),
            "<?php\nnamespace App;\nfinal class CountTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test()\n    {\n        $collection = new Collection();\n        $this->assertSame(5, $collection->count());\n    }\n}",
            "<?php\nnamespace App;\nfinal class CountTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test()\n    {\n        $collection = new Collection();\n        $this->assertCount(5, $collection);\n    }\n}",
        );
    }

    #[test]
    fn unwraps_a_proven_countable() {
        assert_rule(
            &AssertCompareOnCountableWithMethodToAssertCount::new(),
            "<?php\nnamespace App;\nclass Collection implements \\Countable\n{\n    public function count(): int\n    {\n        return 0;\n    }\n}\nfinal class CountTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test()\n    {\n        $collection = new Collection();\n        $this->assertSame(5, $collection->count());\n        \\PHPUnit\\Framework\\TestCase::assertSame(5, $collection->count());\n        self::assertNotEquals(6, $collection->count());\n    }\n}",
            "<?php\nnamespace App;\nclass Collection implements \\Countable\n{\n    public function count(): int\n    {\n        return 0;\n    }\n}\nfinal class CountTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test()\n    {\n        $collection = new Collection();\n        $this->assertCount(5, $collection);\n        \\PHPUnit\\Framework\\TestCase::assertCount(5, $collection);\n        self::assertNotCount(6, $collection);\n    }\n}",
        );
    }

    #[test]
    fn unwraps_count_and_sizeof() {
        assert_rule(
            &AssertCompareOnCountableWithMethodToAssertCount::new(),
            "<?php\nfinal class DirectCountCall extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test()\n    {\n        $items = [1, 2, 3];\n        $this->assertSame(3, count($items));\n        $this->assertNotEquals($count, sizeof($items), 'third argument');\n    }\n}",
            "<?php\nfinal class DirectCountCall extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test()\n    {\n        $items = [1, 2, 3];\n        $this->assertCount(3, $items);\n        $this->assertNotCount($count, $items, 'third argument');\n    }\n}",
        );
    }

    #[test]
    fn keeps_iterator_count_of_a_possible_generator() {
        assert_rule(
            &AssertCompareOnCountableWithMethodToAssertCount::new(),
            "<?php\nfinal class SkipGenerator extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test(\\Iterator $iterator)\n    {\n        $this->assertSame(10, iterator_count($this->get()));\n        $this->assertSame(10, iterator_count($something));\n        $this->assertSame(10, iterator_count($iterator));\n    }\n\n    private function get(): \\Generator\n    {\n        yield 1;\n    }\n}",
            "<?php\nfinal class SkipGenerator extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test(\\Iterator $iterator)\n    {\n        $this->assertSame(10, iterator_count($this->get()));\n        $this->assertSame(10, iterator_count($something));\n        $this->assertSame(10, iterator_count($iterator));\n    }\n\n    private function get(): \\Generator\n    {\n        yield 1;\n    }\n}",
        );
    }

    #[test]
    fn unwraps_iterator_count_of_a_proven_non_generator() {
        assert_rule(
            &AssertCompareOnCountableWithMethodToAssertCount::new(),
            "<?php\nfinal class IteratorTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test(\\ArrayIterator $iterator)\n    {\n        $this->assertSame(10, iterator_count($iterator));\n    }\n}",
            "<?php\nfinal class IteratorTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test(\\ArrayIterator $iterator)\n    {\n        $this->assertCount(10, $iterator);\n    }\n}",
        );
    }

    #[test]
    fn keeps_an_unproven_count_method() {
        assert_rule(
            &AssertCompareOnCountableWithMethodToAssertCount::new(),
            "<?php\nfinal class UnknownTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test($collection)\n    {\n        $this->assertSame(5, $collection->count());\n    }\n}",
            "<?php\nfinal class UnknownTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test($collection)\n    {\n        $this->assertSame(5, $collection->count());\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_count_on_both_sides() {
        assert_rule(
            &AssertCompareOnCountableWithMethodToAssertCount::new(),
            "<?php\nclass Collection implements \\Countable\n{\n    public function count(): int\n    {\n        return 0;\n    }\n}\nfinal class CountsTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test(array $first, array $second, Collection $collection)\n    {\n        $this->assertSame(count($first), count($second));\n        $this->assertNotSame(count($first), count($second));\n        $this->assertEquals(sizeof($first), sizeof($second), 'message');\n        self::assertSame($collection->count(), count($second));\n        self::assertSame(count($first), $collection->count());\n    }\n}",
            "<?php\nclass Collection implements \\Countable\n{\n    public function count(): int\n    {\n        return 0;\n    }\n}\nfinal class CountsTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test(array $first, array $second, Collection $collection)\n    {\n        $this->assertSame(count($first), count($second));\n        $this->assertNotSame(count($first), count($second));\n        $this->assertEquals(sizeof($first), sizeof($second), 'message');\n        self::assertSame($collection->count(), count($second));\n        self::assertSame(count($first), $collection->count());\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_call_outside_a_test_case() {
        assert_rule(
            &AssertCompareOnCountableWithMethodToAssertCount::new(),
            "<?php\nfinal class SkipOnNonTestClass\n{\n    public function test()\n    {\n        $this->assertSame(5, count($items));\n        self::assertSame(5, count($items));\n    }\n}",
            "<?php\nfinal class SkipOnNonTestClass\n{\n    public function test()\n    {\n        $this->assertSame(5, count($items));\n        self::assertSame(5, count($items));\n    }\n}",
        );
    }

    #[test]
    fn unwraps_a_property_documented_as_countable() {
        assert_rule(
            &AssertCompareOnCountableWithMethodToAssertCount::new(),
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase\n{\n    /** @var \\Countable */\n    private $items;\n\n    public function test()\n    {\n        $this->assertSame(5, $this->items->count());\n    }\n}",
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase\n{\n    /** @var \\Countable */\n    private $items;\n\n    public function test()\n    {\n        $this->assertCount(5, $this->items);\n    }\n}",
        );
    }
}
