//! Passes the base 32 format to Ulid::isValid(), which Symfony 8.1 no longer defaults.

use php_parser::ast::{Argument, IntoNode, Node};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::positional_arguments;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::snippet::parse_expression;
use rustor_base::rule::internal::symfony::{append_to_list, is_identifier, is_name};

const ULID_CLASS: &str = "Symfony\\Component\\Uid\\Ulid";

/// Turns `Ulid::isValid($id)` into `Ulid::isValid($id, \Symfony\Component\Uid\Ulid::FORMAT_BASE_32)`.
pub struct AddFormatArgumentToUlidIsValid;

impl Rule for AddFormatArgumentToUlidIsValid {
    fn name(&self) -> &'static str {
        "add-format-argument-to-ulid-is-valid"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::ExprStaticCall(call) = node else {
                return true;
            };
            let class = call.class.as_ref().and_then(resolved_name).unwrap_or_default();
            if !is_name(class, ULID_CLASS) || !is_identifier(call.call.as_ref(), "isValid") {
                return true;
            }
            let arguments = call.args.as_deref().unwrap_or_default();
            if arguments.len() != 1 || positional_arguments(arguments).is_none() {
                return true;
            }
            let Some(format) = parse_expression(arena, &format!("\\{ULID_CLASS}::FORMAT_BASE_32")) else {
                return true;
            };
            let argument = Argument {
                expr: Some(format),
                ..Default::default()
            }
            .node(arena);
            append_to_list(arena, &mut call.args, &mut call.separator_tkns, argument);
            changed = true;
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::AddFormatArgumentToUlidIsValid;
    use rustor_base::testing::assert_rule;

    #[test]
    fn passes_the_base_32_format_to_ulid_is_valid() {
        assert_rule(
            &AddFormatArgumentToUlidIsValid,
            "<?php
use Symfony\\Component\\Uid\\Ulid;
final class Foo
{
    public function bar(string $id): bool
    {
        return Ulid::isValid($id);
    }
}",
            "<?php
use Symfony\\Component\\Uid\\Ulid;
final class Foo
{
    public function bar(string $id): bool
    {
        return Ulid::isValid($id, \\Symfony\\Component\\Uid\\Ulid::FORMAT_BASE_32);
    }
}",
        );
    }

    #[test]
    fn leaves_a_call_passing_the_format_untouched() {
        let source = "<?php
use Symfony\\Component\\Uid\\Ulid;
Ulid::isValid($id, Ulid::FORMAT_RFC_4122);";
        assert_rule(&AddFormatArgumentToUlidIsValid, source, source);
    }

    #[test]
    fn leaves_is_valid_of_another_class_untouched() {
        let source = "<?php
use Symfony\\Component\\Uid\\Uuid;
Uuid::isValid($id);";
        assert_rule(&AddFormatArgumentToUlidIsValid, source, source);
    }

    #[test]
    fn leaves_a_spread_argument_untouched() {
        let source = "<?php
use Symfony\\Component\\Uid\\Ulid;
Ulid::isValid(...$arguments);";
        assert_rule(&AddFormatArgumentToUlidIsValid, source, source);
    }
}
