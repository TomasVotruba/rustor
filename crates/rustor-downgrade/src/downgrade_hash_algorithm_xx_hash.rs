//! Replaces the xxHash algorithms of `hash()`, which PHP 8.1 added, with md5 -
//! port of Rector's DowngradeHashAlgorithmXxHashRector.
//!
//! A call inside an `if` or ternary branching on the PHP version is left
//! alone, as it already runs only where the algorithm exists.

use std::collections::HashSet;

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::node_id;
use rustor_base::rule::internal::funccall::{plain_string, single_name_part};
use rustor_base::rule::internal::nodeutil::{identifier_name, name_text, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::snippet::{parse_expression, replacement};

const ALGORITHMS: [&str; 4] = ["xxh32", "xxh64", "xxh3", "xxh128"];

const ALGORITHM_CONSTANTS: [&str; 4] = ["MHASH_XXH32", "MHASH_XXH64", "MHASH_XXH3", "MHASH_XXH128"];

/// Downgrades the xxHash algorithms of `hash()` to md5.
#[derive(Default)]
pub struct DowngradeHashAlgorithmXxHash;

impl Rule for DowngradeHashAlgorithmXxHash {
    fn name(&self) -> &'static str {
        "downgrade-hash-algorithm-xx-hash"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["xxh"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let guarded = version_guarded_calls(root);
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if guarded.contains(&node_id(node)) {
                return true;
            }
            let Node::ExprFunctionCall(call) = node else {
                return true;
            };
            if !single_name_part(call.function.as_ref())
                .is_some_and(|part| text(part.value).eq_ignore_ascii_case("hash"))
            {
                return true;
            }
            let Some(index) = algorithm_argument(call.args.as_deref().unwrap_or_default()) else {
                return true;
            };
            let Some(Node::Argument(argument)) = call.args.as_mut().and_then(|args| args.get_mut(index)) else {
                return true;
            };
            if !argument.expr.as_ref().is_some_and(is_xx_hash) {
                return true;
            }
            if let (Some(md5), Some(replaced)) = (parse_expression(arena, "'md5'"), argument.expr.as_ref()) {
                argument.expr = Some(replacement(arena, md5, replaced));
                changed = true;
            }
            true
        });
        changed
    }
}

/// The index of the `algo` argument: the one named so, or else the first one.
fn algorithm_argument(arguments: &[Node<'_>]) -> Option<usize> {
    let mut has_named = false;
    for (index, argument) in arguments.iter().enumerate() {
        let Node::Argument(argument) = argument else {
            continue;
        };
        if argument.name.is_none() {
            continue;
        }
        has_named = true;
        if identifier_name(argument.name.as_ref()) == Some("algo") {
            return Some(index);
        }
    }
    if has_named {
        return None;
    }
    match arguments.first() {
        Some(Node::Argument(argument)) if argument.expr.is_some() && argument.variadic_tkn.is_none() => Some(0),
        _ => None,
    }
}

fn is_xx_hash(expr: &Node<'_>) -> bool {
    if let Some(value) = plain_string(expr) {
        return ALGORITHMS.contains(&value);
    }
    if let Node::ExprConstFetch(constant) = expr {
        return constant
            .r#const
            .as_ref()
            .is_some_and(|name| ALGORITHM_CONSTANTS.contains(&name_text(name).as_str()));
    }
    false
}

/// The calls inside an `if` or ternary whose condition reads `PHP_VERSION_ID`,
/// `PHP_VERSION` or calls `version_compare()`, by node id.
fn version_guarded_calls(root: &Node<'_>) -> HashSet<usize> {
    let mut guarded = HashSet::new();
    inspect(root, &mut |node| {
        let cond = match node {
            Node::StmtIf(typed) => typed.cond.as_ref(),
            Node::ExprTernary(typed) => typed.cond.as_ref(),
            _ => return true,
        };
        if cond.is_some_and(checks_version) {
            inspect(node, &mut |child| {
                if matches!(child, Node::ExprFunctionCall(_)) {
                    guarded.insert(node_id(child));
                }
                true
            });
        }
        true
    });
    guarded
}

fn checks_version(cond: &Node<'_>) -> bool {
    let mut found = false;
    inspect(cond, &mut |node| {
        match node {
            Node::ExprConstFetch(typed) => {
                let name = typed.r#const.as_ref().map(name_text).unwrap_or_default();
                found = found || name == "PHP_VERSION_ID" || name == "PHP_VERSION";
            }
            Node::ExprFunctionCall(typed)
                if single_name_part(typed.function.as_ref())
                    .is_some_and(|part| text(part.value).eq_ignore_ascii_case("version_compare")) =>
            {
                found = true;
            }
            _ => {}
        }
        !found
    });
    found
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeHashAlgorithmXxHash;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradeHashAlgorithmXxHash, Version::new(8, 4), source, expected);
    }

    #[test]
    fn literal_constant_and_named_argument() {
        check(
            "<?php

$value = hash('xxh32', 'some-data-to-hash');
$value = hash(\\MHASH_XXH128, 'some-data-to-hash');
$value = hash(algo: 'xxh128', data: 'some-data-to-hash');",
            "<?php

$value = hash('md5', 'some-data-to-hash');
$value = hash('md5', 'some-data-to-hash');
$value = hash(algo: 'md5', data: 'some-data-to-hash');",
        );
    }

    #[test]
    fn skip_version_guarded_and_other_algorithms() {
        let source = "<?php

$value = PHP_VERSION_ID >= 80100 ? hash('xxh128', $value) : hash('md4', $value);
if (version_compare(PHP_VERSION, '8.1', '>=')) {
    $hash = hash('xxh128', $value);
}
$value = hash('sha1', 'data');
$value = hash($algorithm, 'data');";
        check(source, source);
    }
}
