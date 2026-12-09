//! Moves the name, description, aliases and hidden flag a console command sets in configure() to the #[AsCommand]
//! attribute Symfony 6.1 reads them from.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Arena, ExprMethodCall, Node, StmtClass, StmtStmtList};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::is_first_class_callable;
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::doctrineannotation::{append_groups, parse_attribute};
use rustor_base::rule::internal::nodeutil::{attributes, identifier_name};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, replace, token_text};
use rustor_base::rule::internal::objecttype::Resolver;
use rustor_base::rule::internal::propertyinit::has_modifier;
use rustor_base::rule::internal::symfony::{AS_COMMAND_ATTRIBUTE, COMMAND_CLASS, is_command, print_node};

/// Each configure() setter with its attribute argument, in the order Rector adds them.
const SETTERS: &[(&str, &str)] = &[
    ("setName", "name"),
    ("setDescription", "description"),
    ("setAliases", "aliases"),
    ("setHidden", "hidden"),
];

/// Turns `$this->setName('run')->setDescription('Run')` in configure() into
/// `#[AsCommand(name: 'run', description: 'Run')]`, dropping configure() once nothing but a parent::configure() call
/// is left.
///
/// Only a setter called once, on `$this`, with a constant expression moves. An emptied configure() stays when it
/// overrides a project parent, whose configure() it would otherwise expose.
#[derive(Default)]
pub struct CommandConfigureToAttribute {
    class_registry: Option<Arc<Registry>>,
}

impl CommandConfigureToAttribute {
    pub fn new() -> Self {
        Self::default()
    }

    /// Sees commands extending Command through collected classes.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        CommandConfigureToAttribute {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for CommandConfigureToAttribute {
    fn name(&self) -> &'static str {
        "command-configure-to-attribute"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut commands = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            inspect(tree, &mut |node| {
                if let Node::StmtClass(class) = node
                    && class.name.is_some()
                    && !has_modifier(class.modifiers.as_deref(), "abstract")
                    && is_command(class, &resolver)
                {
                    commands.insert(node_address(node));
                }
                true
            });
        }
        if commands.is_empty() {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if commands.contains(&node_address(node)) {
                changed |= refactor(arena, node);
            }
            true
        });
        changed
    }
}

/// What the read pass decides for one command.
struct Plan {
    configure_index: usize,
    /// The address of the #[AsCommand] attribute already there, with its printed name.
    attribute: Option<(usize, String)>,
    arguments: Vec<String>,
    existing_names: HashSet<String>,
    /// The moved setter calls by method, with their printed first argument.
    calls: HashMap<&'static str, (usize, String)>,
}

fn refactor<'a>(arena: &'a Arena, node: &mut Node<'a>) -> bool {
    let Node::StmtClass(class) = node else {
        return false;
    };
    let Some(plan) = plan(class) else {
        return false;
    };
    let Plan {
        configure_index,
        attribute,
        mut arguments,
        existing_names,
        calls,
    } = plan;

    let mut added = false;
    if let Some(body) = configure_body(class, configure_index) {
        for (method, argument) in SETTERS {
            let Some((address, value)) = calls.get(method) else {
                continue;
            };
            remove_call(body, *address);
            if existing_names.contains(*argument) {
                continue;
            }
            arguments.push(format!("{argument}: {value}"));
            added = true;
        }
    }
    if added && !write_attribute(arena, node, attribute, &arguments) {
        return true;
    }

    let Node::StmtClass(class) = node else {
        return true;
    };
    let extends_command = class.extends.as_ref().and_then(resolved_name).is_some_and(|name| {
        name.strip_prefix('\\')
            .unwrap_or(name)
            .eq_ignore_ascii_case(COMMAND_CLASS)
    });
    let Some(body) = configure_body(class, configure_index) else {
        return true;
    };
    if let Some(statements) = body.stmts.as_mut() {
        statements.retain(|statement| !is_bare_this(statement));
    }
    if can_drop_configure(body, extends_command)
        && let Some(statements) = class.stmts.as_mut()
    {
        statements.remove(configure_index);
    }
    true
}

