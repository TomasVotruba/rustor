//! Renames the console Application::add() Symfony 7.4 deprecates to addCommand().

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::objecttype::{Resolver, walk};
use rustor_base::rule::internal::symfony::rename;

const CONSOLE_APPLICATION_CLASS: &str = "Symfony\\Component\\Console\\Application";
const FRAMEWORK_BUNDLE_APPLICATION_CLASS: &str = "Symfony\\Bundle\\FrameworkBundle\\Console\\Application";

/// Turns `$application->add($command)` and `parent::add($command)` into `addCommand()` when the add() reached is
/// the console Application's own.
pub struct ApplicationAddToAddCommand {
    class_registry: Option<Arc<Registry>>,
    collector: Option<Arc<Collector>>,
    /// Set when the project's FrameworkBundle Application overrides addCommand() too (7.4 and later); before, the
    /// console one would skip registering the bundle commands.
    framework_bundle_add_command: bool,
}

impl Default for ApplicationAddToAddCommand {
    fn default() -> Self {
        Self::new()
    }
}

impl ApplicationAddToAddCommand {
    pub fn new() -> Self {
        ApplicationAddToAddCommand {
            class_registry: None,
            collector: None,
            framework_bundle_add_command: true,
        }
    }

    /// Resolves classes declared in other files, renaming on the FrameworkBundle Application only when
    /// framework_bundle_add_command is set.
    pub fn with_registry(
        class_registry: Arc<Registry>,
        collector: Arc<Collector>,
        framework_bundle_add_command: bool,
    ) -> Self {
        ApplicationAddToAddCommand {
            class_registry: Some(class_registry),
            collector: Some(collector),
            framework_bundle_add_command,
        }
    }

    /// Whether add() on the class is the console Application's: the class is it, or extends it through scanned
    /// classes that neither declare add() nor use a trait.
    fn reaches_symfony_add(&self, collector: &Collector, class: &str) -> bool {
        let mut seen = HashSet::new();
        let mut name = class.strip_prefix('\\').unwrap_or(class).to_string();
        while !name.is_empty() && seen.insert(name.to_lowercase()) {
            if name.eq_ignore_ascii_case(CONSOLE_APPLICATION_CLASS) {
                return true;
            }
            if name.eq_ignore_ascii_case(FRAMEWORK_BUNDLE_APPLICATION_CLASS) {
                return framework_bundle_reaches_symfony_add(collector, &name, self.framework_bundle_add_command);
            }
            if collector.method(&name, "add").is_some() || collector.uses_traits(&name) != Some(false) {
                return false;
            }
            name = collector.parent(&name).unwrap_or_default().to_string();
        }
        false
    }
}

impl Rule for ApplicationAddToAddCommand {
    fn name(&self) -> &'static str {
        "application-add-to-add-command"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut calls = HashSet::new();
        {
            let local_collector;
            let collector = match self.collector.as_deref() {
                Some(collector) => collector,
                None => {
                    let mut collector = Collector::new();
                    collector.collect(root);
                    local_collector = collector;
                    &local_collector
                }
            };
            let resolver = Resolver::with_class_registry(root, self.class_registry.as_deref());
            walk(root, &mut |node, scope| {
                let (method, classes) = match node {
                    Node::ExprMethodCall(call) => (
                        call.method.as_ref(),
                        call.var.as_ref().and_then(|var| resolver.object_types(var, scope)),
                    ),
                    Node::ExprStaticCall(call) => (
                        call.call.as_ref(),
                        call.class.as_ref().and_then(|class| resolver.class_types(class, scope)),
                    ),
                    _ => return,
                };
                if !identifier_name(method).is_some_and(|name| name.eq_ignore_ascii_case("add")) {
                    return;
                }
                let Some(classes) = classes.filter(|classes| !classes.is_empty()) else {
                    return;
                };
                if classes.iter().all(|class| self.reaches_symfony_add(collector, class)) {
                    calls.insert(node_address(node));
                }
            });
        }
        if calls.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            if calls.contains(&node_address(node)) {
                match node {
                    Node::ExprMethodCall(call) => {
                        if let Some(method) = call.method.as_mut() {
                            rename(arena, method, "addCommand");
                        }
                    }
                    Node::ExprStaticCall(call) => {
                        if let Some(method) = call.call.as_mut() {
                            rename(arena, method, "addCommand");
                        }
                    }
                    _ => {}
                }
            }
            true
        });
        true
    }
}

/// Reads a scanned FrameworkBundle Application the way Rector reflects it: an add() of its own needs an
/// addCommand() of its own too (7.4 and later), or the console one would skip registering the bundle commands. An
/// unscanned one falls back to the installed version.
fn framework_bundle_reaches_symfony_add(collector: &Collector, name: &str, installed_add_command: bool) -> bool {
    if collector.uses_traits(name) != Some(false) {
        return installed_add_command;
    }
    let declares = |method: &str| {
        collector
            .declaring_class(name, method)
            .unwrap_or_default()
            .eq_ignore_ascii_case(name)
    };
    !declares("add") || declares("addCommand")
}

#[cfg(test)]
mod tests {
    use php_parser::ast::Arena;
    use php_parser::version::Version;
    use php_parser::visitor::printer::Printer;
    use php_parser::{Config, parse};

    use super::ApplicationAddToAddCommand;
    use rustor_base::rector::{FileContext, Rule};

