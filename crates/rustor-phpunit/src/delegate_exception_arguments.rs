//! Splits PHPUnit's removed `setExpectedException(Foo::class, $message, $code)`
//! into `expectException()`, `expectExceptionMessage()` and
//! `expectExceptionCode()` calls. `setExpectedExceptionRegExp()` hands its
//! message to `expectExceptionMessageRegExp()`.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Arena, Node, Vec};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::{clone, expression_statements, rewrite_statements, set_leading_trivia};
use rustor_base::rule::internal::phpunit::{TestClasses, call_name, call_of, inspect_body, is_own_call, rename_call};

/// Delegates the extra setExpectedException() arguments to their own calls.
#[derive(Default)]
pub struct DelegateExceptionArguments {
    class_registry: Option<Arc<Registry>>,
}

impl DelegateExceptionArguments {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for DelegateExceptionArguments {
    fn name(&self) -> &'static str {
        "delegate-exception-arguments"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        test_classes.each_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return;
            };
            let mut targets = HashSet::new();
            inspect_body(class, &mut |node| {
                if let Node::StmtExpression(statement) = node
                    && statement
                        .expr
                        .as_ref()
                        .is_some_and(|expr| is_own_call(expr, &["setExpectedException", "setExpectedExceptionRegExp"]))
                {
                    targets.insert(statement_key(node));
                }
                true
            });
            if targets.is_empty() {
                return;
            }
            rewrite_statements(node, &mut |statements| {
                if !statements
                    .iter()
                    .any(|statement| targets.contains(&statement_key(statement)))
                {
                    return;
                }
                changed = true;
                let all = std::mem::replace(statements, Vec::new_in(arena));
                for mut statement in all {
                    if targets.contains(&statement_key(&statement))
                        && let Some(split) = delegate(arena, &mut statement)
                    {
                        statements.extend(split);
                        continue;
                    }
                    statements.push(statement);
                }
            });
        });
        changed
    }
}

fn statement_key(node: &Node<'_>) -> usize {
    match node {
        Node::StmtExpression(statement) => &**statement as *const _ as usize,
        _ => 0,
    }
}

/// The statements the call splits into, or none to keep the statement, which
/// a lone exception argument renames in place.
fn delegate<'a>(arena: &'a Arena, statement: &mut Node<'a>) -> Option<std::vec::Vec<Node<'a>>> {
    let Node::StmtExpression(typed) = statement else {
        return None;
    };
    let call = typed.expr.as_mut()?;
    let method = call_name(call)?.to_ascii_lowercase();
    let arguments = match &*call {
        Node::ExprMethodCall(typed) => typed.args.as_deref(),
        Node::ExprStaticCall(typed) => typed.args.as_deref(),
        _ => None,
    }
    .unwrap_or_default();
    let plain = arguments.iter().all(|argument| {
        matches!(argument, Node::Argument(argument)
            if argument.name.is_none() && argument.variadic_tkn.is_none() && argument.expr.is_some())
    });
    if !plain || arguments.is_empty() || arguments.len() > 3 {
        return None;
    }

    let mut extra = std::vec::Vec::new();
    if let Some(message) = arguments.get(1) {
        let name = if method == "setexpectedexceptionregexp" {
            "expectExceptionMessageRegExp"
        } else {
            "expectExceptionMessage"
        };
        extra.push(extra_call(arena, call, name, message));
    }
    if let Some(code) = arguments.get(2) {
        extra.push(extra_call(arena, call, "expectExceptionCode", code));
    }
    if let Some(parts) = call_of(call) {
        if let Some(args) = parts.args.as_mut() {
            args.truncate(1);
        }
        *parts.separator_tkns = None;
    }
    rename_call(arena, call, "expectException");
    if extra.is_empty() {
        return None;
    }
    let mut expressions = vec![clone(arena, call)];
    expressions.extend(extra);
    Some(expression_statements(arena, expressions, statement))
}

/// The same caller's call of the name with the one argument.
fn extra_call<'a>(arena: &'a Arena, call: &Node<'a>, name: &str, argument: &Node<'a>) -> Node<'a> {
    let mut cloned = clone(arena, call);
    rename_call(arena, &mut cloned, name);
    let mut moved = clone(arena, argument);
    set_leading_trivia(arena, &mut moved, None);
    if let Some(parts) = call_of(&mut cloned) {
        let mut args = Vec::new_in(arena);
        args.push(moved);
        *parts.args = Some(args);
        *parts.separator_tkns = None;
    }
    cloned
}