fn plan(class: &StmtClass<'_>) -> Option<Plan> {
    let statements = class.stmts.as_deref().unwrap_or_default();
    let configure_index = statements.iter().position(|statement| {
        matches!(statement, Node::StmtClassMethod(method)
            if identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("configure")))
    })?;
    let Node::StmtClassMethod(configure) = &statements[configure_index] else {
        return None;
    };
    let Some(Node::StmtStmtList(body)) = configure.stmt.as_ref() else {
        return None;
    };

    let found = attributes(class.attr_groups.as_deref().unwrap_or_default(), AS_COMMAND_ATTRIBUTE);
    if found.len() > 1 {
        return None;
    }
    let mut attribute = None;
    let mut arguments = Vec::new();
    let mut existing_names = HashSet::new();
    if let Some(existing) = found.first() {
        for argument_node in existing.args.iter().flatten() {
            let Node::Argument(argument) = argument_node else {
                return None;
            };
            existing_names.insert(token_text(argument.name.as_ref()?));
            arguments.push(print_node(argument_node).trim().to_string());
        }
        let name = existing.name.as_ref().map(print_node).unwrap_or_default();
        attribute = Some((
            std::ptr::from_ref(&existing.attributes) as usize,
            name.trim().to_string(),
        ));
    }

    let mut calls = HashMap::new();
    for (method, _) in SETTERS {
        let found = setter_calls(body, method);
        if found.len() > 1 {
            return None;
        }
        if let Some(call) = found.first()
            && is_movable(call)
            && let Some(value) = first_argument(call)
        {
            let address = std::ptr::from_ref(&call.attributes) as usize;
            calls.insert(*method, (address, print_node(value).trim().to_string()));
        }
    }
    // #[AsCommand] requires a name
    if !existing_names.contains("name") && !calls.contains_key("setName") && !calls.is_empty() {
        return None;
    }
    Some(Plan {
        configure_index,
        attribute,
        arguments,
        existing_names,
        calls,
    })
}

fn configure_body<'t, 'a>(class: &'t mut StmtClass<'a>, index: usize) -> Option<&'t mut StmtStmtList<'a>> {
    match class.stmts.as_mut()?.get_mut(index)? {
        Node::StmtClassMethod(method) => match method.stmt.as_mut()? {
            Node::StmtStmtList(body) => Some(&mut **body),
            _ => None,
        },
        _ => None,
    }
}

/// Allows dropping a configure() holding at most a parent::configure() call, unless its emptiness hides a project
/// parent's.
fn can_drop_configure(body: &StmtStmtList<'_>, extends_command: bool) -> bool {
    let mut calls_parent = false;
    for statement in body.stmts.iter().flatten() {
        if !is_parent_configure_call(statement) {
            return false;
        }
        calls_parent = true;
    }
    calls_parent || extends_command
}

/// The method calls of the name in the body, first-class callables included.
fn setter_calls<'t, 'a>(body: &'t StmtStmtList<'a>, name: &str) -> Vec<&'t ExprMethodCall<'a>> {
    let mut found = Vec::new();
    for statement in body.stmts.iter().flatten() {
        inspect(statement, &mut |node| {
            if let Node::ExprMethodCall(call) = node
                && call
                    .method
                    .as_ref()
                    .is_some_and(|method| token_text(method).eq_ignore_ascii_case(name))
            {
                found.push(&**call);
            }
            true
        });
    }
    found
}

/// Whether the call sits on a `$this` chain with a constant first argument.
fn is_movable(call: &ExprMethodCall<'_>) -> bool {
    if is_first_class_callable(call.args.as_deref().unwrap_or_default())
        || !first_argument(call).is_some_and(is_permitted_value)
    {
        return false;
    }
    let mut receiver = call.var.as_ref();
    while let Some(Node::ExprMethodCall(inner)) = receiver {
        receiver = inner.var.as_ref();
    }
    matches!(receiver, Some(variable @ Node::ExprVariable(_)) if token_text(variable) == "$this")
}

fn first_argument<'t, 'a>(call: &'t ExprMethodCall<'a>) -> Option<&'t Node<'a>> {
    let Node::Argument(argument) = call.args.as_deref()?.first()? else {
        return None;
    };
    if argument.name.is_some() || argument.variadic_tkn.is_some() {
        return None;
    }
    argument.expr.as_ref()
}

