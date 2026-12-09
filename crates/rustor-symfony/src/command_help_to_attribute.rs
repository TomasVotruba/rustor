//! Moves the setHelp() text of a console command into the `help` argument of its #[AsCommand] attribute, new in
//! Symfony 7.3.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Arena, Attribute, Node, StmtClass, StmtStmtList};

use super::command_property_to_attribute::attribute_mut;
use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::positional_arguments;
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::doctrineannotation::parse_attribute;
use rustor_base::rule::internal::localcallee::is_this;
use rustor_base::rule::internal::nodeutil::{attributes, identifier_name, name_text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, replace};
use rustor_base::rule::internal::objecttype::Resolver;
use rustor_base::rule::internal::phpstring::decode;
use rustor_base::rule::internal::samefile::find_method;
use rustor_base::rule::internal::symfony::{AS_COMMAND_ATTRIBUTE, append_to_list, is_command};

/// Removes `$this->setHelp('...')` from configure() of a command carrying #[AsCommand] and passes the text as
/// `help: <<<'TXT' ... TXT`. A configure() left with nothing but parent::configure() goes too. Only a literal string,
/// or a concatenation of them, moves, and only a single setHelp() called on `$this`.
#[derive(Default)]
pub struct CommandHelpToAttribute {
    class_registry: Option<Arc<Registry>>,
}

impl CommandHelpToAttribute {
    pub fn new() -> Self {
        Self::default()
    }

    /// Sees commands extending Command through collected classes.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        CommandHelpToAttribute {
            class_registry: Some(class_registry),
        }
    }
}

/// The nodes of one command to change, by address, and the `help` argument to add.
struct Plan<'a> {
    attribute: usize,
    configure: usize,
    call: usize,
    argument: Node<'a>,
}

impl Rule for CommandHelpToAttribute {
    fn name(&self) -> &'static str {
        "command-help-to-attribute"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut plans: HashMap<usize, Plan<'a>> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            inspect(tree, &mut |node| {
                if let Node::StmtClass(class) = node
                    && !is_abstract(class)
                    && is_command(class, &resolver)
                    && let Some(plan) = plan(arena, class)
                {
                    plans.insert(node_address(node), plan);
                }
                true
            });
        }
        if plans.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            if let Some(plan) = plans.remove(&node_address(node))
                && let Node::StmtClass(class) = node
            {
                apply_plan(arena, class, plan);
            }
            true
        });
        true
    }
}

fn plan<'a>(arena: &'a Arena, class: &StmtClass<'a>) -> Option<Plan<'a>> {
    let [attribute] = attributes(class.attr_groups.as_deref().unwrap_or_default(), AS_COMMAND_ATTRIBUTE)[..] else {
        return None;
    };
    if attribute.open_parenthesis_tkn.is_none() || has_named_argument(attribute, "help") {
        return None;
    }
    let configure = find_method(Some(class), "configure")?;
    let Some(Node::StmtStmtList(body)) = configure.stmt.as_ref() else {
        return None;
    };
    let (call, help) = set_help_call(body)?;
    let argument = help_argument(arena, &help)?;
    Some(Plan {
        attribute: std::ptr::from_ref(&attribute.attributes) as usize,
        configure: std::ptr::from_ref(&configure.attributes) as usize,
        call,
        argument,
    })
}

fn apply_plan<'a>(arena: &'a Arena, class: &mut StmtClass<'a>, plan: Plan<'a>) {
    let mut emptied = false;
    for statement in class.stmts.iter_mut().flatten() {
        if node_address(statement) != plan.configure {
            continue;
        }
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        let Some(body) = method.stmt.as_mut() else {
            continue;
        };
        replace(body, &mut |node| match node {
            Node::ExprMethodCall(call) if std::ptr::from_ref(&call.attributes) as usize == plan.call => call.var.take(),
            _ => None,
        });
        let Node::StmtStmtList(body) = body else {
            continue;
        };
        if let Some(statements) = body.stmts.as_mut() {
            statements.retain(|statement| !is_this_statement(statement));
        }
        emptied = only_parent_configure(body.stmts.as_deref().unwrap_or_default());
    }
    if let Some(attribute) = attribute_mut(class, plan.attribute) {
        append_to_list(arena, &mut attribute.args, &mut attribute.separator_tkns, plan.argument);
    }
    if emptied && let Some(statements) = class.stmts.as_mut() {
        statements.retain(|statement| node_address(statement) != plan.configure);
    }
}

fn is_abstract(class: &StmtClass<'_>) -> bool {
    class
        .modifiers
        .iter()
        .flatten()
        .any(|modifier| identifier_name(Some(modifier)).is_some_and(|name| name.eq_ignore_ascii_case("abstract")))
}

