//! Removes the argument at a configured position from calls to a configured
//! function, a port of Rector's RemoveFuncCallArgRector.

use std::collections::HashMap;

use php_parser::ast::Node;
use serde_json::Value;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funcname;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::paramremove::remove_items;

const REMOVE_FUNC_CALL_ARG_CLASS: &str = "Rector\\Removing\\ValueObject\\RemoveFuncCallArg";

/// Drops the configured argument positions from function calls.
#[derive(Default)]
pub struct RemoveFuncCallArg {
    /// Positions keyed by the lowercased function name.
    removed_positions: HashMap<String, Vec<usize>>,
}

impl RemoveFuncCallArg {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads RemoveFuncCallArg objects.
    pub fn configure(&mut self, configuration: &str) -> Result<(), String> {
        let items: Vec<Value> = serde_json::from_str(configuration).map_err(|error| error.to_string())?;
        self.removed_positions.clear();
        for item in &items {
            let class = item.get("@class").and_then(Value::as_str).unwrap_or_default();
            if class != REMOVE_FUNC_CALL_ARG_CLASS {
                return Err(format!("unsupported configuration {class:?}"));
            }
            let function = item.get("function").and_then(Value::as_str).unwrap_or_default();
            let position = item.get("argumentPosition").and_then(Value::as_u64);
            let (false, Some(position)) = (function.is_empty(), position) else {
                return Err(format!("incomplete function argument removal {item}"));
            };
            let function = function.strip_prefix('\\').unwrap_or(function).to_lowercase();
            self.removed_positions
                .entry(function)
                .or_default()
                .push(position as usize);
        }
        Ok(())
    }
}

impl Rule for RemoveFuncCallArg {
    fn name(&self) -> &'static str {
        "remove-func-call-arg"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self.removed_positions.is_empty() {
            return false;
        }

        let mut removals: HashMap<usize, Vec<usize>> = HashMap::new();
        funcname::calls(root, &mut |call, name| {
            let Some(positions) = self.removed_positions.get(&name.to_lowercase()) else {
                return;
            };
            let arguments = call.args.as_deref().unwrap_or_default();
            let removable: Vec<usize> = positions
                .iter()
                .copied()
                .filter(|&position| position < arguments.len() && positional_up_to(arguments, position))
                .collect();
            if !removable.is_empty() {
                removals.insert(std::ptr::from_ref(&call.attributes) as usize, removable);
            }
        });
        if removals.is_empty() {
            return false;
        }

        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            if let Node::ExprFunctionCall(call) = node
                && let Some(removable) = removals.get(&(std::ptr::from_ref(&call.attributes) as usize))
            {
                remove_items(
                    arena,
                    &mut call.args,
                    &mut call.separator_tkns,
                    &mut call.close_parenthesis_tkn,
                    removable,
                );
            }
            true
        });
        true
    }
}

/// Whether the arguments through position are plain positional ones, so the
/// index is the parameter position; a named or spread argument, or a
/// placeholder of a first-class callable or partial application, breaks that.
fn positional_up_to(arguments: &[Node<'_>], position: usize) -> bool {
    arguments[..=position].iter().all(|argument| {
        matches!(argument, Node::Argument(argument)
            if argument.name.is_none()
                && argument.variadic_tkn.is_none()
                && argument.placeholder_tkn.is_none()
                && argument.expr.is_some())
    })
}

#[cfg(test)]
mod tests {
    use super::RemoveFuncCallArg;
    use rustor_base::testing::assert_rule;

    const CONFIGURATION: &str = r#"[
	{"@class": "Rector\\Removing\\ValueObject\\RemoveFuncCallArg", "function": "ldap_first_attribute", "argumentPosition": 2},
	{"@class": "Rector\\Removing\\ValueObject\\RemoveFuncCallArg", "function": "remove_two", "argumentPosition": 0},
	{"@class": "Rector\\Removing\\ValueObject\\RemoveFuncCallArg", "function": "remove_two", "argumentPosition": 2}
]"#;

    fn check(source: &str, expected: &str) {
        let mut rule = RemoveFuncCallArg::new();
        rule.configure(CONFIGURATION).expect("configuration");
        assert_rule(&rule, source, expected);
    }

    #[test]
    fn removes_the_argument_at_the_configured_position() {
        check(
            r#"<?php
namespace App;

class RemoveLdap
{
    public function run()
    {
        $ber_identifier = 'random_value';
        $name = ldap_first_attribute($this->_ldap->getResource(), $this->_current, $ber_identifier);

        return $name;
    }
}"#,
            r#"<?php
namespace App;

class RemoveLdap
{
    public function run()
    {
        $ber_identifier = 'random_value';
        $name = ldap_first_attribute($this->_ldap->getResource(), $this->_current);

        return $name;
    }
}"#,
        );
    }

    #[test]
    fn removes_several_positions_of_one_call() {
        check(r#"<?php remove_two(1, 2, 3, 4);"#, r#"<?php remove_two(2, 4);"#);
    }

    #[test]
    fn skips_a_call_without_an_argument_at_the_position() {
        check(
            r#"<?php ldap_first_attribute($link, $entry);"#,
            r#"<?php ldap_first_attribute($link, $entry);"#,
        );
    }

    #[test]
    fn skips_a_call_returned_by_a_method_call() {
        check(
            r#"<?php $this->getClosure()('Hello');"#,
            r#"<?php $this->getClosure()('Hello');"#,
        );
    }

    #[test]
    fn skips_named_and_spread_arguments_up_to_the_position() {
        check(
            r#"<?php ldap_first_attribute($link, entry: $entry, ber: $ber); ldap_first_attribute(...$arguments); ldap_first_attribute(...);"#,
            r#"<?php ldap_first_attribute($link, entry: $entry, ber: $ber); ldap_first_attribute(...$arguments); ldap_first_attribute(...);"#,
        );
    }

    #[test]
    fn apply_without_configuration() {
        let source = "<?php ldap_first_attribute($link, $entry, $ber);";
        assert_rule(&RemoveFuncCallArg::new(), source, source);
    }

    #[test]
    fn configure_rejects_unknown_value_object() {
        let mut rule = RemoveFuncCallArg::new();
        assert!(
            rule.configure(r#"[{"@class": "Other", "function": "f", "argumentPosition": 0}]"#)
                .is_err()
        );
    }
}