/// Whether the expression is a constant an attribute argument takes.
fn is_permitted_value(expr: &Node<'_>) -> bool {
    match expr {
        Node::ScalarString(_)
        | Node::ScalarLnumber(_)
        | Node::ScalarDnumber(_)
        | Node::ExprConstFetch(_)
        | Node::ExprClassConstFetch(_) => true,
        Node::ExprArray(array) => array.items.iter().flatten().all(|item| {
            let Node::ExprArrayItem(item) = item else {
                return false;
            };
            if item.key.is_none() && item.val.is_none() {
                return true;
            }
            item.ellipsis_tkn.is_none()
                && item.ampersand_tkn.is_none()
                && item.key.as_ref().is_none_or(is_permitted_value)
                && item.val.as_ref().is_some_and(is_permitted_value)
        }),
        _ => false,
    }
}

/// Replaces the call with the object it is called on.
fn remove_call(body: &mut StmtStmtList<'_>, address: usize) {
    for statement in body.stmts.iter_mut().flatten() {
        replace(statement, &mut |node| match node {
            Node::ExprMethodCall(call) if std::ptr::from_ref(&call.attributes) as usize == address => call.var.take(),
            _ => None,
        });
    }
}

fn write_attribute<'a>(
    arena: &'a Arena,
    node: &mut Node<'a>,
    attribute: Option<(usize, String)>,
    arguments: &[String],
) -> bool {
    let name = attribute
        .as_ref()
        .map_or_else(|| format!("\\{AS_COMMAND_ATTRIBUTE}"), |(_, name)| name.clone());
    let Some(mut group) = parse_attribute(arena, &format!("{name}({})", arguments.join(", "))) else {
        return false;
    };
    let Some((address, _)) = attribute else {
        append_groups(arena, node, vec![group]);
        return true;
    };
    let Node::AttributeGroup(parsed_group) = &mut group else {
        return false;
    };
    let Some(Node::Attribute(parsed)) = parsed_group.attrs.as_mut().and_then(|attrs| attrs.first_mut()) else {
        return false;
    };
    let Node::StmtClass(class) = node else {
        return false;
    };
    for existing_group in class.attr_groups.iter_mut().flatten() {
        let Node::AttributeGroup(existing_group) = existing_group else {
            continue;
        };
        for existing in existing_group.attrs.iter_mut().flatten() {
            if let Node::Attribute(existing) = existing
                && std::ptr::from_ref(&existing.attributes) as usize == address
            {
                existing.open_parenthesis_tkn = parsed.open_parenthesis_tkn;
                existing.args = parsed.args.take();
                existing.separator_tkns = parsed.separator_tkns.take();
                existing.close_parenthesis_tkn = parsed.close_parenthesis_tkn;
                return true;
            }
        }
    }
    false
}

/// Whether the statement is the `$this;` a moved chain leaves behind.
fn is_bare_this(statement: &Node<'_>) -> bool {
    matches!(statement, Node::StmtExpression(expression)
        if matches!(expression.expr.as_ref(), Some(variable @ Node::ExprVariable(_)) if token_text(variable) == "$this"))
}

