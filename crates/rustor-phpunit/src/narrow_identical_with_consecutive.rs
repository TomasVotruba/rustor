//! Narrows a mock's `->withConsecutive([1], [1], [1])` whose every call
//! expects the same arguments to `->with(1)`, and
//! `->willReturnOnConsecutiveCalls($a, $a)` returning the same value each time
//! to `->willReturn($a)`.
//!
//! Each withConsecutive() argument lists the arguments of one call, so the
//! array is unpacked into with(), and one given as another expression is
//! spread. A `new` in the values stays, as each call would get a fresh instance.

use std::sync::Arc;

use php_parser::ast::{Argument, ExprMethodCall, IntoNode, Node};
use php_parser::token::TokenId;
use php_parser::visitor::printer::{Printer, PrinterState};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg;
use rustor_base::rule::internal::classscope::{self, Kind};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect, leading_token, set_leading_trivia};
use rustor_base::rule::internal::phpunit::{
    TestClasses, array_items, array_items_mut, join_call_to_chain, rename_call, reprint_arguments,
};
use rustor_base::rule::internal::tokens;

/// Narrows identical consecutive expectations to a single one.
#[derive(Default)]
pub struct NarrowIdenticalWithConsecutive {
    class_registry: Option<Arc<Registry>>,
}

