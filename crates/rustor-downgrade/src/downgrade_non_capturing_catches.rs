//! Adds a variable to a catch without one, which PHP 8.0 allows.

use std::collections::HashSet;

use php_parser::ast::{Arena, Node};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::{counted_name, variable, variable_names};
use rustor_base::rule::internal::nodewalk::{inspect_mut, set_leading_trivia};
use rustor_base::rule::internal::tokens;

/// Adds a variable to non-capturing catches.
#[derive(Default)]
pub struct DowngradeNonCapturingCatches;

impl Rule for DowngradeNonCapturingCatches {
    fn name(&self) -> &'static str {
        "downgrade-non-capturing-catches"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["catch"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        !name_catches(context.arena, root).is_empty()
    }
}

/// Names the catches of scope, a function-like or the file, leaving nested functions to their own pass. Returns
/// the names given, nested ones included, as they count among the variables of the enclosing scope.
fn name_catches<'a>(arena: &'a Arena, scope: &mut Node<'a>) -> Vec<String> {
    let original = variable_names(scope);
    let mut given: Vec<String> = Vec::new();
    let mut used_names: Option<HashSet<String>> = None;
    let mut is_scope = true;
    inspect_mut(scope, &mut |node| {
        if std::mem::take(&mut is_scope) {
            return true;
        }
        match node {
            Node::StmtFunction(_) | Node::StmtClassMethod(_) | Node::ExprClosure(_) => {
                given.extend(name_catches(arena, node));
                false
            }
            Node::StmtCatch(catch) => {
                if catch.var.is_some() {
                    return true;
                }
                let used = used_names.get_or_insert_with(|| {
                    let mut names = original.clone();
                    names.extend(given.iter().cloned());
                    names
                });
                let name = counted_name("exception", used);
                let mut var = variable(arena, &name);
                set_leading_trivia(arena, &mut var, tokens::whitespace(arena, " "));
                catch.var = Some(var);
                given.push(name);
                true
            }
            _ => true,
        }
    });
    given
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeNonCapturingCatches;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradeNonCapturingCatches, Version::new(8, 4), source, expected);
    }

    #[test]
    fn adds_an_exception_variable() {
        check(
            "<?php function run() { try { work(); } catch (\\Exception) { } }",
            "<?php function run() { try { work(); } catch (\\Exception $exception) { } }",
        );
    }

    #[test]
    fn adds_a_variable_to_a_multi_catch() {
        check(
            "<?php function run() { try { work(); } catch (\\Exception|\\RuntimeException) { } }",
            "<?php function run() { try { work(); } catch (\\Exception|\\RuntimeException $exception) { } }",
        );
    }

    #[test]
    fn numbers_the_variable_when_the_name_is_taken() {
        check(
            "<?php function run() { $exception = 'test'; try { work(); } catch (\\Exception) { } echo $exception; }",
            "<?php function run() { $exception = 'test'; try { work(); } catch (\\Exception $exception2) { } echo $exception; }",
        );
    }

    #[test]
    fn shares_the_name_between_catches_of_a_function() {
        check(
            "<?php function run() { try { a(); } catch (A) { } try { b(); } catch (B) { } }",
            "<?php function run() { try { a(); } catch (A $exception) { } try { b(); } catch (B $exception) { } }",
        );
    }

    #[test]
    fn reads_names_per_function() {
        check(
            "<?php function a() { $exception = 1; } function b() { try { b(); } catch (B) { } }",
            "<?php function a() { $exception = 1; } function b() { try { b(); } catch (B $exception) { } }",
        );
    }

    #[test]
    fn leaves_a_capturing_catch_untouched() {
        let source = "<?php try { work(); } catch (\\Exception $error) { }";
        check(source, source);
    }
}
