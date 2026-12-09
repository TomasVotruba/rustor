//! Drops the parentheses wrapped around a dereferenced `new` expression,
//! `(new Foo())->bar()` becoming `new Foo()->bar()` as PHP 8.4 allows, for
//! every kind of dereference and through any number of nested parentheses.
//! As in Rector, only the parenthesis characters go, so the whitespace and
//! comments around them stay.

use php_parser::ast::{Arena, ExprNew, Node};
use php_parser::token::Token;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::tokens;

/// Unwraps `(new Foo())->bar()` into `new Foo()->bar()`.
#[derive(Default)]
pub struct NewMethodCallWithoutParentheses {
    pub php_version: Option<Version>,
}

impl NewMethodCallWithoutParentheses {
    pub fn new(php_version: Option<Version>) -> Self {
        NewMethodCallWithoutParentheses { php_version }
    }
}

impl Rule for NewMethodCallWithoutParentheses {
    fn name(&self) -> &'static str {
        "new-method-call-without-parentheses"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 4)))
        {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            changed |= match node {
                Node::ExprMethodCall(n) => unwrap(arena, &mut n.var, &mut n.object_operator_tkn),
                Node::ExprNullsafeMethodCall(n) => unwrap(arena, &mut n.var, &mut n.object_operator_tkn),
                Node::ExprPropertyFetch(n) => unwrap(arena, &mut n.var, &mut n.object_operator_tkn),
                Node::ExprNullsafePropertyFetch(n) => unwrap(arena, &mut n.var, &mut n.object_operator_tkn),
                Node::ExprArrayDimFetch(n) => unwrap(arena, &mut n.var, &mut n.open_bracket_tkn),
                Node::ExprFunctionCall(n) => unwrap(arena, &mut n.function, &mut n.open_parenthesis_tkn),
                Node::ExprStaticCall(n) => unwrap(arena, &mut n.class, &mut n.double_colon_tkn),
                Node::ExprClassConstFetch(n) => unwrap(arena, &mut n.class, &mut n.double_colon_tkn),
                Node::ExprStaticPropertyFetch(n) => unwrap(arena, &mut n.class, &mut n.double_colon_tkn),
                _ => false,
            };
            true
        });
        changed
    }
}

/// Replaces the bracketed `new` a dereference is made on with the bare
/// `new`, when the bare form parses the same way. The trivia before each
/// opening parenthesis moves onto the `new` keyword, and the trivia before
/// each closing one onto the dereference token that follows.
fn unwrap<'a>(arena: &'a Arena, target: &mut Option<Node<'a>>, following: &mut Option<&'a Token<'a>>) -> bool {
    let Some(Node::ExprBrackets(_)) = target else {
        return false;
    };
    let Some(following_token) = *following else {
        return false;
    };
    let mut open_tokens = std::vec::Vec::new();
    let mut close_tokens = std::vec::Vec::new();
    let mut inner = target.as_ref();
    while let Some(Node::ExprBrackets(nested)) = inner {
        let (Some(open), Some(close)) = (nested.open_parenthesis_tkn, nested.close_parenthesis_tkn) else {
            return false;
        };
        open_tokens.push(open);
        // the innermost closing parenthesis comes first in the source
        close_tokens.insert(0, close);
        inner = nested.expr.as_ref();
    }
    let Some(Node::ExprNew(new_expression)) = inner else {
        return false;
    };
    if !stands_unwrapped(new_expression) {
        return false;
    }

    let mut bare = target.take();
    while let Some(Node::ExprBrackets(nested)) = &mut bare {
        bare = nested.expr.take();
    }
    let Some(Node::ExprNew(new_expression)) = &mut bare else {
        return true;
    };
    if let Some(new_token) = new_expression.new_tkn {
        let leading = joined_trivia(&open_tokens, new_token);
        new_expression.new_tkn = Some(tokens::with_trivia(arena, new_token, leading_slice(arena, leading)));
    }
    let trailing = joined_trivia(&close_tokens, following_token);
    *following = Some(tokens::with_trivia(
        arena,
        following_token,
        leading_slice(arena, trailing),
    ));
    *target = bare;
    true
}

