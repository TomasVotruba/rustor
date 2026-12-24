//! Marks every class final, as the FinalizeByReflectionRector of Rector's class reflection refresh test does.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classscope::{has_final_modifier, prepend_final};
use rustor_base::rule::internal::nodewalk::inspect_mut;

/// Adds `final` to a named class that is not final.
pub struct FinalizeByReflection;

impl Rule for FinalizeByReflection {
    fn name(&self) -> &'static str {
        "finalize-by-reflection"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClass(class) = node
                && class.name.is_some()
                && !has_final_modifier(class)
            {
                prepend_final(context.arena, class);
                changed = true;
            }
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::FinalizeByReflection;
    use rustor_base::testing::assert_rule;

    #[test]
    fn finalizes_a_class() {
        assert_rule(
            &FinalizeByReflection,
            "<?php\nnamespace App;\n\nclass RefreshOnClassChange\n{\n    public function run()\n    {\n    }\n}\n",
            "<?php\nnamespace App;\n\nfinal class RefreshOnClassChange\n{\n    public function run()\n    {\n    }\n}\n",
        );
    }

    #[test]
    fn skips_a_final_and_an_anonymous_class() {
        let source = "<?php\nfinal class Done\n{\n}\n$object = new class {\n};\n";
        assert_rule(&FinalizeByReflection, source, source);
    }
}
