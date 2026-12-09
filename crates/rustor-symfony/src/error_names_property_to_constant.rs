//! Turns the static $errorNames property of a validator constraint, deprecated in Symfony 6.1, into the ERROR_NAMES
//! constant.

use std::sync::Arc;

use php_parser::ast::{Arena, Node, StmtClass, StmtPropertyList};
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classmember::parse_members;
use rustor_base::rule::internal::nodeutil::{identifier_name, move_leading_trivia};
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token, replace, set_leading_trivia};
use rustor_base::rule::internal::symfony::{class_constant, print_node};

const CONSTRAINT_CLASS: &str = "Symfony\\Component\\Validator\\Constraint";
const CONSTRAINTS_NAMESPACE: &str = "Symfony\\Component\\Validator\\Constraints\\";

/// Replaces `protected static $errorNames = [...]` with `protected const ERROR_NAMES = [...]`, and a `$errorNames`
/// static fetch inside a constraint with `Parent::ERROR_NAMES`.
///
/// A class counts as a constraint when it extends Constraint or a Symfony constraint directly, or reaches Constraint
/// through collected classes.
#[derive(Default)]
pub struct ErrorNamesPropertyToConstant {
    class_registry: Option<Arc<Registry>>,
}

impl ErrorNamesPropertyToConstant {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves the constraint ancestry against project-wide data.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        ErrorNamesPropertyToConstant {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for ErrorNamesPropertyToConstant {
    fn name(&self) -> &'static str {
        "error-names-property-to-constant"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let local;
        let class_registry = match self.class_registry.as_deref() {
            Some(class_registry) => class_registry,
            None => {
                let mut registry = Registry::new();
                registry.collect(root);
                local = registry;
                &local
            }
        };
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            let Some(extends) = class.extends.as_ref() else {
                return true;
            };
            let parent_name = resolved_name(extends).unwrap_or_default();
            let parent_name = parent_name.strip_prefix('\\').unwrap_or(parent_name);
            let class_name = attributes_resolved_name(&class.attributes).unwrap_or_default();
            if !is_constraint(class_name, parent_name, class_registry) {
                return true;
            }
            changed |= replace_fetches(arena, class, parent_name);
            changed |= replace_property(arena, class);
            true
        });
        changed
    }
}

fn is_constraint(class_name: &str, parent_name: &str, class_registry: &Registry) -> bool {
    if parent_name.eq_ignore_ascii_case(CONSTRAINT_CLASS) {
        return true;
    }
    if let Some(short_name) = parent_name.strip_prefix(CONSTRAINTS_NAMESPACE)
        && !short_name.contains('\\')
    {
        return !short_name.ends_with("Validator") && !short_name.starts_with("GroupSequence");
    }
    !class_name.is_empty() && class_registry.is_subtype_of(class_name, CONSTRAINT_CLASS)
}

/// Turns every `X::$errorNames` in the class body into a fetch of the parent's constant.
fn replace_fetches<'a>(arena: &'a Arena, class: &mut StmtClass<'a>, parent_name: &str) -> bool {
    let mut changed = false;
    for statement in class.stmts.iter_mut().flatten() {
        replace(statement, &mut |node| {
            let Node::ExprStaticPropertyFetch(fetch) = node else {
                return None;
            };
            if !is_error_names(fetch.prop.as_ref()) {
                return None;
            }
            let mut constant = class_constant(arena, parent_name, "ERROR_NAMES");
            move_leading_trivia(arena, node, &mut constant);
            changed = true;
            Some(constant)
        });
    }
    changed
}

fn is_error_names(prop: Option<&Node<'_>>) -> bool {
    match prop {
        Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()) == Some("$errorNames"),
        _ => false,
    }
}