fn has_named_argument(attribute: &Attribute<'_>, name: &str) -> bool {
    attribute.args.iter().flatten().any(|argument| {
        matches!(argument, Node::Argument(argument) if identifier_name(argument.name.as_ref()) == Some(name))
    })
}

/// The one setHelp() call of the configure body, on a chain starting at `$this`, by address, with its literal text.
fn set_help_call(body: &StmtStmtList<'_>) -> Option<(usize, String)> {
    let mut calls = Vec::new();
    for statement in body.stmts.iter().flatten() {
        inspect(statement, &mut |node| match node {
            Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => false,
            Node::ExprMethodCall(call) => {
                if identifier_name(call.method.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("setHelp")) {
                    calls.push(&**call);
                }
                true
            }
            _ => true,
        });
    }
    let [call] = calls[..] else {
        return None;
    };
    let arguments = call.args.as_deref().unwrap_or_default();
    if !chains_from_this(call.var.as_ref()) || arguments.is_empty() {
        return None;
    }
    let positional = positional_arguments(arguments)?;
    let help = literal_string(positional.first()?.expr.as_ref()?)?;
    Some((
        std::ptr::from_ref(&call.attributes) as usize,
        String::from_utf8(help).ok()?,
    ))
}

fn chains_from_this(mut expr: Option<&Node<'_>>) -> bool {
    while let Some(Node::ExprMethodCall(call)) = expr {
        expr = call.var.as_ref();
    }
    is_this(expr)
}

/// A string literal, or a concatenation of them.
fn literal_string(expr: &Node<'_>) -> Option<Vec<u8>> {
    match expr {
        Node::ScalarString(literal) => decode(literal.value.unwrap_or_default()).map(|(value, _)| value),
        Node::ExprBinaryConcat(concat) => {
            let mut left = literal_string(concat.left.as_ref()?)?;
            left.extend(literal_string(concat.right.as_ref()?)?);
            Some(left)
        }
        _ => None,
    }
}

/// Builds `help: <<<'TXT' ... TXT`, declining text the nowdoc cannot hold.
fn help_argument<'a>(arena: &'a Arena, help: &str) -> Option<Node<'a>> {
    if help
        .split('\n')
        .any(|line| line.trim_start_matches([' ', '\t']).starts_with("TXT"))
    {
        return None;
    }
    let mut group = parse_attribute(arena, &format!("Holder(help: <<<'TXT'\n{help}\nTXT)"))?;
    let Node::AttributeGroup(group) = &mut group else {
        return None;
    };
    let Some(Node::Attribute(attribute)) = group.attrs.as_mut().and_then(|attrs| attrs.first_mut()) else {
        return None;
    };
    let argument = attribute.args.take()?.into_iter().next()?;
    matches!(argument, Node::Argument(_)).then_some(argument)
}

fn is_this_statement(statement: &Node<'_>) -> bool {
    matches!(statement, Node::StmtExpression(expression) if is_this(expression.expr.as_ref()))
}

