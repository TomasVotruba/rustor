//! Flips `->method('run')->with($this->callback(function ($arg) { ...; return
//! true; }))` to `->willReturnCallback(function ($arg): void { ... })` when the
//! mocked method returns void. Only a callback whose every value return is
//! `true` (or `return throw`) qualifies - a matcher that may answer false would
//! stop failing the test once flipped.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Arena, ExprClosure, ExprMethodCall, IntoNode, Node, StmtExpression};

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall::is_constant;
use rustor_base::rule::internal::localcallee::is_this;
use rustor_base::rule::internal::methodreturn::type_identifier;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{
    comment_text, inspect, inspect_mut, leading_token, remove_statements, rewrite_statements, set_leading_trivia,
    token_comments,
};
use rustor_base::rule::internal::phpunit::{TestClasses, mocked_method, rename_call};
use rustor_base::rule::internal::tokens;

/// Turns a callback matcher on a void mocked method into willReturnCallback().
#[derive(Default)]
pub struct VoidMethodWithCallbackToWillReturnCallback {
    signatures: Option<Arc<Collector>>,
    class_registry: Option<Arc<Registry>>,
}

impl VoidMethodWithCallbackToWillReturnCallback {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves mocked classes other files declare.
    pub fn with_collector(signatures: Arc<Collector>) -> Self {
        Self {
            signatures: Some(signatures),
            class_registry: None,
        }
    }

    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for VoidMethodWithCallbackToWillReturnCallback {
    fn name(&self) -> &'static str {
        "void-method-with-callback-to-will-return-callback"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["callback"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let local;
        let signatures = match &self.signatures {
            Some(signatures) => &**signatures,
            None => {
                let mut collector = Collector::new();
                collector.collect(root);
                local = collector;
                &local
            }
        };
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let mut flips: HashSet<*const ExprMethodCall<'static>> = HashSet::new();
        inspect(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            if !test_classes.is_test_case(class) {
                return true;
            }
            for statement in class.stmts.iter().flatten() {
                let Node::StmtClassMethod(method) = statement else {
                    continue;
                };
                let Some(body) = &method.stmt else {
                    continue;
                };
                inspect(body, &mut |child| {
                    if let Node::ExprMethodCall(call) = child
                        && callback_closure_argument(call).is_some()
                        && let Some(Node::ExprMethodCall(mocked_call)) = &call.var
                        && mocked_method(mocked_call, method, class, Some(signatures))
                            .is_some_and(|mocked| mocked.return_type.text.eq_ignore_ascii_case("void"))
                        && callback_closure_argument(call).is_some_and(value_returns_droppable)
                    {
                        flips.insert(address(call));
                    }
                    true
                });
            }
            true
        });
        if flips.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            if let Node::ExprMethodCall(call) = node
                && flips.contains(&address(call))
            {
                flip(arena, node);
            }
            true
        });
        true
    }
}

