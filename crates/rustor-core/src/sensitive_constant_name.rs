//! Writes a constant fetched in another case than it was declared in with its
//! declared name. PHP 7.3 deprecated case-insensitive constants and 8.0
//! dropped them, so `foo` stops reaching a constant declared as
//! `define('FOO', 42, true)`. A fetch is rewritten only when the same file
//! declares an upper-case constant of that name case-insensitively.

use std::collections::HashSet;

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall::{is_constant, named, single_name_part};
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, leading_token};

/// Rewrites a constant fetch to the case its case-insensitive declaration
/// used.
#[derive(Default)]
pub struct SensitiveConstantName {
    pub php_version: Option<Version>,
}

impl SensitiveConstantName {
    pub fn new(php_version: Option<Version>) -> Self {
        SensitiveConstantName { php_version }
    }
}

impl Rule for SensitiveConstantName {
    fn name(&self) -> &'static str {
        "sensitive-constant-name"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["define"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 3)))
        {
            return false;
        }
        let declared = case_insensitive_constants(root);
        if declared.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::ExprConstFetch(fetch) = node else {
                return true;
            };
            let Some(part) = single_name_part(fetch.r#const.as_ref()) else {
                return true;
            };
            let name = text(part.value);
            let upper = name.to_uppercase();
            if name == upper || !declared.contains(&upper) {
                return true;
            }
            let trivia = fetch
                .r#const
                .as_ref()
                .and_then(leading_token)
                .and_then(|token| token.free_floating);
            fetch.r#const = Some(fully_qualified_name(arena, &upper, trivia));
            changed = true;
            true
        });
        changed
    }
}

/// The upper-case names the file declares with `define('NAME', $value, true)`.
fn case_insensitive_constants(root: &Node<'_>) -> HashSet<String> {
    let mut declared = HashSet::new();
    inspect(root, &mut |node| {
        let Some(call) = named(node, "define", 3) else {
            return true;
        };
        let arguments = call.args.as_deref().unwrap_or_default();
        let expression = |index: usize| match arguments.get(index) {
            Some(Node::Argument(argument)) => argument.expr.as_ref(),
            _ => None,
        };
        if !expression(2).is_some_and(|expr| is_constant(expr, "true")) {
            return true;
        }
        if let Some(Node::ScalarString(literal)) = expression(0)
            && let Some(name) = upper_case_name(text(literal.value))
        {
            declared.insert(name.to_string());
        }
        true
    });
    declared
}

/// The name in a quoted upper-case constant name literal.
fn upper_case_name(literal: &str) -> Option<&str> {
    let bytes = literal.as_bytes();
    if bytes.len() < 3 || !matches!(bytes[0], b'\'' | b'"') || !matches!(bytes[bytes.len() - 1], b'\'' | b'"') {
        return None;
    }
    let name = &literal[1..literal.len() - 1];
    let mut characters = name.bytes();
    let first = characters.next()?;
    if !(first.is_ascii_uppercase() || first == b'_')
        || !characters
            .all(|character| character.is_ascii_uppercase() || character.is_ascii_digit() || character == b'_')
    {
        return None;
    }
    Some(name)
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::SensitiveConstantName;
    use rustor_base::testing::assert_rule;

    #[test]
    fn applies() {
        let cases = [
            // rewrites a fetch of a case-insensitive constant
            (
                "<?php define('FOO', 42, true); FOO; var_dump(foo); $a = Foo;",
                r#"<?php define('FOO', 42, true); FOO; var_dump(\FOO); $a = \FOO;"#,
            ),
            // leaves a case-sensitive constant untouched
            (
                "<?php define('FOO', 42); var_dump(foo);",
                "<?php define('FOO', 42); var_dump(foo);",
            ),
            // leaves an undeclared constant untouched
            ("<?php var_dump(foo);", "<?php var_dump(foo);"),
            // leaves a constant declared in mixed case untouched
            (
                "<?php define('Foo', 42, true); var_dump(foo);",
                "<?php define('Foo', 42, true); var_dump(foo);",
            ),
            // leaves a namespaced fetch untouched
            (
                r#"<?php define('FOO', 42, true); var_dump(Abc\foo);"#,
                r#"<?php define('FOO', 42, true); var_dump(Abc\foo);"#,
            ),
        ];
        for (source, expected) in cases {
            assert_rule(&SensitiveConstantName::default(), source, expected);
        }
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php define('FOO', 42, true); var_dump(foo);";
        assert_rule(&SensitiveConstantName::new(Some(Version::new(7, 2))), source, source);
    }
}
