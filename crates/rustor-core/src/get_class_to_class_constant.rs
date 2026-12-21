//! Rewrites `get_class($object)` into `$object::class`. It requires PHP 8.0+.
//! An argument-less `get_class()` written straight in a method body becomes
//! `self::class`; inside a closure or outside a class it is left alone.

use std::collections::HashSet;

use php_parser::ast::{ExprClassConstFetch, ExprFunctionCall, IntoNode, Node};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classscope::{self, carries_comment};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nodeutil::identifier;
use rustor_base::rule::internal::nodewalk::{self, leading_token};
use rustor_base::rule::internal::tokens;

/// Replaces `get_class($object)` with `$object::class`.
#[derive(Default)]
pub struct GetClassToClassConstant {
    pub php_version: Option<Version>,
}

impl GetClassToClassConstant {
    pub fn new(php_version: Option<Version>) -> Self {
        GetClassToClassConstant { php_version }
    }
}

impl Rule for GetClassToClassConstant {
    fn name(&self) -> &'static str {
        "get-class-to-class-constant"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["get_class"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 0)))
        {
            return false;
        }
        let arena = context.arena;
        let method_level_calls = argumentless_calls_in_methods(root);
        let mut changed = false;
        nodewalk::replace(root, &mut |node| {
            if let Some(call) = funccall::named(node, "get_class", 0)
                && method_level_calls.contains(&address(call))
            {
                changed = true;
                return Some(classscope::class_const_fetch(arena, "self", node));
            }
            if !is_collapsible(node) {
                return None;
            }
            changed = true;
            let Node::ExprFunctionCall(call) = node else {
                return None;
            };
            let mut class = funccall::take_argument_expressions(call).into_iter().next()?;
            // The call's leading trivia hangs on the dropped name token, so it
            // moves onto the argument now printed first.
            funccall::adopt_leading_trivia(arena, &mut class, node);
            if !stands_before_double_colon(&class) {
                class = nodewalk::bracketed(arena, class);
            }
            Some(
                ExprClassConstFetch {
                    class: Some(class),
                    double_colon_tkn: Some(tokens::token(arena, TokenId::T_PAAMAYIM_NEKUDOTAYIM, "::")),
                    r#const: Some(identifier(arena, TokenId::T_CLASS, "class")),
                    ..Default::default()
                }
                .node(arena),
            )
        });
        changed
    }
}

fn address(call: &ExprFunctionCall<'_>) -> usize {
    call as *const ExprFunctionCall<'_> as usize
}

/// The `get_class()` calls without arguments written straight in a method
/// body, not in a closure, arrow function, function or class declared inside
/// it.
fn argumentless_calls_in_methods(root: &Node<'_>) -> HashSet<usize> {
    let mut calls = HashSet::new();
    nodewalk::inspect(root, &mut |node| {
        let Node::StmtClassMethod(method) = node else {
            return true;
        };
        if let Some(body) = &method.stmt {
            nodewalk::inspect(body, &mut |inner| {
                if matches!(
                    inner,
                    Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_)
                ) {
                    return false;
                }
                if let Some(call) = funccall::named(inner, "get_class", 0) {
                    calls.insert(address(call));
                }
                true
            });
        }
        false
    });
    calls
}

/// Whether a node is a `get_class()` call collapsing to a `::class` fetch.
fn is_collapsible(node: &Node<'_>) -> bool {
    let Some(call) = funccall::named(node, "get_class", 1) else {
        return false;
    };
    if carries_comment(call.open_parenthesis_tkn) || carries_comment(call.close_parenthesis_tkn) {
        return false;
    }
    let Some(Node::Argument(argument)) = call.args.as_deref().and_then(|args| args.first()) else {
        return false;
    };
    let Some(expr) = &argument.expr else {
        return false;
    };
    // A comment written between the parentheses hangs on the argument itself,
    // where the trivia move would overwrite it.
    // `$items[]` cannot be read
    let appends = matches!(expr, Node::ExprArrayDimFetch(fetch) if fetch.dim.is_none());
    !appends && !carries_comment(leading_token(expr))
}

/// Whether an expression may be written to the left of `::` as it stands,
/// without brackets.
fn stands_before_double_colon(expr: &Node<'_>) -> bool {
    matches!(
        expr,
        Node::ExprVariable(_)
            | Node::ExprStaticPropertyFetch(_)
            | Node::ExprPropertyFetch(_)
            | Node::ExprNullsafePropertyFetch(_)
            | Node::ExprArrayDimFetch(_)
            | Node::ExprFunctionCall(_)
            | Node::ExprMethodCall(_)
            | Node::ExprNullsafeMethodCall(_)
            | Node::ExprStaticCall(_)
            | Node::ExprClassConstFetch(_)
            | Node::ExprBrackets(_)
    )
}

#[cfg(test)]
mod tests {
    use super::GetClassToClassConstant;
    use php_parser::version::Version;
    use rustor_base::testing::{apply_and_print, assert_rule, with_root};

    fn check(source: &str, expected: &str) {
        assert_rule(&GetClassToClassConstant::default(), source, expected);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php $name = get_class($object);";
        assert_rule(&GetClassToClassConstant::new(Some(Version::new(7, 4))), source, source);
    }

