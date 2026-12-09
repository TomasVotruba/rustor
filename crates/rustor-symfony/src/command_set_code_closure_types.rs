//! Types the closure passed to a console Command's setCode(), which Symfony 7.3 expects to take InputInterface and
//! OutputInterface and return int.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Arena, ExprClosure, Node};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::positional_arguments;
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::methodreturn::{always_returns, collect_returns, contains_yield, type_identifier};
use rustor_base::rule::internal::nativetype::{self, Kind};
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, identifier_name, move_leading_trivia};
use rustor_base::rule::internal::nodewalk::{indentation, inspect_mut, set_leading_trivia};
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::snippet::parse_statements;
use rustor_base::rule::internal::symfony::{is_instance_of, is_name, set_leading, space};
use rustor_base::rule::internal::tokens;

const COMMAND_CLASS: &str = "Symfony\\Component\\Console\\Command\\Command";

/// The types of the closure parameters, by position.
const PARAMETER_TYPES: &[&str] = &[
    "Symfony\\Component\\Console\\Input\\InputInterface",
    "Symfony\\Component\\Console\\Output\\OutputInterface",
];

/// The Command constants holding an exit status.
const STATUS_CONSTANTS: &[&str] = &["SUCCESS", "FAILURE", "INVALID"];

/// Types the untyped parameters of a closure or arrow function passed to `$command->setCode()`, on a receiver proven
/// to be a Command, and declares `: int` when every value it returns is an int. A closure returning nothing gets
/// `return Command::SUCCESS;` to keep the status explicit. Unlike Rector, a closure that may also fall off its end
/// without a return is not declared int, as the implicit null would then fail the type.
#[derive(Default)]
pub struct CommandSetCodeClosureTypes {
    class_registry: Option<Arc<Registry>>,
}

impl CommandSetCodeClosureTypes {
    pub fn new() -> Self {
        Self::default()
    }

    /// Sees subclasses of Command among the scanned files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        CommandSetCodeClosureTypes {
            class_registry: Some(class_registry),
        }
    }
}

/// What happens to the return type of a typed function.
#[derive(Clone, Copy, PartialEq)]
enum Return {
    Keep,
    Int,
    AppendSuccess,
}

impl Rule for CommandSetCodeClosureTypes {
    fn name(&self) -> &'static str {
        "command-set-code-closure-types"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut plans: HashMap<usize, Return> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            let kinds = nativetype::Resolver::new(tree);
            let is_int = |expr: &Node<'_>| kinds.kind(expr) == Kind::Int || is_status_constant(expr);
            objecttype::walk(tree, &mut |node, scope| {
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                if !identifier_name(call.method.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("setCode")) {
                    return;
                }
                let Some(arguments) = positional_arguments(call.args.as_deref().unwrap_or_default()) else {
                    return;
                };
                let [argument] = arguments[..] else {
                    return;
                };
                let Some(function) = argument.expr.as_ref() else {
                    return;
                };
                let (parameters, plan) = match function {
                    Node::ExprClosure(closure) => (closure.params.as_deref(), closure_return(closure, &is_int)),
                    Node::ExprArrowFunction(arrow) => {
                        let int = arrow.return_type.is_none() && arrow.expr.as_ref().is_some_and(&is_int);
                        (arrow.params.as_deref(), if int { Return::Int } else { Return::Keep })
                    }
                    _ => return,
                };
                if parameters.unwrap_or_default().len() > PARAMETER_TYPES.len()
                    || !call
                        .var
                        .as_ref()
                        .is_some_and(|receiver| is_instance_of(&resolver, receiver, scope, &[COMMAND_CLASS]))
                {
                    return;
                }
                plans.insert(node_address(function), plan);
            });
        }
        if plans.is_empty() {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Some(plan) = plans.remove(&node_address(node)) else {
                return true;
            };
            match node {
                Node::ExprClosure(closure) => {
                    changed |= type_parameters(arena, closure.params.as_deref_mut().unwrap_or_default());
                    if plan == Return::Int || (plan == Return::AppendSuccess && append_success_return(arena, closure)) {
                        changed = true;
                        closure.return_type = Some(type_identifier(arena, "int"));
                    }
                }
                Node::ExprArrowFunction(arrow) => {
                    changed |= type_parameters(arena, arrow.params.as_deref_mut().unwrap_or_default());
                    if plan == Return::Int {
                        changed = true;
                        arrow.return_type = Some(type_identifier(arena, "int"));
                    }
                }
                _ => {}
            }
            true
        });
        changed
    }
}