/// The trivia of the tokens followed by the trivia of last.
fn joined_trivia<'a>(tokens: &[&'a Token<'a>], last: &'a Token<'a>) -> std::vec::Vec<Token<'a>> {
    tokens
        .iter()
        .chain(std::iter::once(&last))
        .flat_map(|token| token.free_floating.unwrap_or_default().iter().copied())
        .collect()
}

fn leading_slice<'a>(arena: &'a Arena, trivia: std::vec::Vec<Token<'a>>) -> tokens::Trivia<'a> {
    if trivia.is_empty() {
        return None;
    }
    Some(arena.alloc_slice_copy(&trivia))
}

/// Whether a `new` expression keeps its meaning without the surrounding
/// parentheses: it needs its own argument list and a class written as a
/// plain name or variable.
fn stands_unwrapped(new_expression: &ExprNew<'_>) -> bool {
    if new_expression.open_parenthesis_tkn.is_none() || new_expression.new_tkn.is_none() {
        return false;
    }
    match &new_expression.class {
        Some(Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_) | Node::Identifier(_)) => true,
        Some(Node::ExprVariable(variable)) => matches!(variable.name, Some(Node::Identifier(_))),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use php_parser::ast::Arena;
    use php_parser::visitor::printer::Printer;
    use php_parser::{Config, parse};

    use super::*;

    /// Parses the source as PHP 8.4, applies the rule and prints the tree.
    fn apply_and_print(rule: &NewMethodCallWithoutParentheses, source: &str, version: Version) -> String {
        let arena = Arena::new();
        let result = parse(&arena, source.as_bytes(), Config { version: Some(version) }).expect("supported version");
        assert!(result.errors.is_empty(), "parse errors: {:?}", result.errors);
        let mut root = result.root.expect("root node");
        let context = FileContext::new(&arena, &mut root);
        let print = |root: &Node<'_>| {
            let mut printer = Printer::new(Vec::new());
            printer.print(root).expect("print");
            String::from_utf8(printer.into_inner()).expect("utf-8")
        };
        let before = print(&root);
        let changed = rule.apply(&mut root, &context);
        let after = print(&root);
        assert!(changed || before == after, "changed the tree but returned false");
        after
    }

    fn assert_rule(source: &str, expected: &str) {
        let actual = apply_and_print(&NewMethodCallWithoutParentheses::default(), source, Version::new(8, 4));
        assert_eq!(actual, expected, "\nexpected:\n{expected}\n\ngot:\n{actual}");
    }

    #[test]
    fn unwraps_a_method_call_chain() {
        assert_rule(
            "<?php (new Request())->withMethod('GET')->withUri('/hello-world');",
            "<?php new Request()->withMethod('GET')->withUri('/hello-world');",
        );
    }

    #[test]
    fn unwraps_a_new_with_arguments() {
        assert_rule(
            "<?php $value = (new Money(100, 'EUR'))->format();",
            "<?php $value = new Money(100, 'EUR')->format();",
        );
    }

    #[test]
    fn unwraps_a_fully_qualified_class() {
        assert_rule(
            "<?php $value = (new \\App\\Money())->format();",
            "<?php $value = new \\App\\Money()->format();",
        );
    }

    #[test]
    fn unwraps_new_static() {
        assert_rule(
            "<?php return (new static())->build();",
            "<?php return new static()->build();",
        );
    }

    #[test]
    fn unwraps_a_variable_class() {
        assert_rule(
            "<?php return (new $class())->build();",
            "<?php return new $class()->build();",
        );
    }

    #[test]
    fn keeps_the_indentation_of_the_statement() {
        assert_rule(
            "<?php\nif ($ok) {\n    (new Request())->send();\n}",
            "<?php\nif ($ok) {\n    new Request()->send();\n}",
        );
    }

    #[test]
    fn keeps_a_multi_line_chain() {
        assert_rule(
            "<?php\nreturn (new Builder())\n    ->select('id')\n    ->build();",
            "<?php\nreturn new Builder()\n    ->select('id')\n    ->build();",
        );
    }

    #[test]
    fn keeps_the_whitespace_inside_the_parentheses() {
        assert_rule(
            "<?php\n$message = (\n    new Regex('x')\n)->message;",
            "<?php\n$message = \n    new Regex('x')\n->message;",
        );
    }

    #[test]
    fn leaves_a_new_without_argument_parentheses_untouched() {
        assert_rule("<?php (new Request)->send();", "<?php (new Request)->send();");
    }

    #[test]
    fn leaves_a_new_of_a_property_fetch_untouched() {
        assert_rule(
            "<?php return (new $this->class())->build();",
            "<?php return (new $this->class())->build();",
        );
    }

    #[test]
    fn leaves_an_anonymous_class_untouched() {
        assert_rule(
            "<?php return (new class() {})->build();",
            "<?php return (new class() {})->build();",
        );
    }

    #[test]
    fn unwraps_a_property_fetch() {
        assert_rule(
            "<?php return (new Request())->method;",
            "<?php return new Request()->method;",
        );
    }

    #[test]
    fn unwraps_a_nullsafe_method_call_and_property_fetch() {
        assert_rule(
            "<?php (new Request())?->send(); return (new Request())?->uri;",
            "<?php new Request()?->send(); return new Request()?->uri;",
        );
    }

    #[test]
    fn unwraps_an_array_access() {
        assert_rule(
            "<?php return (new ArrayObject([1]))[0];",
            "<?php return new ArrayObject([1])[0];",
        );
    }

    #[test]
    fn unwraps_an_invocation() {
        assert_rule(
            "<?php return (new Invokable(1))(2);",
            "<?php return new Invokable(1)(2);",
        );
    }

    #[test]
    fn unwraps_a_static_call_constant_and_property_fetch() {
        assert_rule(
            "<?php (new Request())::create(); (new Request())::GET; (new Request())::$method;",
            "<?php new Request()::create(); new Request()::GET; new Request()::$method;",
        );
    }

    #[test]
    fn unwraps_nested_parentheses() {
        assert_rule(
            "<?php return (((new Request())))->send();",
            "<?php return new Request()->send();",
        );
    }

    #[test]
    fn keeps_a_comment_between_nested_parentheses() {
        assert_rule(
            "<?php return ((new Request()) /* build */)->send();",
            "<?php return new Request() /* build */->send();",
        );
    }

    #[test]
    fn leaves_a_parenthesised_new_that_is_not_dereferenced_untouched() {
        assert_rule("<?php return (new Request());", "<?php return (new Request());");
    }

    #[test]
    fn leaves_an_already_unwrapped_call_untouched() {
        assert_rule("<?php new Request()->send();", "<?php new Request()->send();");
    }

    #[test]
    fn keeps_a_comment_after_the_opening_parenthesis() {
        assert_rule(
            "<?php (/* build */ new Request())->send();",
            "<?php /* build */ new Request()->send();",
        );
    }

    #[test]
    fn keeps_a_comment_before_the_closing_parenthesis() {
        assert_rule(
            "<?php (new Request() /* build */)->send();",
            "<?php new Request() /* build */->send();",
        );
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php (new Request())->send();";
        let rule = NewMethodCallWithoutParentheses::new(Some(Version::new(8, 3)));
        assert_eq!(apply_and_print(&rule, source, Version::new(8, 3)), source);
    }

    /// The unwrapped call still reads as a dereference of the new object.
    #[test]
    fn rewrite_parses() {
        let sources = [
            "<?php (new Request())->send();",
            "<?php (new static())->send();",
            "<?php (new $class(1, 2))->send()->then();",
            "<?php ((new Request()))?->uri;",
            "<?php (new ArrayObject([1]))[0];",
            "<?php (new Invokable())();",
            "<?php (new Request())::create(); (new Request())::GET; (new Request())::$method; (new Request())::class;",
        ];
        for source in sources {
            let rewritten = apply_and_print(&NewMethodCallWithoutParentheses::default(), source, Version::new(8, 4));
            let arena = Arena::new();
            let config = Config {
                version: Some(Version::new(8, 4)),
            };
            let result = parse(&arena, rewritten.as_bytes(), config).expect("supported version");
            assert!(result.errors.is_empty(), "rewritten source does not parse: {rewritten}");
        }
    }
}
