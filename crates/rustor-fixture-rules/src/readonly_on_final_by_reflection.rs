//! Marks every final class readonly, as the ReadonlyOnFinalByReflectionRector of Rector's class reflection refresh
//! test does: it changes only a class the rule before it made final.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classscope::has_final_modifier;
use rustor_base::rule::internal::nodeutil::has_modifier_in;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::readonlymembers::add_readonly_modifier;

/// Adds `readonly` to a final class that is not readonly.
pub struct ReadonlyOnFinalByReflection;

impl Rule for ReadonlyOnFinalByReflection {
    fn name(&self) -> &'static str {
        "readonly-on-final-by-reflection"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClass(class) = node
                && has_final_modifier(class)
                && !has_modifier_in(class.modifiers.as_deref(), "readonly")
            {
                add_readonly_modifier(context.arena, class);
                changed = true;
            }
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::ReadonlyOnFinalByReflection;
    use crate::finalize_by_reflection::FinalizeByReflection;
    use rustor_base::testing::{apply_and_print, assert_rule};

    #[test]
    fn marks_a_final_class_readonly() {
        assert_rule(
            &ReadonlyOnFinalByReflection,
            "<?php\nfinal class Name\n{\n}\n",
            "<?php\nfinal readonly class Name\n{\n}\n",
        );
    }

    #[test]
    fn skips_an_open_and_a_readonly_class() {
        let source = "<?php\nclass Open\n{\n}\nfinal readonly class Done\n{\n}\n";
        assert_rule(&ReadonlyOnFinalByReflection, source, source);
    }

    #[test]
    fn sees_the_class_the_rule_before_made_final() {
        let source = "<?php\nnamespace App;\n\nuse App\\Source\\SomeInterface;\n\nclass RefreshOnClassChange implements SomeInterface\n{\n    public function run(): SomeInterface\n    {\n        return $this;\n    }\n}\n";
        let finalized = apply_and_print(&FinalizeByReflection, source);
        assert_rule(
            &ReadonlyOnFinalByReflection,
            &finalized,
            "<?php\nnamespace App;\n\nuse App\\Source\\SomeInterface;\n\nfinal readonly class RefreshOnClassChange implements SomeInterface\n{\n    public function run(): SomeInterface\n    {\n        return $this;\n    }\n}\n",
        );
    }
}