fn only_parent_configure(statements: &[Node<'_>]) -> bool {
    statements.iter().all(|statement| {
        let Node::StmtExpression(expression) = statement else {
            return false;
        };
        let Some(Node::ExprStaticCall(call)) = expression.expr.as_ref() else {
            return false;
        };
        let Some(class @ Node::Name(_)) = call.class.as_ref() else {
            return false;
        };
        name_text(class).eq_ignore_ascii_case("parent")
            && identifier_name(call.call.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("configure"))
    })
}

#[cfg(test)]
mod tests {
    use super::CommandHelpToAttribute;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&CommandHelpToAttribute::new(), source, expected);
    }

    #[test]
    fn moves_a_concatenated_help_text() {
        check(
            "<?php
use Symfony\\Component\\Console\\Attribute\\AsCommand;
use Symfony\\Component\\Console\\Command\\Command;
use Symfony\\Component\\Console\\Input\\InputOption;
#[AsCommand(name: 'some_name')]
final class ConcatenatedHelpStringCommand extends Command
{
    public function configure()
    {
        $this
            ->setHelp(\"First line of help.\\n\"
                . \"Second line of help.\\n\"
                . \"Third line of help.\")
            ->addOption('run', null, InputOption::VALUE_NONE, 'Run mode');
    }
}",
            "<?php
use Symfony\\Component\\Console\\Attribute\\AsCommand;
use Symfony\\Component\\Console\\Command\\Command;
use Symfony\\Component\\Console\\Input\\InputOption;
#[AsCommand(name: 'some_name', help: <<<'TXT'
First line of help.
Second line of help.
Third line of help.
TXT)]
final class ConcatenatedHelpStringCommand extends Command
{
    public function configure()
    {
        $this
            ->addOption('run', null, InputOption::VALUE_NONE, 'Run mode');
    }
}",
        );
    }

    #[test]
    fn moves_the_help_text_and_drops_the_emptied_configure() {
        check(
            "<?php
use Symfony\\Component\\Console\\Attribute\\AsCommand;
use Symfony\\Component\\Console\\Command\\Command;
#[AsCommand(name: 'some_name')]
final class AddHelpToAttributeCommand extends Command
{
    public function configure()
    {
        $this->setHelp('Some help text');
    }
}",
            "<?php
use Symfony\\Component\\Console\\Attribute\\AsCommand;
use Symfony\\Component\\Console\\Command\\Command;
#[AsCommand(name: 'some_name', help: <<<'TXT'
Some help text
TXT)]
final class AddHelpToAttributeCommand extends Command
{
}",
        );
    }

    #[test]
    fn drops_a_configure_left_with_the_parent_call() {
        check(
            "<?php
use Symfony\\Component\\Console\\Attribute\\AsCommand;
use Symfony\\Component\\Console\\Command\\Command;
#[AsCommand(name: 'some_name')]
final class RemoveConfigureWithParentCall extends Command
{
    public function configure()
    {
        parent::configure();
        $this->setHelp('Some help text');
    }
}",
            "<?php
use Symfony\\Component\\Console\\Attribute\\AsCommand;
use Symfony\\Component\\Console\\Command\\Command;
#[AsCommand(name: 'some_name', help: <<<'TXT'
Some help text
TXT)]
final class RemoveConfigureWithParentCall extends Command
{
}",
        );
    }

    #[test]
    fn appends_help_after_the_other_attribute_arguments() {
        check(
            "<?php
use Symfony\\Component\\Console\\Input\\InputArgument;
use Symfony\\Component\\Console\\Input\\InputOption;
#[\\Symfony\\Component\\Console\\Attribute\\AsCommand(name: 'sunshine', description: 'Some description', aliases: ['first', 'second'], hidden: true)]
final class OtherCallsMiddle extends \\Symfony\\Component\\Console\\Command\\Command
{
    public function configure()
    {
        $this
            ->setHelp('Some help text')
            ->addArgument('argument name')
            ->addOption('option', 'o', InputOption::VALUE_NONE, 'Option description');
    }
}",
            "<?php
use Symfony\\Component\\Console\\Input\\InputArgument;
use Symfony\\Component\\Console\\Input\\InputOption;
#[\\Symfony\\Component\\Console\\Attribute\\AsCommand(name: 'sunshine', description: 'Some description', aliases: ['first', 'second'], hidden: true, help: <<<'TXT'
Some help text
TXT)]
final class OtherCallsMiddle extends \\Symfony\\Component\\Console\\Command\\Command
{
    public function configure()
    {
        $this
            ->addArgument('argument name')
            ->addOption('option', 'o', InputOption::VALUE_NONE, 'Option description');
    }
}",
        );
    }

    #[test]
    fn leaves_an_attribute_with_help_untouched() {
        let source = "<?php
use Symfony\\Component\\Console\\Attribute\\AsCommand;
use Symfony\\Component\\Console\\Command\\Command;
use Symfony\\Component\\Console\\Input\\InputInterface;
use Symfony\\Component\\Console\\Output\\OutputInterface;
use Symfony\\Component\\Console\\Input\\InputArgument;
use Symfony\\Component\\Console\\Input\\InputOption;
#[AsCommand(name: 'some_name' , help: 'some_help')]
final class SkipHasHelpAttributeCommand extends Command
{
    public function configure()
    {
        $this->addArgument('argument', InputArgument::REQUIRED, 'Argument description');
        $this->addOption('option', 'o', InputOption::VALUE_NONE, 'Option description');
    }
    public function execute(InputInterface $input, OutputInterface $output): int
    {
        $someArgument = $input->getArgument('argument');
        $someOption = $input->getOption('option');
        // ...
        return 1;
    }
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_command_without_the_attribute_untouched() {
        let source = "<?php
use Symfony\\Component\\Console\\Attribute\\AsCommand;
use Symfony\\Component\\Console\\Command\\Command;
final class SkipNoAsCommandAttributeAndNoHelpAttributeCommand extends Command
{
    public function configure()
    {
        $this->setName('Some command');
    }
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_computed_help_text_untouched() {
        let source = "<?php
use Symfony\\Component\\Console\\Attribute\\AsCommand;
use Symfony\\Component\\Console\\Command\\Command;
#[AsCommand(name: 'some_name')]
final class SomeCommand extends Command
{
    public function configure()
    {
        $this->setHelp($this->help());
    }
}";
        check(source, source);
    }
}
