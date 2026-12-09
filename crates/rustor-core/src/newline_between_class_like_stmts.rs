//! Adds a blank line between the members of a class, interface, trait or
//! enum when one follows on the very next line. Consecutive trait uses and
//! consecutive enum cases stay grouped.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::blankline;
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token};

/// Separates adjacent class-like members with a blank line.
#[derive(Default)]
pub struct NewlineBetweenClassLikeStmts;

impl NewlineBetweenClassLikeStmts {
    pub fn new() -> Self {
        NewlineBetweenClassLikeStmts
    }
}

impl Rule for NewlineBetweenClassLikeStmts {
    fn name(&self) -> &'static str {
        "newline-between-class-like-stmts"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let members = match node {
                Node::StmtClass(class) => class.stmts.as_deref_mut(),
                Node::StmtInterface(interface) => interface.stmts.as_deref_mut(),
                Node::StmtTrait(class_trait) => class_trait.stmts.as_deref_mut(),
                Node::StmtEnum(enumeration) => enumeration.stmts.as_deref_mut(),
                _ => None,
            };
            let Some(members) = members else {
                return true;
            };
            for index in 1..members.len() {
                if !stays_grouped(&members[index - 1], &members[index]) {
                    let before = leading_token(&members[index]).map(std::ptr::from_ref);
                    blankline::insert_before(arena, &mut members[index]);
                    changed |= leading_token(&members[index]).map(std::ptr::from_ref) != before;
                }
            }
            true
        });
        changed
    }
}

/// Whether a pair is kept together: trait uses, enum cases, or a stray
/// semicolon that is no member at all.
fn stays_grouped(member: &Node<'_>, next: &Node<'_>) -> bool {
    matches!(next, Node::StmtNop(_))
        || matches!((member, next), (Node::StmtTraitUse(_), Node::StmtTraitUse(_)))
        || matches!((member, next), (Node::StmtEnumCase(_), Node::StmtEnumCase(_)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&NewlineBetweenClassLikeStmts::new(), source, expected);
    }

    fn unchanged(source: &str) {
        check(source, source);
    }

    #[test]
    fn separates_properties_and_methods_blank_line_before_the_docblock() {
        check(
            "<?php\nfinal class Some\n{\n    /**\n     * @var string\n     */\n    private $property;\n    private $property2;\n    public function run()\n    {\n    }\n    /**\n     * a method\n     */\n    public function run2()\n    {\n    }\n}\n",
            "<?php\nfinal class Some\n{\n    /**\n     * @var string\n     */\n    private $property;\n\n    private $property2;\n\n    public function run()\n    {\n    }\n\n    /**\n     * a method\n     */\n    public function run2()\n    {\n    }\n}\n",
        );
    }

    #[test]
    fn separates_a_trait_use_from_a_property() {
        check(
            "<?php\nclass Some\n{\n    private $a;\n    use SomeTrait;\n}\n",
            "<?php\nclass Some\n{\n    private $a;\n\n    use SomeTrait;\n}\n",
        );
    }

    #[test]
    fn keeps_trait_uses_and_enum_cases_grouped() {
        check(
            "<?php\nenum Some\n{\n    use FirstTrait;\n    use SecondTrait;\n    case One;\n    case Two = 2;\n    public function run()\n    {\n    }\n}\n",
            "<?php\nenum Some\n{\n    use FirstTrait;\n    use SecondTrait;\n\n    case One;\n    case Two = 2;\n\n    public function run()\n    {\n    }\n}\n",
        );
    }

    #[test]
    fn separates_interface_methods_and_anonymous_class_members() {
        check(
            "<?php\ninterface Some\n{\n    public function first();\n    public function second();\n}\n$object = new class {\n    public $a;\n    public $b;\n};\n",
            "<?php\ninterface Some\n{\n    public function first();\n\n    public function second();\n}\n$object = new class {\n    public $a;\n\n    public $b;\n};\n",
        );
    }

    #[test]
    fn keeps_tab_indentation() {
        check(
            "<?php\nclass Some\n{\n\tconst A = 1;\n\tconst B = 2;\n}\n",
            "<?php\nclass Some\n{\n\tconst A = 1;\n\n\tconst B = 2;\n}\n",
        );
    }

    #[test]
    fn leaves_members_already_separated() {
        unchanged("<?php\nclass Some\n{\n    private $property;\n\n    private $property2;\n}\n");
    }

    #[test]
    fn leaves_members_on_one_line_alone() {
        unchanged("<?php\nclass Some\n{\n    private $a; private $b;\n}\n");
    }
}