    fn apply_and_print(rule: &ApplicationAddToAddCommand, source: &str) -> String {
        let arena = Arena::new();
        let config = Config {
            version: Some(Version::new(8, 4)),
        };
        let result = parse(&arena, source.as_bytes(), config).expect("supported version");
        assert!(result.errors.is_empty(), "parse errors: {:?}", result.errors);
        let mut root = result.root.expect("root node");
        let context = FileContext::new(&arena, &mut root);
        let before = print(&root);
        let changed = rule.apply(&mut root, &context);
        let after = print(&root);
        assert!(
            changed || before == after,
            "the rule changed the tree but reported no change"
        );
        after
    }

    fn print(root: &php_parser::ast::Node<'_>) -> String {
        let mut printer = Printer::new(Vec::new());
        printer.print(root).expect("print");
        String::from_utf8(printer.into_inner()).expect("utf-8")
    }

    /// Go's `NewWithRegistry(nil, nil, flag)`.
    fn with_flag(framework_bundle_add_command: bool) -> ApplicationAddToAddCommand {
        ApplicationAddToAddCommand {
            class_registry: None,
            collector: None,
            framework_bundle_add_command,
        }
    }

    fn check(source: &str, expected: &str) {
        let actual = apply_and_print(&ApplicationAddToAddCommand::new(), source);
        assert_eq!(actual, expected, "\nexpected:\n{expected}\n\ngot:\n{actual}");
    }

    #[test]
    fn renames_add_on_a_console_application() {
        check(
            r#"<?php
use Symfony\Component\Console\Application;
use Symfony\Component\Console\Command\Command;
final class AddCall
{
    public function run(Application $application, Command $command)
    {
        $application->add($command);
    }
}"#,
            r#"<?php
use Symfony\Component\Console\Application;
use Symfony\Component\Console\Command\Command;
final class AddCall
{
    public function run(Application $application, Command $command)
    {
        $application->addCommand($command);
    }
}"#,
        );
    }

    #[test]
    fn renames_add_on_a_subclass_and_parent_add_in_an_override() {
        check(
            r#"<?php
use Symfony\Component\Console\Application;
use Symfony\Component\Console\Command\Command;
final class Registering extends Application
{
    public function register(Command $command)
    {
        $this->add($command);
    }
}
final class Overriding extends Application
{
    public function add(Command $command): ?Command
    {
        return parent::add($command);
    }

    public function register(Command $command)
    {
        $this->add($command);
    }
}"#,
            r#"<?php
use Symfony\Component\Console\Application;
use Symfony\Component\Console\Command\Command;
final class Registering extends Application
{
    public function register(Command $command)
    {
        $this->addCommand($command);
    }
}
final class Overriding extends Application
{
    public function add(Command $command): ?Command
    {
        return parent::addCommand($command);
    }

    public function register(Command $command)
    {
        $this->add($command);
    }
}"#,
        );
    }

    #[test]
    fn leaves_add_of_a_subclass_overriding_it_and_of_other_objects_untouched() {
        check(
            r#"<?php
use Symfony\Component\Console\Application;
use Symfony\Component\Console\Command\Command;
class OverridingApplication extends Application
{
    public function add(Command $command): ?Command
    {
        return parent::add($command);
    }
}
final class ChildApplication extends OverridingApplication
{
}
function run(ChildApplication $application, \ArrayObject $collection, Command $command)
{
    $application->add($command);
    $collection->add($command);
}"#,
            r#"<?php
use Symfony\Component\Console\Application;
use Symfony\Component\Console\Command\Command;
class OverridingApplication extends Application
{
    public function add(Command $command): ?Command
    {
        return parent::addCommand($command);
    }
}
final class ChildApplication extends OverridingApplication
{
}
function run(ChildApplication $application, \ArrayObject $collection, Command $command)
{
    $application->add($command);
    $collection->add($command);
}"#,
        );
    }

    #[test]
    fn framework_bundle_application() {
        let source = r#"<?php
use Symfony\Bundle\FrameworkBundle\Console\Application;
function run(Application $application, $command)
{
    $application->add($command);
}"#;
        for (framework_bundle_add_command, expected) in [
            (true, source.replacen("->add(", "->addCommand(", 1)),
            (false, source.to_string()),
        ] {
            let rule = with_flag(framework_bundle_add_command);
            let actual = apply_and_print(&rule, source);
            assert_eq!(
                actual, expected,
                "framework_bundle_add_command {framework_bundle_add_command}"
            );
        }
    }

    #[test]
    fn scanned_framework_bundle_application() {
        let call = r#"
function run(\Symfony\Bundle\FrameworkBundle\Console\Application $application, $command)
{
    $application->add($command);
}"#;
        for (name, methods, framework_bundle_add_command, renamed) in [
            (
                "overrides add() and addCommand()",
                "public function add($command) {} public function addCommand($command) {}",
                false,
                true,
            ),
            ("overrides add() only", "public function add($command) {}", true, false),
            ("overrides neither", "", false, true),
        ] {
            let source = format!(
                "<?php
namespace Symfony\\Bundle\\FrameworkBundle\\Console {{
    class Application extends \\Symfony\\Component\\Console\\Application {{ {methods} }}
}}
namespace App {{{call}
}}"
            );
            let expected = if renamed {
                source.replacen("->add(", "->addCommand(", 1)
            } else {
                source.clone()
            };
            let rule = with_flag(framework_bundle_add_command);
            let actual = apply_and_print(&rule, &source);
            assert_eq!(actual, expected, "{name}");
        }
    }
}
