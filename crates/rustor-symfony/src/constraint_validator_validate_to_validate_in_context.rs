//! Moves calls of a nested constraint validator to validateInContext(), as Symfony 8.1 does.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Argument, IntoNode, Node, StmtClass};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::positional_arguments;
use rustor_base::rule::internal::classscope::Kind;
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::localcallee::is_this;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::scope::{self, Scope};
use rustor_base::rule::internal::snippet::parse_expression;
use rustor_base::rule::internal::symfony::{append_to_list, is_name, rename};
use rustor_base::rule::internal::types::Types;

const CONSTRAINT_VALIDATOR_INTERFACE: &str = "Symfony\\Component\\Validator\\ConstraintValidatorInterface";
const CONSTRAINT_VALIDATOR: &str = "Symfony\\Component\\Validator\\ConstraintValidator";
const CONSTRAINT_VALIDATOR_TEST_CASE: &str = "Symfony\\Component\\Validator\\Test\\ConstraintValidatorTestCase";
const VALIDATOR_INTERFACE: &str = "Symfony\\Component\\Validator\\Validator\\ValidatorInterface";
const CONTEXTUAL_VALIDATOR: &str = "Symfony\\Component\\Validator\\Validator\\ContextualValidatorInterface";

/// Rewrites `$this->validator`, a ConstraintValidatorInterface: in a ConstraintValidator,
/// `$this->validator->validate($value, $constraint)` gets `$this->context` passed to validateInContext(); in a
/// ConstraintValidatorTestCase, validate() and validateInContext() on it become `$this->validate($value, $constraint)`.
#[derive(Default)]
pub struct ConstraintValidatorValidateToValidateInContext {
    class_registry: Option<Arc<Registry>>,
}

impl ConstraintValidatorValidateToValidateInContext {
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        ConstraintValidatorValidateToValidateInContext {
            class_registry: Some(class_registry),
        }
    }
}

#[derive(Clone, Copy)]
enum Change {
    ThisValidate,
    ValidateInContext,
}

impl Rule for ConstraintValidatorValidateToValidateInContext {
    fn name(&self) -> &'static str {
        "constraint-validator-validate-to-validate-in-context"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changes: HashMap<usize, Change> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = context.object_types(tree, self.class_registry.as_deref());
            scope::walk(tree, &mut |node, scope| {
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                let Some(fetch) = call.var.as_ref() else {
                    return;
                };
                if !is_this_validator_fetch(fetch) || scope.kind != Kind::Class {
                    return;
                }
                let Some(Node::StmtClass(class)) = scope.class_like else {
                    return;
                };
                let Some(name) = identifier_name(call.method.as_ref()) else {
                    return;
                };
                let arguments = call.args.as_deref().unwrap_or_default();
                if positional_arguments(arguments).is_none() {
                    return;
                }
                let test_case = resolver.is_subtype(&scope.class_name, CONSTRAINT_VALIDATOR_TEST_CASE);
                if !is_constraint_validator_property(fetch, class, scope, test_case, &resolver) {
                    return;
                }
                if test_case {
                    if (name.eq_ignore_ascii_case("validate") && arguments.len() == 2)
                        || (name.eq_ignore_ascii_case("validateInContext") && arguments.len() == 3)
                    {
                        changes.insert(node_address(node), Change::ThisValidate);
                    }
                } else if resolver.is_subtype(&scope.class_name, CONSTRAINT_VALIDATOR)
                    && name.eq_ignore_ascii_case("validate")
                    && arguments.len() == 2
                {
                    changes.insert(node_address(node), Change::ValidateInContext);
                }
            });
        }
        if changes.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            let Some(change) = changes.get(&node_address(node)).copied() else {
                return true;
            };
            let Node::ExprMethodCall(call) = node else {
                return true;
            };
            match change {
                Change::ThisValidate => {
                    let Some(Node::ExprPropertyFetch(fetch)) = call.var.as_mut() else {
                        return true;
                    };
                    let receiver = fetch.var.take();
                    let operator = fetch.object_operator_tkn;
                    call.var = receiver;
                    call.object_operator_tkn = operator;
                    if let Some(method) = call.method.as_mut() {
                        rename(arena, method, "validate");
                    }
                    if let Some(arguments) = call.args.as_mut()
                        && arguments.len() == 3
                    {
                        arguments.truncate(2);
                        if let Some(separators) = call.separator_tkns.as_mut() {
                            separators.truncate(1);
                        }
                    }
                }
                Change::ValidateInContext => {
                    let Some(this_context) = parse_expression(arena, "$this->context") else {
                        return true;
                    };
                    if let Some(method) = call.method.as_mut() {
                        rename(arena, method, "validateInContext");
                    }
                    let argument = Argument {
                        expr: Some(this_context),
                        ..Default::default()
                    }
                    .node(arena);
                    append_to_list(arena, &mut call.args, &mut call.separator_tkns, argument);
                }
            }
            true
        });
        true
    }
}

