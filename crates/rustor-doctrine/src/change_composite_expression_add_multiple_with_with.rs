//! Replaces the CompositeExpression addMultiple() DBAL 4 removed with with().

use std::sync::Arc;

use php_parser::ast::{ExprMethodCall, Node};
use php_parser::token::TokenId;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::{arguments, is_instance, is_method, rename_method};
use rustor_base::rule::internal::localvalue::assigned_values;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token, set_leading_trivia};
use rustor_base::rule::internal::scope::{Scope, walk};
use rustor_base::rule::internal::tokens;
use rustor_base::rule::internal::variablescope::has_hidden_access;

const COMPOSITE_EXPRESSION_CLASS: &str = "Doctrine\\DBAL\\Query\\Expression\\CompositeExpression";

/// Turns `$expression->addMultiple($parts)` into `$expression->with(...$parts)` when the receiver is proven a
/// CompositeExpression, or a method local assigned only `CompositeExpression::and(...)` or `::or(...)`.
#[derive(Default)]
pub struct ChangeCompositeExpressionAddMultipleWithWith {
    class_registry: Option<Arc<Registry>>,
}

impl ChangeCompositeExpressionAddMultipleWithWith {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        ChangeCompositeExpressionAddMultipleWithWith {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for ChangeCompositeExpressionAddMultipleWithWith {
    fn name(&self) -> &'static str {
        "doctrine-composite-expression-add-multiple-to-with"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut calls = Vec::new();
        {
            let resolver = context.object_types(root, self.class_registry.as_deref());
            walk(root, &mut |node, scope| {
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                if !is_method(call, &["addMultiple"]) {
                    return;
                }
                let Some(call_arguments) = arguments(call.args.as_deref()) else {
                    return;
                };
                let [argument] = call_arguments.as_slice() else {
                    return;
                };
                if argument.name.is_some() || argument.variadic_tkn.is_some() || argument.ampersand_tkn.is_some() {
                    return;
                }
                let Some(receiver) = call.var.as_ref() else {
                    return;
                };
                if is_instance(&resolver, receiver, scope, COMPOSITE_EXPRESSION_CLASS)
                    || is_factory_result(receiver, scope)
                {
                    calls.push(&**call as *const ExprMethodCall<'_> as usize);
                }
            });
        }
        if calls.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            let Node::ExprMethodCall(call) = node else {
                return true;
            };
            if !calls.contains(&(&**call as *const ExprMethodCall<'_> as usize)) {
                return true;
            }
            rename_method(arena, call, "with");
            let Some(Node::Argument(argument)) = call.args.as_mut().and_then(|args| args.first_mut()) else {
                return true;
            };
            let mut ellipsis = tokens::token(arena, TokenId::T_ELLIPSIS, "...");
            if let Some(expr) = argument.expr.as_mut()
                && let Some(leading) = leading_token(expr)
            {
                ellipsis = tokens::with_trivia(arena, ellipsis, leading.free_floating);
                set_leading_trivia(arena, expr, None);
            }
            argument.variadic_tkn = Some(ellipsis);
            true
        });
        true
    }
}

/// Whether the expression is a method local whose only assignment is a `CompositeExpression::and(...)` or
/// `::or(...)` call.
fn is_factory_result(expr: &Node<'_>, scope: &Scope<'_, '_>) -> bool {
    let Node::ExprVariable(variable) = expr else {
        return false;
    };
    let Some(name) = identifier_name(variable.name.as_ref()) else {
        return false;
    };
    let Some(Node::StmtClassMethod(method)) = scope.function else {
        return false;
    };
    let Some(body) = method.stmt.as_ref() else {
        return false;
    };
    if name == "$this" || has_hidden_access(body) {
        return false;
    }
    let declares = method.params.iter().flatten().any(|parameter| {
        matches!(parameter, Node::Parameter(parameter)
            if matches!(&parameter.var, Some(Node::ExprVariable(variable)) if identifier_name(variable.name.as_ref()) == Some(name)))
    });
    if declares {
        return false;
    }
    let (values, written) = assigned_values(body, name);
    let ([Node::ExprStaticCall(call)], false) = (values.as_slice(), written) else {
        return false;
    };
    call.class
        .as_ref()
        .and_then(resolved_name)
        .unwrap_or_default()
        .trim_start_matches('\\')
        .eq_ignore_ascii_case(COMPOSITE_EXPRESSION_CLASS)
        && identifier_name(call.call.as_ref())
            .is_some_and(|factory| factory.eq_ignore_ascii_case("and") || factory.eq_ignore_ascii_case("or"))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::ChangeCompositeExpressionAddMultipleWithWith;
    use rustor_base::classresolver::Registry;
    use rustor_base::testing::{assert_rule, with_root};

    fn check(source: &str, expected: &str) {
        let mut registry = Registry::new();
        with_root(source, |_, root| registry.collect(root));
        assert_rule(
            &ChangeCompositeExpressionAddMultipleWithWith::with_registry(Arc::new(registry)),
            source,
            expected,
        );
    }

    #[test]
    fn replaces_addmultiple_on_a_factory_built_expression() {
        check(
            r#"<?php
use Doctrine\DBAL\Query\Expression\CompositeExpression;
final class SomeRepository
{
    public function getSomething(array $parts)
    {
        $compositeExpression = CompositeExpression::and('', ...$parts);
        $compositeExpression->addMultiple($parts);
    }
}"#,
            r#"<?php
use Doctrine\DBAL\Query\Expression\CompositeExpression;
final class SomeRepository
{
    public function getSomething(array $parts)
    {
        $compositeExpression = CompositeExpression::and('', ...$parts);
        $compositeExpression->with(...$parts);
    }
}"#,
        );
    }

    #[test]
    fn replaces_addmultiple_on_a_typed_parameter() {
        check(
            r#"<?php
use Doctrine\DBAL\Query\Expression\CompositeExpression;
final class SomeRepository
{
    public function getSomething(CompositeExpression $compositeExpression, array $parts)
    {
        $compositeExpression->addMultiple($parts);
    }
}"#,
            r#"<?php
use Doctrine\DBAL\Query\Expression\CompositeExpression;
final class SomeRepository
{
    public function getSomething(CompositeExpression $compositeExpression, array $parts)
    {
        $compositeExpression->with(...$parts);
    }
}"#,
        );
    }

    #[test]
    fn leaves_another_class_untouched() {
        check(
            r#"<?php
class TestClass
{
    public function addMultiple(array $parts)
    {
        return $parts;
    }
}
class SomeRepository
{
    public function getSomething($parts)
    {
        $testClass = new TestClass();
        $testClass->addMultiple($parts);
    }
}"#,
            r#"<?php
class TestClass
{
    public function addMultiple(array $parts)
    {
        return $parts;
    }
}
class SomeRepository
{
    public function getSomething($parts)
    {
        $testClass = new TestClass();
        $testClass->addMultiple($parts);
    }
}"#,
        );
    }
}
