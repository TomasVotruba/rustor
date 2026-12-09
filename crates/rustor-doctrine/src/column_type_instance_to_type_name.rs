//! Passes a DBAL Column its type name instead of a Type instance, as doctrine/dbal 4.5 expects.

use php_parser::ast::{ExprVariable, IntoNode, Node};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::arguments;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::snippet::replacement;

const COLUMN_CLASS: &str = "Doctrine\\DBAL\\Schema\\Column";
const TYPE_CLASS: &str = "Doctrine\\DBAL\\Types\\Type";

/// Turns `new Column('id', Type::getType(Types::INTEGER))` into `new Column('id', Types::INTEGER)`.
pub struct ColumnTypeInstanceToTypeName;

impl Rule for ColumnTypeInstanceToTypeName {
    fn name(&self) -> &'static str {
        "doctrine-column-type-instance-to-type-name"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::ExprNew(new_column) = node else {
                return true;
            };
            if !is_class(new_column.class.as_ref(), COLUMN_CLASS) {
                return true;
            }
            let Some(Node::Argument(type_argument)) = new_column.args.as_mut().and_then(|args| args.get_mut(1)) else {
                return true;
            };
            let Some(slot) = type_argument.expr.as_mut() else {
                return true;
            };
            if !is_type_name_call(slot) {
                return true;
            }
            let mut static_call = std::mem::replace(slot, ExprVariable::default().node(arena));
            changed = true;
            let Node::ExprStaticCall(call) = &mut static_call else {
                return true;
            };
            let Some(Node::Argument(first)) = call.args.as_mut().and_then(|args| args.first_mut()) else {
                return true;
            };
            let Some(type_name) = first.expr.take() else {
                return true;
            };
            *slot = replacement(arena, type_name, &static_call);
            true
        });
        changed
    }
}

/// Whether the expression is `Type::getType($name)` with a plain first argument.
fn is_type_name_call(expr: &Node<'_>) -> bool {
    let Node::ExprStaticCall(call) = expr else {
        return false;
    };
    if !is_class(call.class.as_ref(), TYPE_CLASS)
        || !identifier_name(call.call.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("getType"))
    {
        return false;
    }
    arguments(call.args.as_deref()).is_some_and(|arguments| {
        arguments
            .first()
            .is_some_and(|first| first.name.is_none() && first.variadic_tkn.is_none())
    })
}

fn is_class(name_node: Option<&Node<'_>>, class_name: &str) -> bool {
    name_node
        .and_then(resolved_name)
        .is_some_and(|name| name.trim_start_matches('\\').eq_ignore_ascii_case(class_name))
}

#[cfg(test)]
mod tests {
    use super::ColumnTypeInstanceToTypeName;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&ColumnTypeInstanceToTypeName, source, expected);
    }

    #[test]
    fn passes_the_type_name() {
        check(
            r#"<?php
use Doctrine\DBAL\Schema\Column;
use Doctrine\DBAL\Types\Type;
use Doctrine\DBAL\Types\Types;

return [
    new Column('id', Type::getType(Types::INTEGER)),
    new Column('name', Type::getType('string'), ['length' => 255]),
];"#,
            r#"<?php
use Doctrine\DBAL\Schema\Column;
use Doctrine\DBAL\Types\Type;
use Doctrine\DBAL\Types\Types;

return [
    new Column('id', Types::INTEGER),
    new Column('name', 'string', ['length' => 255]),
];"#,
        );
    }

    #[test]
    fn skips_another_type_source_or_class() {
        check(
            r#"<?php
use Doctrine\DBAL\Schema\Column;
use Doctrine\DBAL\Types\Type;
use Doctrine\DBAL\Types\Types;

return [
    new Column('id', $type),
    new Column('name', Types::STRING),
    new \ArrayObject(Type::getType(Types::INTEGER)),
    new Column('id', Other::getType(Types::INTEGER)),
];"#,
            r#"<?php
use Doctrine\DBAL\Schema\Column;
use Doctrine\DBAL\Types\Type;
use Doctrine\DBAL\Types\Types;

return [
    new Column('id', $type),
    new Column('name', Types::STRING),
    new \ArrayObject(Type::getType(Types::INTEGER)),
    new Column('id', Other::getType(Types::INTEGER)),
];"#,
        );
    }
}
