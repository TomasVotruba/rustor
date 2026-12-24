//! Makes a console command's execute() declare and return an int.
//!
//! A return PHPStan types an int is kept, `null` and an empty return become 0, `false` becomes 1, and anything else
//! is cast with `(int)`. The int proof is syntactic, plus the int properties the project-wide signatures declare, so a return of an int it cannot see is cast too, which changes
//! no value. A body that must end in `return 0;` but closes on a comment is declined.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{
    Arena, ExprCastInt, ExprPropertyFetch, IntoNode, Node, ScalarLnumber, StmtClass, StmtClassMethod, StmtReturn,
};
use php_parser::token::TokenId;

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::funccall::is_constant;
use rustor_base::rule::internal::methodreturn::{
    add_type, always_terminates, collect_returns, contains_yield, type_text,
};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token, set_leading_trivia, token_comments};
use rustor_base::rule::internal::precedence;
use rustor_base::rule::internal::scope::{self, Scope};
use rustor_base::rule::internal::symfony::append_statement;
use rustor_base::rule::internal::tokens;
use rustor_base::rule::internal::types::Types;

mod integer;

use integer::IntegerProver;

const COMMAND: &str = "Symfony\\Component\\Console\\Command\\Command";

/// Adds `: int` to Command::execute() and turns its returns into ints.
#[derive(Default)]
pub struct ConsoleExecuteReturnInt {
    class_registry: Option<Arc<Registry>>,
    collector: Option<Arc<Collector>>,
}

impl ConsoleExecuteReturnInt {
    /// Proves Command subclasses and int class constants declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>, collector: Arc<Collector>) -> Self {
        ConsoleExecuteReturnInt {
            class_registry: Some(class_registry),
            collector: Some(collector),
        }
    }
}

/// How a return is made to give an int.
#[derive(Clone, Copy)]
enum Rewrite {
    /// An empty return gives 0.
    Empty,
    /// The returned `null` or `false` becomes the int.
    Value(&'static str),
    /// The `null` right of `??` becomes 0.
    CoalesceRight,
    /// The `null` branches of a ternary become 0.
    Ternary { if_true: bool, if_false: bool },
    /// The value is cast with `(int)`.
    Cast,
}

/// What an execute() method gets.
struct Plan {
    /// Whether its body is refactored, absent a yield.
    body: bool,
    returns: HashMap<usize, Rewrite>,
}

impl Rule for ConsoleExecuteReturnInt {
    fn name(&self) -> &'static str {
        "symfony-console-execute-return-int"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut plans: HashMap<usize, Plan> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = match self.class_registry.as_deref() {
                Some(registry) => context.object_types(tree, Some(registry)),
                None => context.object_types(tree, self.collector.as_deref()),
            };
            let types = context.types(tree, self.collector.as_deref());
            let mut commands = Vec::new();
            let mut int_properties = HashSet::new();
            scope::walk(tree, &mut |node, scope| match node {
                Node::StmtClass(class) if resolver.is_subtype(&scope.class_name, COMMAND) => {
                    if let Some(method_node) = execute_method(class) {
                        commands.push((class, scope.class_name.clone(), method_node));
                    }
                }
                Node::ExprPropertyFetch(fetch) => {
                    if let Some(collector) = self.collector.as_deref()
                        && is_int_property(collector, &resolver, fetch, scope)
                    {
                        int_properties.insert(node_address(node));
                    }
                }
                _ => {}
            });
            for (class, class_name, method_node) in commands {
                let Node::StmtClassMethod(method) = method_node else {
                    continue;
                };
                let prover = IntegerProver {
                    class,
                    class_name: &class_name,
                    method: method_node,
                    collector: self.collector.as_deref(),
                    int_properties: &int_properties,
                    types: &types,
                };
                plans.insert(node_address(method_node), plan(method, &prover));
            }
        }
        if plans.is_empty() {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Some(plan) = plans.remove(&node_address(node))
                && let Node::StmtClassMethod(method) = node
            {
                changed |= refactor_execute(arena, method, &plan);
            }
            true
        });
        changed
    }
}

