//! Quotes the bare constant name of `define(FOO, ...)` into
//! `define('FOO', ...)`. Like Rector, every define() whose name is a constant
//! fetch is quoted, unless that constant is known to hold a string - a built-in
//! string constant or one the file itself defines with a string literal.

use std::collections::HashSet;

use php_parser::ast::{Argument, ExprFunctionCall, IntoNode, Node, ScalarString};
use php_parser::token::TokenId;
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::{funccall, nodewalk, tokens};

/// The core constants PHPStan types as string.
const BUILTIN_STRING_CONSTANTS: [&str; 23] = [
    "PHP_EOL",
    "PHP_VERSION",
    "PHP_EXTRA_VERSION",
    "PHP_OS",
    "PHP_OS_FAMILY",
    "PHP_SAPI",
    "PHP_BINARY",
    "DIRECTORY_SEPARATOR",
    "PATH_SEPARATOR",
    "DEFAULT_INCLUDE_PATH",
    "PEAR_INSTALL_DIR",
    "PEAR_EXTENSION_DIR",
    "PHP_EXTENSION_DIR",
    "PHP_PREFIX",
    "PHP_BINDIR",
    "PHP_LIBDIR",
    "PHP_DATADIR",
    "PHP_SYSCONFDIR",
    "PHP_LOCALSTATEDIR",
    "PHP_CONFIG_FILE_PATH",
    "PHP_CONFIG_FILE_SCAN_DIR",
    "PHP_SHLIB_SUFFIX",
    "PHP_MANDIR",
];

/// Quotes the bare constant name of a define().
#[derive(Default)]
pub struct StringifyDefine {
    php_version: Option<Version>,
}

impl StringifyDefine {
    pub fn with_version(php_version: Option<Version>) -> Self {
        StringifyDefine { php_version }
    }
}

impl Rule for StringifyDefine {
    fn name(&self) -> &'static str {
        "stringify-define"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["define"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 2)))
        {
            return false;
        }
        let string_constants = file_string_constants(root);
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            let Node::ExprFunctionCall(call) = node else {
                return true;
            };
            if !funccall::single_name_part(call.function.as_ref())
                .is_some_and(|part| text(part.value).eq_ignore_ascii_case("define"))
            {
                return true;
            }
            let Some(argument) = name_argument(call) else {
                return true;
            };
            let Some(Node::ExprConstFetch(constant)) = argument.expr.as_ref() else {
                return true;
            };
            let name = constant.r#const.as_ref().map(constant_name).unwrap_or_default();
            if name.is_empty() || BUILTIN_STRING_CONSTANTS.contains(&name.as_str()) || string_constants.contains(&name)
            {
                return true;
            }
            let trivia = argument
                .expr
                .as_ref()
                .and_then(nodewalk::leading_token)
                .and_then(|leading| leading.free_floating);
            let token = tokens::with_trivia(
                arena,
                tokens::token(arena, TokenId::T_CONSTANT_ENCAPSED_STRING, &format!("'{name}'")),
                trivia,
            );
            argument.expr = Some(
                ScalarString {
                    string_tkn: Some(token),
                    value: token.value,
                    ..Default::default()
                }
                .node(arena),
            );
            changed = true;
            true
        });
        changed
    }
}

/// The `constant_name` argument of a define() call, named or first positional.
fn name_argument<'t, 'a>(call: &'t mut ExprFunctionCall<'a>) -> Option<&'t mut Argument<'a>> {
    for (index, argument) in call.args.iter_mut().flatten().enumerate() {
        let Node::Argument(argument) = argument else {
            return None;
        };
        if argument.variadic_tkn.is_some() || argument.expr.is_none() {
            return None;
        }
        if let Some(name) = &argument.name {
            if matches!(name, Node::Identifier(identifier) if text(identifier.value) == "constant_name") {
                return Some(&mut **argument);
            }
            continue;
        }
        if index == 0 {
            return Some(&mut **argument);
        }
    }
    None
}

