//! Turns the Symfony 2.5 deprecated `addViolationAt()` into the `buildViolation()` builder - port of rector-symfony's
//! AddViolationToBuildViolationRector.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Arena, Argument, Node};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::carboncall::method_call;
use rustor_base::rule::internal::classscope::Kind;
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{clone, replace};
use rustor_base::rule::internal::objecttype::{self, Resolver, Scope};
use rustor_base::rule::internal::symfony::{is_identifier, positional_argument};

const EXECUTION_CONTEXT_INTERFACE: &str = "Symfony\\Component\\Validator\\Context\\ExecutionContextInterface";
const CONSTRAINT_VALIDATOR: &str = "Symfony\\Component\\Validator\\ConstraintValidator";

/// The builder calls for the 4th to 6th argument.
const OPTIONAL_SETTERS: [&str; 3] = ["setInvalidValue", "setPlural", "setCode"];

/// Rewrites `$context->addViolationAt($path, $message, $parameters, $invalidValue, $plural, $code)` to
/// `$context->buildViolation($message)->atPath($path)->setParameter(...)...->addViolation()`, on a receiver proven
/// to be an ExecutionContextInterface: a typed one, or the `$this->context` a ConstraintValidator subclass inherits.
#[derive(Default)]
pub struct AddViolationToBuildViolation {
    class_registry: Option<Arc<Registry>>,
}

impl AddViolationToBuildViolation {
    pub fn new() -> Self {
        Self::default()
    }

    /// Also resolves class hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        AddViolationToBuildViolation {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for AddViolationToBuildViolation {
    fn name(&self) -> &'static str {
        "add-violation-to-build-violation"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut replacements: HashMap<usize, Node<'a>> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                let all_arguments = call.args.as_deref().unwrap_or_default();
                if !is_identifier(call.method.as_ref(), "addViolationAt") || all_arguments.len() < 2 {
                    return;
                }
                let Some(arguments) = positional_arguments(all_arguments) else {
                    return;
                };
                let Some(receiver) = call.var.as_ref() else {
                    return;
                };
                if !is_execution_context(&resolver, receiver, scope) {
                    return;
                }
                if let Some(replacement) = build_violation(arena, receiver, &arguments) {
                    replacements.insert(node_address(node), replacement);
                }
            });
        }
        if replacements.is_empty() {
            return false;
        }
        replace(root, &mut |node| replacements.remove(&node_address(node)));
        true
    }
}

fn positional_arguments<'t, 'a>(arguments: &'t [Node<'a>]) -> Option<Vec<&'t Argument<'a>>> {
    (0..arguments.len())
        .map(|index| positional_argument(arguments, index))
        .collect()
}

fn is_execution_context<'t, 'a>(resolver: &Resolver<'t, 'a, '_>, receiver: &Node<'_>, scope: &Scope<'t, 'a>) -> bool {
    if let Some(object_types) = resolver.object_types(receiver, scope) {
        return object_types.len() == 1 && resolver.is_subtype(&object_types[0], EXECUTION_CONTEXT_INTERFACE);
    }
    is_inherited_context(resolver, receiver, scope)
}

/// Whether the receiver is `$this->context` in a ConstraintValidator subclass that does not declare the property
/// itself, so it is the parent's ExecutionContextInterface.
fn is_inherited_context(resolver: &Resolver<'_, '_, '_>, receiver: &Node<'_>, scope: &Scope<'_, '_>) -> bool {
    let Node::ExprPropertyFetch(fetch) = receiver else {
        return false;
    };
    if !is_identifier(fetch.prop.as_ref(), "context") {
        return false;
    }
    let Some(Node::ExprVariable(variable)) = fetch.var.as_ref() else {
        return false;
    };
    if identifier_name(variable.name.as_ref()) != Some("$this") {
        return false;
    }
    let Some(Node::StmtClass(class)) = scope.class_like else {
        return false;
    };
    if scope.kind != Kind::Class || !resolver.is_subtype(&scope.class_name, CONSTRAINT_VALIDATOR) {
        return false;
    }
    for statement in class.stmts.iter().flatten() {
        match statement {
            Node::StmtPropertyList(typed) => {
                if typed
                    .props
                    .iter()
                    .flatten()
                    .any(|property| property_name(property) == "$context")
                {
                    return false;
                }
            }
            Node::StmtTraitUse(_) => return false,
            _ => {}
        }
    }
    true
}

fn property_name(property: &Node<'_>) -> String {
    let Node::StmtProperty(property) = property else {
        return String::new();
    };
    let Some(Node::ExprVariable(variable)) = property.var.as_ref() else {
        return String::new();
    };
    identifier_name(variable.name.as_ref())
        .unwrap_or_default()
        .to_lowercase()
}

fn build_violation<'a>(arena: &'a Arena, receiver: &Node<'a>, arguments: &[&Argument<'a>]) -> Option<Node<'a>> {
    let expr = |position: usize| arguments[position].expr.as_ref().map(|expr| clone(arena, expr));
    let mut chain = method_call(arena, clone(arena, receiver), "buildViolation", vec![expr(1)?]);
    chain = method_call(arena, chain, "atPath", vec![expr(0)?]);
    if let Some(Some(Node::ExprArray(parameters))) = arguments.get(2).map(|argument| argument.expr.as_ref()) {
        for item in parameters.items.iter().flatten() {
            let Node::ExprArrayItem(item) = item else {
                continue;
            };
            let (Some(key), Some(value)) = (item.key.as_ref(), item.val.as_ref()) else {
                continue;
            };
            chain = method_call(
                arena,
                chain,
                "setParameter",
                vec![clone(arena, key), clone(arena, value)],
            );
        }
    }
    for (index, setter) in OPTIONAL_SETTERS.iter().enumerate() {
        let position = index + 3;
        if position < arguments.len() {
            chain = method_call(arena, chain, setter, vec![expr(position)?]);
        }
    }
    Some(method_call(arena, chain, "addViolation", Vec::new()))
}

#[cfg(test)]
mod tests {
    use super::AddViolationToBuildViolation;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&AddViolationToBuildViolation::new(), source, expected);
    }

    #[test]
    fn builds_the_violation_on_a_typed_context() {
        check(
            "<?php
use Symfony\\Component\\Validator\\Context\\ExecutionContextInterface;

function run(ExecutionContextInterface $context)
{
    $context->addViolationAt('property', 'The value is invalid.');
}",
            "<?php
use Symfony\\Component\\Validator\\Context\\ExecutionContextInterface;

function run(ExecutionContextInterface $context)
{
    $context->buildViolation('The value is invalid.')->atPath('property')->addViolation();
}",
        );
    }

    #[test]
    fn leaves_a_class_that_is_no_validator_untouched() {
        let source = "<?php
class SkipDifferentObject
{
    public function validate()
    {
        $this->context->addViolationAt('property', 'The value is invalid.');
    }
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_redeclared_context_property_untouched() {
        let source = "<?php
class OwnContext extends \\Symfony\\Component\\Validator\\ConstraintValidator
{
    private $context;

    public function validate()
    {
        $this->context->addViolationAt('property', 'The value is invalid.');
    }
}";
        check(source, source);
    }
}
