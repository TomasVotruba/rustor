//! Drops a statement that assigns a value to itself, like `$var = $var;` or
//! `$data->count = $data->count;`, when both sides are the same
//! side-effect-free lvalue. A statement carrying a comment is kept.

use php_parser::ast::{Arena, Name, Node, Vec};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::{nodeutil, nodewalk};

/// Removes a self-assignment statement whose value equals its target.
pub struct RemoveSelfAssign;

impl Rule for RemoveSelfAssign {
    fn name(&self) -> &'static str {
        "remove-self-assign"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            let statements = match node {
                Node::Root(n) => &mut n.stmts,
                Node::StmtStmtList(n) => &mut n.stmts,
                Node::StmtFunction(n) => &mut n.stmts,
                Node::ExprClosure(n) => &mut n.stmts,
                Node::StmtNamespace(n) => &mut n.stmts,
                Node::StmtCase(n) => &mut n.stmts,
                Node::StmtDefault(n) => &mut n.stmts,
                _ => return true,
            };
            if let Some(statements) = statements {
                changed |= trim(arena, statements);
            }
            true
        });
        changed
    }
}

/// Drops every comment-free self-assign statement from one block, reporting whether it dropped any.
fn trim<'a>(arena: &'a Arena, statements: &mut Vec<'a, Node<'a>>) -> bool {
    let dropped: std::vec::Vec<bool> = statements
        .iter()
        .map(|statement| is_self_assign(statement) && nodewalk::comment_text(statement).is_empty())
        .collect();
    if !dropped.contains(&true) {
        return false;
    }
    let mut index = 0;
    nodewalk::remove_statements(arena, statements, &mut |_| {
        index += 1;
        dropped[index - 1]
    });
    true
}

fn is_self_assign(statement: &Node<'_>) -> bool {
    let Node::StmtExpression(statement) = statement else {
        return false;
    };
    let Some(Node::ExprAssign(assign)) = statement.expr.as_ref() else {
        return false;
    };
    same_expr(assign.var.as_ref(), assign.expr.as_ref())
}

