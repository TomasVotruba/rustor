//! Replaces `dirname(__FILE__)` with `__DIR__`. It requires PHP 5.3+.

use php_parser::ast::{IntoNode, Node, ScalarMagicConstant};
use php_parser::token::{Token, TokenId};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{self, comment_text, leading_token};
use rustor_base::rule::internal::tokens;

/// Replaces `dirname(__FILE__)` with `__DIR__`.
#[derive(Default)]
pub struct DirnameFileConstantToDirConstant {
    pub php_version: Option<Version>,
}

impl DirnameFileConstantToDirConstant {
    pub fn new(php_version: Option<Version>) -> Self {
        DirnameFileConstantToDirConstant { php_version }
    }
}

impl Rule for DirnameFileConstantToDirConstant {
    fn name(&self) -> &'static str {
        "dirname-file-constant-to-dir-constant"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["__file__"]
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
        // the constant takes over the call's leading trivia; a comment inside
        // the call would be lost, so such a call is left alone
        nodewalk::replace(root, &mut |node| {
            let call = funccall::named(node, "dirname", 1)?;
            let argument = call.args.as_deref()?.first()?;
            let Node::Argument(argument_node) = argument else {
                return None;
            };
            let Some(Node::ScalarMagicConstant(constant)) = &argument_node.expr else {
                return None;
            };
            if !text(constant.value).eq_ignore_ascii_case("__FILE__") {
                return None;
            }
            if !comment_text(argument).is_empty()
                || has_comment(call.open_parenthesis_tkn)
                || has_comment(call.close_parenthesis_tkn)
            {
                return None;
            }
            let trivia = leading_token(node).and_then(|leading| leading.free_floating);
            let dir_token = tokens::with_trivia(arena, tokens::token(arena, TokenId::T_DIR, "__DIR__"), trivia);
            changed = true;
            Some(
                ScalarMagicConstant {
                    magic_const_tkn: Some(dir_token),
                    value: dir_token.value,
                    ..Default::default()
                }
                .node(arena),
            )
        });
        changed
    }
}

fn has_comment(carrier: Option<&Token<'_>>) -> bool {
    carrier
        .and_then(|carrier| carrier.free_floating)
        .unwrap_or_default()
        .iter()
        .any(|trivia| trivia.id == TokenId::T_COMMENT || trivia.id == TokenId::T_DOC_COMMENT)
}

#[cfg(test)]
mod tests {
    use super::DirnameFileConstantToDirConstant;
    use php_parser::version::Version;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&DirnameFileConstantToDirConstant::default(), source, expected);
    }

    #[test]
    fn replaces_dirname_of_file() {
        check("<?php return dirname(__FILE__);", "<?php return __DIR__;");
    }

    #[test]
    fn replaces_a_root_qualified_call_inside_a_concatenation() {
        check(
            r"<?php require \dirname(__FILE__) . '/bootstrap.php';",
            "<?php require __DIR__ . '/bootstrap.php';",
        );
    }

    #[test]
    fn replaces_any_casing() {
        check("<?php $path = DirName(__file__);", "<?php $path = __DIR__;");
    }

    #[test]
    fn leaves_a_levels_argument_untouched() {
        let source = "<?php $path = dirname(__FILE__, 2);";
        check(source, source);
    }

    #[test]
    fn leaves_dirname_of_another_path_untouched() {
        let source = "<?php $path = dirname(__DIR__);";
        check(source, source);
    }

    #[test]
    fn leaves_a_namespaced_function_untouched() {
        let source = r"<?php $path = \App\dirname(__FILE__);";
        check(source, source);
    }

    #[test]
    fn leaves_a_call_with_a_comment_untouched() {
        let source = "<?php $path = dirname(/* here */ __FILE__);";
        check(source, source);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php return dirname(__FILE__);";
        assert_rule(
            &DirnameFileConstantToDirConstant::new(Some(Version::new(5, 2))),
            source,
            source,
        );
    }
}
