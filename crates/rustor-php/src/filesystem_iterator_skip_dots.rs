//! Keeps `new FilesystemIterator($path, $flags)` skipping `.` and `..` on PHP
//! 8.2+, which honours the flags given instead of always setting SKIP_DOTS:
//! appends `\FilesystemIterator::SKIP_DOTS` to flags that leave it out. Only
//! flags written as `FilesystemIterator::` constants of known value, joined by
//! `|`, are read.

use php_parser::ast::{ExprBinaryBitwiseOr, ExprClassConstFetch, IntoNode, Node};
use php_parser::token::TokenId;
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;
use php_parser::visitor::walk_mut::walk_mut;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, identifier, text};
use rustor_base::rule::internal::tokens;

const ITERATOR_CLASS: &str = "FilesystemIterator";

/// The FilesystemIterator flag constants whose value does not carry the
/// SKIP_DOTS bit. OTHER_MODE_MASK does carry it.
const FLAGS_WITHOUT_SKIP_DOTS: [&str; 10] = [
    "CURRENT_AS_PATHNAME",
    "CURRENT_AS_FILEINFO",
    "CURRENT_AS_SELF",
    "CURRENT_MODE_MASK",
    "KEY_AS_PATHNAME",
    "KEY_AS_FILENAME",
    "FOLLOW_SYMLINKS",
    "KEY_MODE_MASK",
    "NEW_CURRENT_AND_KEY",
    "UNIX_PATHS",
];

/// Appends SKIP_DOTS to the flags of a `new FilesystemIterator()`.
#[derive(Default)]
pub struct FilesystemIteratorSkipDots {
    php_version: Option<Version>,
}

impl FilesystemIteratorSkipDots {
    pub fn new(php_version: Option<Version>) -> Self {
        FilesystemIteratorSkipDots { php_version }
    }
}

impl Rule for FilesystemIteratorSkipDots {
    fn name(&self) -> &'static str {
        "filesystem-iterator-skip-dots"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["filesystemiterator"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 2)))
        {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        walk_mut(root, &mut |node| {
            let Node::ExprNew(new) = node else {
                return;
            };
            if !is_iterator_class(new.class.as_ref()) {
                return;
            }
            let Some(arguments) = new.args.as_mut() else {
                return;
            };
            if arguments.len() != 2 {
                return;
            }
            let Node::Argument(argument) = &mut arguments[1] else {
                return;
            };
            if argument.name.is_some() || argument.variadic_tkn.is_some() {
                return;
            }
            if !argument.expr.as_ref().is_some_and(lacks_skip_dots) {
                return;
            }
            let operator = tokens::with_trivia(arena, tokens::char_token(arena, b'|'), tokens::whitespace(arena, " "));
            let skip_dots = ExprClassConstFetch {
                class: Some(fully_qualified_name(
                    arena,
                    ITERATOR_CLASS,
                    tokens::whitespace(arena, " "),
                )),
                double_colon_tkn: Some(tokens::token(arena, TokenId::T_PAAMAYIM_NEKUDOTAYIM, "::")),
                r#const: Some(identifier(arena, TokenId::T_STRING, "SKIP_DOTS")),
                ..Default::default()
            }
            .node(arena);
            changed = true;
            argument.expr = Some(
                ExprBinaryBitwiseOr {
                    left: argument.expr.take(),
                    op_tkn: Some(operator),
                    right: Some(skip_dots),
                    ..Default::default()
                }
                .node(arena),
            );
        });
        changed
    }
}

