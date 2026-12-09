//! Turns on validation attributes in a PHP framework config - port of rector-symfony's
//! EnableValidationAttributesRector.

use php_parser::ast::{ExprArrayItem, Node};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall::is_constant;
use rustor_base::rule::internal::nodeutil::move_leading_trivia;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::symfony::{
    constant, is_identifier, positional_argument, positional_argument_mut, string_or_class_value,
};

/// Flips `'enable_attributes' => false` under the `'validation'` key of a `->loadFromExtension('framework', [...])`
/// call to true.
pub struct EnableValidationAttributes;

impl Rule for EnableValidationAttributes {
    fn name(&self) -> &'static str {
        "enable-validation-attributes"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::ExprMethodCall(call) = node else {
                return true;
            };
            if !is_identifier(call.method.as_ref(), "loadFromExtension") {
                return true;
            }
            let arguments = call.args.as_deref_mut().unwrap_or_default();
            let is_framework = positional_argument(arguments, 0)
                .and_then(|extension| extension.expr.as_ref())
                .and_then(string_or_class_value)
                .is_some_and(|name| name == "framework");
            if !is_framework {
                return true;
            }
            let Some(config) = positional_argument_mut(arguments, 1) else {
                return true;
            };
            let Some(validation) = config.expr.as_mut().and_then(|expr| array_item(expr, "validation")) else {
                return true;
            };
            let Some(enable_attributes) = validation
                .val
                .as_mut()
                .and_then(|expr| array_item(expr, "enable_attributes"))
            else {
                return true;
            };
            let Some(old) = enable_attributes
                .val
                .as_ref()
                .filter(|value| is_constant(value, "false"))
            else {
                return true;
            };
            let mut replacement = constant(arena, "true");
            move_leading_trivia(arena, old, &mut replacement);
            enable_attributes.val = Some(replacement);
            changed = true;
            true
        });
        changed
    }
}

/// The item of an array literal keyed by the string key.
fn array_item<'t, 'a>(expr: &'t mut Node<'a>, key: &str) -> Option<&'t mut ExprArrayItem<'a>> {
    let Node::ExprArray(array) = expr else {
        return None;
    };
    array.items.iter_mut().flatten().find_map(|item| match item {
        Node::ExprArrayItem(item)
            if item
                .key
                .as_ref()
                .and_then(string_or_class_value)
                .is_some_and(|value| value == key) =>
        {
            Some(&mut **item)
        }
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::EnableValidationAttributes;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&EnableValidationAttributes, source, expected);
    }

    #[test]
    fn enables_disabled_attributes() {
        check(
            "<?php
$container->loadFromExtension('framework', [
    'validation' => [
        'enable_attributes' => false,
    ],
]);",
            "<?php
$container->loadFromExtension('framework', [
    'validation' => [
        'enable_attributes' => true,
    ],
]);",
        );
    }

    #[test]
    fn leaves_enabled_attributes_untouched() {
        check(
            "<?php
$container->loadFromExtension('framework', [
    'validation' => [
        'enable_attributes' => true,
    ],
]);",
            "<?php
$container->loadFromExtension('framework', [
    'validation' => [
        'enable_attributes' => true,
    ],
]);",
        );
    }

    #[test]
    fn leaves_another_extension_untouched() {
        check(
            "<?php
$container->loadFromExtension('twig', [
    'validation' => [
        'enable_attributes' => false,
    ],
]);",
            "<?php
$container->loadFromExtension('twig', [
    'validation' => [
        'enable_attributes' => false,
    ],
]);",
        );
    }
}
