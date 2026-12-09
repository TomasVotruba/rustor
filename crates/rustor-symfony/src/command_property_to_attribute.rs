//! Moves the static $defaultName and $defaultDescription of a console command, deprecated in Symfony 6.1, to the
//! #[AsCommand] attribute.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Arena, Attribute, Node, StmtClass};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::doctrineannotation::{append_groups, parse_attribute};
use rustor_base::rule::internal::nodeutil::attributes;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, token_text};
use rustor_base::rule::internal::objecttype::Resolver;
use rustor_base::rule::internal::symfony::{AS_COMMAND_ATTRIBUTE, is_command, print_node};

/// Turns `public static $defaultName = 'run';` into `#[AsCommand(name: 'run')]`, with $defaultDescription as
/// `description`. A command already carrying #[AsCommand] with positional, name or description arguments, or reading
/// the properties itself, stays untouched.
#[derive(Default)]
pub struct CommandPropertyToAttribute {
    class_registry: Option<Arc<Registry>>,
}

impl CommandPropertyToAttribute {
    pub fn new() -> Self {
        Self::default()
    }

    /// Sees commands extending Command through collected classes.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        CommandPropertyToAttribute {
            class_registry: Some(class_registry),
        }
    }
}

/// What to do with one command class.
struct Plan {
    /// The attribute to merge the arguments into, by address; none adds a new attribute.
    existing: Option<usize>,
    arguments: Vec<String>,
    removed: Vec<usize>,
}

impl Rule for CommandPropertyToAttribute {
    fn name(&self) -> &'static str {
        "command-property-to-attribute"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut plans: HashMap<usize, Plan> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            inspect(tree, &mut |node| {
                if let Node::StmtClass(class) = node
                    && is_command(class, &resolver)
                    && let Some(plan) = plan(class)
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
            if let Some(plan) = plans.remove(&node_address(node)) {
                apply_plan(arena, node, plan);
            }
            true
        });
        true
    }
}

fn plan(class: &StmtClass<'_>) -> Option<Plan> {
    let (name_property, name_expr) = find_property(class, "$defaultName")?;
    if reads_properties(class) {
        return None;
    }
    let mut removed = vec![name_property];
    let mut arguments = vec![format!("name: {}", printed(name_expr))];
    if let Some((description_property, description_expr)) = find_property(class, "$defaultDescription") {
        removed.push(description_property);
        arguments.push(format!("description: {}", printed(description_expr)));
    }
    let existing = attributes(class.attr_groups.as_deref().unwrap_or_default(), AS_COMMAND_ATTRIBUTE);
    match existing.as_slice() {
        [] => Some(Plan {
            existing: None,
            arguments,
            removed,
        }),
        [attribute] => {
            merged_arguments(attribute, &mut arguments)?;
            Some(Plan {
                existing: Some(std::ptr::from_ref(&attribute.attributes) as usize),
                arguments,
                removed,
            })
        }
        _ => None,
    }
}

fn apply_plan<'a>(arena: &'a Arena, node: &mut Node<'a>, plan: Plan) {
    let text = format!("\\{AS_COMMAND_ATTRIBUTE}({})", plan.arguments.join(", "));
    let Some(mut group) = parse_attribute(arena, &text) else {
        return;
    };
    match plan.existing {
        Some(address) => {
            let Node::AttributeGroup(parsed_group) = &mut group else {
                return;
            };
            let Some(Node::Attribute(parsed)) = parsed_group.attrs.as_mut().and_then(|attrs| attrs.first_mut()) else {
                return;
            };
            let Node::StmtClass(class) = node else {
                return;
            };
            let Some(attribute) = attribute_mut(class, address) else {
                return;
            };
            attribute.open_parenthesis_tkn = parsed.open_parenthesis_tkn;
            attribute.args = parsed.args.take();
            attribute.separator_tkns = parsed.separator_tkns.take();
            attribute.close_parenthesis_tkn = parsed.close_parenthesis_tkn;
        }
        None => append_groups(arena, node, vec![group]),
    }
    if let Node::StmtClass(class) = node
        && let Some(statements) = class.stmts.as_mut()
    {
        statements.retain(|statement| !plan.removed.contains(&node_address(statement)));
    }
}

