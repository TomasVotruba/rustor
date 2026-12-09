//! Replaces the empty base path of `Path::isBasePath()`, deprecated in Symfony 8.2, with "/".

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::string_value;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::symfony::{
    is_class_name, is_identifier, positional_argument_mut, replace_expr, single_quoted_string,
};

const PATH_CLASS: &str = "Symfony\\Component\\Filesystem\\Path";

/// Turns an empty string base path of `Path::isBasePath()` into `'/'`.
pub struct EmptyBasePathToRoot;

impl Rule for EmptyBasePathToRoot {
    fn name(&self) -> &'static str {
        "empty-base-path-to-root"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::ExprStaticCall(call) = node else {
                return true;
            };
            if !call
                .class
                .as_ref()
                .is_some_and(|class| is_class_name(class, PATH_CLASS))
                || !is_identifier(call.call.as_ref(), "isBasePath")
            {
                return true;
            }
            let Some(argument) = positional_argument_mut(call.args.as_deref_mut().unwrap_or_default(), 0) else {
                return true;
            };
            if !argument
                .expr
                .as_ref()
                .and_then(string_value)
                .is_some_and(|value| value.is_empty())
            {
                return true;
            }
            replace_expr(arena, argument, single_quoted_string(arena, "/"));
            changed = true;
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::EmptyBasePathToRoot;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&EmptyBasePathToRoot, source, expected);
    }

    #[test]
    fn replaces_the_empty_base_path_with_the_root() {
        check(
            "<?php
use Symfony\\Component\\Filesystem\\Path;
$isBasePath = Path::isBasePath('', $path);",
            "<?php
use Symfony\\Component\\Filesystem\\Path;
$isBasePath = Path::isBasePath('/', $path);",
        );
    }

    #[test]
    fn leaves_a_non_empty_base_path_untouched() {
        check(
            "<?php
use Symfony\\Component\\Filesystem\\Path;
Path::isBasePath('/var/www', $path);
Path::isBasePath($basePath, $path);",
            "<?php
use Symfony\\Component\\Filesystem\\Path;
Path::isBasePath('/var/www', $path);
Path::isBasePath($basePath, $path);",
        );
    }

    #[test]
    fn leaves_named_arguments_untouched() {
        check(
            "<?php
use Symfony\\Component\\Filesystem\\Path;
Path::isBasePath(ofPath: '', basePath: $basePath);",
            "<?php
use Symfony\\Component\\Filesystem\\Path;
Path::isBasePath(ofPath: '', basePath: $basePath);",
        );
    }

    #[test]
    fn leaves_is_base_path_of_another_class_untouched() {
        check(
            "<?php
Other::isBasePath('', $path);",
            "<?php
Other::isBasePath('', $path);",
        );
    }
}