fn is_parent_configure_call(statement: &Node<'_>) -> bool {
    let Node::StmtExpression(expression) = statement else {
        return false;
    };
    let Some(Node::ExprStaticCall(call)) = expression.expr.as_ref() else {
        return false;
    };
    call.args.as_ref().is_none_or(|args| args.is_empty())
        && call
            .class
            .as_ref()
            .is_some_and(|class| token_text(class).eq_ignore_ascii_case("parent"))
        && call
            .call
            .as_ref()
            .is_some_and(|name| token_text(name).eq_ignore_ascii_case("configure"))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::ast::Arena;
    use php_parser::version::Version;
    use php_parser::{Config, parse};

    use super::CommandConfigureToAttribute;
    use rustor_base::classresolver::Registry;
    use rustor_base::rector::{FileContext, Rule};
    use rustor_base::testing::print;

    fn check(source: &str, expected: &str) {
        let arena = Arena::new();
        let config = Config {
            version: Some(Version::new(8, 3)),
        };
        let mut root = parse(&arena, source.as_bytes(), config)
            .expect("supported version")
            .root
            .expect("root node");
        let context = FileContext::new(&arena, &mut root);
        let mut registry = Registry::new();
        registry.collect(&root);
        let before = print(&root);
        let changed = CommandConfigureToAttribute::with_registry(Arc::new(registry)).apply(&mut root, &context);
        let actual = print(&root);
        assert!(
            changed || before == actual,
            "the rule changed the tree but reported no change"
        );
        assert_eq!(actual, expected, "\nexpected:\n{expected}\n\ngot:\n{actual}");
    }

    /// moves the setters of a fluent chain and keeps the other calls
    #[test]
    fn moves_the_setters_of_a_fluent_chain_and_keeps_the_other_calls() {
        check(
            "<?php
use Symfony\\Component\\Console\\Input\\InputOption;

final class CallAllOptions extends \\Symfony\\Component\\Console\\Command\\Command
{
    public function configure()
    {
        $this->setName('sunshine')
            ->setDescription('Some description')
            ->setHidden(false)
            ->setHelp('Some help text')
            ->addOption('option', 'o', InputOption::VALUE_NONE, 'Option description')
            ->setAliases(['first', 'second']);
    }
}",
            "<?php
use Symfony\\Component\\Console\\Input\\InputOption;

#[\\Symfony\\Component\\Console\\Attribute\\AsCommand(name: 'sunshine', description: 'Some description', aliases: ['first', 'second'], hidden: false)]
final class CallAllOptions extends \\Symfony\\Component\\Console\\Command\\Command
{
    public function configure()
    {
        $this
            ->setHelp('Some help text')
            ->addOption('option', 'o', InputOption::VALUE_NONE, 'Option description');
    }
}",
        );
    }

    /// extends an existing attribute and drops the emptied configure
    #[test]
    fn extends_an_existing_attribute_and_drops_the_emptied_configure() {
        check(
            "<?php
#[\\Symfony\\Component\\Console\\Attribute\\AsCommand(name: 'sunshine')]
final class Hybrid extends \\Symfony\\Component\\Console\\Command\\Command
{
    public function configure()
    {
        $this->setDescription('rising above');
        $this->setHidden(true);
    }
}",
            "<?php
#[\\Symfony\\Component\\Console\\Attribute\\AsCommand(name: 'sunshine', description: 'rising above', hidden: true)]
final class Hybrid extends \\Symfony\\Component\\Console\\Command\\Command
{
}",
        );
    }

    /// drops a configure left with a parent call and the attribute already set
    #[test]
    fn drops_a_configure_left_with_a_parent_call_and_the_attribute_already_set() {
        check(
            "<?php
use Symfony\\Component\\Console\\Attribute\\AsCommand;
use Symfony\\Component\\Console\\Command\\Command;

#[AsCommand(
    name: 'app:accounting',
)]
class DoNotReAdd extends Command
{

    protected function configure(): void
    {
        parent::configure();

        $this->setName('app:accounting');
    }
}",
            "<?php
use Symfony\\Component\\Console\\Attribute\\AsCommand;
use Symfony\\Component\\Console\\Command\\Command;

#[AsCommand(
    name: 'app:accounting',
)]
class DoNotReAdd extends Command
{
}",
        );
    }

    /// keeps an emptied configure overriding a project parent
    #[test]
    fn keeps_an_emptied_configure_overriding_a_project_parent() {
        check(
            "<?php
abstract class AbstractCommand extends \\Symfony\\Component\\Console\\Command\\Command
{
}

#[\\Symfony\\Component\\Console\\Attribute\\AsCommand(name: 'sunshine')]
final class ChildCommand extends AbstractCommand
{
    public function configure()
    {
        $this->setDescription('Child');
    }
}",
            "<?php
abstract class AbstractCommand extends \\Symfony\\Component\\Console\\Command\\Command
{
}

#[\\Symfony\\Component\\Console\\Attribute\\AsCommand(name: 'sunshine', description: 'Child')]
final class ChildCommand extends AbstractCommand
{
    public function configure()
    {
    }
}",
        );
    }

    /// leaves a command with a runtime name untouched
    #[test]
    fn leaves_a_command_with_a_runtime_name_untouched() {
        check(
            "<?php
use Symfony\\Component\\Console\\Command\\Command;

final class SkipNonConstantNameCommand extends Command
{
    protected function configure(): void
    {
        $this->setName($this->commandName);
        $this->setDescription('Some description');
    }
}",
            "<?php
use Symfony\\Component\\Console\\Command\\Command;

final class SkipNonConstantNameCommand extends Command
{
    protected function configure(): void
    {
        $this->setName($this->commandName);
        $this->setDescription('Some description');
    }
}",
        );
    }
}
