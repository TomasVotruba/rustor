//! Passes the request a test pushes onto a fresh RequestStack to its constructor, which takes the requests from
//! Symfony 7.2.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{
    Arena, Argument, ExprArray, ExprArrayItem, ExprNew, IntoNode, Node, StmtExpression, StmtNop, Vec,
};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{comment_text, inspect, set_leading_trivia};
use rustor_base::rule::internal::phpunit::{TestClasses, inspect_body_mut};
use rustor_base::rule::internal::symfony::{is_identifier, is_name};
use rustor_base::rule::internal::tokens;

const REQUEST_STACK_CLASS: &str = "Symfony\\Component\\HttpFoundation\\RequestStack";

/// Turns `$stack = new RequestStack(); ...; $stack->push($request);` in a test case into
/// `...; $stack = new RequestStack([$request]);`, moving the assignment down to the push so the statements defining
/// the request stay before it.
///
/// The statements in between must not mention the stack variable, which the move would leave undefined there.
#[derive(Default)]
pub struct PushRequestToRequestStackConstructor {
    class_registry: Option<Arc<Registry>>,
}

impl PushRequestToRequestStackConstructor {
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for PushRequestToRequestStackConstructor {
    fn name(&self) -> &'static str {
        "push-request-to-request-stack-constructor"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        test_classes.each_mut(root, &mut |class| {
            let Node::StmtClass(class) = class else {
                return;
            };
            inspect_body_mut(class, &mut |node| {
                if let Node::StmtStmtList(list) = node
                    && let Some(statements) = list.stmts.as_mut()
                {
                    changed |= merge_pushes(arena, statements);
                }
                true
            });
        });
        changed
    }
}

fn merge_pushes<'a>(arena: &'a Arena, statements: &mut Vec<'a, Node<'a>>) -> bool {
    let mut pending: HashMap<String, usize> = HashMap::new();
    let mut removed = HashSet::new();
    for index in 0..statements.len() {
        let Node::StmtExpression(expression) = &statements[index] else {
            continue;
        };
        if let Some(variable_name) = empty_request_stack_assign(expression) {
            pending.insert(variable_name, index);
            continue;
        }
        let Some(variable_name) = push_call(expression) else {
            continue;
        };
        let Some(assign_index) = pending.remove(&variable_name) else {
            continue;
        };
        if !comment_text(&statements[index]).is_empty()
            || mentions_between(&statements[assign_index + 1..index], &variable_name)
        {
            continue;
        }
        let Some(request) = take_pushed_request(&mut statements[index]) else {
            continue;
        };
        let mut assign_statement = std::mem::replace(&mut statements[assign_index], StmtNop::default().node(arena));
        if let Node::StmtExpression(expression) = &mut assign_statement
            && let Some(Node::ExprAssign(assign)) = expression.expr.as_mut()
            && let Some(Node::ExprNew(new_expr)) = assign.expr.as_mut()
        {
            add_request(arena, new_expr, request);
        }
        statements[index] = assign_statement;
        removed.insert(assign_index);
    }
    if removed.is_empty() {
        return false;
    }
    let all = std::mem::replace(statements, Vec::new_in(arena));
    statements.extend(
        all.into_iter()
            .enumerate()
            .filter(|(index, _)| !removed.contains(index))
            .map(|(_, statement)| statement),
    );
    true
}

/// The `$name` of a plain variable node.
fn plain_variable_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::ExprVariable(variable)) = node else {
        return None;
    };
    if !matches!(variable.name, Some(Node::Identifier(_))) {
        return None;
    }
    identifier_name(variable.name.as_ref())
}

/// Matches `$name = new RequestStack();`.
fn empty_request_stack_assign(expression: &StmtExpression<'_>) -> Option<String> {
    let Some(Node::ExprAssign(assign)) = expression.expr.as_ref() else {
        return None;
    };
    let name = plain_variable_name(assign.var.as_ref())?;
    let Some(Node::ExprNew(new_expr)) = assign.expr.as_ref() else {
        return None;
    };
    if new_expr.args.as_ref().is_some_and(|arguments| !arguments.is_empty())
        || !is_name(
            new_expr.class.as_ref().and_then(resolved_name).unwrap_or_default(),
            REQUEST_STACK_CLASS,
        )
    {
        return None;
    }
    Some(name.to_string())
}

/// Matches `$name->push($request);`.
fn push_call(expression: &StmtExpression<'_>) -> Option<String> {
    let Some(Node::ExprMethodCall(call)) = expression.expr.as_ref() else {
        return None;
    };
    let arguments = call.args.as_deref().unwrap_or_default();
    if !is_identifier(call.method.as_ref(), "push") || arguments.len() != 1 {
        return None;
    }
    let name = plain_variable_name(call.var.as_ref())?;
    let Node::Argument(argument) = &arguments[0] else {
        return None;
    };
    if argument.name.is_some() || argument.variadic_tkn.is_some() {
        return None;
    }
    Some(name.to_string())
}

