//! Wraps a `new` expression accessed without parentheses, which PHP 8.4 allows, in parentheses.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::precedence::wrap;

/// Replaces `new Request()->withMethod('GET')` with `(new Request())->withMethod('GET')`, and likewise for a
/// property fetch, static access, array access or invocation.
#[derive(Default)]
pub struct DowngradeNewMethodCallWithoutParentheses;

impl Rule for DowngradeNewMethodCallWithoutParentheses {
    fn name(&self) -> &'static str {
        "downgrade-new-method-call-without-parentheses"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["new"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Some(slot) = dereferenced_field(node)
                && matches!(slot, Some(Node::ExprNew(_)))
                && let Some(new_expr) = slot.take()
            {
                *slot = Some(wrap(context.arena, new_expr));
                changed = true;
            }
            true
        });
        changed
    }
}

/// The slot of the expression a node accesses or invokes.
fn dereferenced_field<'t, 'a>(node: &'t mut Node<'a>) -> Option<&'t mut Option<Node<'a>>> {
    Some(match node {
        Node::ExprMethodCall(typed) => &mut typed.var,
        Node::ExprNullsafeMethodCall(typed) => &mut typed.var,
        Node::ExprPropertyFetch(typed) => &mut typed.var,
        Node::ExprNullsafePropertyFetch(typed) => &mut typed.var,
        Node::ExprArrayDimFetch(typed) => &mut typed.var,
        Node::ExprStaticCall(typed) => &mut typed.class,
        Node::ExprStaticPropertyFetch(typed) => &mut typed.class,
        Node::ExprClassConstFetch(typed) => &mut typed.class,
        Node::ExprFunctionCall(typed) => &mut typed.function,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeNewMethodCallWithoutParentheses;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(
            &DowngradeNewMethodCallWithoutParentheses,
            Version::new(8, 5),
            source,
            expected,
        );
    }

    #[test]
    fn wraps_a_method_call_chain() {
        check(
            "<?php\nnew Request()->withMethod('GET')->withUri('/hello-world');",
            "<?php\n(new Request())->withMethod('GET')->withUri('/hello-world');",
        );
    }

    #[test]
    fn wraps_nested_news() {
        check(
            "<?php\n$value = new Outer(new Inner()->value)->run();",
            "<?php\n$value = (new Outer((new Inner())->value))->run();",
        );
    }

    #[test]
    fn wraps_array_access_invocation_and_nullsafe_access() {
        check(
            "<?php\n$value = new \\ArrayObject([])['a']['b'];\n$result = new Invokable(1)(2, 3);\n$uri = new Request()?->uri;",
            "<?php\n$value = (new \\ArrayObject([]))['a']['b'];\n$result = (new Invokable(1))(2, 3);\n$uri = (new Request())?->uri;",
        );
    }

    #[test]
    fn wraps_static_access() {
        check(
            "<?php\nnew Request()::create();\n$constant = new Request()::METHOD_GET;\n$property = new Request()::$defaultMethod;\n$className = new Request()::class;",
            "<?php\n(new Request())::create();\n$constant = (new Request())::METHOD_GET;\n$property = (new Request())::$defaultMethod;\n$className = (new Request())::class;",
        );
    }

    #[test]
    fn skips_a_new_already_in_parentheses() {
        let source = "<?php\n(new Request())->withMethod('GET');\n$items = $this->items['key'];";
        check(source, source);
    }
}
