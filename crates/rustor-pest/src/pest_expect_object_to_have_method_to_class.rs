//! Passes the class name instead of an object to the toHaveMethod() and
//! toHaveMethods() expectations, which take a class since Pest 3.0 - port of
//! Rector's ExpectObjectToHaveMethodToClassRector.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Arena, Argument, ExprBrackets, ExprClassConstFetch, ExprFunctionCall, IntoNode, Node};
use php_parser::token::TokenId;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{identifier, identifier_name};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::pest::{is_function_call, method_call_named};
use rustor_base::rule::internal::tokens;

/// Turns `expect($object)->toHaveMethod(...)` into
/// `expect($object::class)->toHaveMethod(...)`.
#[derive(Default)]
pub struct PestExpectObjectToHaveMethodToClass {
    registry: Option<Arc<Registry>>,
}

impl PestExpectObjectToHaveMethodToClass {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves classes declared in other files.
    pub fn with_registry(registry: Arc<Registry>) -> Self {
        PestExpectObjectToHaveMethodToClass {
            registry: Some(registry),
        }
    }
}

fn address(argument: &Argument<'_>) -> usize {
    std::ptr::from_ref(argument) as *const () as usize
}

impl Rule for PestExpectObjectToHaveMethodToClass {
    fn name(&self) -> &'static str {
        "pest-expect-object-to-have-method-to-class"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut matched = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Some(call) = method_call_named(node, &["toHaveMethod", "toHaveMethods"]) else {
                    return;
                };
                let Some(expect_call) = call.var.as_ref().and_then(expect_call) else {
                    return;
                };
                let Some(Node::Argument(argument)) = expect_call.args.as_deref().and_then(<[Node<'_>]>::first) else {
                    return;
                };
                let Some(expr) = argument.expr.as_ref() else {
                    return;
                };
                if argument.variadic_tkn.is_some() || resolver.object_types(expr, scope).is_none() {
                    return;
                }
                matched.insert(address(argument));
            });
        }
        if matched.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            if let Node::Argument(argument) = node
                && matched.contains(&address(argument))
                && let Some(expr) = argument.expr.take()
            {
                argument.expr = Some(class_const_fetch(arena, expr));
            }
            true
        });
        true
    }
}

/// The `expect()` call of `expect(...)` or `expect(...)->not`.
fn expect_call<'t, 'a>(mut expr: &'t Node<'a>) -> Option<&'t ExprFunctionCall<'a>> {
    if let Node::ExprPropertyFetch(fetch) = expr
        && identifier_name(fetch.prop.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("not"))
    {
        expr = fetch.var.as_ref()?;
    }
    if !is_function_call(expr, &["expect"]) {
        return None;
    }
    match expr {
        Node::ExprFunctionCall(call) => Some(call),
        _ => None,
    }
}

/// Builds `<expr>::class`, wrapping a `new` in parentheses.
fn class_const_fetch<'a>(arena: &'a Arena, mut expr: Node<'a>) -> Node<'a> {
    if matches!(expr, Node::ExprNew(_)) {
        expr = ExprBrackets {
            open_parenthesis_tkn: Some(tokens::char_token(arena, b'(')),
            expr: Some(expr),
            close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
            ..Default::default()
        }
        .node(arena);
    }
    ExprClassConstFetch {
        class: Some(expr),
        double_colon_tkn: Some(tokens::token(arena, TokenId::T_PAAMAYIM_NEKUDOTAYIM, "::")),
        r#const: Some(identifier(arena, TokenId::T_CLASS, "class")),
        ..Default::default()
    }
    .node(arena)
}

#[cfg(test)]
mod tests {
    use super::PestExpectObjectToHaveMethodToClass;
    use rustor_base::testing::assert_rule;

    #[test]
    fn passes_the_class_of_an_assigned_object() {
        assert_rule(
            &PestExpectObjectToHaveMethodToClass::new(),
            "<?php
test('has methods', function () {
    $object = new \\stdClass();
    expect($object)->not->toHaveMethod('method');
    expect(new \\DateTime())->toHaveMethods(['format']);
});",
            "<?php
test('has methods', function () {
    $object = new \\stdClass();
    expect($object::class)->not->toHaveMethod('method');
    expect((new \\DateTime())::class)->toHaveMethods(['format']);
});",
        );
    }

    #[test]
    fn leaves_a_string_or_unknown_value_untouched() {
        assert_rule(
            &PestExpectObjectToHaveMethodToClass::new(),
            "<?php
test('has methods', function (string $className, $unknown) {
    expect($className)->toHaveMethod('method');
    expect($unknown)->toHaveMethod('method');
});",
            "<?php
test('has methods', function (string $className, $unknown) {
    expect($className)->toHaveMethod('method');
    expect($unknown)->toHaveMethod('method');
});",
        );
    }
}
