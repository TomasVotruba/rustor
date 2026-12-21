//! Drops `final` from a `final private` method, which PHP 8.0 warns about
//! since a private method cannot be overridden. The constructor is left
//! alone: there `final private` still means something.

use php_parser::ast::{Arena, Node, StmtClassMethod};
use php_parser::token::{Token, TokenId};
use php_parser::version::Version;
use php_parser::visitor::walk_mut::walk_mut;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier_name, text};
use rustor_base::rule::internal::tokens;

/// Removes `final` from a private method.
#[derive(Default)]
pub struct FinalPrivateToPrivate {
    php_version: Option<Version>,
}

impl FinalPrivateToPrivate {
    pub fn new(php_version: Option<Version>) -> Self {
        FinalPrivateToPrivate { php_version }
    }
}

impl Rule for FinalPrivateToPrivate {
    fn name(&self) -> &'static str {
        "final-private-to-private"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["final"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 0)))
        {
            return false;
        }
        let mut changed = false;
        walk_mut(root, &mut |node| {
            if let Node::StmtClassMethod(method) = node {
                changed |= remove_final(context.arena, method);
            }
        });
        changed
    }
}

/// Removes the `final` modifier of a private method. Its leading trivia moves
/// onto the token that now opens the method; a comment right before a later
/// `final` would be lost, so such a method is left alone.
fn remove_final<'a>(arena: &'a Arena, method: &mut StmtClassMethod<'a>) -> bool {
    if !has_modifier(method, "private") {
        return false;
    }
    match identifier_name(method.name.as_ref()) {
        Some(name) if !name.eq_ignore_ascii_case("__construct") => {}
        _ => return false,
    }
    let Some(modifiers) = method.modifiers.as_ref() else {
        return false;
    };
    let Some((index, final_token)) = modifiers
        .iter()
        .enumerate()
        .find_map(|(index, modifier)| match modifier {
            Node::Identifier(identifier) if text(identifier.value).eq_ignore_ascii_case("final") => {
                identifier.identifier_tkn.map(|token| (index, token))
            }
            _ => None,
        })
    else {
        return false;
    };
    if index > 0 && has_comment(final_token) {
        return false;
    }
    if index == 0 {
        let Some(next) = next_token(method, index) else {
            return false;
        };
        if has_comment(next) {
            return false;
        }
        *next = tokens::with_trivia(arena, next, final_token.free_floating);
    }
    if let Some(modifiers) = method.modifiers.as_mut() {
        modifiers.remove(index);
    }
    true
}

/// The token printed right after the modifier at index: the next modifier,
/// or the `function` keyword.
fn next_token<'t, 'a>(method: &'t mut StmtClassMethod<'a>, index: usize) -> Option<&'t mut &'a Token<'a>> {
    let modifiers = method.modifiers.as_mut()?;
    if index + 1 < modifiers.len() {
        return match &mut modifiers[index + 1] {
            Node::Identifier(identifier) => identifier.identifier_tkn.as_mut(),
            _ => None,
        };
    }
    method.function_tkn.as_mut()
}

fn has_comment(carrier: &Token<'_>) -> bool {
    carrier
        .free_floating
        .unwrap_or_default()
        .iter()
        .any(|trivia| trivia.id == TokenId::T_COMMENT || trivia.id == TokenId::T_DOC_COMMENT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn drops_final_before_private_and_keeps_the_docblock() {
        assert_rule(
            &FinalPrivateToPrivate::default(),
            "<?php\nclass Service\n{\n    /**\n     * Runs it.\n     */\n    final private function run()\n    {\n    }\n}",
            "<?php\nclass Service\n{\n    /**\n     * Runs it.\n     */\n    private function run()\n    {\n    }\n}",
        );
    }

    #[test]
    fn drops_final_after_private() {
        assert_rule(
            &FinalPrivateToPrivate::default(),
            "<?php\nclass Service\n{\n    private final static function run()\n    {\n    }\n}",
            "<?php\nclass Service\n{\n    private static function run()\n    {\n    }\n}",
        );
    }

    #[test]
    fn drops_final_in_a_trait() {
        assert_rule(
            &FinalPrivateToPrivate::default(),
            "<?php\ntrait Runs\n{\n    final private function run() {}\n}",
            "<?php\ntrait Runs\n{\n    private function run() {}\n}",
        );
    }

    #[test]
    fn leaves_a_final_private_constructor_untouched() {
        let source = "<?php\nabstract class Service\n{\n    final private function __construct() {}\n}";
        assert_rule(&FinalPrivateToPrivate::default(), source, source);
    }

    #[test]
    fn leaves_a_final_protected_method_untouched() {
        let source = "<?php\nclass Service\n{\n    final protected function run() {}\n}";
        assert_rule(&FinalPrivateToPrivate::default(), source, source);
    }

    #[test]
    fn leaves_a_private_method_without_final_untouched() {
        let source = "<?php\nclass Service\n{\n    private function run() {}\n}";
        assert_rule(&FinalPrivateToPrivate::default(), source, source);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php\nclass Service\n{\n    final private function run() {}\n}";
        assert_rule(&FinalPrivateToPrivate::new(Some(Version::new(7, 4))), source, source);
    }
}
