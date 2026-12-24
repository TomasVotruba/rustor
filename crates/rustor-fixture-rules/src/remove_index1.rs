//! Removes the statement `'with index 1';`, as the RemoveIndex1Rector of Rector's indexed statement test does.

use php_parser::ast::Node;

use rustor_base::methodusage::string_literal_value;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::{remove_statements, rewrite_statements};

/// Removes every `'with index 1';` statement.
pub struct RemoveIndex1;

impl Rule for RemoveIndex1 {
    fn name(&self) -> &'static str {
        "remove-index1"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["with index 1"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        rewrite_statements(root, &mut |statements| {
            if statements.iter().any(|statement| is_string(statement, "with index 1")) {
                remove_statements(context.arena, statements, &mut |statement| {
                    is_string(statement, "with index 1")
                });
                changed = true;
            }
        });
        changed
    }
}

/// Whether the statement is the string alone, as `'value';`.
pub(crate) fn is_string(statement: &Node<'_>, value: &str) -> bool {
    let Node::StmtExpression(statement) = statement else {
        return false;
    };
    matches!(&statement.expr, Some(Node::ScalarString(string))
        if string.value.is_some_and(|raw| string_literal_value(raw) == value))
}

#[cfg(test)]
mod tests {
    use super::RemoveIndex1;
    use rustor_base::testing::assert_rule;

    #[test]
    fn removes_the_statement() {
        assert_rule(
            &RemoveIndex1,
            "<?php\nfunction run()\n{\n    'with index 0';\n    'with index 1';\n    'with index 2';\n}\n",
            "<?php\nfunction run()\n{\n    'with index 0';\n    'with index 2';\n}\n",
        );
    }

    #[test]
    fn skips_other_strings() {
        let source = "<?php\nfunction run()\n{\n    'with index 0';\n    echo 'with index 1';\n}\n";
        assert_rule(&RemoveIndex1, source, source);
    }
}
