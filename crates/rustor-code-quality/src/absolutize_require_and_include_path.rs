//! Anchors a relative include or require path to the including file:
//! `require 'autoload.php'` becomes `require __DIR__ . '/autoload.php'`, and a
//! literal leading a concatenation is prefixed the same way. Absolute paths,
//! Windows drive paths, stream wrappers, `config/` paths and literals with
//! escapes are left alone.

use php_parser::ast::{Arena, ExprBinaryConcat, IntoNode, Node, ScalarMagicConstant};
use php_parser::token::TokenId;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall::plain_string;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::tokens;

/// Prefixes relative include paths with __DIR__.
pub struct AbsolutizeRequireAndIncludePath;

impl Rule for AbsolutizeRequireAndIncludePath {
    fn name(&self) -> &'static str {
        "absolutize-require-and-include-path"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let path = match node {
                Node::ExprInclude(include) => &mut include.expr,
                Node::ExprIncludeOnce(include) => &mut include.expr,
                Node::ExprRequire(include) => &mut include.expr,
                Node::ExprRequireOnce(include) => &mut include.expr,
                _ => return true,
            };
            if path.as_ref().is_some_and(would_absolutize) {
                changed = true;
            }
            *path = path.take().map(|path| absolutize(arena, path));
            true
        });
        changed
    }
}

/// The path expression anchored to __DIR__, or the path unchanged.
fn absolutize<'a>(arena: &'a Arena, path: Node<'a>) -> Node<'a> {
    match path {
        Node::ExprBrackets(brackets) => {
            brackets.expr = brackets.expr.take().map(|expr| absolutize(arena, expr));
            Node::ExprBrackets(brackets)
        }
        Node::ExprBinaryConcat(concat) => {
            concat.left = concat.left.take().map(|left| prefix_with_dir(arena, left));
            Node::ExprBinaryConcat(concat)
        }
        path => prefix_with_dir(arena, path),
    }
}

/// Whether absolutize would change the path expression.
fn would_absolutize(path: &Node<'_>) -> bool {
    match path {
        Node::ExprBrackets(brackets) => brackets.expr.as_ref().is_some_and(would_absolutize),
        Node::ExprBinaryConcat(concat) => concat.left.as_ref().is_some_and(would_prefix),
        path => would_prefix(path),
    }
}

/// Whether prefix_with_dir would replace the node.
fn would_prefix(node: &Node<'_>) -> bool {
    plain_string(node).is_some_and(is_relative)
        && matches!(node, Node::ScalarString(literal) if literal.string_tkn.is_some())
}

/// Builds `__DIR__ . '/path'` from a relative path literal, the literal's
/// leading trivia moving to __DIR__, or returns the node unchanged.
fn prefix_with_dir<'a>(arena: &'a Arena, node: Node<'a>) -> Node<'a> {
    let Some(text) = plain_string(&node) else {
        return node;
    };
    if !is_relative(text) {
        return node;
    }
    let literal = match node {
        Node::ScalarString(literal) => literal,
        other => return other,
    };
    let Some(string_tkn) = literal.string_tkn else {
        return Node::ScalarString(literal);
    };

    let quote = char::from(string_tkn.bytes()[0]);
    let relative = format!("/{}", text.strip_prefix("./").unwrap_or(text));
    let value = format!("{quote}{relative}{quote}");
    let new_string_tkn = tokens::with_trivia(
        arena,
        tokens::with_value(arena, string_tkn, &value),
        tokens::whitespace(arena, " "),
    );
    literal.string_tkn = Some(new_string_tkn);
    literal.value = new_string_tkn.value;

    let dir_tkn = tokens::with_trivia(
        arena,
        tokens::token(arena, TokenId::T_DIR, "__DIR__"),
        string_tkn.free_floating,
    );
    ExprBinaryConcat {
        left: Some(
            ScalarMagicConstant {
                magic_const_tkn: Some(dir_tkn),
                value: dir_tkn.value,
                ..Default::default()
            }
            .node(arena),
        ),
        op_tkn: Some(tokens::with_trivia(
            arena,
            tokens::char_token(arena, b'.'),
            tokens::whitespace(arena, " "),
        )),
        right: Some(Node::ScalarString(literal)),
        ..Default::default()
    }
    .node(arena)
}

fn is_relative(path: &str) -> bool {
    if path.is_empty() || path.starts_with('/') || path.contains("://") {
        return false;
    }
    !path.contains("config/") && !is_windows_drive(path)
}

/// Whether the path starts like `C:/` or `C:\`.
fn is_windows_drive(path: &str) -> bool {
    matches!(path.as_bytes(), [drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn prefixes_every_include_kind() {
        assert_rule(
            &AbsolutizeRequireAndIncludePath,
            "<?php\nrequire 'autoload.php';\nrequire_once \"autoload.php\";\ninclude 'autoload.php';\ninclude_once 'autoload.php';",
            "<?php\nrequire __DIR__ . '/autoload.php';\nrequire_once __DIR__ . \"/autoload.php\";\ninclude __DIR__ . '/autoload.php';\ninclude_once __DIR__ . '/autoload.php';",
        );
    }

    #[test]
    fn replaces_a_leading_dot_slash_and_keeps_parent_dots() {
        assert_rule(
            &AbsolutizeRequireAndIncludePath,
            "<?php\nrequire './vendor/autoload.php';\nrequire '../bootstrap.php';",
            "<?php\nrequire __DIR__ . '/vendor/autoload.php';\nrequire __DIR__ . '/../bootstrap.php';",
        );
    }

    #[test]
    fn prefixes_a_literal_leading_a_concatenation() {
        assert_rule(
            &AbsolutizeRequireAndIncludePath,
            "<?php\nrequire 'path/' . $name;",
            "<?php\nrequire __DIR__ . '/path/' . $name;",
        );
    }

    #[test]
    fn prefixes_inside_brackets() {
        assert_rule(
            &AbsolutizeRequireAndIncludePath,
            "<?php\n$config = include('settings.php');",
            "<?php\n$config = include(__DIR__ . '/settings.php');",
        );
    }

    #[test]
    fn keeps_absolute_paths_wrappers_config_paths_and_variables() {
        let source = "<?php\nrequire '/vendor/autoload.php';\nrequire 'phar://vendor/autoload.php';\nrequire 'C:/prj/autoload.php';\n$config = include 'config/module.php';\nrequire $file;\nrequire __DIR__ . 'file.php';\nrequire '/path/' . $name;";
        assert_rule(&AbsolutizeRequireAndIncludePath, source, source);
    }
}
