//! Renames the long `$HTTP_*_VARS` arrays, removed in PHP 5.4, to the
//! superglobals they mirrored: `$HTTP_SERVER_VARS` to `$_SERVER` and so on.

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::tokens;

const SUPERGLOBAL_BY_LONG_NAME: [(&str, &str); 7] = [
    ("$HTTP_SERVER_VARS", "$_SERVER"),
    ("$HTTP_GET_VARS", "$_GET"),
    ("$HTTP_POST_VARS", "$_POST"),
    ("$HTTP_POST_FILES", "$_FILES"),
    ("$HTTP_SESSION_VARS", "$_SESSION"),
    ("$HTTP_ENV_VARS", "$_ENV"),
    ("$HTTP_COOKIE_VARS", "$_COOKIE"),
];

/// Renames `$HTTP_*_VARS` variables to their superglobals.
#[derive(Default)]
pub struct HttpVarsToSuperglobals {
    php_version: Option<Version>,
}

impl HttpVarsToSuperglobals {
    pub fn new() -> Self {
        HttpVarsToSuperglobals { php_version: None }
    }

    pub fn with_version(php_version: Version) -> Self {
        HttpVarsToSuperglobals {
            php_version: Some(php_version),
        }
    }
}

impl Rule for HttpVarsToSuperglobals {
    fn name(&self) -> &'static str {
        "http-vars-to-superglobals"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["$http_"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(5, 3)))
        {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::ExprVariable(variable) = node else {
                return true;
            };
            let Some(Node::Identifier(identifier)) = &mut variable.name else {
                return true;
            };
            let name = text(identifier.value);
            let Some((_, superglobal)) = SUPERGLOBAL_BY_LONG_NAME.iter().find(|(long, _)| *long == name) else {
                return true;
            };
            let value: &'a str = arena.alloc_str(superglobal);
            identifier.value = Some(value.as_bytes());
            changed = true;
            if let Some(token) = identifier.identifier_tkn {
                identifier.identifier_tkn = Some(tokens::with_value(arena, token, superglobal));
            }
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::HttpVarsToSuperglobals;
    use rustor_base::testing::assert_rule;

    #[test]
    fn applies() {
        let cases = [
            // renames $HTTP_SERVER_VARS
            (
                "<?php\n$value = $HTTP_SERVER_VARS[$key];\n",
                "<?php\n$value = $_SERVER[$key];\n",
            ),
            // renames every long array
            (
                "<?php\nfoo($HTTP_GET_VARS, $HTTP_POST_VARS, $HTTP_POST_FILES, $HTTP_SESSION_VARS, $HTTP_ENV_VARS, $HTTP_COOKIE_VARS);\n",
                "<?php\nfoo($_GET, $_POST, $_FILES, $_SESSION, $_ENV, $_COOKIE);\n",
            ),
            // keeps other variables
            (
                "<?php\n$value = $HTTP_OTHER_VARS;\n",
                "<?php\n$value = $HTTP_OTHER_VARS;\n",
            ),
        ];
        for (source, expected) in cases {
            assert_rule(&HttpVarsToSuperglobals::new(), source, expected);
        }
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php\n$value = $HTTP_SERVER_VARS;\n";
        assert_rule(
            &HttpVarsToSuperglobals::with_version(Version::new(5, 2)),
            source,
            source,
        );
    }
}