/// Whether two expressions are structurally identical lvalue shapes, free of
/// side effects.
fn same_expr(left: Option<&Node<'_>>, right: Option<&Node<'_>>) -> bool {
    let (Some(left), Some(right)) = (left, right) else {
        return false;
    };
    match (left, right) {
        (Node::ExprVariable(left), Node::ExprVariable(right)) => {
            let left = nodeutil::identifier_name(left.name.as_ref());
            left.is_some() && left == nodeutil::identifier_name(right.name.as_ref())
        }
        (Node::ExprPropertyFetch(left), Node::ExprPropertyFetch(right)) => {
            same_expr(left.var.as_ref(), right.var.as_ref()) && same_expr(left.prop.as_ref(), right.prop.as_ref())
        }
        (Node::ExprStaticPropertyFetch(left), Node::ExprStaticPropertyFetch(right)) => {
            same_expr(left.class.as_ref(), right.class.as_ref()) && same_expr(left.prop.as_ref(), right.prop.as_ref())
        }
        (Node::ExprArrayDimFetch(left), Node::ExprArrayDimFetch(right)) => {
            // a `$a[] = $a[]` append has no comparable key and is not a no-op
            left.dim.is_some()
                && right.dim.is_some()
                && same_expr(left.var.as_ref(), right.var.as_ref())
                && same_expr(left.dim.as_ref(), right.dim.as_ref())
        }
        (Node::Identifier(left), Node::Identifier(right)) => left.value == right.value,
        (Node::Name(left), Node::Name(right)) => same_name(left, right),
        (Node::ScalarLnumber(left), Node::ScalarLnumber(right)) => left.value == right.value,
        (Node::ScalarDnumber(left), Node::ScalarDnumber(right)) => left.value == right.value,
        (Node::ScalarString(left), Node::ScalarString(right)) => left.value == right.value,
        (Node::ExprConstFetch(left), Node::ExprConstFetch(right)) => {
            same_expr(left.r#const.as_ref(), right.r#const.as_ref())
        }
        _ => false,
    }
}

fn same_name(left: &Name<'_>, right: &Name<'_>) -> bool {
    let left = left.parts.as_deref().unwrap_or_default();
    let right = right.parts.as_deref().unwrap_or_default();
    left.len() == right.len()
        && left.iter().zip(right).all(|pair| match pair {
            (Node::NamePart(left), Node::NamePart(right)) => left.value == right.value,
            _ => false,
        })
}

#[cfg(test)]
mod tests {
    use super::RemoveSelfAssign;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveSelfAssign, source, expected);
    }

    #[test]
    fn drops_a_plain_variable_self_assign() {
        check(
            "<?php\nfunction run()\n{\n    $var = $var;\n    return $var;\n}",
            "<?php\nfunction run()\n{\n    return $var;\n}",
        );
    }

    #[test]
    fn drops_the_blank_line_after_a_self_assign_opening_the_body() {
        check(
            "<?php\nfunction run()\n{\n    $var = $var;\n\n    return $var;\n}",
            "<?php\nfunction run()\n{\n    return $var;\n}",
        );
    }

    #[test]
    fn keeps_the_blank_line_before_the_next_statement_after_a_mid_body_self_assign() {
        check(
            "<?php\nfunction run()\n{\n    $var = 1;\n    $var = $var;\n\n    return $var;\n}",
            "<?php\nfunction run()\n{\n    $var = 1;\n\n    return $var;\n}",
        );
    }

    #[test]
    fn drops_a_property_fetch_self_assign() {
        check(
            "<?php\nfunction run($data)\n{\n    $data->person_count = $data->person_count;\n    return $data;\n}",
            "<?php\nfunction run($data)\n{\n    return $data;\n}",
        );
    }

    #[test]
    fn drops_a_nested_property_fetch_self_assign() {
        check(
            "<?php\nfunction run($data)\n{\n    $data->a->b = $data->a->b;\n    return $data;\n}",
            "<?php\nfunction run($data)\n{\n    return $data;\n}",
        );
    }

    #[test]
    fn drops_a_static_property_fetch_self_assign() {
        check(
            "<?php\nfunction run()\n{\n    Foo::$bar = Foo::$bar;\n    return 1;\n}",
            "<?php\nfunction run()\n{\n    return 1;\n}",
        );
    }

    #[test]
    fn drops_an_array_dim_self_assign_with_a_string_key() {
        check(
            "<?php\nfunction run($data)\n{\n    $data['a'] = $data['a'];\n    return $data;\n}",
            "<?php\nfunction run($data)\n{\n    return $data;\n}",
        );
    }

    #[test]
    fn drops_a_self_assign_inside_a_class_method() {
        check(
            "<?php\nclass SomeClass\n{\n    public function run()\n    {\n        $this->count = $this->count;\n        return $this->count;\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function run()\n    {\n        return $this->count;\n    }\n}",
        );
    }

    #[test]
    fn keeps_an_assignment_with_a_different_target() {
        check(
            "<?php\nfunction run($a, $b)\n{\n    $a = $b;\n    return $a;\n}",
            "<?php\nfunction run($a, $b)\n{\n    $a = $b;\n    return $a;\n}",
        );
    }

    #[test]
    fn keeps_an_assignment_whose_value_is_a_call_on_the_same_variable() {
        check(
            "<?php\nfunction run($data)\n{\n    $data->count = $data->getCount();\n    return $data;\n}",
            "<?php\nfunction run($data)\n{\n    $data->count = $data->getCount();\n    return $data;\n}",
        );
    }

    #[test]
    fn keeps_an_array_dim_self_assign_whose_key_has_a_side_effect() {
        check(
            "<?php\nfunction run($data)\n{\n    $data[next($data)] = $data[next($data)];\n    return $data;\n}",
            "<?php\nfunction run($data)\n{\n    $data[next($data)] = $data[next($data)];\n    return $data;\n}",
        );
    }

    #[test]
    fn keeps_an_append_self_assign() {
        check(
            "<?php\nfunction run($data)\n{\n    $data[] = $data[];\n    return $data;\n}",
            "<?php\nfunction run($data)\n{\n    $data[] = $data[];\n    return $data;\n}",
        );
    }

    #[test]
    fn keeps_a_compound_self_assign() {
        check(
            "<?php\nfunction run($count)\n{\n    $count += $count;\n    return $count;\n}",
            "<?php\nfunction run($count)\n{\n    $count += $count;\n    return $count;\n}",
        );
    }

    #[test]
    fn keeps_a_self_assign_that_carries_a_comment() {
        check(
            "<?php\nfunction run($var)\n{\n    // keep me\n    $var = $var;\n    return $var;\n}",
            "<?php\nfunction run($var)\n{\n    // keep me\n    $var = $var;\n    return $var;\n}",
        );
    }
}
