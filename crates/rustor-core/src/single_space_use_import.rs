//! Collapses extra whitespace between the use keyword and the imported name to
//! a single space, so `use\n    Foo\Bar;` becomes `use Foo\Bar;` as PSR-12
//! requires.

use php_parser::ast::{Arena, Node, StmtUse};
use php_parser::token::{Token, TokenId};

use rustor_base::rector::{FileContext, Rule};

/// Normalizes the spacing between use and the first imported name.
pub struct SingleSpaceUseImport;

impl Rule for SingleSpaceUseImport {
    fn name(&self) -> &'static str {
        "single-space-use-import"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let Node::Root(file) = root else {
            return false;
        };
        let Some(statements) = file.stmts.as_mut() else {
            return false;
        };
        let mut changed = normalize_statements(context.arena, statements);
        for statement in statements.iter_mut() {
            if let Node::StmtNamespace(namespace) = statement
                && namespace.open_curly_bracket_tkn.is_some()
                && let Some(statements) = namespace.stmts.as_mut()
            {
                changed |= normalize_statements(context.arena, statements);
            }
        }
        changed
    }
}

/// Collapses the post-use whitespace of every plain import in the list. Typed
/// imports (use function a, b) are left untouched. Returns whether any changed.
fn normalize_statements<'a>(arena: &'a Arena, statements: &mut [Node<'a>]) -> bool {
    let mut changed = false;
    for statement in statements {
        let Node::StmtUseList(use_list) = statement else {
            continue;
        };
        if use_list.r#type.is_some() {
            continue;
        }
        let Some(Node::StmtUse(first_use)) = use_list.uses.as_deref_mut().and_then(|uses| uses.first_mut()) else {
            continue;
        };
        if let Some(slot) = first_import_token(first_use) {
            let collapsed = collapse_leading_whitespace(arena, slot);
            changed |= !std::ptr::eq(collapsed, *slot);
            *slot = collapsed;
        }
    }
    changed
}

/// The token carrying the whitespace printed right after the use keyword: the
/// leading backslash when the import keeps one, else the first name part.
fn first_import_token<'t, 'a>(import: &'t mut StmtUse<'a>) -> Option<&'t mut &'a Token<'a>> {
    if import.ns_separator_tkn.is_some() {
        return import.ns_separator_tkn.as_mut();
    }
    let Some(Node::Name(name)) = &mut import.r#use else {
        return None;
    };
    match name.parts.as_deref_mut()?.first_mut()? {
        Node::NamePart(part) => part.string_tkn.as_mut(),
        _ => None,
    }
}

/// The token with each whitespace of its leading trivia turned into a single
/// space, any interleaved comment preserved.
fn collapse_leading_whitespace<'a>(arena: &'a Arena, token: &'a Token<'a>) -> &'a Token<'a> {
    let trivia = token.free_floating.unwrap_or_default();
    if !trivia
        .iter()
        .any(|each| each.id == TokenId::T_WHITESPACE && each.bytes() != b" ")
    {
        return token;
    }
    let collapsed: std::vec::Vec<Token<'a>> = trivia
        .iter()
        .map(|each| {
            if each.id == TokenId::T_WHITESPACE {
                Token {
                    value: Some(b" "),
                    ..*each
                }
            } else {
                *each
            }
        })
        .collect();
    arena.alloc(Token {
        free_floating: Some(arena.alloc_slice_fill_iter(collapsed)),
        ..*token
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn collapses_a_newline_and_indent_after_use() {
        assert_rule(
            &SingleSpaceUseImport,
            "<?php\nuse\n     Doctrine\\DBAL\\Schema\\Schema;\n",
            "<?php\nuse Doctrine\\DBAL\\Schema\\Schema;\n",
        );
    }

    #[test]
    fn collapses_a_run_of_spaces_after_use() {
        assert_rule(
            &SingleSpaceUseImport,
            "<?php\nuse    Foo\\Bar;\n",
            "<?php\nuse Foo\\Bar;\n",
        );
    }

    #[test]
    fn collapses_the_whitespace_before_a_leading_backslash() {
        assert_rule(
            &SingleSpaceUseImport,
            "<?php\nuse\n    \\Foo\\Bar;\n",
            "<?php\nuse \\Foo\\Bar;\n",
        );
    }

    #[test]
    fn leaves_a_single_space_untouched() {
        assert_rule(
            &SingleSpaceUseImport,
            "<?php\nuse Foo\\Bar;\n",
            "<?php\nuse Foo\\Bar;\n",
        );
    }

    #[test]
    fn keeps_an_aliased_import_alias_spacing() {
        assert_rule(
            &SingleSpaceUseImport,
            "<?php\nuse\n    Foo\\Bar as Baz;\n",
            "<?php\nuse Foo\\Bar as Baz;\n",
        );
    }

    #[test]
    fn leaves_a_typed_group_import_untouched() {
        let source = "<?php\nuse function\n    foo;\n";
        assert_rule(&SingleSpaceUseImport, source, source);
    }

    #[test]
    fn normalizes_imports_inside_a_braced_namespace() {
        assert_rule(
            &SingleSpaceUseImport,
            "<?php\nnamespace App {\n    use\n        Foo\\Bar;\n}\n",
            "<?php\nnamespace App {\n    use Foo\\Bar;\n}\n",
        );
    }
}
