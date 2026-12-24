//! Turns a foreach whose only statement asserts each item's class into a
//! single `assertContainsOnlyInstancesOf()`. An assert carrying a message is
//! kept, as the message may differ per item.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Arena, Node, StmtForeach};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodeutil::node_id;
use rustor_base::rule::internal::nodewalk::{comment_text, leading_token, replace, set_leading_trivia, token_comments};
use rustor_base::rule::internal::phpunit::{TestClasses, call_of, call_positional_arguments, rename_call};

/// Folds a foreach of assertInstanceOf() into assertContainsOnlyInstancesOf().
#[derive(Default)]
pub struct SimplifyForeachInstanceOf {
    class_registry: Option<Arc<Registry>>,
}

impl SimplifyForeachInstanceOf {
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for SimplifyForeachInstanceOf {
    fn name(&self) -> &'static str {
        "simplify-foreach-instance-of"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["assertinstanceof"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut asserts = HashSet::new();
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        test_classes.inspect_assert_calls(arena, root, &mut |call| {
            if call.is_name(&["assertInstanceOf"]) {
                asserts.insert(node_id(call.node));
            }
        });
        if asserts.is_empty() {
            return false;
        }
        let mut changed = false;
        replace(root, &mut |node| {
            let Node::StmtForeach(foreach) = node else {
                return None;
            };
            // a comment inside the loop would be lost with it
            let foreach_tkn = foreach.foreach_tkn;
            if comment_text(node) != token_comments(foreach_tkn) {
                return None;
            }
            let Node::StmtForeach(foreach) = node else {
                return None;
            };
            simplify(arena, foreach, &asserts, &mut changed)
        });
        changed
    }
}

/// Builds the folded assert, marking changed once it starts taking the loop apart.
fn simplify<'a>(
    arena: &'a Arena,
    foreach: &mut StmtForeach<'a>,
    asserts: &HashSet<usize>,
    changed: &mut bool,
) -> Option<Node<'a>> {
    if foreach.ampersand_tkn.is_some() {
        return None;
    }
    let value_name = variable_name(foreach.var.as_ref())?;
    let statement = only_statement(foreach.stmt.as_ref()?)?;
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let call = expression.expr.as_ref()?;
    if !asserts.contains(&node_id(call)) {
        return None;
    }
    let arguments = call_positional_arguments(call)?;
    if arguments.len() != 2 || variable_name(arguments[1].expr.as_ref()) != Some(value_name) {
        return None;
    }

    *changed = true;
    let mut iterated = foreach.expr.take()?;
    let foreach_trivia = foreach.foreach_tkn.and_then(|token| token.free_floating);
    let mut statement = take_only_statement(foreach.stmt.take()?)?;
    let Node::StmtExpression(expression) = &mut statement else {
        return None;
    };
    let call = expression.expr.as_mut()?;
    let parts = call_of(call)?;
    let Some(Node::Argument(checked)) = parts.args.as_mut()?.get_mut(1) else {
        return None;
    };
    if let Some(checked_expr) = &checked.expr
        && let Some(checked_leading) = leading_token(checked_expr)
        && leading_token(&iterated).is_some()
    {
        set_leading_trivia(arena, &mut iterated, checked_leading.free_floating);
    }
    checked.expr = Some(iterated);
    rename_call(arena, call, "assertContainsOnlyInstancesOf");
    if leading_token(call).is_some() {
        set_leading_trivia(arena, call, foreach_trivia);
    }
    Some(statement)
}

/// The loop body's sole statement, braced or not.
fn only_statement<'t, 'a>(body: &'t Node<'a>) -> Option<&'t Node<'a>> {
    match body {
        Node::StmtStmtList(list) => match list.stmts.as_deref()? {
            [statement] => Some(statement),
            _ => None,
        },
        _ => Some(body),
    }
}

fn take_only_statement(body: Node<'_>) -> Option<Node<'_>> {
    match body {
        Node::StmtStmtList(list) => list.stmts.as_mut()?.pop(),
        _ => Some(body),
    }
}

fn variable_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    match node? {
        Node::ExprVariable(variable) => identifier_name(variable.name.as_ref()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::SimplifyForeachInstanceOf;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&SimplifyForeachInstanceOf::default(), source, expected);
    }

    #[test]
    fn folds_a_method_call_assert() {
        check(
            "<?php\nfinal class MyTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test()\n    {\n        $foos = [];\n        foreach ($foos as $foo) {\n            $this->assertInstanceOf(\\SplFileInfo::class, $foo);\n        }\n    }\n}",
            "<?php\nfinal class MyTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test()\n    {\n        $foos = [];\n        $this->assertContainsOnlyInstancesOf(\\SplFileInfo::class, $foos);\n    }\n}",
        );
    }

    #[test]
    fn folds_a_static_assert() {
        check(
            "<?php\nfinal class MyTest extends TestCase\n{\n    public function test(array $foos)\n    {\n        foreach ($foos as $key => $foo)\n            self::assertInstanceOf(Foo::class, $foo);\n    }\n}",
            "<?php\nfinal class MyTest extends TestCase\n{\n    public function test(array $foos)\n    {\n        self::assertContainsOnlyInstancesOf(Foo::class, $foos);\n    }\n}",
        );
    }

    #[test]
    fn folds_an_assert_class_call_outside_a_test_case() {
        check(
            "<?php\nuse PHPUnit\\Framework\\Assert;\nforeach ($foos as $foo) {\n    Assert::assertInstanceOf(Foo::class, $foo);\n}",
            "<?php\nuse PHPUnit\\Framework\\Assert;\nAssert::assertContainsOnlyInstancesOf(Foo::class, $foos);",
        );
    }

    #[test]
    fn keeps_an_assert_on_the_key() {
        let source = "<?php\nfinal class MyTest extends TestCase\n{\n    public function test(array $foos)\n    {\n        foreach ($foos as $bar => $foo) {\n            $this->assertInstanceOf(Foo::class, $bar);\n        }\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_assert_with_a_message() {
        let source = "<?php\nfinal class MyTest extends TestCase\n{\n    public function test(array $foos)\n    {\n        foreach ($foos as $foo) {\n            $this->assertInstanceOf(Foo::class, $foo, 'message');\n        }\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_loop_outside_a_test_case() {
        let source = "<?php\nfinal class Checker\n{\n    public function check(array $foos)\n    {\n        foreach ($foos as $foo) {\n            $this->assertInstanceOf(Foo::class, $foo);\n        }\n    }\n}";
        check(source, source);
    }
}
