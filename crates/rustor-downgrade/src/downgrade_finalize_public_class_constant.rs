//! Drops `final` from a class constant, which PHP 8.1 added - port of Rector's
//! DowngradeFinalizePublicClassConstantRector.

use php_parser::ast::{Arena, Node, StmtClassConstList};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{inspect_mut, token_comments};
use rustor_base::rule::internal::tokens;

/// Replaces `final public const NAME` with `public const NAME`.
#[derive(Default)]
pub struct DowngradeFinalizePublicClassConstant;

impl Rule for DowngradeFinalizePublicClassConstant {
    fn name(&self) -> &'static str {
        "downgrade-finalize-public-class-constant"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["final"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClassConstList(constant_list) = node {
                changed |= remove_final(arena, constant_list);
            }
            true
        });
        changed
    }
}

/// Removes the `final` modifier; when it opens the declaration, its leading trivia moves onto the token printed
/// next. Reports whether it removed it.
fn remove_final<'a>(arena: &'a Arena, constant_list: &mut StmtClassConstList<'a>) -> bool {
    let Some(modifiers) = constant_list.modifiers.as_mut() else {
        return false;
    };
    let mut found = None;
    for (position, modifier) in modifiers.iter().enumerate() {
        if let Node::Identifier(identifier) = modifier
            && let Some(token) = identifier.identifier_tkn
            && text(identifier.value).eq_ignore_ascii_case("final")
        {
            found = Some((position, token));
        }
    }
    let Some((index, final_token)) = found else {
        return false;
    };
    if index > 0 && !token_comments(Some(final_token)).is_empty() {
        return false;
    }
    if index == 0 {
        let next = if index + 1 < modifiers.len() {
            match &mut modifiers[index + 1] {
                Node::Identifier(identifier) => identifier.identifier_tkn.as_mut(),
                _ => None,
            }
        } else {
            constant_list.const_tkn.as_mut()
        };
        let Some(next) = next else {
            return false;
        };
        if !token_comments(Some(next)).is_empty() {
            return false;
        }
        *next = tokens::with_trivia(arena, next, final_token.free_floating);
    }
    if let Some(modifiers) = constant_list.modifiers.as_mut() {
        modifiers.remove(index);
    }
    true
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeFinalizePublicClassConstant;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(
            &DowngradeFinalizePublicClassConstant,
            Version::new(8, 4),
            source,
            expected,
        );
    }

    #[test]
    fn final_public_constant() {
        check(
            "<?php

class SomeClass
{
    final public const NAME = 'value';
}",
            "<?php

class SomeClass
{
    public const NAME = 'value';
}",
        );
    }

    #[test]
    fn final_after_visibility_keeps_docblock() {
        check(
            "<?php

class SomeClass
{
    /** the name */
    public final const NAME = 'value';
}",
            "<?php

class SomeClass
{
    /** the name */
    public const NAME = 'value';
}",
        );
    }

    #[test]
    fn skip_constant_without_final() {
        let source = "<?php

class SomeClass
{
    public const NAME = 'value';
}";
        check(source, source);
    }
}