fn is_this_validator_fetch(expr: &Node<'_>) -> bool {
    let Node::ExprPropertyFetch(fetch) = expr else {
        return false;
    };
    is_this(fetch.var.as_ref()) && identifier_name(fetch.prop.as_ref()) == Some("validator")
}

/// Proves `$this->validator` is a constraint validator and neither a validator nor a contextual validator.
fn is_constraint_validator_property<'t, 'a>(
    fetch: &Node<'_>,
    class: &StmtClass<'_>,
    scope: &Scope<'t, 'a>,
    test_case: bool,
    resolver: &Types<'_>,
) -> bool {
    let Some(types) = resolver.object_types(fetch, scope) else {
        return test_case
            && class.extends.as_ref().is_some_and(|extends| {
                is_name(
                    resolved_name(extends).unwrap_or_default(),
                    CONSTRAINT_VALIDATOR_TEST_CASE,
                )
            })
            && !declares_validator(class);
    };
    for name in &types {
        if resolver.is_subtype(name, VALIDATOR_INTERFACE) || resolver.is_subtype(name, CONTEXTUAL_VALIDATOR) {
            return false;
        }
        if !resolver.is_subtype(name, CONSTRAINT_VALIDATOR_INTERFACE)
            && !resolver.is_subtype(name, CONSTRAINT_VALIDATOR)
        {
            return false;
        }
    }
    !types.is_empty()
}

/// Whether the class, or a trait it uses, may declare a `$validator` itself.
fn declares_validator(class: &StmtClass<'_>) -> bool {
    class.stmts.iter().flatten().any(|statement| {
        match statement {
        Node::StmtTraitUse(_) => true,
        Node::StmtPropertyList(list) => list.props.iter().flatten().any(|property| {
            matches!(property, Node::StmtProperty(declared) if variable_name(declared.var.as_ref()) == "$validator")
        }),
        Node::StmtClassMethod(method) => method.params.iter().flatten().any(|parameter| {
            matches!(parameter, Node::Parameter(promoted)
                if promoted.modifiers.as_ref().is_some_and(|modifiers| !modifiers.is_empty())
                    && variable_name(promoted.var.as_ref()) == "$validator")
        }),
        _ => false,
    }
    })
}

