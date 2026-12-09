//! Drops the redundant leading namespace separator from an import, so
//! `use \Foo\Bar;` becomes `use Foo\Bar;`.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::tokens;

/// Removes the leading namespace separator from plain and grouped imports.
pub struct NoLeadingImportSlash;

impl Rule for NoLeadingImportSlash {
    fn name(&self) -> &'static str {
        "no-leading-import-slash"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let separator = match node {
                Node::StmtUse(node) => &mut node.ns_separator_tkn,
                Node::StmtGroupUseList(node) => &mut node.leading_ns_separator_tkn,
                _ => return true,
            };
            // the trivia stays, so only the `\` vanishes
            if let Some(token) = separator {
                *token = tokens::with_value(arena, token, "");
                changed = true;
            }
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::NoLeadingImportSlash;
    use rustor_base::testing::assert_rule;

    #[test]
    fn applies() {
        let cases = [
            // drops the leading backslash from an import
            (r"<?php use \App\Foo;", r"<?php use App\Foo;"),
            // keeps an import without a leading backslash untouched
            (r"<?php use App\Foo;", r"<?php use App\Foo;"),
            // drops the leading backslash from an aliased import
            (r"<?php use \App\Foo as Bar;", r"<?php use App\Foo as Bar;"),
            // drops the leading backslash from a grouped import
            (r"<?php use \App\{Foo, Bar};", r"<?php use App\{Foo, Bar};"),
        ];
        for (source, expected) in cases {
            assert_rule(&NoLeadingImportSlash, source, expected);
        }
    }
}
