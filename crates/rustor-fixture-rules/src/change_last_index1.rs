//! Renames the statement `'with index 2';` standing second in its statement list to `'final index';`, as the
//! ChangeLastIndex1Rector of Rector's indexed statement test does: it is second only once the statement before it is
//! removed and the list is indexed again.

use php_parser::ast::Node;
use php_parser::token::TokenId;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::rewrite_statements;
use rustor_base::rule::internal::tokens;

use crate::remove_index1::is_string;

/// Renames a `'with index 2';` at index 1.
pub struct ChangeLastIndex1;

impl Rule for ChangeLastIndex1 {
    fn name(&self) -> &'static str {
        "change-last-index1"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["with index 2"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        rewrite_statements(root, &mut |statements| {
            let Some(second) = statements.get_mut(1) else {
                return;
            };
            if !is_string(second, "with index 2") {
                return;
            }
            if let Node::StmtExpression(statement) = second
                && let Some(Node::ScalarString(string)) = statement.expr.as_mut()
            {
                let mut token = tokens::token(arena, TokenId::T_CONSTANT_ENCAPSED_STRING, "'final index'");
                if let Some(replaced) = string.string_tkn {
                    token = tokens::with_trivia(arena, token, replaced.free_floating);
                }
                string.string_tkn = Some(token);
                string.value = token.value;
                changed = true;
            }
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::ChangeLastIndex1;
    use crate::remove_index1::RemoveIndex1;
    use rustor_base::testing::{apply_and_print, assert_rule};

    #[test]
    fn renames_the_second_statement() {
        assert_rule(
            &ChangeLastIndex1,
            "<?php\nfunction run()\n{\n    'with index 0';\n    'with index 2';\n}\n",
            "<?php\nfunction run()\n{\n    'with index 0';\n    'final index';\n}\n",
        );
    }

    #[test]
    fn skips_the_statement_at_another_index() {
        let source = "<?php\nfunction run()\n{\n    'with index 0';\n    'with index 1';\n    'with index 2';\n}\n";
        assert_rule(&ChangeLastIndex1, source, source);
    }

    #[test]
    fn sees_the_index_after_a_removal() {
        let source = "<?php\nfinal class Fixture\n{\n    public function run()\n    {\n        'with index 0';\n        'with index 1';\n        'with index 2';\n    }\n}\n";
        let removed = apply_and_print(&RemoveIndex1, source);
        assert_rule(
            &ChangeLastIndex1,
            &removed,
            "<?php\nfinal class Fixture\n{\n    public function run()\n    {\n        'with index 0';\n        'final index';\n    }\n}\n",
        );
    }
}
