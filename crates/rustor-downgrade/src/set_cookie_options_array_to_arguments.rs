//! Spreads the options array of `setcookie()` and `setrawcookie()`, a PHP 7.3 signature, into the positional
//! expires, path, domain, secure and httponly arguments.

use std::collections::HashMap;

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::positional_arguments;
use rustor_base::rule::internal::downgrade::{replace_expression, replace_with_parent, source};
use rustor_base::rule::internal::funccall::{plain_string, single_name_part};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::sideeffect;
use rustor_base::rule::internal::snippet::print;

/// The argument position of each option.
fn option_position(key: &str) -> Option<usize> {
    match key {
        "expires" => Some(2),
        "path" => Some(3),
        "domain" => Some(4),
        "secure" => Some(5),
        "httponly" => Some(6),
        _ => None,
    }
}

/// The argument filling a gap before the last option given.
fn default_value(position: usize) -> &'static str {
    match position {
        2 => "0",
        3 | 4 => "''",
        _ => "false",
    }
}

/// Spreads the `setcookie()` options array into arguments. Like Rector it drops an option PHP 7.2 has no argument
/// for, such as samesite, but declines when that would drop an evaluation, reorder evaluations, or misread a
/// differently cased key.
pub struct SetCookieOptionsArrayToArguments;

impl Rule for SetCookieOptionsArrayToArguments {
    fn name(&self) -> &'static str {
        "set-cookie-options-array-to-arguments"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["setcookie", "setrawcookie"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        replace_with_parent(root, &mut |node, parent| {
            let code = rewritten(node)?;
            let replacement = replace_expression(context.arena, &code, node, parent);
            changed |= replacement.is_some();
            replacement
        });
        changed
    }
}

/// The call with its options spread, as code.
fn rewritten(node: &Node<'_>) -> Option<String> {
    let Node::ExprFunctionCall(call) = node else {
        return None;
    };
    let args = call.args.as_deref().unwrap_or_default();
    if args.len() != 3 {
        return None;
    }
    let part = single_name_part(call.function.as_ref())?;
    let name = text(part.value).to_ascii_lowercase();
    if name != "setcookie" && name != "setrawcookie" {
        return None;
    }
    let arguments = positional_arguments(args)?;
    let Some(Node::ExprArray(options)) = &arguments[2].expr else {
        return None;
    };
    let values = option_values(options.items.as_deref().unwrap_or_default())?;
    let mut printed = vec![print(arguments[0].expr.as_ref()?), print(arguments[1].expr.as_ref()?)];
    let highest = values.keys().copied().fold(1, usize::max);
    for position in 2..=highest {
        let value = values
            .get(&position)
            .cloned()
            .unwrap_or_else(|| default_value(position).to_string());
        printed.push(value);
    }
    Some(format!("{}({})", source(call.function.as_ref()?), printed.join(", ")))
}

/// The printed value of each option by argument position.
fn option_values(items: &[Node<'_>]) -> Option<HashMap<usize, String>> {
    let mut values = HashMap::new();
    let mut last_position = 0;
    let mut reordered = false;
    let mut all_free = true;
    for item in items {
        let Node::ExprArrayItem(item) = item else {
            continue;
        };
        let Some(value) = &item.val else {
            continue;
        };
        if item.ellipsis_tkn.is_some() || item.ampersand_tkn.is_some() {
            return None;
        }
        let key = plain_string(item.key.as_ref()?)?;
        let Some(position) = option_position(key) else {
            if option_position(&key.to_lowercase()).is_some() || !sideeffect::pure(Some(value)) {
                return None;
            }
            continue;
        };
        if values.contains_key(&position) {
            return None;
        }
        if position < last_position {
            reordered = true;
        }
        last_position = position;
        all_free = all_free && sideeffect::free(value);
        values.insert(position, print(value));
    }
    (!reordered || all_free).then_some(values)
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::SetCookieOptionsArrayToArguments;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&SetCookieOptionsArrayToArguments, Version::new(8, 4), source, expected);
    }

    #[test]
    fn spreads_the_options() {
        check(
            "<?php setcookie('name', 'value', ['expires' => 1, 'path' => 'path', 'domain' => 'domain', 'secure' => true, 'httponly' => true]);",
            "<?php setcookie('name', 'value', 1, 'path', 'domain', true, true);",
        );
    }

    #[test]
    fn fills_the_gaps_with_defaults() {
        check(
            "<?php setcookie('name', 'value', ['httponly' => true]);",
            "<?php setcookie('name', 'value', 0, '', '', false, true);",
        );
    }

    #[test]
    fn drops_an_option_php_7_2_cannot_pass() {
        check(
            "<?php setrawcookie('name', 'value', ['expires' => 3600, 'samesite' => 'Lax']);",
            "<?php setrawcookie('name', 'value', 3600);",
        );
    }

    #[test]
    fn puts_variables_in_order() {
        check(
            "<?php setcookie('name', 'value', ['path' => $path, 'expires' => $expire]);",
            "<?php setcookie('name', 'value', $expire, $path);",
        );
    }

    #[test]
    fn leaves_calls_it_would_reorder_alone() {
        check(
            "<?php setcookie('name', 'value', ['path' => path(), 'expires' => expire()]);",
            "<?php setcookie('name', 'value', ['path' => path(), 'expires' => expire()]);",
        );
    }

    #[test]
    fn leaves_a_differently_cased_key_alone() {
        check(
            "<?php setcookie('name', 'value', ['Expires' => 3600]);",
            "<?php setcookie('name', 'value', ['Expires' => 3600]);",
        );
    }

    #[test]
    fn leaves_positional_arguments_alone() {
        check(
            "<?php setcookie('name', 'value', 3600);",
            "<?php setcookie('name', 'value', 3600);",
        );
    }
}