impl NarrowIdenticalWithConsecutive {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for NarrowIdenticalWithConsecutive {
    fn name(&self) -> &'static str {
        "narrow-identical-with-consecutive"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["consecutive"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let mut changed = false;
        classscope::walk_mut(root, &|class| test_classes.is_test_case(class), &mut |node, scope| {
            if scope.kind != Kind::Class || scope.class != Some(true) {
                return true;
            }
            let Node::ExprMethodCall(call) = node else {
                return true;
            };
            let with_consecutive = match identifier_name(call.method.as_ref()) {
                Some("withConsecutive") => true,
                Some("willReturnOnConsecutiveCalls") => false,
                _ => return true,
            };
            if !is_narrowable(call, with_consecutive) {
                return true;
            }
            changed = true;
            // a single value stays as it is, comments and line breaks included, as in Rector
            if !with_consecutive && call.args.as_ref().is_some_and(|arguments| arguments.len() == 1) {
                rename_call(arena, node, "willReturn");
                return true;
            }
            let Some(mut arguments) = call.args.take() else {
                return true;
            };
            let first = arguments.remove(0);
            let leading = leading_token(&first).and_then(|token| token.free_floating);
            let mut new_arguments = Vec::new();
            if with_consecutive {
                let Node::Argument(argument) = first else {
                    return true;
                };
                let spread = || Some(tokens::token(arena, TokenId::T_ELLIPSIS, "..."));
                match argument.expr.take() {
                    Some(Node::ExprArray(array)) => {
                        for item in array_items_mut(array) {
                            if let Node::ExprArrayItem(item) = item
                                && let Some(value) = item.val.take()
                            {
                                new_arguments.push(
                                    Argument {
                                        variadic_tkn: item.ellipsis_tkn.and_then(|_| spread()),
                                        expr: Some(value),
                                        ..Default::default()
                                    }
                                    .node(arena),
                                );
                            }
                        }
                    }
                    Some(mut value) => {
                        set_leading_trivia(arena, &mut value, None);
                        new_arguments.push(
                            Argument {
                                variadic_tkn: spread(),
                                expr: Some(value),
                                ..Default::default()
                            }
                            .node(arena),
                        );
                    }
                    None => return true,
                }
            } else {
                new_arguments.push(first);
            }
            // one argument for one takes its place; another count makes Rector reprint the call, joined to the one before
            if arguments.is_empty() && new_arguments.len() == 1 {
                set_leading_trivia(arena, &mut new_arguments[0], leading);
                arguments.push(new_arguments.remove(0));
                call.args = Some(arguments);
                rename_call(arena, node, "with");
                return true;
            }
            let mut new_arguments = php_parser::ast::Vec::from_iter_in(new_arguments, arena);
            call.separator_tkns = Some(reprint_arguments(
                arena,
                &mut new_arguments,
                &mut call.close_parenthesis_tkn,
            ));
            call.args = Some(new_arguments);
            // Rector drops a comment after the last argument; kept, a line comment would swallow the closing parenthesis
            if let Some(close) = call.close_parenthesis_tkn {
                call.close_parenthesis_tkn = Some(tokens::with_trivia(arena, close, None));
            }
            rename_call(arena, node, if with_consecutive { "with" } else { "willReturn" });
            join_call_to_chain(arena, node);
            true
        });
        changed
    }
}

/// Whether every positional argument is written alike, holds no `new` and,
/// for withConsecutive(), is a plain list.
fn is_narrowable(call: &ExprMethodCall<'_>, with_consecutive: bool) -> bool {
    let Some(arguments) = callarg::positional_arguments(call.args.as_deref().unwrap_or_default()) else {
        return false;
    };
    let Some(first) = arguments.first() else {
        return false;
    };
    if arguments.iter().any(|argument| has_new(argument.expr.as_ref())) {
        return false;
    }
    let first_printed = printed(first.expr.as_ref());
    if arguments[1..]
        .iter()
        .any(|argument| printed(argument.expr.as_ref()) != first_printed)
    {
        return false;
    }
    !with_consecutive || first.expr.as_ref().is_some_and(is_argument_list)
}

/// A `[1, ...$values]` list unpackable into arguments, or another expression to spread.
fn is_argument_list(expr: &Node<'_>) -> bool {
    let Node::ExprArray(array) = expr else {
        return true;
    };
    let items = array_items(array);
    !items.is_empty()
        && items.iter().all(|item| {
            matches!(item, Node::ExprArrayItem(item)
                if item.key.is_none() && item.ampersand_tkn.is_none() && item.val.is_some())
        })
}

fn has_new(expr: Option<&Node<'_>>) -> bool {
    let mut found = false;
    if let Some(expr) = expr {
        inspect(expr, &mut |node| {
            found |= matches!(node, Node::ExprNew(_));
            !found
        });
    }
    found
}

fn printed(expr: Option<&Node<'_>>) -> String {
    let Some(expr) = expr else {
        return String::new();
    };
    let mut printer = Printer::new(Vec::new()).with_state(PrinterState::Php);
    if printer.print(expr).is_err() {
        return String::new();
    }
    String::from_utf8_lossy(&printer.into_inner()).trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::NarrowIdenticalWithConsecutive;
    use rustor_base::testing::assert_rule;

    const TEMPLATE: &str = "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test()\n    {\n        BODY\n    }\n}\n";

    fn check(template: &str, body: &str, expected: &str) {
        assert_rule(
            &NarrowIdenticalWithConsecutive::default(),
            &template.replacen("BODY", body, 1),
            &template.replacen("BODY", expected, 1),
        );
    }

    #[test]
    fn narrows_repeated_with_consecutive_arguments_to_with() {
        check(
            TEMPLATE,
            "$mock->expects($this->exactly(3))\n            ->method('prepare')\n            ->withConsecutive(\n                [1, 'a'],\n                [1, 'a'],\n                [1, 'a'],\n            );",
            "$mock->expects($this->exactly(3))\n            ->method('prepare')->with(1, 'a');",
        );
    }

    #[test]
    fn puts_a_single_argument_in_the_place_of_the_single_list() {
        check(
            TEMPLATE,
            "$mock->method('prepare')\n            ->withConsecutive(\n                [1],\n            );",
            "$mock->method('prepare')\n            ->with(\n                1,\n            );",
        );
    }

    #[test]
    fn spreads_repeated_arguments_given_as_one_expression() {
        check(
            TEMPLATE,
            "$mock->method('prepare')->withConsecutive($arguments, $arguments);\n        $mock->method('run')->withConsecutive([1, ...$rest], [1, ...$rest]);",
            "$mock->method('prepare')->with(...$arguments);\n        $mock->method('run')->with(1, ...$rest);",
        );
    }

    #[test]
    fn narrows_repeated_will_return_on_consecutive_calls_values_to_will_return() {
        check(
            TEMPLATE,
            "$mock->method('prepare')\n            ->willReturnOnConsecutiveCalls([4, 5], [4, 5]);",
            "$mock->method('prepare')->willReturn([4, 5]);",
        );
    }

    #[test]
    fn renames_a_single_value_in_place_keeping_its_comment() {
        check(
            TEMPLATE,
            "$mock->method('prepare')\n            ->willReturnOnConsecutiveCalls(\n                ['value' => '']  // no key yet\n            );",
            "$mock->method('prepare')\n            ->willReturn(\n                ['value' => '']  // no key yet\n            );",
        );
    }

    #[test]
    fn drops_a_comment_after_the_last_repeated_value() {
        check(
            TEMPLATE,
            "$mock->method('prepare')\n            ->willReturnOnConsecutiveCalls(\n                [4, 5],\n                [4, 5]  // same again\n            );",
            "$mock->method('prepare')->willReturn([4, 5]);",
        );
    }

    #[test]
    fn keeps() {
        for body in [
            "$mock->method('prepare')->withConsecutive([1], [1], [2]);",
            r"$mock->method('prepare')->withConsecutive([new \stdClass()], [new \stdClass()]);",
            "$mock->method('prepare')->withConsecutive(...$items);",
        ] {
            check(TEMPLATE, body, body);
        }
    }

    #[test]
    fn skips_non_test_class() {
        let template = TEMPLATE.replacen(" extends \\PHPUnit\\Framework\\TestCase", "", 1);
        let body = "$mock->expects($this->exactly(3))\n            ->method('prepare')\n            ->withConsecutive(\n                [1, 'a'],\n                [1, 'a'],\n                [1, 'a'],\n            );";
        check(&template, body, body);
    }
}
