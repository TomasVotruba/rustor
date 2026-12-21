//! Empties a constructor whose body only repeats `$this->name = $name;` for its
//! promoted parameters: the promotion already stored the same value. Readonly
//! promotions, a readonly class, a class with property hooks and a statement
//! carrying a comment are left alone.

use std::collections::HashSet;

use php_parser::ast::{Node, StmtClass};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::{comment_text, inspect_mut};
use rustor_base::rule::internal::propertyinit::{
    constructor, has_hooks, has_modifier, this_property_name, variable_name,
};

/// Removes constructor assigns that repeat a property promotion.
pub struct RemoveUselessAssignFromPropertyPromotion;

impl Rule for RemoveUselessAssignFromPropertyPromotion {
    fn name(&self) -> &'static str {
        "remove-useless-assign-from-property-promotion"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["__construct"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, _context: &FileContext<'a>) -> bool {
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClass(class) = node
                && is_refactorable(class)
                && let Some(Node::StmtClassMethod(method)) = class.stmts.iter_mut().flatten().find(
                    |statement| matches!(statement, Node::StmtClassMethod(method) if method.name.as_ref().is_some_and(is_constructor_name)),
                )
                && let Some(Node::StmtStmtList(body)) = method.stmt.as_mut()
            {
                body.stmts = None;
                changed = true;
            }
            true
        });
        changed
    }
}

fn is_constructor_name(name: &Node<'_>) -> bool {
    matches!(name, Node::Identifier(identifier) if identifier.value.is_some_and(|value| value.eq_ignore_ascii_case(b"__construct")))
}

/// Whether the class's constructor body only repeats its promotions.
fn is_refactorable(class: &StmtClass<'_>) -> bool {
    if has_modifier(class.modifiers.as_deref(), "readonly") || has_hooks(class) {
        return false;
    }
    let Some(constructor) = constructor(class) else {
        return false;
    };
    let Some(Node::StmtStmtList(body)) = constructor.stmt.as_ref() else {
        return false;
    };
    let statements = body.stmts.as_deref().unwrap_or_default();
    if statements.is_empty() {
        return false;
    }

    let mut promoted = HashSet::new();
    for parameter in constructor.params.iter().flatten() {
        let Node::Parameter(parameter) = parameter else {
            continue;
        };
        if parameter
            .modifiers
            .as_ref()
            .is_none_or(|modifiers| modifiers.is_empty())
            || parameter.ampersand_tkn.is_some()
            || has_modifier(parameter.modifiers.as_deref(), "readonly")
        {
            continue;
        }
        if let Some(name) = variable_name(parameter.var.as_ref())
            && !name.is_empty()
        {
            promoted.insert(name);
        }
    }
    if promoted.is_empty() {
        return false;
    }

    statements
        .iter()
        .all(|statement| is_promotion_repeat(statement, &promoted) && comment_text(statement).is_empty())
}

/// Matches `$this->name = $name;` for a promoted name.
fn is_promotion_repeat(statement: &Node<'_>, promoted: &HashSet<&str>) -> bool {
    let Node::StmtExpression(expression) = statement else {
        return false;
    };
    let Some(Node::ExprAssign(assign)) = expression.expr.as_ref() else {
        return false;
    };
    let Some(name) = this_property_name(assign.var.as_ref()).filter(|name| !name.is_empty()) else {
        return false;
    };
    promoted.contains(name) && variable_name(assign.expr.as_ref()) == Some(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn assert_case(source: &str, expected: &str) {
        assert_rule(&RemoveUselessAssignFromPropertyPromotion, source, expected);
    }

    #[test]
    fn removes_assigns_repeating_the_promotion() {
        assert_case(
            "<?php\nclass SomeClass\n{\n    public function __construct(private \\stdClass $std, protected int $count)\n    {\n        $this->std = $std;\n        $this->count = $count;\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function __construct(private \\stdClass $std, protected int $count)\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_constructor_with_another_statement() {
        let source = "<?php\nclass SomeClass\n{\n    public function __construct(private \\stdClass $std)\n    {\n        $this->std = $std;\n        echo 1;\n    }\n}";
        assert_case(source, source);
    }

    #[test]
    fn keeps_an_assign_from_a_different_variable() {
        let source = "<?php\nclass SomeClass\n{\n    public function __construct(private \\stdClass $std, \\stdClass $other)\n    {\n        $this->std = $other;\n    }\n}";
        assert_case(source, source);
    }

    #[test]
    fn keeps_an_assign_to_a_plain_parameter() {
        let source = "<?php\nclass SomeClass\n{\n    private \\stdClass $std;\n    public function __construct(\\stdClass $std)\n    {\n        $this->std = $std;\n    }\n}";
        assert_case(source, source);
    }

    #[test]
    fn keeps_an_assign_to_a_readonly_promotion_which_fails_at_runtime() {
        let source = "<?php\nclass SomeClass\n{\n    public function __construct(private readonly int $count)\n    {\n        $this->count = $count;\n    }\n}";
        assert_case(source, source);
    }

    #[test]
    fn keeps_an_assign_in_a_readonly_class() {
        let source = "<?php\nreadonly class SomeClass\n{\n    public function __construct(private int $count)\n    {\n        $this->count = $count;\n    }\n}";
        assert_case(source, source);
    }

    #[test]
    fn keeps_an_assign_carrying_a_comment() {
        let source = "<?php\nclass SomeClass\n{\n    public function __construct(private int $count)\n    {\n        // keep\n        $this->count = $count;\n    }\n}";
        assert_case(source, source);
    }
}