/// Declares `: int` when every return of the closure gives an int and no path falls off its end, or, when it
/// returns nothing, adds `return Command::SUCCESS;` and declares it.
fn closure_return(closure: &ExprClosure<'_>, is_int: &dyn Fn(&Node<'_>) -> bool) -> Return {
    let statements = closure.stmts.as_deref().unwrap_or_default();
    if closure.return_type.is_some() || statements.iter().any(contains_yield) {
        return Return::Keep;
    }
    let returns: Vec<_> = statements.iter().flat_map(collect_returns).collect();
    if returns.is_empty() {
        return Return::AppendSuccess;
    }
    let all_int = returns
        .iter()
        .all(|return_node| return_node.expr.as_ref().is_some_and(is_int));
    if all_int && statements.last().is_some_and(always_returns) {
        Return::Int
    } else {
        Return::Keep
    }
}

/// Declares the input and output types on the parameters declaring none.
fn type_parameters<'a>(arena: &'a Arena, parameters: &mut [Node<'a>]) -> bool {
    let mut changed = false;
    for (position, parameter_node) in parameters.iter_mut().enumerate() {
        let mut type_name = fully_qualified_name(arena, PARAMETER_TYPES[position], None);
        let Node::Parameter(parameter) = &*parameter_node else {
            continue;
        };
        if parameter.r#type.is_some() || parameter.variadic_tkn.is_some() {
            continue;
        }
        changed = true;
        if parameter.attr_groups.as_ref().is_none_or(|groups| groups.is_empty())
            && parameter
                .modifiers
                .as_ref()
                .is_none_or(|modifiers| modifiers.is_empty())
        {
            move_leading_trivia(arena, parameter_node, &mut type_name);
        } else {
            set_leading(arena, &mut type_name, space(arena));
        }
        let Node::Parameter(parameter) = parameter_node else {
            continue;
        };
        parameter.r#type = Some(type_name);
        if let Some(ampersand) = parameter.ampersand_tkn {
            parameter.ampersand_tkn = Some(tokens::with_trivia(arena, ampersand, space(arena)));
        } else if let Some(variable) = parameter.var.as_mut() {
            set_leading_trivia(arena, variable, space(arena));
        }
    }
    changed
}

/// Adds `return \...\Command::SUCCESS;` after the last statement, indented like it; an empty body is indented one
/// level past its closing brace, which must then sit on its own line.
fn append_success_return<'a>(arena: &'a Arena, closure: &mut ExprClosure<'a>) -> bool {
    let mut indent = String::new();
    if let Some(last) = closure.stmts.as_deref().and_then(<[Node<'_>]>::last) {
        indent = indentation(last);
    } else if let Some(close) = closure.close_curly_bracket_tkn {
        let Some(closing) = trivia_indentation(close.free_floating) else {
            return false;
        };
        indent = closing + "    ";
    }
    if indent.is_empty() {
        return false;
    }
    let Some(statements) = parse_statements(arena, &format!("\n{indent}return \\{COMMAND_CLASS}::SUCCESS;")) else {
        return false;
    };
    closure
        .stmts
        .get_or_insert_with(|| php_parser::ast::Vec::new_in(arena))
        .extend(statements);
    true
}

/// The whitespace after the last line break of the trivia, none when it holds none or anything but whitespace.
fn trivia_indentation(trivia: tokens::Trivia<'_>) -> Option<String> {
    let mut bytes = Vec::new();
    for token in trivia.unwrap_or_default() {
        bytes.extend_from_slice(token.value.unwrap_or_default());
    }
    let newline = bytes.iter().rposition(|&byte| byte == b'\n')?;
    if !bytes.iter().all(u8::is_ascii_whitespace) {
        return None;
    }
    String::from_utf8(bytes[newline + 1..].to_vec()).ok()
}

