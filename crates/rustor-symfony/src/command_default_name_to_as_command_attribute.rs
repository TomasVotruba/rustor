//! Moves a console command's getDefaultName() and getDefaultDescription() into an #[AsCommand] attribute, as
//! Symfony 7.3 deprecates the static methods.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Node, StmtClass, StmtClassMethod};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::doctrineannotation::{append_groups, parse_attribute};
use rustor_base::rule::internal::nodeutil::{has_attribute, identifier_name};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::objecttype::Resolver;
use rustor_base::rule::internal::samefile::find_method;
use rustor_base::rule::internal::symfony::{
    AS_COMMAND_ATTRIBUTE, is_command, is_constant_expression, set_leading, space,
};

/// Turns `getDefaultName()`/`getDefaultDescription()` methods returning a constant expression into
/// `#[AsCommand(name: ..., description: ...)]` on a Command subclass.
///
/// Unlike Rector, a class already carrying #[AsCommand] is left alone, as is a method whose body is more than the
/// return of a constant expression.
#[derive(Default)]
pub struct CommandDefaultNameToAsCommandAttribute {
    class_registry: Option<Arc<Registry>>,
}

impl CommandDefaultNameToAsCommandAttribute {
    pub fn new() -> Self {
        Self::default()
    }

    /// Proves a class extends Command through project classes.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        CommandDefaultNameToAsCommandAttribute {
            class_registry: Some(class_registry),
        }
    }
}

/// The methods whose returned constant moves into the attribute, as lowercased names, name first.
type Moved = Vec<&'static str>;

impl Rule for CommandDefaultNameToAsCommandAttribute {
    fn name(&self) -> &'static str {
        "command-default-name-to-as-command-attribute"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut classes: HashMap<usize, Moved> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            inspect(tree, &mut |node| {
                let Node::StmtClass(class) = node else {
                    return true;
                };
                if !is_command(class, &resolver)
                    || has_attribute(class.attr_groups.as_deref().unwrap_or_default(), AS_COMMAND_ATTRIBUTE)
                {
                    return true;
                }
                let moved: Moved = ["getdefaultname", "getdefaultdescription"]
                    .into_iter()
                    .filter(|method| returned_constant(find_method(Some(class), method)).is_some())
                    .collect();
                if !moved.is_empty() {
                    classes.insert(node_address(node), moved);
                }
                true
            });
        }
        if classes.is_empty() {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Some(moved) = classes.get(&node_address(node)) else {
                return true;
            };
            let arguments: Vec<&str> = moved
                .iter()
                .map(|method| {
                    if *method == "getdefaultname" {
                        "name: null"
                    } else {
                        "description: null"
                    }
                })
                .collect();
            let Some(mut group) =
                parse_attribute(arena, &format!("\\{AS_COMMAND_ATTRIBUTE}({})", arguments.join(", ")))
            else {
                return true;
            };
            let Node::StmtClass(class) = node else {
                return true;
            };
            changed = true;
            let values = take_values(class, moved);
            if values.len() != moved.len() {
                return true;
            }
            if let Node::AttributeGroup(typed) = &mut group
                && let Some(Node::Attribute(attribute)) = typed.attrs.as_mut().and_then(|attrs| attrs.first_mut())
            {
                for (argument, mut value) in attribute.args.iter_mut().flatten().zip(values) {
                    if let Node::Argument(argument) = argument {
                        set_leading(arena, &mut value, space(arena));
                        argument.expr = Some(value);
                    }
                }
            }
            append_groups(arena, node, vec![group]);
            true
        });
        changed
    }
}

/// The returned expression when the method's body is a sole return of a constant expression.
fn returned_constant<'t, 'a>(method: Option<&'t StmtClassMethod<'a>>) -> Option<&'t Node<'a>> {
    let Some(Node::StmtStmtList(body)) = method?.stmt.as_ref() else {
        return None;
    };
    let [Node::StmtReturn(returned)] = body.stmts.as_deref().unwrap_or_default() else {
        return None;
    };
    returned.expr.as_ref().filter(|expr| is_constant_expression(expr))
}

