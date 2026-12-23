//! Drops `final` from a constant of a final class, where nothing can extend the
//! class to override the constant anyway.

use php_parser::ast::{Arena, Node, StmtClassConstList};
use php_parser::token::Token;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk;
use rustor_base::rule::internal::tokens;

/// Removes `final` from the constants of a final class.
pub struct RemoveFinalFromConst;

impl Rule for RemoveFinalFromConst {
    fn name(&self) -> &'static str {
        "remove-final-from-const"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["final"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            if final_index(class.modifiers.as_deref()).is_none() {
                return true;
            }
            for statement in class.stmts.iter_mut().flatten() {
                if let Node::StmtClassConstList(constant_list) = statement {
                    changed |= remove_final(arena, constant_list);
                }
            }
            true
        });
        changed
    }
}

/// Removes the `final` modifier of a constant declaration. Its leading trivia
/// moves onto the token now opening the declaration; a comment that would be
/// lost leaves the declaration alone. Returns whether it removed it.
fn remove_final<'a>(arena: &'a Arena, constant_list: &mut StmtClassConstList<'a>) -> bool {
    let Some(index) = final_index(constant_list.modifiers.as_deref()) else {
        return false;
    };
    let Some(modifiers) = constant_list.modifiers.as_mut() else {
        return false;
    };
    let Node::Identifier(final_modifier) = &modifiers[index] else {
        return false;
    };
    let final_tkn = final_modifier.identifier_tkn;
    if index > 0 && !nodewalk::token_comments(final_tkn).is_empty() {
        return false;
    }
    if index == 0 {
        let trivia = final_tkn.and_then(|token| token.free_floating);
        let next: &mut Option<&'a Token<'a>> = if index + 1 < modifiers.len() {
            match &mut modifiers[index + 1] {
                Node::Identifier(identifier) => &mut identifier.identifier_tkn,
                _ => return false,
            }
        } else {
            &mut constant_list.const_tkn
        };
        let Some(next_tkn) = *next else {
            return false;
        };
        if !nodewalk::token_comments(Some(next_tkn)).is_empty() {
            return false;
        }
        *next = Some(tokens::with_trivia(arena, next_tkn, trivia));
    }
    if let Some(modifiers) = constant_list.modifiers.as_mut() {
        modifiers.remove(index);
    }
    true
}

/// The position of the `final` modifier.
fn final_index(modifiers: Option<&[Node<'_>]>) -> Option<usize> {
    modifiers.unwrap_or_default().iter().position(|modifier| {
        matches!(modifier, Node::Identifier(identifier)
            if identifier.identifier_tkn.is_some()
                && identifier.value.unwrap_or_default().eq_ignore_ascii_case(b"final"))
    })
}

#[cfg(test)]
mod tests {
    use super::RemoveFinalFromConst;
    use rustor_base::testing::assert_rule;

    #[test]
    fn drops_final_from_a_constant_of_a_final_class() {
        assert_rule(
            &RemoveFinalFromConst,
            "<?php\nfinal class SomeClass\n{\n    final public const NAME = 'value';\n}\n",
            "<?php\nfinal class SomeClass\n{\n    public const NAME = 'value';\n}\n",
        );
    }

    #[test]
    fn drops_final_written_after_the_visibility() {
        assert_rule(
            &RemoveFinalFromConst,
            "<?php\nfinal class SomeClass\n{\n    public final const NAME = 'value';\n}\n",
            "<?php\nfinal class SomeClass\n{\n    public const NAME = 'value';\n}\n",
        );
    }

    #[test]
    fn keeps_the_docblock_and_attribute_line() {
        assert_rule(
            &RemoveFinalFromConst,
            "<?php\nfinal readonly class SomeClass\n{\n    /** the name */\n    #[Deprecated]\n    final const NAME = 'value';\n}\n",
            "<?php\nfinal readonly class SomeClass\n{\n    /** the name */\n    #[Deprecated]\n    const NAME = 'value';\n}\n",
        );
    }

    #[test]
    fn skips_a_constant_of_a_class_that_is_not_final() {
        let source = "<?php\nclass SomeClass\n{\n    final public const NAME = 'value';\n}\n";
        assert_rule(&RemoveFinalFromConst, source, source);
    }

    #[test]
    fn skips_a_constant_of_an_interface() {
        let source = "<?php\ninterface SomeInterface\n{\n    final public const NAME = 'value';\n}\n";
        assert_rule(&RemoveFinalFromConst, source, source);
    }

    #[test]
    fn skips_a_constant_that_is_not_final() {
        let source = "<?php\nfinal class SomeClass\n{\n    public const NAME = 'value';\n}\n";
        assert_rule(&RemoveFinalFromConst, source, source);
    }
}