/// Whether every class the object is proven to be declares the property `int`, as PHPStan types the fetch.
fn is_int_property<'t, 'a>(
    collector: &Collector,
    resolver: &Types<'_>,
    fetch: &ExprPropertyFetch<'_>,
    scope: &Scope<'t, 'a>,
) -> bool {
    let (Some(property_name), Some(object)) = (identifier_name(fetch.prop.as_ref()), fetch.var.as_ref()) else {
        return false;
    };
    resolver.object_types(object, scope).is_some_and(|class_names| {
        !class_names.is_empty()
            && class_names.iter().all(|class_name| {
                collector
                    .read_property_type(class_name, property_name)
                    .is_some_and(|declared| declared.source.eq_ignore_ascii_case("int"))
            })
    })
}

fn execute_method<'t, 'a>(class: &'t StmtClass<'a>) -> Option<&'t Node<'a>> {
    class.stmts.iter().flatten().find(|statement| {
        matches!(statement, Node::StmtClassMethod(method)
            if identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("execute")))
    })
}

fn plan(method: &StmtClassMethod<'_>, prover: &IntegerProver<'_, '_>) -> Plan {
    let mut returns = HashMap::new();
    let body = match method.stmt.as_ref() {
        Some(body @ Node::StmtStmtList(_)) if !contains_yield(body) => {
            for return_statement in collect_returns(body) {
                if let Some(rewrite) = return_rewrite(return_statement, prover) {
                    returns.insert(std::ptr::from_ref(&return_statement.attributes) as usize, rewrite);
                }
            }
            true
        }
        _ => false,
    };
    Plan { body, returns }
}

/// The rewrite a return needs, none when it already gives an int.
fn return_rewrite(return_statement: &StmtReturn<'_>, prover: &IntegerProver<'_, '_>) -> Option<Rewrite> {
    let Some(expr) = return_statement.expr.as_ref() else {
        return Some(Rewrite::Empty);
    };
    if prover.is_integer(expr) {
        return None;
    }
    if let Node::ExprTernary(ternary) = expr
        && let (Some(if_true), Some(if_false)) = (ternary.if_true.as_ref(), ternary.if_false.as_ref())
        && prover.is_integer(if_true)
        && prover.is_integer(if_false)
    {
        return None;
    }
    if is_constant(expr, "null") {
        return Some(Rewrite::Value("0"));
    }
    if is_constant(expr, "false") {
        return Some(Rewrite::Value("1"));
    }
    if let Node::ExprBinaryCoalesce(coalesce) = expr
        && coalesce.right.as_ref().is_some_and(|right| is_constant(right, "null"))
    {
        return Some(Rewrite::CoalesceRight);
    }
    if let Node::ExprTernary(ternary) = expr {
        let if_true = ternary
            .if_true
            .as_ref()
            .is_some_and(|branch| is_constant(branch, "null"));
        let if_false = ternary
            .if_false
            .as_ref()
            .is_some_and(|branch| is_constant(branch, "null"));
        if if_true || if_false {
            return Some(Rewrite::Ternary { if_true, if_false });
        }
    }
    Some(Rewrite::Cast)
}

fn refactor_execute<'a>(arena: &'a Arena, method: &mut StmtClassMethod<'a>, plan: &Plan) -> bool {
    let mut changed = false;
    if plan.body {
        let Some(body_changed) = refactor_body(arena, method, plan) else {
            return false;
        };
        changed = body_changed;
    }
    let declares_int = method
        .return_type
        .as_ref()
        .and_then(type_text)
        .is_some_and(|return_type| return_type.eq_ignore_ascii_case("int"));
    if !declares_int {
        add_type(arena, method, "int");
        changed = true;
    }
    changed
}