/// Removes the moved methods from the class, handing back their returned values in order.
fn take_values<'a>(class: &mut StmtClass<'a>, moved: &[&str]) -> Vec<Node<'a>> {
    let mut values = Vec::new();
    let Some(statements) = class.stmts.as_mut() else {
        return values;
    };
    for method_name in moved {
        let Some(index) = statements.iter().position(|statement| {
            matches!(statement, Node::StmtClassMethod(method)
                if identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case(method_name)))
        }) else {
            continue;
        };
        let removed = statements.remove(index);
        if let Node::StmtClassMethod(method) = removed
            && let Some(Node::StmtStmtList(body)) = method.stmt.as_mut()
            && let Some(Node::StmtReturn(returned)) = body.stmts.as_mut().and_then(|statements| statements.first_mut())
            && let Some(value) = returned.expr.take()
        {
            values.push(value);
        }
    }
    values
}

#[cfg(test)]
mod tests {
    use super::CommandDefaultNameToAsCommandAttribute;
    use rustor_base::testing::assert_rule;

    /// moves the default name and description into the attribute
    #[test]
    fn moves_the_default_name_and_description_into_the_attribute() {
        assert_rule(
            &CommandDefaultNameToAsCommandAttribute::new(),
            "<?php
use Symfony\\Component\\Console\\Command\\Command;
final class SomeCommand extends Command
{
    public static function getDefaultName(): string
    {
        return 'app:some-command';
    }
    public static function getDefaultDescription(): string
    {
        return 'This is some command description';
    }
}",
            "<?php
use Symfony\\Component\\Console\\Command\\Command;
#[\\Symfony\\Component\\Console\\Attribute\\AsCommand(name: 'app:some-command', description: 'This is some command description')]
final class SomeCommand extends Command
{
}",
        );
    }

    /// moves the name alone below a docblock
    #[test]
    fn moves_the_name_alone_below_a_docblock() {
        assert_rule(
            &CommandDefaultNameToAsCommandAttribute::new(),
            "<?php
use Symfony\\Component\\Console\\Command\\Command;
/**
 * Runs things.
 */
final class SomeCommand extends Command
{
    private const NAME = 'app:run';

    public static function getDefaultName(): string
    {
        return self::NAME;
    }
}",
            "<?php
use Symfony\\Component\\Console\\Command\\Command;
/**
 * Runs things.
 */
#[\\Symfony\\Component\\Console\\Attribute\\AsCommand(name: self::NAME)]
final class SomeCommand extends Command
{
    private const NAME = 'app:run';
}",
        );
    }

    /// leaves a computed default name untouched
    #[test]
    fn leaves_a_computed_default_name_untouched() {
        assert_rule(
            &CommandDefaultNameToAsCommandAttribute::new(),
            "<?php
use Symfony\\Component\\Console\\Command\\Command;
final class SomeCommand extends Command
{
    public static function getDefaultName(): string
    {
        return sprintf('app:%s', 'run');
    }
}",
            "<?php
use Symfony\\Component\\Console\\Command\\Command;
final class SomeCommand extends Command
{
    public static function getDefaultName(): string
    {
        return sprintf('app:%s', 'run');
    }
}",
        );
    }

    /// leaves a command already carrying the attribute untouched
    #[test]
    fn leaves_a_command_already_carrying_the_attribute_untouched() {
        assert_rule(
            &CommandDefaultNameToAsCommandAttribute::new(),
            "<?php
use Symfony\\Component\\Console\\Attribute\\AsCommand;
use Symfony\\Component\\Console\\Command\\Command;
#[AsCommand(name: 'app:run')]
final class SomeCommand extends Command
{
    public static function getDefaultDescription(): string
    {
        return 'Runs';
    }
}",
            "<?php
use Symfony\\Component\\Console\\Attribute\\AsCommand;
use Symfony\\Component\\Console\\Command\\Command;
#[AsCommand(name: 'app:run')]
final class SomeCommand extends Command
{
    public static function getDefaultDescription(): string
    {
        return 'Runs';
    }
}",
        );
    }

    /// leaves a class of another parent untouched
    #[test]
    fn leaves_a_class_of_another_parent_untouched() {
        assert_rule(
            &CommandDefaultNameToAsCommandAttribute::new(),
            "<?php
final class SomeCommand extends Other
{
    public static function getDefaultName(): string
    {
        return 'app:run';
    }
}",
            "<?php
final class SomeCommand extends Other
{
    public static function getDefaultName(): string
    {
        return 'app:run';
    }
}",
        );
    }
}
