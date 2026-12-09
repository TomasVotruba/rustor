//! Drops an import alias that repeats the last part of the imported name, so
//! `use App\Mapping as Mapping;` becomes `use App\Mapping;`.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::token_comments;

/// Removes the alias of every import aliased to its own short name.
pub struct RemoveUselessAliasInUseStatement;

impl Rule for RemoveUselessAliasInUseStatement {
    fn name(&self) -> &'static str {
        "remove-useless-alias-in-use-statement"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, _context: &FileContext<'a>) -> bool {
        let Node::Root(file) = root else {
            return false;
        };
        let Some(statements) = file.stmts.as_mut() else {
            return false;
        };
        let mut changed = remove_useless_aliases(statements);
        for statement in statements.iter_mut() {
            if let Node::StmtNamespace(namespace) = statement
                && let Some(statements) = namespace.stmts.as_mut()
            {
                changed |= remove_useless_aliases(statements);
            }
        }
        changed
    }
}

/// Drops the alias of each single-name import whose alias equals, case
/// included, the last part of the imported name. Returns whether it dropped any.
fn remove_useless_aliases(statements: &mut [Node<'_>]) -> bool {
    let mut changed = false;
    for statement in statements {
        let Node::StmtUseList(use_list) = statement else {
            continue;
        };
        let Some([Node::StmtUse(import)]) = use_list.uses.as_deref_mut() else {
            continue;
        };
        if import.as_tkn.is_none() {
            continue;
        }
        let Some(Node::Identifier(alias)) = &import.alias else {
            continue;
        };
        if alias.identifier_tkn.is_none()
            || !token_comments(import.as_tkn).is_empty()
            || !token_comments(alias.identifier_tkn).is_empty()
        {
            continue;
        }
        if last_name_part(import.r#use.as_ref()) != Some(alias.value.unwrap_or_default()) {
            continue;
        }
        import.as_tkn = None;
        import.alias = None;
        changed = true;
    }
    changed
}

/// The last part of an imported name.
fn last_name_part<'a>(name: Option<&Node<'a>>) -> Option<&'a [u8]> {
    let parts = match name? {
        Node::Name(name) => name.parts.as_deref()?,
        Node::NameFullyQualified(name) => name.parts.as_deref()?,
        _ => return None,
    };
    match parts.last()? {
        Node::NamePart(part) => Some(part.value.unwrap_or_default()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn drops_an_alias_repeating_the_last_name_part() {
        assert_rule(
            &RemoveUselessAliasInUseStatement,
            "<?php\n\nnamespace App;\n\nuse Doctrine\\ORM\\Mapping as Mapping;\n",
            "<?php\n\nnamespace App;\n\nuse Doctrine\\ORM\\Mapping;\n",
        );
    }

    #[test]
    fn drops_an_alias_of_a_global_class_in_a_file_without_namespace() {
        assert_rule(
            &RemoveUselessAliasInUseStatement,
            "<?php\n\nuse stdClass as stdClass;\n",
            "<?php\n\nuse stdClass;\n",
        );
    }

    #[test]
    fn drops_an_alias_inside_a_braced_namespace() {
        assert_rule(
            &RemoveUselessAliasInUseStatement,
            "<?php\nnamespace App {\n    use function Foo\\bar as bar;\n}\n",
            "<?php\nnamespace App {\n    use function Foo\\bar;\n}\n",
        );
    }

    #[test]
    fn skips_an_alias_that_renames_the_import() {
        let source = "<?php\n\nuse Doctrine\\ORM\\Mapping as ORM;\n";
        assert_rule(&RemoveUselessAliasInUseStatement, source, source);
    }

    #[test]
    fn skips_an_alias_differing_only_in_case() {
        let source = "<?php\n\nuse Doctrine\\ORM\\Mapping as mapping;\n";
        assert_rule(&RemoveUselessAliasInUseStatement, source, source);
    }

    #[test]
    fn skips_an_import_listing_several_names() {
        let source = "<?php\n\nuse Foo\\Bar as Bar, Foo\\Baz;\n";
        assert_rule(&RemoveUselessAliasInUseStatement, source, source);
    }

    #[test]
    fn skips_an_alias_carrying_a_comment() {
        let source = "<?php\n\nuse Foo\\Bar as /* keep */ Bar;\n";
        assert_rule(&RemoveUselessAliasInUseStatement, source, source);
    }
}
