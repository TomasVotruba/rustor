//! Replaces `restore_include_path()`, deprecated in PHP 7.4, with
//! `ini_restore('include_path')`, which is what the function did internally.

use php_parser::ast::{Argument, IntoNode, Node, ScalarString, Vec};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall::named;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::tokens;

/// Turns `restore_include_path()` into `ini_restore('include_path')`.
#[derive(Default)]
pub struct RestoreIncludePathToIniRestore {
    pub php_version: Option<Version>,
}

impl RestoreIncludePathToIniRestore {
    pub fn new(php_version: Option<Version>) -> Self {
        RestoreIncludePathToIniRestore { php_version }
    }
}

impl Rule for RestoreIncludePathToIniRestore {
    fn name(&self) -> &'static str {
        "restore-include-path-to-ini-restore"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["restore_include_path"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 4)))
        {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if named(node, "restore_include_path", 0).is_none() {
                return true;
            }
            let Node::ExprFunctionCall(call) = node else {
                return true;
            };
            let literal = tokens::token(arena, TokenId::T_CONSTANT_ENCAPSED_STRING, "'include_path'");
            let mut arguments = Vec::new_in(arena);
            arguments.push(
                Argument {
                    expr: Some(
                        ScalarString {
                            string_tkn: Some(literal),
                            value: literal.value,
                            ..Default::default()
                        }
                        .node(arena),
                    ),
                    ..Default::default()
                }
                .node(arena),
            );
            call.args = Some(arguments);
            changed = true;
            let parts = match call.function.as_mut() {
                Some(Node::Name(name)) => name.parts.as_deref_mut(),
                Some(Node::NameFullyQualified(name)) => name.parts.as_deref_mut(),
                _ => None,
            };
            if let Some([Node::NamePart(part)]) = parts {
                if let Some(token) = part.string_tkn {
                    part.string_tkn = Some(tokens::with_value(arena, token, "ini_restore"));
                }
                part.value = Some(b"ini_restore");
            }
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::RestoreIncludePathToIniRestore;
    use rustor_base::testing::assert_rule;

    #[test]
    fn applies() {
        let cases = [
            // replaces restore_include_path()
            ("<?php restore_include_path();", "<?php ini_restore('include_path');"),
            // replaces a root-qualified call
            (
                r#"<?php \restore_include_path();"#,
                r#"<?php \ini_restore('include_path');"#,
            ),
            // leaves a first-class callable untouched
            (
                "<?php $f = restore_include_path(...);",
                "<?php $f = restore_include_path(...);",
            ),
            // leaves a namespaced function untouched
            (
                r#"<?php Paths\restore_include_path();"#,
                r#"<?php Paths\restore_include_path();"#,
            ),
        ];
        for (source, expected) in cases {
            assert_rule(&RestoreIncludePathToIniRestore::default(), source, expected);
        }
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php restore_include_path();";
        assert_rule(
            &RestoreIncludePathToIniRestore::new(Some(Version::new(7, 3))),
            source,
            source,
        );
    }
}
