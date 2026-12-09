//! Passes the groups straight to GroupSequence instead of under a "value" key, deprecated in Symfony 7.4.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::string_value;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::symfony::{is_class_name, positional_argument_mut, replace_expr};

const GROUP_SEQUENCE_CLASS: &str = "Symfony\\Component\\Validator\\Constraints\\GroupSequence";

/// Turns `new GroupSequence(['value' => ['a', 'b']])` into `new GroupSequence(['a', 'b'])`.
pub struct GroupSequenceValueKeyToList;

impl Rule for GroupSequenceValueKeyToList {
    fn name(&self) -> &'static str {
        "group-sequence-value-key-to-list"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::ExprNew(new_expr) = node else {
                return true;
            };
            if !new_expr
                .class
                .as_ref()
                .is_some_and(|class| is_class_name(class, GROUP_SEQUENCE_CLASS))
            {
                return true;
            }
            let Some(arguments) = new_expr.args.as_mut().filter(|arguments| arguments.len() == 1) else {
                return true;
            };
            let Some(argument) = positional_argument_mut(arguments, 0) else {
                return true;
            };
            let Some(groups) = value_key_groups(argument.expr.as_mut()) else {
                return true;
            };
            replace_expr(arena, argument, groups);
            changed = true;
            true
        });
        changed
    }
}

/// Takes the array under the only "value" key of an array.
fn value_key_groups<'a>(expr: Option<&mut Node<'a>>) -> Option<Node<'a>> {
    let Some(Node::ExprArray(array)) = expr else {
        return None;
    };
    let items = array.items.as_mut().filter(|items| items.len() == 1)?;
    let Node::ExprArrayItem(item) = &mut items[0] else {
        return None;
    };
    if item.ellipsis_tkn.is_some() || item.ampersand_tkn.is_some() {
        return None;
    }
    if item.key.as_ref().and_then(string_value).as_deref() != Some(b"value".as_slice()) {
        return None;
    }
    if !matches!(item.val, Some(Node::ExprArray(_))) {
        return None;
    }
    item.val.take()
}

#[cfg(test)]
mod tests {
    use super::GroupSequenceValueKeyToList;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&GroupSequenceValueKeyToList, source, expected);
    }

    #[test]
    fn passes_the_groups_straight_to_group_sequence() {
        check(
            r#"<?php
use Symfony\Component\Validator\Constraints\GroupSequence;
$groupSequence = new GroupSequence(['value' => ['group 1', 'group 2']]);"#,
            r#"<?php
use Symfony\Component\Validator\Constraints\GroupSequence;
$groupSequence = new GroupSequence(['group 1', 'group 2']);"#,
        );
    }

    #[test]
    fn leaves_a_list_of_groups_untouched() {
        check(
            r#"<?php
use Symfony\Component\Validator\Constraints\GroupSequence;
new GroupSequence(['group 1', 'group 2']);"#,
            r#"<?php
use Symfony\Component\Validator\Constraints\GroupSequence;
new GroupSequence(['group 1', 'group 2']);"#,
        );
    }

    #[test]
    fn leaves_a_value_key_next_to_other_keys_untouched() {
        check(
            r#"<?php
use Symfony\Component\Validator\Constraints\GroupSequence;
new GroupSequence(['value' => ['group 1'], 'other' => 1]);"#,
            r#"<?php
use Symfony\Component\Validator\Constraints\GroupSequence;
new GroupSequence(['value' => ['group 1'], 'other' => 1]);"#,
        );
    }

    #[test]
    fn leaves_a_non_array_value_untouched() {
        check(
            r#"<?php
use Symfony\Component\Validator\Constraints\GroupSequence;
new GroupSequence(['value' => $groups]);"#,
            r#"<?php
use Symfony\Component\Validator\Constraints\GroupSequence;
new GroupSequence(['value' => $groups]);"#,
        );
    }

    #[test]
    fn leaves_another_class_untouched() {
        check(
            r#"<?php
new Other(['value' => ['group 1']]);"#,
            r#"<?php
new Other(['value' => ['group 1']]);"#,
        );
    }
}