fn take_pushed_request<'a>(statement: &mut Node<'a>) -> Option<Node<'a>> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let Some(Node::ExprMethodCall(call)) = expression.expr.as_mut() else {
        return None;
    };
    match call.args.as_deref_mut()?.first_mut()? {
        Node::Argument(argument) => argument.expr.take(),
        _ => None,
    }
}

fn mentions_between(statements: &[Node<'_>], variable_name: &str) -> bool {
    let mut found = false;
    for statement in statements {
        inspect(statement, &mut |node| {
            if let Node::ExprVariable(variable) = node
                && identifier_name(variable.name.as_ref()) == Some(variable_name)
            {
                found = true;
            }
            !found
        });
    }
    found
}

/// Passes `[$request]` to the constructor, adding the parentheses a bare `new RequestStack` lacks.
fn add_request<'a>(arena: &'a Arena, new_expr: &mut ExprNew<'a>, mut request: Node<'a>) {
    set_leading_trivia(arena, &mut request, None);
    if new_expr.open_parenthesis_tkn.is_none() {
        new_expr.open_parenthesis_tkn = Some(tokens::char_token(arena, b'('));
        new_expr.close_parenthesis_tkn = Some(tokens::char_token(arena, b')'));
    }
    let mut items = Vec::new_in(arena);
    items.push(
        ExprArrayItem {
            val: Some(request),
            ..Default::default()
        }
        .node(arena),
    );
    let array = ExprArray {
        open_bracket_tkn: Some(tokens::char_token(arena, b'[')),
        items: Some(items),
        close_bracket_tkn: Some(tokens::char_token(arena, b']')),
        ..Default::default()
    }
    .node(arena);
    let mut arguments = Vec::new_in(arena);
    arguments.push(
        Argument {
            expr: Some(array),
            ..Default::default()
        }
        .node(arena),
    );
    new_expr.args = Some(arguments);
}

#[cfg(test)]
mod tests {
    use super::PushRequestToRequestStackConstructor;
    use rustor_base::testing::assert_rule;

    #[test]
    fn passes_the_pushed_request_to_the_constructor() {
        assert_rule(
            &PushRequestToRequestStackConstructor::default(),
            "<?php
use PHPUnit\\Framework\\TestCase;
use Symfony\\Component\\HttpFoundation\\Request;
use Symfony\\Component\\HttpFoundation\\RequestStack;

final class SomeTest extends TestCase
{
    public function testThis()
    {
        $requestStack = new RequestStack;
        $requestStack->push(Request::create('/'));
    }
}",
            "<?php
use PHPUnit\\Framework\\TestCase;
use Symfony\\Component\\HttpFoundation\\Request;
use Symfony\\Component\\HttpFoundation\\RequestStack;

final class SomeTest extends TestCase
{
    public function testThis()
    {
        $requestStack = new RequestStack([Request::create('/')]);
    }
}",
        );
    }

    #[test]
    fn moves_the_assignment_below_the_statements_building_the_request() {
        assert_rule(
            &PushRequestToRequestStackConstructor::default(),
            "<?php
use PHPUnit\\Framework\\TestCase;
use Symfony\\Component\\HttpFoundation\\Request;
use Symfony\\Component\\HttpFoundation\\RequestStack;

final class SomeTest extends TestCase
{
    public function testThis()
    {
        $requestStack = new RequestStack();
        $request = new Request();
        $request->setLocale('fr');
        $requestStack->push($request);
    }
}",
            "<?php
use PHPUnit\\Framework\\TestCase;
use Symfony\\Component\\HttpFoundation\\Request;
use Symfony\\Component\\HttpFoundation\\RequestStack;

final class SomeTest extends TestCase
{
    public function testThis()
    {
        $request = new Request();
        $request->setLocale('fr');
        $requestStack = new RequestStack([$request]);
    }
}",
        );
    }

    #[test]
    fn leaves_a_stack_used_before_the_push_untouched() {
        let source = "<?php
use PHPUnit\\Framework\\TestCase;
use Symfony\\Component\\HttpFoundation\\RequestStack;

final class SomeTest extends TestCase
{
    public function testThis()
    {
        $requestStack = new RequestStack();
        $service = new Service($requestStack);
        $requestStack->push($request);
    }
}";
        assert_rule(&PushRequestToRequestStackConstructor::default(), source, source);
    }

    #[test]
    fn leaves_a_class_outside_a_test_case_untouched() {
        let source = "<?php
use Symfony\\Component\\HttpFoundation\\RequestStack;

final class SkipOutsideTestCase
{
    public function run()
    {
        $requestStack = new RequestStack();
        $requestStack->push($request);
    }
}";
        assert_rule(&PushRequestToRequestStackConstructor::default(), source, source);
    }
}