#[cfg(test)]
mod tests {
    use super::DelegateExceptionArguments;
    use rustor_base::testing::assert_rule;

    #[test]
    fn bare_method_rename() {
        assert_rule(
            &DelegateExceptionArguments::default(),
            r"<?php

final class BareMethodRenameTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $this->setExpectedException('FirstException');
    }
}",
            r"<?php

final class BareMethodRenameTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $this->expectException('FirstException');
    }
}",
        );
    }

    #[test]
    fn before_test_stmt() {
        assert_rule(
            &DelegateExceptionArguments::default(),
            r"<?php

final class BeforeTestStmt extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $this->setExpectedException('SecondException', $message);
        $this->execute();
    }

    private function execute()
    {}
}",
            r"<?php

final class BeforeTestStmt extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $this->expectException('SecondException');
        $this->expectExceptionMessage($message);
        $this->execute();
    }

    private function execute()
    {}
}",
        );
    }

    #[test]
    fn before_test_stmt_with_code() {
        assert_rule(
            &DelegateExceptionArguments::default(),
            r"<?php

final class BeforeTestStmtWithCode extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $this->setExpectedException('SecondException', $message, 101);
        $this->execute();
    }

    private function execute()
    {}
}",
            r"<?php

final class BeforeTestStmtWithCode extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $this->expectException('SecondException');
        $this->expectExceptionMessage($message);
        $this->expectExceptionCode(101);
        $this->execute();
    }

    private function execute()
    {}
}",
        );
    }

    #[test]
    fn message() {
        assert_rule(
            &DelegateExceptionArguments::default(),
            r"<?php

final class MyMessageTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $this->setExpectedException('SecondException', $message);
    }
}",
            r"<?php

final class MyMessageTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $this->expectException('SecondException');
        $this->expectExceptionMessage($message);
    }
}",
        );
    }

    #[test]
    fn message_with_code() {
        assert_rule(
            &DelegateExceptionArguments::default(),
            r"<?php

final class MessageWithCodeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        self::setExpectedException('ThirdException', $message, 101);
    }
}",
            r"<?php

final class MessageWithCodeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        self::expectException('ThirdException');
        self::expectExceptionMessage($message);
        self::expectExceptionCode(101);
    }
}",
        );
    }

    #[test]
    fn regexp() {
        assert_rule(
            &DelegateExceptionArguments::default(),
            r"<?php

final class MyRegexpTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        self::setExpectedExceptionRegExp('SomeException', 'SomREGEPX');
    }
}",
            r"<?php

final class MyRegexpTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        self::expectException('SomeException');
        self::expectExceptionMessageRegExp('SomREGEPX');
    }
}",
        );
    }

    #[test]
    fn self_nested() {
        assert_rule(
            &DelegateExceptionArguments::default(),
            r"<?php

use PHPUnit\Framework\TestCase;

class ArrayInputTest extends TestCase
{
    public function testParseInvalidInput($expectedExceptionMessage)
    {
        if (method_exists($this, 'expectException')) {
            $this->setExpectedException('SomeException', $message);
        } else {
            $this->setExpectedException('InvalidArgumentException', $expectedExceptionMessage);
        }
    }
}",
            r"<?php

use PHPUnit\Framework\TestCase;

class ArrayInputTest extends TestCase
{
    public function testParseInvalidInput($expectedExceptionMessage)
    {
        if (method_exists($this, 'expectException')) {
            $this->expectException('SomeException');
            $this->expectExceptionMessage($message);
        } else {
            $this->expectException('InvalidArgumentException');
            $this->expectExceptionMessage($expectedExceptionMessage);
        }
    }
}",
        );
    }

    #[test]
    fn skip_outside_a_test_case() {
        let source = r"<?php

final class SomeService
{
    public function run()
    {
        $this->setExpectedException('SecondException', $message);
    }
}";
        assert_rule(&DelegateExceptionArguments::default(), source, source);
    }
}
