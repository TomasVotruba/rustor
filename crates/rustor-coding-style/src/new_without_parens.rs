//! Adds the empty parentheses PSR-12 requires on an argument-less object
//! instantiation, so `new Foo` becomes `new Foo()`.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk;
use rustor_base::rule::internal::tokens;

/// Adds empty parentheses to every parenthesis-less `new` expression.
pub struct NewWithoutParens;

impl Rule for NewWithoutParens {
    fn name(&self) -> &'static str {
        "new-without-parens"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            let Node::ExprNew(new) = node else {
                return true;
            };
            if new.open_parenthesis_tkn.is_some() || new.close_parenthesis_tkn.is_some() {
                return true;
            }
            // an anonymous class takes its parentheses before the body
            if matches!(new.class, Some(Node::StmtClass(_))) {
                return true;
            }
            new.open_parenthesis_tkn = Some(tokens::char_token(arena, b'('));
            new.close_parenthesis_tkn = Some(tokens::char_token(arena, b')'));
            changed = true;
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn adds_parentheses_to_a_bare_new() {
        assert_rule(&NewWithoutParens, r#"<?php $a = new Foo;"#, r#"<?php $a = new Foo();"#);
    }

    #[test]
    fn adds_parentheses_to_a_fully_qualified_bare_new() {
        assert_rule(
            &NewWithoutParens,
            r#"<?php $a = new \App\Foo;"#,
            r#"<?php $a = new \App\Foo();"#,
        );
    }

    #[test]
    fn leaves_an_already_parenthesised_new_untouched() {
        assert_rule(
            &NewWithoutParens,
            r#"<?php $a = new Foo();"#,
            r#"<?php $a = new Foo();"#,
        );
    }

    #[test]
    fn leaves_a_new_with_arguments_untouched() {
        assert_rule(
            &NewWithoutParens,
            r#"<?php $a = new Foo($b);"#,
            r#"<?php $a = new Foo($b);"#,
        );
    }

    #[test]
    fn leaves_an_anonymous_class_without_parentheses_untouched() {
        assert_rule(
            &NewWithoutParens,
            r#"<?php $a = new class {};"#,
            r#"<?php $a = new class {};"#,
        );
    }
}
