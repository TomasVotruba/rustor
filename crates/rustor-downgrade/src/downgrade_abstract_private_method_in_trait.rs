//! Turns an abstract private method of a trait, which PHP 8.0 allowed, into a
//! private method with an empty body.

use php_parser::ast::{Arena, IntoNode, Node, StmtStmtList};
use php_parser::token::Token;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::remove_modifier;
use rustor_base::rule::internal::nodewalk::{indentation, inspect_mut};
use rustor_base::rule::internal::readonlymembers::has_modifier;
use rustor_base::rule::internal::tokens;

/// Drops `abstract` from private trait methods and gives them a body.
#[derive(Default)]
pub struct DowngradeAbstractPrivateMethodInTrait;

impl Rule for DowngradeAbstractPrivateMethodInTrait {
    fn name(&self) -> &'static str {
        "downgrade-abstract-private-method-in-trait"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["abstract"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtTrait(trait_node) = node else {
                return true;
            };
            for statement in trait_node.stmts.iter_mut().flatten() {
                let indent = indentation(statement);
                let Node::StmtClassMethod(method) = statement else {
                    continue;
                };
                if !has_modifier(method.modifiers.as_deref(), "abstract")
                    || !has_modifier(method.modifiers.as_deref(), "private")
                {
                    continue;
                }
                if let Some(modifiers) = method.modifiers.as_mut() {
                    remove_modifier(arena, modifiers, "abstract");
                }
                method.stmt = Some(
                    StmtStmtList {
                        open_curly_bracket_tkn: Some(brace(arena, b'{', &indent)),
                        close_curly_bracket_tkn: Some(brace(arena, b'}', &indent)),
                        ..Default::default()
                    }
                    .node(arena),
                );
                changed = true;
            }
            true
        });
        changed
    }
}

/// A brace on a new line at the indentation.
fn brace<'a>(arena: &'a Arena, character: u8, indent: &str) -> &'a Token<'a> {
    let token = tokens::char_token(arena, character);
    tokens::with_trivia(arena, token, tokens::whitespace(arena, &format!("\n{indent}")))
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::*;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(
            &DowngradeAbstractPrivateMethodInTrait,
            Version::new(8, 0),
            source,
            expected,
        );
    }

    #[test]
    fn gives_an_abstract_private_trait_method_an_empty_body() {
        check(
            "<?php\ntrait SomeTrait\n{\n    abstract private function run();\n}",
            "<?php\ntrait SomeTrait\n{\n    private function run()\n    {\n    }\n}",
        );
    }

    #[test]
    fn handles_the_modifiers_in_any_order() {
        check(
            "<?php\ntrait SomeTrait\n{\n    private abstract static function run(): int;\n}",
            "<?php\ntrait SomeTrait\n{\n    private static function run(): int\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_abstract_public_and_protected_trait_methods() {
        check(
            "<?php\ntrait SomeTrait\n{\n    abstract public function first();\n    abstract protected function second();\n    private function third() {}\n}",
            "<?php\ntrait SomeTrait\n{\n    abstract public function first();\n    abstract protected function second();\n    private function third() {}\n}",
        );
    }

    #[test]
    fn keeps_abstract_methods_of_a_class() {
        check(
            "<?php\nabstract class SomeClass\n{\n    abstract protected function run();\n}",
            "<?php\nabstract class SomeClass\n{\n    abstract protected function run();\n}",
        );
    }
}