fn variable_name<'a>(node: Option<&Node<'a>>) -> &'a str {
    match node {
        Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()).unwrap_or_default(),
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::ConstraintValidatorValidateToValidateInContext;
    use rustor_base::testing::assert_rule;

    #[test]
    fn calls_validate_of_the_test_case() {
        assert_rule(
            &ConstraintValidatorValidateToValidateInContext::default(),
            r#"<?php
declare(strict_types=1);
use Symfony\Component\Validator\Constraints\NotNull;
use Symfony\Component\Validator\Test\ConstraintValidatorTestCase;
final class SomeValidatorTest extends ConstraintValidatorTestCase
{
    public function testValidate(): void
    {
        $this->validator->validate('value', new NotNull());
    }
}"#,
            r#"<?php
declare(strict_types=1);
use Symfony\Component\Validator\Constraints\NotNull;
use Symfony\Component\Validator\Test\ConstraintValidatorTestCase;
final class SomeValidatorTest extends ConstraintValidatorTestCase
{
    public function testValidate(): void
    {
        $this->validate('value', new NotNull());
    }
}"#,
        );
    }

    #[test]
    fn turns_validateincontext_of_a_test_case_into_validate() {
        assert_rule(
            &ConstraintValidatorValidateToValidateInContext::default(),
            r#"<?php
declare(strict_types=1);
use Symfony\Component\Validator\Constraints\NotNull;
use Symfony\Component\Validator\Test\ConstraintValidatorTestCase;
final class AlreadyMigratedValidatorTest extends ConstraintValidatorTestCase
{
    public function testValidate(): void
    {
        $this->validator->validateInContext('value', new NotNull(), $this->context);
    }
}"#,
            r#"<?php
declare(strict_types=1);
use Symfony\Component\Validator\Constraints\NotNull;
use Symfony\Component\Validator\Test\ConstraintValidatorTestCase;
final class AlreadyMigratedValidatorTest extends ConstraintValidatorTestCase
{
    public function testValidate(): void
    {
        $this->validate('value', new NotNull());
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_contextual_validator_untouched() {
        assert_rule(
            &ConstraintValidatorValidateToValidateInContext::default(),
            r#"<?php
declare(strict_types=1);
use Symfony\Component\Validator\Constraint;
use Symfony\Component\Validator\ConstraintValidator;
use Symfony\Component\Validator\Constraints\NotNull;
final class SomeConstraintValidator extends ConstraintValidator
{
    public function validate(mixed $value, Constraint $constraint): void
    {
        $validator = $this->context->getValidator()->inContext($this->context);
        $validator->validate($value, $constraint);
    }
}"#,
            r#"<?php
declare(strict_types=1);
use Symfony\Component\Validator\Constraint;
use Symfony\Component\Validator\ConstraintValidator;
use Symfony\Component\Validator\Constraints\NotNull;
final class SomeConstraintValidator extends ConstraintValidator
{
    public function validate(mixed $value, Constraint $constraint): void
    {
        $validator = $this->context->getValidator()->inContext($this->context);
        $validator->validate($value, $constraint);
    }
}"#,
        );
    }

    #[test]
    fn leaves_the_validator_itself_untouched() {
        assert_rule(
            &ConstraintValidatorValidateToValidateInContext::default(),
            r#"<?php
declare(strict_types=1);
use Symfony\Component\Validator\Constraint;
use Symfony\Component\Validator\ConstraintValidator;
use Symfony\Component\Validator\Constraints\NotNull;
final class RecursiveConstraintValidator extends ConstraintValidator
{
    public function validate(mixed $value, Constraint $constraint): void
    {
        if (\is_array($value)) {
            foreach ($value as $item) {
                $this->validate($item, $constraint);
            }
            return;
        }
        \assert($constraint instanceof NotNull);
    }
}"#,
            r#"<?php
declare(strict_types=1);
use Symfony\Component\Validator\Constraint;
use Symfony\Component\Validator\ConstraintValidator;
use Symfony\Component\Validator\Constraints\NotNull;
final class RecursiveConstraintValidator extends ConstraintValidator
{
    public function validate(mixed $value, Constraint $constraint): void
    {
        if (\is_array($value)) {
            foreach ($value as $item) {
                $this->validate($item, $constraint);
            }
            return;
        }
        \assert($constraint instanceof NotNull);
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_validatorinterface_property_untouched() {
        assert_rule(
            &ConstraintValidatorValidateToValidateInContext::default(),
            r#"<?php
declare(strict_types=1);
use Symfony\Bundle\FrameworkBundle\Test\KernelTestCase;
use Symfony\Component\Validator\Validator\ValidatorInterface;
final class SomeKernelTest extends KernelTestCase
{
    private ValidatorInterface $validator;
    public function testValidate(): void
    {
        $this->validator->validate(new \stdClass(), null);
    }
}"#,
            r#"<?php
declare(strict_types=1);
use Symfony\Bundle\FrameworkBundle\Test\KernelTestCase;
use Symfony\Component\Validator\Validator\ValidatorInterface;
final class SomeKernelTest extends KernelTestCase
{
    private ValidatorInterface $validator;
    public function testValidate(): void
    {
        $this->validator->validate(new \stdClass(), null);
    }
}"#,
        );
    }

    #[test]
    fn passes_the_context_to_a_nested_constraint_validator() {
        assert_rule(
            &ConstraintValidatorValidateToValidateInContext::default(),
            r#"<?php
use Symfony\Component\Validator\Constraint;
use Symfony\Component\Validator\ConstraintValidator;
use Symfony\Component\Validator\ConstraintValidatorInterface;
final class WrappingValidator extends ConstraintValidator
{
    public function __construct(private ConstraintValidatorInterface $validator)
    {
    }
    public function validate(mixed $value, Constraint $constraint): void
    {
        $this->validator->validate($value, $constraint);
    }
}"#,
            r#"<?php
use Symfony\Component\Validator\Constraint;
use Symfony\Component\Validator\ConstraintValidator;
use Symfony\Component\Validator\ConstraintValidatorInterface;
final class WrappingValidator extends ConstraintValidator
{
    public function __construct(private ConstraintValidatorInterface $validator)
    {
    }
    public function validate(mixed $value, Constraint $constraint): void
    {
        $this->validator->validateInContext($value, $constraint, $this->context);
    }
}"#,
        );
    }
}
