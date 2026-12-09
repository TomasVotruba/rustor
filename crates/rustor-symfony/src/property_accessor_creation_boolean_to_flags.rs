//! Replaces the magic-call boolean of the PropertyAccessor constructor, which Symfony 5.2 deprecated, with MAGIC_*
//! flags.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::move_leading_trivia;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::symfony::{bool_constant, is_class_name, magic_flags};

const PROPERTY_ACCESSOR_CLASS: &str = "Symfony\\Component\\PropertyAccess\\PropertyAccessor";

/// Turns `new PropertyAccessor(true)` into
/// `new PropertyAccessor(\...\PropertyAccessor::MAGIC_CALL | ...::MAGIC_GET | ...::MAGIC_SET)`, and a false into
/// MAGIC_GET | MAGIC_SET.
pub struct PropertyAccessorCreationBooleanToFlags;

impl Rule for PropertyAccessorCreationBooleanToFlags {
    fn name(&self) -> &'static str {
        "property-accessor-creation-boolean-to-flags"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::ExprNew(new_accessor) = node else {
                return true;
            };
            if !new_accessor
                .class
                .as_ref()
                .is_some_and(|class| is_class_name(class, PROPERTY_ACCESSOR_CLASS))
            {
                return true;
            }
            let Some(Node::Argument(argument)) = new_accessor.args.as_mut().and_then(|arguments| arguments.first_mut())
            else {
                return true;
            };
            if argument.name.is_some() || argument.variadic_tkn.is_some() {
                return true;
            }
            let Some(expr) = argument.expr.as_mut() else {
                return true;
            };
            let Some(magic_call) = bool_constant(expr) else {
                return true;
            };
            let Some(mut flags) = magic_flags(arena, PROPERTY_ACCESSOR_CLASS, magic_call) else {
                return true;
            };
            move_leading_trivia(arena, expr, &mut flags);
            *expr = flags;
            changed = true;
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::PropertyAccessorCreationBooleanToFlags;
    use rustor_base::testing::assert_rule;

    #[test]
    fn turns_false_into_get_and_set_flags() {
        assert_rule(
            &PropertyAccessorCreationBooleanToFlags,
            "<?php
use Symfony\\Component\\PropertyAccess\\PropertyAccessor;
return new PropertyAccessor(false);",
            "<?php
use Symfony\\Component\\PropertyAccess\\PropertyAccessor;
return new PropertyAccessor(\\Symfony\\Component\\PropertyAccess\\PropertyAccessor::MAGIC_GET | \\Symfony\\Component\\PropertyAccess\\PropertyAccessor::MAGIC_SET);",
        );
    }

    #[test]
    fn turns_true_into_call_get_and_set_flags() {
        assert_rule(
            &PropertyAccessorCreationBooleanToFlags,
            "<?php
use Symfony\\Component\\PropertyAccess\\PropertyAccessor;
return new PropertyAccessor(true);",
            "<?php
use Symfony\\Component\\PropertyAccess\\PropertyAccessor;
return new PropertyAccessor(\\Symfony\\Component\\PropertyAccess\\PropertyAccessor::MAGIC_CALL | \\Symfony\\Component\\PropertyAccess\\PropertyAccessor::MAGIC_GET | \\Symfony\\Component\\PropertyAccess\\PropertyAccessor::MAGIC_SET);",
        );
    }

    #[test]
    fn leaves_flags_a_variable_and_no_argument_untouched() {
        let source = "<?php
use Symfony\\Component\\PropertyAccess\\PropertyAccessor;
$first = new PropertyAccessor(PropertyAccessor::MAGIC_CALL);
$second = new PropertyAccessor($magic);
$third = new PropertyAccessor();";
        assert_rule(&PropertyAccessorCreationBooleanToFlags, source, source);
    }
}
