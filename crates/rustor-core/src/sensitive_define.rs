//! Drops the case-insensitivity flag from `define()`, which PHP 7.3
//! deprecated. A `false` flag is the default, so it goes on any version. A
//! `true` flag still makes the constant case-insensitive before PHP 8.0, so it
//! is dropped only when the target is 8.0+, where PHP ignores it.

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall::{is_constant, named};
use rustor_base::rule::internal::nodewalk::{comment_text, inspect_mut, token_comments};

/// Removes the third argument of `define()`.
#[derive(Default)]
pub struct SensitiveDefine {
    pub php_version: Option<Version>,
}

impl SensitiveDefine {
    pub fn new(php_version: Option<Version>) -> Self {
        SensitiveDefine { php_version }
    }
}

impl Rule for SensitiveDefine {
    fn name(&self) -> &'static str {
        "sensitive-define"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["define"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, _context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 3)))
        {
            return false;
        }
        let drops_true = self
            .php_version
            .is_none_or(|version| !version.less(&Version::new(8, 0)));
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Some(call) = named(node, "define", 3) else {
                return true;
            };
            let separators = call.separator_tkns.as_deref().unwrap_or_default();
            if separators.len() < 2 {
                return true;
            }
            let Some(flag @ Node::Argument(argument)) = call.args.as_deref().and_then(|args| args.get(2)) else {
                return true;
            };
            let Some(expr) = argument.expr.as_ref() else {
                return true;
            };
            let droppable = is_constant(expr, "false") || (drops_true && is_constant(expr, "true"));
            if !droppable || !comment_text(flag).is_empty() || !token_comments(Some(separators[1])).is_empty() {
                return true;
            }
            let Node::ExprFunctionCall(call) = node else {
                return true;
            };
            changed = true;
            if let Some(args) = call.args.as_mut() {
                args.truncate(2);
            }
            if let Some(separators) = call.separator_tkns.as_mut() {
                separators.remove(1);
            }
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::SensitiveDefine;
    use rustor_base::testing::assert_rule;

    #[test]
    fn applies() {
        let cases = [
            // drops a true flag
            ("<?php define('FOO', 42, true);", "<?php define('FOO', 42);"),
            // drops a false flag
            ("<?php define('FOO', 42, FALSE);", "<?php define('FOO', 42);"),
            // keeps a trailing comma
            ("<?php define('FOO', 42, true,);", "<?php define('FOO', 42,);"),
            // keeps a computed flag
            (
                "<?php define('FOO', 42, $insensitive);",
                "<?php define('FOO', 42, $insensitive);",
            ),
            // keeps a flag carrying a comment
            (
                "<?php define('FOO', 42, /* legacy */ true);",
                "<?php define('FOO', 42, /* legacy */ true);",
            ),
            // keeps a two-argument define()
            ("<?php define('FOO', 42);", "<?php define('FOO', 42);"),
        ];
        for (source, expected) in cases {
            assert_rule(&SensitiveDefine::default(), source, expected);
        }
    }

    #[test]
    fn keeps_true_flag_before_php80() {
        assert_rule(
            &SensitiveDefine::new(Some(Version::new(7, 4))),
            "<?php define('FOO', 42, true); define('BAR', 1, false);",
            "<?php define('FOO', 42, true); define('BAR', 1);",
        );
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php define('FOO', 42, false);";
        assert_rule(&SensitiveDefine::new(Some(Version::new(7, 2))), source, source);
    }
}