/// Names a constant fetch as Rector's name resolver does: an unqualified or
/// root-qualified name as written, a qualified one resolved against the
/// namespace and imports.
fn constant_name(name_node: &Node<'_>) -> String {
    let parts = match name_node {
        Node::Name(name) => {
            let parts = name.parts.as_deref().unwrap_or_default();
            if parts.len() > 1
                && let Some(resolved) = resolved_name(name_node)
            {
                return resolved.strip_prefix('\\').unwrap_or(resolved).to_string();
            }
            parts
        }
        Node::NameFullyQualified(name) => name.parts.as_deref().unwrap_or_default(),
        Node::NameRelative(_) => {
            let resolved = resolved_name(name_node).unwrap_or_default();
            return resolved.strip_prefix('\\').unwrap_or(resolved).to_string();
        }
        _ => &[],
    };
    let mut values = Vec::new();
    for part in parts {
        let Node::NamePart(part) = part else {
            return String::new();
        };
        values.push(text(part.value));
    }
    values.join("\\")
}

/// The constants the file defines with a string literal, through
/// define('NAME', '...') or `const NAME = '...'`.
fn file_string_constants(root: &Node<'_>) -> HashSet<String> {
    let mut constants = HashSet::new();
    nodewalk::inspect(root, &mut |node| {
        match node {
            Node::StmtConstList(list) => {
                for constant in list.consts.iter().flatten() {
                    let Node::StmtConstant(constant) = constant else {
                        continue;
                    };
                    let Some(Node::Identifier(identifier)) = &constant.name else {
                        continue;
                    };
                    if constant.expr.as_ref().is_some_and(is_string_literal) {
                        constants.insert(text(identifier.value).to_string());
                    }
                }
            }
            Node::ExprFunctionCall(_) => {
                if let Some(call) = funccall::named(node, "define", 2) {
                    let arguments: Vec<_> = call
                        .args
                        .iter()
                        .flatten()
                        .filter_map(|argument| match argument {
                            Node::Argument(argument) => argument.expr.as_ref(),
                            _ => None,
                        })
                        .collect();
                    if let [name, value] = arguments.as_slice()
                        && let Some(name) = funccall::plain_string(name)
                        && is_string_literal(value)
                    {
                        constants.insert(name.to_string());
                    }
                }
            }
            _ => {}
        }
        true
    });
    constants
}

fn is_string_literal(expr: &Node<'_>) -> bool {
    matches!(
        expr,
        Node::ScalarString(_) | Node::ScalarEncapsed(_) | Node::ScalarHeredoc(_)
    )
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::StringifyDefine;
    use rustor_base::testing::assert_rule;

    fn assert(source: &str, expected: &str) {
        assert_rule(&StringifyDefine::default(), source, expected);
    }

    #[test]
    fn quotes_a_define_guarded_by_an_if() {
        assert(
            r"<?php if (!defined('FOO')) { define(FOO, 1); }",
            r"<?php if (!defined('FOO')) { define('FOO', 1); }",
        );
    }

    #[test]
    fn quotes_a_define_in_an_unbraced_if() {
        assert(
            r#"<?php if (!defined("FOO")) define(FOO, 1);"#,
            r#"<?php if (!defined("FOO")) define('FOO', 1);"#,
        );
    }

    #[test]
    fn quotes_a_define_guarded_by() {
        assert(
            r"<?php defined('FOO') || define(FOO, 1);",
            r"<?php defined('FOO') || define('FOO', 1);",
        );
    }

    #[test]
    fn quotes_an_unguarded_define() {
        assert(r"<?php define(FOO, 1);", r"<?php define('FOO', 1);");
    }

    #[test]
    fn quotes_a_define_in_a_namespaced_file() {
        assert(
            r"<?php namespace App; define(FOO, 1);",
            r"<?php namespace App; define('FOO', 1);",
        );
    }

    #[test]
    fn quotes_a_named_constant_name_argument() {
        assert(
            r"<?php define(value: 1, constant_name: FOO);",
            r"<?php define(value: 1, constant_name: 'FOO');",
        );
    }

    #[test]
    fn keeps_a_built_in_string_constant() {
        assert(r"<?php define(PHP_EOL, 1);", r"<?php define(PHP_EOL, 1);");
    }

    #[test]
    fn keeps_a_constant_the_file_defines_as_a_string() {
        assert(
            r"<?php const NAME = 'FOO'; define(NAME, 1);",
            r"<?php const NAME = 'FOO'; define(NAME, 1);",
        );
    }

    #[test]
    fn keeps_a_quoted_name() {
        assert(
            r"<?php if (!defined('FOO')) { define('FOO', 1); }",
            r"<?php if (!defined('FOO')) { define('FOO', 1); }",
        );
    }

    #[test]
    fn skips_old_version() {
        let source = r"<?php define(FOO, 1);";
        assert_rule(&StringifyDefine::with_version(Some(Version::new(7, 1))), source, source);
    }
}
