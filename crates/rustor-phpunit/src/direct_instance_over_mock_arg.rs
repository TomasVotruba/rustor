//! Passes a real Symfony Request or RequestStack instead of its mock - port of
//! Rector's DirectInstanceOverMockArgRector. Inside a PHPUnit test case, a
//! `$this->createMock(Request::class)` call argument or array item becomes
//! `new \Symfony\Component\HttpFoundation\Request()`.

use std::sync::Arc;

use php_parser::ast::{Arena, ExprNew, IntoNode, Node};
use php_parser::token::TokenId;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, identifier_name};
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token};
use rustor_base::rule::internal::phpstring;
use rustor_base::rule::internal::phpunit::TestClasses;
use rustor_base::rule::internal::tokens;

/// The classes cheap and safe to instantiate with no argument.
const DIRECT_CLASSES: [&str; 2] = [
    "Symfony\\Component\\HttpFoundation\\Request",
    "Symfony\\Component\\HttpFoundation\\RequestStack",
];

/// Replaces the mocks with direct instances.
#[derive(Default)]
pub struct DirectInstanceOverMockArg {
    class_registry: Option<Arc<Registry>>,
}

impl DirectInstanceOverMockArg {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for DirectInstanceOverMockArg {
    fn name(&self) -> &'static str {
        "direct-instance-over-mock-arg"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["createmock"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if !matches!(node, Node::StmtClass(_)) {
                return true;
            }
            if matches!(node, Node::StmtClass(class) if !test_classes.is_test_case(class)) {
                return false;
            }
            inspect_mut(node, &mut |inner| {
                match inner {
                    Node::ExprMethodCall(call) => changed |= replace_arguments(arena, call.args.as_deref_mut()),
                    Node::ExprStaticCall(call) => changed |= replace_arguments(arena, call.args.as_deref_mut()),
                    Node::ExprNew(call) => changed |= replace_arguments(arena, call.args.as_deref_mut()),
                    Node::ExprArrayItem(item) if item.ellipsis_tkn.is_none() => {
                        if let Some(value) = &mut item.val
                            && let Some(instance) = direct_instance(arena, value)
                        {
                            *value = instance;
                            changed = true;
                        }
                    }
                    _ => {}
                }
                true
            });
            false
        });
        changed
    }
}

fn replace_arguments<'a>(arena: &'a Arena, arguments: Option<&mut [Node<'a>]>) -> bool {
    let mut changed = false;
    for argument in arguments.unwrap_or_default() {
        let Node::Argument(argument) = argument else {
            continue;
        };
        if argument.variadic_tkn.is_some() {
            continue;
        }
        if let Some(expr) = &mut argument.expr
            && let Some(instance) = direct_instance(arena, expr)
        {
            *expr = instance;
            changed = true;
        }
    }
    changed
}

/// Builds `new \Class()` for a `->createMock(Class::class)` call on one of the direct classes.
fn direct_instance<'a>(arena: &'a Arena, expr: &Node<'a>) -> Option<Node<'a>> {
    let Node::ExprMethodCall(call) = expr else {
        return None;
    };
    if !identifier_name(call.method.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("createMock")) {
        return None;
    }
    let Some(Node::Argument(argument)) = call.args.as_deref().unwrap_or_default().first() else {
        return None;
    };
    if argument.variadic_tkn.is_some() {
        return None;
    }
    let class_name = class_value(argument.expr.as_ref()?)?;
    if !DIRECT_CLASSES.contains(&class_name.as_str()) {
        return None;
    }

    let leading = leading_token(expr).and_then(|token| token.free_floating);
    Some(
        ExprNew {
            new_tkn: Some(tokens::with_trivia(
                arena,
                tokens::token(arena, TokenId::T_NEW, "new"),
                leading,
            )),
            class: Some(fully_qualified_name(arena, &class_name, tokens::whitespace(arena, " "))),
            open_parenthesis_tkn: Some(tokens::char_token(arena, b'(')),
            close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
            ..Default::default()
        }
        .node(arena),
    )
}

/// The class a `Foo::class` fetch or a string literal names.
fn class_value(expr: &Node<'_>) -> Option<String> {
    let name = match expr {
        Node::ExprClassConstFetch(fetch) => {
            if !identifier_name(fetch.r#const.as_ref()).is_some_and(|constant| constant.eq_ignore_ascii_case("class")) {
                return None;
            }
            resolved_name(fetch.class.as_ref()?)?.to_string()
        }
        Node::ScalarString(literal) => {
            let (decoded, _) = phpstring::decode(literal.value.unwrap_or_default())?;
            String::from_utf8(decoded).ok()?
        }
        _ => return None,
    };
    Some(name.strip_prefix('\\').map(str::to_string).unwrap_or(name))
}

#[cfg(test)]
mod tests {
    use super::DirectInstanceOverMockArg;
    use rustor_base::testing::assert_rule;

    #[test]
    fn replaces_an_array_item() {
        assert_rule(
            &DirectInstanceOverMockArg::default(),
            r#"<?php
use PHPUnit\Framework\TestCase;
use Symfony\Component\HttpFoundation\Request;

final class HandleArrayItem extends TestCase
{
    public function testThat()
    {
        $args = [
            $this->createMock(Request::class),
        ];
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;
use Symfony\Component\HttpFoundation\Request;

final class HandleArrayItem extends TestCase
{
    public function testThat()
    {
        $args = [
            new \Symfony\Component\HttpFoundation\Request(),
        ];
    }
}"#,
        );
    }

    #[test]
    fn replaces_a_static_call_argument() {
        assert_rule(
            &DirectInstanceOverMockArg::default(),
            r#"<?php
use PHPUnit\Framework\TestCase;
use Symfony\Component\HttpFoundation\RequestStack;

final class HandleStaticCall extends TestCase
{
    public function testThat()
    {
        AnyClass::staticRun($this->createMock(RequestStack::class));
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;
use Symfony\Component\HttpFoundation\RequestStack;

final class HandleStaticCall extends TestCase
{
    public function testThat()
    {
        AnyClass::staticRun(new \Symfony\Component\HttpFoundation\RequestStack());
    }
}"#,
        );
    }

    #[test]
    fn skips_another_mocked_class() {
        let source = r#"<?php
use PHPUnit\Framework\TestCase;

final class SkipAnotherObject extends TestCase
{
    public function testThat()
    {
        AnyClass::staticRun($this->createMock(AnotherObject::class));
    }
}"#;
        assert_rule(&DirectInstanceOverMockArg::default(), source, source);
    }

    #[test]
    fn skips_a_non_test_class() {
        let source = r#"<?php
use Symfony\Component\HttpFoundation\Request;

final class SkipNonTestClass
{
    public function run()
    {
        $this->process($this->createMock(Request::class));
    }
}"#;
        assert_rule(&DirectInstanceOverMockArg::default(), source, source);
    }

    #[test]
    fn skips_a_first_class_callable() {
        let source = r#"<?php
use PHPUnit\Framework\TestCase;

final class SkipFirstClassCallable extends TestCase
{
    public function testThat()
    {
        AnyClass::staticRun(...);
    }
}"#;
        assert_rule(&DirectInstanceOverMockArg::default(), source, source);
    }
}