/// Rewrites the returns and appends `return 0;` when the body may end without one; whether it changed the body,
/// none when it is declined.
fn refactor_body<'a>(arena: &'a Arena, method: &mut StmtClassMethod<'a>, plan: &Plan) -> Option<bool> {
    let body = method.stmt.as_mut()?;
    // the empty returns give 0 first: one ending the body terminates it
    let empty: HashSet<usize> = plan
        .returns
        .iter()
        .filter(|(_, rewrite)| matches!(rewrite, Rewrite::Empty))
        .map(|(address, _)| *address)
        .collect();
    rewrite_returns(body, &mut |return_statement| {
        if empty.contains(&(std::ptr::from_ref(&return_statement.attributes) as usize)) {
            return_statement.expr = Some(integer(arena, "0", tokens::whitespace(arena, " ")));
        }
    });
    let append_return = !always_terminates(body);
    let Node::StmtStmtList(list) = &*body else {
        return None;
    };
    if append_return && !token_comments(list.close_curly_bracket_tkn).is_empty() {
        rewrite_returns(body, &mut |return_statement| {
            if empty.contains(&(std::ptr::from_ref(&return_statement.attributes) as usize)) {
                return_statement.expr = None;
            }
        });
        return None;
    }
    rewrite_returns(body, &mut |return_statement| {
        let address = std::ptr::from_ref(&return_statement.attributes) as usize;
        if let Some(rewrite) = plan.returns.get(&address) {
            apply_rewrite(arena, return_statement, *rewrite);
        }
    });
    if append_return {
        append_statement(arena, method, "return 0;");
    }
    Some(!plan.returns.is_empty() || append_return)
}

/// Calls rewrite for every return under the body, nested functions and classes included; only the planned ones
/// are changed.
fn rewrite_returns<'a>(body: &mut Node<'a>, rewrite: &mut dyn FnMut(&mut StmtReturn<'a>)) {
    inspect_mut(body, &mut |node| {
        if let Node::StmtReturn(return_statement) = node {
            rewrite(return_statement);
        }
        true
    });
}

fn apply_rewrite<'a>(arena: &'a Arena, return_statement: &mut StmtReturn<'a>, rewrite: Rewrite) {
    match rewrite {
        Rewrite::Empty => {}
        Rewrite::Value(value) => {
            if let Some(expr) = return_statement.expr.as_mut() {
                replace_with_integer(arena, expr, value);
            }
        }
        Rewrite::CoalesceRight => {
            if let Some(Node::ExprBinaryCoalesce(coalesce)) = return_statement.expr.as_mut()
                && let Some(right) = coalesce.right.as_mut()
            {
                replace_with_integer(arena, right, "0");
            }
        }
        Rewrite::Ternary { if_true, if_false } => {
            let Some(Node::ExprTernary(ternary)) = return_statement.expr.as_mut() else {
                return;
            };
            if if_true && let Some(branch) = ternary.if_true.as_mut() {
                replace_with_integer(arena, branch, "0");
            }
            if if_false && let Some(branch) = ternary.if_false.as_mut() {
                replace_with_integer(arena, branch, "0");
            }
        }
        Rewrite::Cast => {
            if let Some(expr) = return_statement.expr.take() {
                return_statement.expr = Some(cast_int(arena, expr));
            }
        }
    }
}

fn integer<'a>(arena: &'a Arena, value: &str, leading: tokens::Trivia<'a>) -> Node<'a> {
    let token = tokens::with_trivia(arena, tokens::token(arena, TokenId::T_LNUMBER, value), leading);
    ScalarLnumber {
        number_tkn: Some(token),
        value: token.value,
        ..Default::default()
    }
    .node(arena)
}

/// Puts an int literal where the node stood, keeping its leading trivia.
fn replace_with_integer<'a>(arena: &'a Arena, slot: &mut Node<'a>, value: &str) {
    let trivia = leading_token(slot).and_then(|leading| leading.free_floating);
    *slot = integer(arena, value, trivia);
}