/// Whether the expression is `Command::SUCCESS`, `Command::FAILURE` or `Command::INVALID`.
fn is_status_constant(expr: &Node<'_>) -> bool {
    let Node::ExprClassConstFetch(fetch) = expr else {
        return false;
    };
    fetch
        .class
        .as_ref()
        .and_then(resolved_name)
        .is_some_and(|resolved| is_name(resolved, COMMAND_CLASS))
        && identifier_name(fetch.r#const.as_ref()).is_some_and(|name| STATUS_CONSTANTS.contains(&name))
}

#[cfg(test)]
mod tests {
    use super::CommandSetCodeClosureTypes;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&CommandSetCodeClosureTypes::new(), source, expected);
    }

    #[test]
    fn types_the_parameters_and_returns_the_success_status() {
        check(
            "<?php
use Symfony\\Component\\Console\\Command\\Command;
function run(Command $command): void
{
    $command->setCode(function ($input, $output) {
        $output->writeln('hello');
    });
}",
            "<?php
use Symfony\\Component\\Console\\Command\\Command;
function run(Command $command): void
{
    $command->setCode(function (\\Symfony\\Component\\Console\\Input\\InputInterface $input, \\Symfony\\Component\\Console\\Output\\OutputInterface $output): int {
        $output->writeln('hello');
        return \\Symfony\\Component\\Console\\Command\\Command::SUCCESS;
    });
}",
        );
    }

    #[test]
    fn returns_the_success_status_from_an_empty_body() {
        check(
            "<?php
use Symfony\\Component\\Console\\Command\\Command;
function run(Command $command): void
{
    $command->setCode(function () {
    });
}",
            "<?php
use Symfony\\Component\\Console\\Command\\Command;
function run(Command $command): void
{
    $command->setCode(function (): int {
        return \\Symfony\\Component\\Console\\Command\\Command::SUCCESS;
    });
}",
        );
    }

    #[test]
    fn declares_int_when_every_return_is_an_int() {
        check(
            "<?php
use Symfony\\Component\\Console\\Command\\Command;
use Symfony\\Component\\Console\\Input\\InputInterface;
function run(Command $command): void
{
    $command->setCode(function (InputInterface $input, $output) {
        if ($input->getArgument('name') === null) {
            return Command::FAILURE;
        }
        return 0;
    });
}",
            "<?php
use Symfony\\Component\\Console\\Command\\Command;
use Symfony\\Component\\Console\\Input\\InputInterface;
function run(Command $command): void
{
    $command->setCode(function (InputInterface $input, \\Symfony\\Component\\Console\\Output\\OutputInterface $output): int {
        if ($input->getArgument('name') === null) {
            return Command::FAILURE;
        }
        return 0;
    });
}",
        );
    }

    #[test]
    fn types_only_the_parameters_when_a_path_may_fall_off_the_end() {
        check(
            "<?php
use Symfony\\Component\\Console\\Command\\Command;
function run(Command $command): void
{
    $command->setCode(function ($input) {
        if ($input->getArgument('name') === null) {
            return Command::FAILURE;
        }
    });
}",
            "<?php
use Symfony\\Component\\Console\\Command\\Command;
function run(Command $command): void
{
    $command->setCode(function (\\Symfony\\Component\\Console\\Input\\InputInterface $input) {
        if ($input->getArgument('name') === null) {
            return Command::FAILURE;
        }
    });
}",
        );
    }

    #[test]
    fn types_only_the_parameters_when_a_return_is_not_an_int() {
        check(
            "<?php
use Symfony\\Component\\Console\\Command\\Command;
function run(Command $command, $value): void
{
    $command->setCode(function ($input) use ($value) {
        return $value;
    });
}",
            "<?php
use Symfony\\Component\\Console\\Command\\Command;
function run(Command $command, $value): void
{
    $command->setCode(function (\\Symfony\\Component\\Console\\Input\\InputInterface $input) use ($value) {
        return $value;
    });
}",
        );
    }

    #[test]
    fn types_an_arrow_function_returning_a_status() {
        check(
            "<?php
use Symfony\\Component\\Console\\Command\\Command;
function run(Command $command): void
{
    $command->setCode(fn ($input, $output) => Command::SUCCESS);
    $command->setCode(fn ($input, $output) => $output->writeln('hello'));
}",
            "<?php
use Symfony\\Component\\Console\\Command\\Command;
function run(Command $command): void
{
    $command->setCode(fn (\\Symfony\\Component\\Console\\Input\\InputInterface $input, \\Symfony\\Component\\Console\\Output\\OutputInterface $output): int => Command::SUCCESS);
    $command->setCode(fn (\\Symfony\\Component\\Console\\Input\\InputInterface $input, \\Symfony\\Component\\Console\\Output\\OutputInterface $output) => $output->writeln('hello'));
}",
        );
    }

    #[test]
    fn leaves_a_generator_untouched_apart_from_its_parameters() {
        let source = "<?php
use Symfony\\Component\\Console\\Command\\Command;
function run(Command $command): void
{
    $command->setCode(function () {
        yield 1;
    });
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_receiver_of_another_type_untouched() {
        let source = "<?php
function run(\\stdClass $other): void
{
    $other->setCode(function ($input, $output) {
    });
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_callable_array_untouched() {
        let source = "<?php
use Symfony\\Component\\Console\\Command\\Command;
function run(Command $command): void
{
    $command->setCode([$this, 'execute']);
}";
        check(source, source);
    }
}