/// Swaps the first static $errorNames property for the constant, keeping its docblock and visibility.
fn replace_property<'a>(arena: &'a Arena, class: &mut StmtClass<'a>) -> bool {
    let Some(statements) = class.stmts.as_mut() else {
        return false;
    };
    for statement in statements.iter_mut() {
        let Node::StmtPropertyList(property_list) = &*statement else {
            continue;
        };
        let properties = property_list.props.as_deref().unwrap_or_default();
        if properties.len() != 1 || !has_modifier(property_list, "static") {
            continue;
        }
        let Node::StmtProperty(property) = &properties[0] else {
            continue;
        };
        if !is_error_names(property.var.as_ref()) {
            continue;
        }
        let Some(expr) = property.expr.as_ref() else {
            return false;
        };
        let mut parts: std::vec::Vec<String> = property_list
            .modifiers
            .iter()
            .flatten()
            .filter_map(|modifier| match modifier {
                Node::Identifier(_) => identifier_name(Some(modifier)),
                _ => None,
            })
            .filter(|modifier| !modifier.eq_ignore_ascii_case("static"))
            .map(str::to_string)
            .collect();
        parts.push(format!("const ERROR_NAMES = {};", print_node(expr).trim()));
        let code = parts.join(" ");
        let Some(mut members) = parse_members(arena, code.trim()) else {
            return false;
        };
        if members.len() != 1 {
            return false;
        }
        let Some(mut member) = members.pop() else {
            return false;
        };
        if let Some(leading) = leading_token(statement)
            && leading_token(&member).is_some()
        {
            set_leading_trivia(arena, &mut member, leading.free_floating);
        }
        *statement = member;
        return true;
    }
    false
}

fn has_modifier(property_list: &StmtPropertyList<'_>, name: &str) -> bool {
    property_list.modifiers.iter().flatten().any(|modifier| {
        matches!(modifier, Node::Identifier(_))
            && identifier_name(Some(modifier)).is_some_and(|modifier| modifier.eq_ignore_ascii_case(name))
    })
}

#[cfg(test)]
mod tests {
    use super::ErrorNamesPropertyToConstant;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&ErrorNamesPropertyToConstant::new(), source, expected);
    }

    #[test]
    fn turns_the_static_property_into_a_constant() {
        check(
            "<?php
use Symfony\\Component\\Validator\\Constraints\\NotBlank;

final class ClassProperty extends NotBlank
{
    /**
     * @var string[]
     */
    protected static $errorNames = [];
}",
            "<?php
use Symfony\\Component\\Validator\\Constraints\\NotBlank;

final class ClassProperty extends NotBlank
{
    /**
     * @var string[]
     */
    protected const ERROR_NAMES = [];
}",
        );
    }

    #[test]
    fn turns_a_static_fetch_into_the_parent_constant() {
        check(
            "<?php
use Symfony\\Component\\Validator\\Constraints\\NotBlank;

final class Replace extends NotBlank
{
    public function run()
    {
        $message = NotBlank::$errorNames;
    }
}",
            "<?php
use Symfony\\Component\\Validator\\Constraints\\NotBlank;

final class Replace extends NotBlank
{
    public function run()
    {
        $message = \\Symfony\\Component\\Validator\\Constraints\\NotBlank::ERROR_NAMES;
    }
}",
        );
    }

    #[test]
    fn leaves_a_constraint_validator_untouched() {
        check(
            "<?php
use Symfony\\Component\\Validator\\Constraints\\NotBlankValidator;

final class SomeValidator extends NotBlankValidator
{
    protected static $errorNames = [];
}",
            "<?php
use Symfony\\Component\\Validator\\Constraints\\NotBlankValidator;

final class SomeValidator extends NotBlankValidator
{
    protected static $errorNames = [];
}",
        );
    }

    #[test]
    fn leaves_a_class_outside_the_validator_untouched() {
        check(
            "<?php
final class SomeClass extends Base
{
    protected static $errorNames = [];
}",
            "<?php
final class SomeClass extends Base
{
    protected static $errorNames = [];
}",
        );
    }
}