/// Builds `(int) expr`, the cast taking over the leading trivia.
fn cast_int<'a>(arena: &'a Arena, mut expr: Node<'a>) -> Node<'a> {
    let mut cast_token = tokens::token(arena, TokenId::T_INT_CAST, "(int)");
    if let Some(leading) = leading_token(&expr) {
        cast_token = tokens::with_trivia(arena, cast_token, leading.free_floating);
        set_leading_trivia(arena, &mut expr, tokens::whitespace(arena, " "));
    }
    let mut cast = ExprCastInt {
        cast_tkn: Some(cast_token),
        ..Default::default()
    }
    .node(arena);
    if precedence::level(&expr) < precedence::level(&cast) {
        expr = precedence::wrap(arena, expr);
    }
    if let Node::ExprCastInt(typed) = &mut cast {
        typed.expr = Some(expr);
    }
    cast
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{assert_rule, with_root};

    fn check(source: &str, expected: &str) {
        assert_rule(&ConsoleExecuteReturnInt::default(), source, expected);
    }

    #[test]
    fn adds_the_int_return_type() {
        check(
            r"<?php
use Symfony\Component\Console\Command\Command;
final class AddReturnTypeCommand extends Command
{
    public function execute(InputInterface $input, OutputInterface $output)
    {
        return 2;
    }
}",
            r"<?php
use Symfony\Component\Console\Command\Command;
final class AddReturnTypeCommand extends Command
{
    public function execute(InputInterface $input, OutputInterface $output): int
    {
        return 2;
    }
}",
        );
    }

    #[test]
    fn turns_null_false_and_empty_returns_into_exit_codes() {
        check(
            r"<?php
use Symfony\Component\Console\Command\Command;
final class SomeCommand extends Command
{
    public function execute(InputInterface $input, OutputInterface $output)
    {
        if ($empty) {
            return;
        }
        if ($failed) {
            return false;
        }
        $result = random_int(0, 1000);
        return $result ? 1 : null;
    }
}",
            r"<?php
use Symfony\Component\Console\Command\Command;
final class SomeCommand extends Command
{
    public function execute(InputInterface $input, OutputInterface $output): int
    {
        if ($empty) {
            return 0;
        }
        if ($failed) {
            return 1;
        }
        $result = random_int(0, 1000);
        return $result ? 1 : 0;
    }
}",
        );
    }

    #[test]
    fn appends_return_0_and_casts_an_unknown_value() {
        check(
            r"<?php
use Symfony\Component\Console\Command\Command;
final class SomeCommand extends Command
{
    public function execute(InputInterface $input, OutputInterface $output)
    {
        if ($early) {
            return $this->doSomething();
        }
        $this->doSomething();
    }
}",
            r"<?php
use Symfony\Component\Console\Command\Command;
final class SomeCommand extends Command
{
    public function execute(InputInterface $input, OutputInterface $output): int
    {
        if ($early) {
            return (int) $this->doSomething();
        }
        $this->doSomething();
        return 0;
    }
}",
        );
    }

    #[test]
    fn reaches_command_through_a_parent_in_the_file() {
        check(
            r"<?php
use Symfony\Component\Console\Command\Command;
final class AConsoleCommand extends ACommand
{
    public function execute(InputInterface $input, OutputInterface $output)
    {
        return null;
    }
}
class ACommand extends Command {}",
            r"<?php
use Symfony\Component\Console\Command\Command;
final class AConsoleCommand extends ACommand
{
    public function execute(InputInterface $input, OutputInterface $output): int
    {
        return 0;
    }
}
class ACommand extends Command {}",
        );
    }

    #[test]
    fn leaves_int_returns_and_nested_returns_untouched() {
        let source = r"<?php
use Symfony\Component\Console\Command\Command;
final class SkipCommand extends Command
{
    public function execute(InputInterface $input, OutputInterface $output): int
    {
        array_filter([0, 1], function ($a) {
            return false;
        });
        if (mt_rand(0, 100)) {
            return Command::SUCCESS;
        }
        $yes = 0;
        return rand(0, 1) ? $yes : self::FAILURE;
    }
}";
        check(source, source);
    }

    #[test]
    fn leaves_an_int_static_call_of_another_file_untouched() {
        let mut collector = Collector::new();
        with_root(
            r"<?php
namespace App\Helper;
final class ExitCode
{
    public static function zero(): int
    {
        return 0;
    }
}",
            |_, root| collector.collect(root),
        );
        let rule = ConsoleExecuteReturnInt::with_registry(Arc::new(Registry::new()), Arc::new(collector));
        let source = r"<?php
use App\Helper\ExitCode;
use Symfony\Component\Console\Command\Command;
final class SkipIntStaticCallCommand extends Command
{
    public function execute(InputInterface $input, OutputInterface $output): int
    {
        return ExitCode::zero();
    }
}
";
        assert_rule(&rule, source, source);
    }

    #[test]
    fn leaves_int_constants_of_another_file_and_variables_holding_them_untouched() {
        let mut collector = Collector::new();
        with_root(
            r"<?php
namespace App\Helper;
final class ExitCode
{
    public const int SUCCESS = 0;
    public const TERMINATED = 143;
}",
            |_, root| collector.collect(root),
        );
        let rule = ConsoleExecuteReturnInt::with_registry(Arc::new(Registry::new()), Arc::new(collector));
        let source = r"<?php
use App\Helper\ExitCode;
use Symfony\Component\Console\Command\Command;
final class SkipIntConstantCommand extends Command
{
    public function execute(InputInterface $input, OutputInterface $output): int
    {
        if ($input->getOption('stop')) {
            $exitCode = ExitCode::TERMINATED;
            return $exitCode;
        }
        if ($input->getOption('negative')) {
            return -ExitCode::TERMINATED;
        }
        return ExitCode::SUCCESS;
    }
}";
        assert_rule(&rule, source, source);
    }

    fn with_console_output(source: &str, expected: &str) {
        let mut collector = Collector::new();
        with_root(
            r"<?php
namespace App\DTO;
final class ConsoleOutput
{
    public function __construct(
        public int $exitCode,
        public ?int $maybeCode,
        public string $output,
    ) {
    }
}",
            |_, root| collector.collect(root),
        );
        with_root(
            r"<?php
namespace App\Helper;
use App\DTO\ConsoleOutput;
class ComposerHelper
{
    public function install(string $package): ConsoleOutput
    {
    }
}",
            |_, root| collector.collect(root),
        );
        let collector = Arc::new(collector);
        let mut registry = Registry::new();
        registry.set_signatures(Arc::clone(&collector));
        let rule = ConsoleExecuteReturnInt::with_registry(Arc::new(registry), collector);
        assert_rule(&rule, source, expected);
    }

    #[test]
    fn leaves_an_int_property_of_a_method_result_untouched() {
        let source = r"<?php
use App\Helper\ComposerHelper;
use Symfony\Component\Console\Command\Command;
final class SkipIntPropertyCommand extends Command
{
    public function __construct(private readonly ComposerHelper $composer)
    {
    }

    public function execute(InputInterface $input, OutputInterface $output): int
    {
        $result = $this->composer->install('package');
        if (0 !== $result->exitCode) {
            return $result->exitCode;
        }
        $code = $result->exitCode;
        return $code;
    }
}";
        with_console_output(source, source);
    }

    #[test]
    fn casts_a_nullable_or_string_property_of_a_method_result() {
        let source = r"<?php
use App\Helper\ComposerHelper;
use Symfony\Component\Console\Command\Command;
final class SomeCommand extends Command
{
    public function __construct(private readonly ComposerHelper $composer)
    {
    }

    public function execute(InputInterface $input, OutputInterface $output): int
    {
        $result = $this->composer->install('package');
        if ($input->getOption('maybe')) {
            return $result->maybeCode;
        }
        if ($input->getOption('text')) {
            return $result->output;
        }
        return $unknown->exitCode;
    }
}";
        let expected = r"<?php
use App\Helper\ComposerHelper;
use Symfony\Component\Console\Command\Command;
final class SomeCommand extends Command
{
    public function __construct(private readonly ComposerHelper $composer)
    {
    }

    public function execute(InputInterface $input, OutputInterface $output): int
    {
        $result = $this->composer->install('package');
        if ($input->getOption('maybe')) {
            return (int) $result->maybeCode;
        }
        if ($input->getOption('text')) {
            return (int) $result->output;
        }
        return (int) $unknown->exitCode;
    }
}";
        with_console_output(source, expected);
    }

    #[test]
    fn leaves_a_body_closing_on_a_comment_untouched() {
        let source = r"<?php
use Symfony\Component\Console\Command\Command;
final class SomeCommand extends Command
{
    public function execute(InputInterface $input, OutputInterface $output)
    {
        $this->doSomething();
        // done
    }
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_class_that_is_no_command_untouched() {
        let source = r"<?php
final class SkipNonConsoleCommand extends NotACommand
{
    public function execute(string $foo, string $bar)
    {
        return null;
    }
}";
        check(source, source);
    }
}