fn address(call: &ExprMethodCall<'_>) -> *const ExprMethodCall<'static> {
    (call as *const ExprMethodCall<'_>).cast()
}

/// The closure of `->with($this->callback(function () { ... }))`, its only
/// argument, when no comment sits outside the closure.
fn callback_closure_argument<'t, 'a>(with_call: &'t ExprMethodCall<'a>) -> Option<&'t ExprClosure<'a>> {
    if !identifier_name(with_call.method.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("with")) {
        return None;
    }
    let [argument_node @ Node::Argument(argument)] = with_call.args.as_deref().unwrap_or_default() else {
        return None;
    };
    if argument.name.is_some() || argument.variadic_tkn.is_some() {
        return None;
    }
    let closure_node = callback_closure(argument.expr.as_ref())?;
    let Node::ExprClosure(closure) = closure_node else {
        return None;
    };
    (comment_text(argument_node) == comment_text(closure_node)).then_some(&**closure)
}

/// The closure node of `$this->callback(function () { ... })`.
fn callback_closure<'t, 'a>(expr: Option<&'t Node<'a>>) -> Option<&'t Node<'a>> {
    let Some(Node::ExprMethodCall(call)) = expr else {
        return None;
    };
    if !is_this(call.var.as_ref())
        || !identifier_name(call.method.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("callback"))
    {
        return None;
    }
    let [Node::Argument(argument)] = call.args.as_deref().unwrap_or_default() else {
        return None;
    };
    if argument.name.is_some() || argument.variadic_tkn.is_some() {
        return None;
    }
    argument
        .expr
        .as_ref()
        .filter(|expr| matches!(expr, Node::ExprClosure(_)))
}

/// Whether every value return of the closure is `true` or `return throw`, at
/// least one exists, and no nested function has returns of its own.
fn value_returns_droppable(closure: &ExprClosure<'_>) -> bool {
    let mut returns: std::vec::Vec<&Node<'_>> = std::vec::Vec::new();
    let mut nested = false;
    for statement in closure.stmts.iter().flatten() {
        inspect(statement, &mut |node| match node {
            Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => {
                nested = true;
                false
            }
            Node::StmtReturn(_) => {
                returns.push(node);
                true
            }
            _ => true,
        });
    }
    if nested {
        return false;
    }
    let mut value_returns = 0;
    for node in returns {
        let Node::StmtReturn(statement) = node else {
            continue;
        };
        match &statement.expr {
            None => continue,
            Some(Node::ExprThrow(_)) => {}
            Some(returned) => {
                if !is_constant(returned, "true") {
                    return false;
                }
            }
        }
        if comment_text(node) != token_comments(statement.return_tkn) {
            return false;
        }
        value_returns += 1;
    }
    value_returns > 0
}

/// Renames the with() call, unwraps its closure, types it void and drops the
/// value returns.
fn flip<'a>(arena: &'a Arena, node: &mut Node<'a>) {
    rename_call(arena, node, "willReturnCallback");
    let Node::ExprMethodCall(call) = node else {
        return;
    };
    let Some(Node::Argument(argument)) = call.args.as_mut().and_then(|args| args.first_mut()) else {
        return;
    };
    let Some(Node::ExprMethodCall(callback)) = &mut argument.expr else {
        return;
    };
    let Some(Node::Argument(inner)) = callback.args.as_mut().and_then(|args| args.first_mut()) else {
        return;
    };
    let Some(mut closure) = inner.expr.take() else {
        return;
    };
    set_leading_trivia(arena, &mut closure, None);
    if let Node::ExprClosure(typed) = &mut closure {
        let mut void_type = type_identifier(arena, "void");
        if let Some(return_type) = &typed.return_type
            && let Some(leading) = leading_token(return_type)
        {
            set_leading_trivia(arena, &mut void_type, leading.free_floating);
        }
        typed.return_type = Some(void_type);
    }
    drop_value_returns(arena, &mut closure);
    argument.expr = Some(closure);
}

/// Strips `true` from every `return true;`, unwraps `return throw ...;` to a
/// throw statement and drops a now bare trailing `return;`.
fn drop_value_returns<'a>(arena: &'a Arena, closure: &mut Node<'a>) {
    rewrite_statements(closure, &mut |statements| {
        for statement in statements.iter_mut() {
            let Node::StmtReturn(return_statement) = statement else {
                continue;
            };
            let Some(Node::ExprThrow(_)) = &return_statement.expr else {
                return_statement.expr = None;
                continue;
            };
            let Some(mut throw) = return_statement.expr.take() else {
                continue;
            };
            if let Node::ExprThrow(typed) = &mut throw
                && let Some(token) = typed.throw_tkn
            {
                let trivia = return_statement.return_tkn.and_then(|token| token.free_floating);
                typed.throw_tkn = Some(tokens::with_trivia(arena, token, trivia));
            }
            *statement = StmtExpression {
                expr: Some(throw),
                semi_colon_tkn: return_statement.semi_colon_tkn,
                ..Default::default()
            }
            .node(arena);
        }
    });
    let Node::ExprClosure(closure) = closure else {
        return;
    };
    let Some(statements) = &mut closure.stmts else {
        return;
    };
    let Some(last) = statements.len().checked_sub(1) else {
        return;
    };
    if !matches!(&statements[last], Node::StmtReturn(statement) if statement.expr.is_none()) {
        return;
    }
    let mut index = 0;
    remove_statements(arena, statements, &mut |_| {
        index += 1;
        index - 1 == last
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn flips_a_callback_on_a_void_method_mocked_in_setup() {
        assert_rule(
            &VoidMethodWithCallbackToWillReturnCallback::new(),
            r#"<?php
namespace App;
use PHPUnit\Framework\MockObject\MockObject;
use PHPUnit\Framework\TestCase;
interface EntityManager
{
    public function persist($entity): void;
}
final class WithCallbackTest extends TestCase
{
    private MockObject $entityManager;

    protected function setUp(): void
    {
        $this->entityManager = $this->createMock(EntityManager::class);
    }

    public function test(): void
    {
        $this->entityManager
            ->method('persist')
            ->with($this->callback(function ($entity) {
                $this->assertInstanceOf(\stdClass::class, $entity);

                return true;
            }));
    }
}"#,
            r#"<?php
namespace App;
use PHPUnit\Framework\MockObject\MockObject;
use PHPUnit\Framework\TestCase;
interface EntityManager
{
    public function persist($entity): void;
}
final class WithCallbackTest extends TestCase
{
    private MockObject $entityManager;

    protected function setUp(): void
    {
        $this->entityManager = $this->createMock(EntityManager::class);
    }

    public function test(): void
    {
        $this->entityManager
            ->method('persist')
            ->willReturnCallback(function ($entity): void {
                $this->assertInstanceOf(\stdClass::class, $entity);
            });
    }
}"#,
        );
    }

    #[test]
    fn unwraps_a_return_throw() {
        assert_rule(
            &VoidMethodWithCallbackToWillReturnCallback::new(),
            r#"<?php
class Manager
{
    public function persist($entity): void
    {
    }
}
final class ThrowTest extends \PHPUnit\Framework\TestCase
{
    public function test(): void
    {
        $manager = $this->createMock(Manager::class);
        $manager->method('persist')->with($this->callback(function ($entity) {
            if ($entity === null) {
                return throw new \RuntimeException('boom');
            }
            return true;
        }));
    }
}"#,
            r#"<?php
class Manager
{
    public function persist($entity): void
    {
    }
}
final class ThrowTest extends \PHPUnit\Framework\TestCase
{
    public function test(): void
    {
        $manager = $this->createMock(Manager::class);
        $manager->method('persist')->willReturnCallback(function ($entity): void {
            if ($entity === null) {
                throw new \RuntimeException('boom');
            }
        });
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_non_void_method_a_callback_that_may_answer_false_and_several_arguments() {
        assert_rule(
            &VoidMethodWithCallbackToWillReturnCallback::new(),
            r#"<?php
class Manager
{
    public function persist($entity): void
    {
    }

    public function count($name): int
    {
        return 1;
    }
}
final class SkipTest extends \PHPUnit\Framework\TestCase
{
    public function test(): void
    {
        $manager = $this->createMock(Manager::class);
        $manager->method('count')->with($this->callback(function ($name) {
            return true;
        }));
        $manager->method('persist')->with($this->callback(function ($entity) {
            return $entity !== null;
        }));
        $manager->method('persist')->with($this->callback(function ($entity) {
            return true;
        }), false);
    }
}"#,
            r#"<?php
class Manager
{
    public function persist($entity): void
    {
    }

    public function count($name): int
    {
        return 1;
    }
}
final class SkipTest extends \PHPUnit\Framework\TestCase
{
    public function test(): void
    {
        $manager = $this->createMock(Manager::class);
        $manager->method('count')->with($this->callback(function ($name) {
            return true;
        }));
        $manager->method('persist')->with($this->callback(function ($entity) {
            return $entity !== null;
        }));
        $manager->method('persist')->with($this->callback(function ($entity) {
            return true;
        }), false);
    }
}"#,
        );
    }

    #[test]
    fn keeps_an_unknown_mocked_class() {
        assert_rule(
            &VoidMethodWithCallbackToWillReturnCallback::new(),
            r#"<?php
final class UnknownTest extends \PHPUnit\Framework\TestCase
{
    public function test(): void
    {
        $this->createMock(Unknown::class)->method('persist')->with($this->callback(function ($entity) {
            return true;
        }));
    }
}"#,
            r#"<?php
final class UnknownTest extends \PHPUnit\Framework\TestCase
{
    public function test(): void
    {
        $this->createMock(Unknown::class)->method('persist')->with($this->callback(function ($entity) {
            return true;
        }));
    }
}"#,
        );
    }
}