/// The attribute of the class at the address of its attributes.
pub(super) fn attribute_mut<'t, 'a>(class: &'t mut StmtClass<'a>, address: usize) -> Option<&'t mut Attribute<'a>> {
    for group in class.attr_groups.iter_mut().flatten() {
        let Node::AttributeGroup(group) = group else {
            continue;
        };
        for attribute in group.attrs.iter_mut().flatten() {
            if let Node::Attribute(attribute) = attribute
                && std::ptr::from_ref(&attribute.attributes) as usize == address
            {
                return Some(attribute);
            }
        }
    }
    None
}

/// A property with a default value, declared on its own: the property list's address and the default.
fn find_property<'t, 'a>(class: &'t StmtClass<'a>, name: &str) -> Option<(usize, &'t Node<'a>)> {
    for statement in class.stmts.iter().flatten() {
        let Node::StmtPropertyList(list) = statement else {
            continue;
        };
        let [Node::StmtProperty(property)] = list.props.as_deref().unwrap_or_default() else {
            continue;
        };
        let Some(expr) = property.expr.as_ref() else {
            continue;
        };
        if let Some(variable @ Node::ExprVariable(_)) = property.var.as_ref()
            && token_text(variable) == name
        {
            return Some((node_address(statement), expr));
        }
    }
    None
}

/// Whether the class makes a static fetch of either property.
fn reads_properties(class: &StmtClass<'_>) -> bool {
    let mut found = false;
    for statement in class.stmts.iter().flatten() {
        inspect(statement, &mut |node| {
            if let Node::ExprStaticPropertyFetch(fetch) = node {
                let name = fetch.prop.as_ref().map(token_text).unwrap_or_default();
                found = found || name == "$defaultName" || name == "$defaultDescription";
            }
            !found
        });
    }
    found
}

/// Appends the arguments of an existing attribute, which must be all named and name neither.
fn merged_arguments(attribute: &Attribute<'_>, arguments: &mut Vec<String>) -> Option<()> {
    for argument_node in attribute.args.iter().flatten() {
        let Node::Argument(argument) = argument_node else {
            return None;
        };
        let name = token_text(argument.name.as_ref()?);
        if name == "name" || name == "description" {
            return None;
        }
        arguments.push(print_node(argument_node).trim().to_string());
    }
    Some(())
}

fn printed(expr: &Node<'_>) -> String {
    print_node(expr).trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::CommandPropertyToAttribute;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&CommandPropertyToAttribute::new(), source, expected);
    }

    #[test]
    fn moves_name_and_description_to_the_attribute() {
        check(
            "<?php
namespace App;

class SunshineCommand extends \\Symfony\\Component\\Console\\Command\\Command
{
    /** @var string|null */
    public static $defaultName = 'sunshine';

    /** @var string|null */
    public static $defaultDescription = 'Let the sun shine!';
}",
            "<?php
namespace App;

#[\\Symfony\\Component\\Console\\Attribute\\AsCommand(name: 'sunshine', description: 'Let the sun shine!')]
class SunshineCommand extends \\Symfony\\Component\\Console\\Command\\Command
{
}",
        );
    }

    #[test]
    fn keeps_a_constant_expression_as_written() {
        check(
            "<?php
class WithConstantInName extends \\Symfony\\Component\\Console\\Command\\Command
{
    private const NAME = 'infix';

    public static $defaultName = 'start' . self::NAME;
}",
            "<?php
#[\\Symfony\\Component\\Console\\Attribute\\AsCommand(name: 'start' . self::NAME)]
class WithConstantInName extends \\Symfony\\Component\\Console\\Command\\Command
{
    private const NAME = 'infix';
}",
        );
    }

    #[test]
    fn prepends_the_name_to_an_existing_attribute() {
        check(
            "<?php
use Symfony\\Component\\Console\\Attribute\\AsCommand;

#[AsCommand(hidden: true)]
class HiddenCommand extends \\Symfony\\Component\\Console\\Command\\Command
{
    protected static $defaultName = 'hidden';
}",
            "<?php
use Symfony\\Component\\Console\\Attribute\\AsCommand;

#[AsCommand(name: 'hidden', hidden: true)]
class HiddenCommand extends \\Symfony\\Component\\Console\\Command\\Command
{
}",
        );
    }

    #[test]
    fn leaves_a_command_with_a_named_attribute_untouched() {
        let source = "<?php
#[\\Symfony\\Component\\Console\\Attribute\\AsCommand('sunshine')]
class SkipCommandWithAttributeNameSet extends \\Symfony\\Component\\Console\\Command\\Command
{
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_class_outside_the_console_untouched() {
        let source = "<?php
class SomeClass
{
    public static $defaultName = 'sunshine';
}";
        check(source, source);
    }
}