/// Whether flags are a `|` chain of FilesystemIterator constants, none of
/// which carries the SKIP_DOTS bit.
fn lacks_skip_dots(flags: &Node<'_>) -> bool {
    match flags {
        Node::ExprBinaryBitwiseOr(expr) => {
            expr.left.as_ref().is_some_and(lacks_skip_dots) && expr.right.as_ref().is_some_and(lacks_skip_dots)
        }
        Node::ExprClassConstFetch(expr) => {
            if !is_iterator_class(expr.class.as_ref()) {
                return false;
            }
            matches!(&expr.r#const, Some(Node::Identifier(identifier)) if FLAGS_WITHOUT_SKIP_DOTS.contains(&text(identifier.value)))
        }
        _ => false,
    }
}

/// Whether a class name resolves to the global FilesystemIterator; a subclass
/// has its own constructor and keeps its own defaults.
fn is_iterator_class(class: Option<&Node<'_>>) -> bool {
    let Some(class @ (Node::Name(_) | Node::NameFullyQualified(_))) = class else {
        return false;
    };
    resolved_name(class).is_some_and(|resolved| {
        resolved
            .strip_prefix('\\')
            .unwrap_or(resolved)
            .eq_ignore_ascii_case(ITERATOR_CLASS)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn assert_skip_dots(source: &str, expected: &str) {
        assert_rule(&FilesystemIteratorSkipDots::default(), source, expected);
    }

    #[test]
    fn appends_the_flag_to_a_single_imported_constant() {
        assert_skip_dots(
            "<?php\nnamespace App;\nuse FilesystemIterator;\n$iterator = new FilesystemIterator(__DIR__, FilesystemIterator::KEY_AS_FILENAME);",
            "<?php\nnamespace App;\nuse FilesystemIterator;\n$iterator = new FilesystemIterator(__DIR__, FilesystemIterator::KEY_AS_FILENAME | \\FilesystemIterator::SKIP_DOTS);",
        );
    }

    #[test]
    fn appends_the_flag_to_several_fully_qualified_constants() {
        assert_skip_dots(
            r"<?php $iterator = new \FilesystemIterator(__DIR__, \FilesystemIterator::KEY_AS_FILENAME | \FilesystemIterator::FOLLOW_SYMLINKS | \FilesystemIterator::CURRENT_MODE_MASK);",
            r"<?php $iterator = new \FilesystemIterator(__DIR__, \FilesystemIterator::KEY_AS_FILENAME | \FilesystemIterator::FOLLOW_SYMLINKS | \FilesystemIterator::CURRENT_MODE_MASK | \FilesystemIterator::SKIP_DOTS);",
        );
    }

    #[test]
    fn appends_the_flag_outside_a_namespace() {
        assert_skip_dots(
            r"<?php $iterator = new FilesystemIterator($path, FilesystemIterator::UNIX_PATHS);",
            r"<?php $iterator = new FilesystemIterator($path, FilesystemIterator::UNIX_PATHS | \FilesystemIterator::SKIP_DOTS);",
        );
    }

    #[test]
    fn leaves_flags_already_carrying_the_constant_untouched() {
        let source = r"<?php $iterator = new \FilesystemIterator(__DIR__, \FilesystemIterator::FOLLOW_SYMLINKS | \FilesystemIterator::SKIP_DOTS);";
        assert_skip_dots(source, source);
    }

    #[test]
    fn leaves_a_call_without_flags_untouched() {
        let source = r"<?php $iterator = new \FilesystemIterator(__DIR__);";
        assert_skip_dots(source, source);
    }

    #[test]
    fn leaves_variable_flags_untouched() {
        let source = r"<?php $iterator = new \FilesystemIterator(__DIR__, $flags);";
        assert_skip_dots(source, source);
    }

    #[test]
    fn leaves_literal_flags_untouched() {
        let source = r"<?php $iterator = new \FilesystemIterator(__DIR__, 256);";
        assert_skip_dots(source, source);
    }

    #[test]
    fn leaves_a_mask_carrying_the_bit_untouched() {
        let source = r"<?php $iterator = new \FilesystemIterator(__DIR__, \FilesystemIterator::OTHER_MODE_MASK);";
        assert_skip_dots(source, source);
    }

    #[test]
    fn leaves_a_foreign_constant_untouched() {
        let source = r"<?php $iterator = new \FilesystemIterator(__DIR__, Flags::DEFAULT);";
        assert_skip_dots(source, source);
    }

    #[test]
    fn leaves_a_recursive_directory_iterator_untouched() {
        let source = r"<?php $iterator = new \RecursiveDirectoryIterator(__DIR__, \RecursiveDirectoryIterator::KEY_AS_FILENAME);";
        assert_skip_dots(source, source);
    }

    #[test]
    fn leaves_a_namespaced_class_of_the_same_short_name_untouched() {
        let source =
            "<?php\nnamespace App;\n$iterator = new FilesystemIterator(__DIR__, FilesystemIterator::KEY_AS_FILENAME);";
        assert_skip_dots(source, source);
    }

    #[test]
    fn skips_old_version() {
        let source = r"<?php $iterator = new \FilesystemIterator(__DIR__, \FilesystemIterator::KEY_AS_FILENAME);";
        assert_rule(
            &FilesystemIteratorSkipDots::new(Some(Version::new(8, 1))),
            source,
            source,
        );
    }
}