    #[test]
    fn rewrite_parses() {
        let sources = [
            r"<?php $name = get_class($object);",
            r"<?php $name = get_class($this->handler);",
            r"<?php $name = get_class(self::$instance);",
            r"<?php $name = get_class($handlers[0]);",
            r"<?php $name = get_class($this->handlers['first']);",
        ];
        for source in sources {
            let rewritten = apply_and_print(&GetClassToClassConstant::default(), source);
            with_root(&rewritten, |_, _| ());
        }
    }

    #[test]
    fn rewrites_a_variable_argument() {
        check(r"<?php $name = get_class($object);", r"<?php $name = $object::class;");
    }

    #[test]
    fn rewrites_this() {
        check(r"<?php $name = get_class($this);", r"<?php $name = $this::class;");
    }

    #[test]
    fn rewrites_a_property_fetch() {
        check(
            r"<?php $name = get_class($this->handler);",
            r"<?php $name = $this->handler::class;",
        );
    }

    #[test]
    fn rewrites_a_static_property_fetch() {
        check(
            r"<?php $name = get_class(self::$instance);",
            r"<?php $name = self::$instance::class;",
        );
    }

    #[test]
    fn rewrites_a_subscript() {
        check(
            r"<?php $name = get_class($handlers[0]);",
            r"<?php $name = $handlers[0]::class;",
        );
    }

    #[test]
    fn rewrites_a_root_qualified_call() {
        check(r"<?php $name = \get_class($object);", r"<?php $name = $object::class;");
    }

    #[test]
    fn rewrites_a_call_written_in_mixed_case() {
        check(r"<?php $name = GET_CLASS($object);", r"<?php $name = $object::class;");
    }

    #[test]
    fn keeps_the_surrounding_expression() {
        check(
            r"<?php $message = 'seen ' . get_class($object) . '!';",
            r"<?php $message = 'seen ' . $object::class . '!';",
        );
    }

    #[test]
    fn rewrites_both_operands_of_a_comparison() {
        check(
            r"<?php $same = get_class($first) === get_class($second);",
            r"<?php $same = $first::class === $second::class;",
        );
    }

    #[test]
    fn keeps_the_indentation_of_the_statement() {
        check(
            "<?php\nif ($ok) {\n    $name = get_class($object);\n}",
            "<?php\nif ($ok) {\n    $name = $object::class;\n}",
        );
    }

    #[test]
    fn leaves_an_argument_less_call_untouched() {
        let source = r"<?php $name = get_class();";
        check(source, source);
    }

    #[test]
    fn rewrites_an_argument_less_call_in_a_method_to_self_class() {
        check(
            "<?php class Foo { public function run() { return get_class(); } }",
            "<?php class Foo { public function run() { return self::class; } }",
        );
    }

    #[test]
    fn rewrites_an_argument_less_call_in_a_trait_method() {
        check(
            "<?php trait Foo { public function run() { return \\get_class(); } }",
            "<?php trait Foo { public function run() { return self::class; } }",
        );
    }

    #[test]
    fn leaves_an_argument_less_call_in_a_closure_untouched() {
        let source = "<?php class Foo { public function run() { return function () { return get_class(); }; } }";
        check(source, source);
    }

    #[test]
    fn leaves_an_argument_less_call_in_an_arrow_function_untouched() {
        let source = "<?php class Foo { public function run() { return fn () => get_class(); } }";
        check(source, source);
    }

    #[test]
    fn leaves_an_argument_less_call_in_a_function_untouched() {
        let source = "<?php function run() { return get_class(); }";
        check(source, source);
    }

    #[test]
    fn leaves_an_argument_less_call_beside_a_body_less_method_untouched() {
        let source = "<?php interface Foo { public function run(); } $name = get_class();";
        check(source, source);
    }

    #[test]
    fn rewrites_a_call_argument() {
        check(
            r"<?php $name = get_class($this->getHandler()) . get_class(unserialize($job));",
            r"<?php $name = $this->getHandler()::class . unserialize($job)::class;",
        );
    }

    #[test]
    fn brackets_a_new_expression_argument() {
        check(
            r"<?php $name = get_class(new Handler());",
            r"<?php $name = (new Handler())::class;",
        );
    }

    #[test]
    fn rewrites_a_nullsafe_property_fetch() {
        check(
            r"<?php $name = get_class($this?->handler);",
            r"<?php $name = $this?->handler::class;",
        );
    }

    #[test]
    fn leaves_an_append_subscript_untouched() {
        let source = r"<?php $name = get_class($handlers[]);";
        check(source, source);
    }

    #[test]
    fn leaves_get_parent_class_untouched() {
        let source = r"<?php $name = get_parent_class($object);";
        check(source, source);
    }

    #[test]
    fn leaves_a_namespaced_call_untouched() {
        let source = r"<?php $name = Some\get_class($object);";
        check(source, source);
    }

    #[test]
    fn leaves_a_named_argument_call_untouched() {
        let source = r"<?php $name = get_class(object: $object);";
        check(source, source);
    }

    #[test]
    fn leaves_a_spread_argument_call_untouched() {
        let source = r"<?php $name = get_class(...$args);";
        check(source, source);
    }

    #[test]
    fn leaves_a_call_carrying_a_comment_untouched() {
        let source = r"<?php $name = get_class(/* the handler */ $object);";
        check(source, source);
    }

    #[test]
    fn leaves_a_call_commented_before_its_closing_parenthesis_untouched() {
        let source = r"<?php $name = get_class($object /* the handler */);";
        check(source, source);
    }
}
