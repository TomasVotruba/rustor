//! Rewrites `$entry = each($array);`, deprecated in PHP 7.2, as the four
//! assignments each() made from current() and key(), followed by
//! `next($array);`. Array and target must be free of side effects and neither
//! may contain the other.

use php_parser::ast::{Arena, ExprArrayDimFetch, ExprAssign, IntoNode, Node, Vec};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::carboncall;
use rustor_base::rule::internal::nodewalk::{
    self, comment_text, expression_statements, leading_token, set_leading_trivia, token_comments, token_text,
};
use rustor_base::rule::internal::tokens;
use rustor_base::rule::internal::{funccall, sideeffect};

/// Splits an each() assignment into key(), current() and next() calls.
#[derive(Default)]
pub struct EachAssignToKeyCurrent {
    pub php_version: Option<Version>,
}

impl EachAssignToKeyCurrent {
    pub fn new(php_version: Option<Version>) -> Self {
        EachAssignToKeyCurrent { php_version }
    }
}

impl Rule for EachAssignToKeyCurrent {
    fn name(&self) -> &'static str {
        "each-assign-to-key-current"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["each"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 2)))
        {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        nodewalk::rewrite_statements(root, &mut |statements| {
            let replacements: std::vec::Vec<_> = statements.iter().map(|statement| split(arena, statement)).collect();
            if replacements.iter().all(Option::is_none) {
                return;
            }
            changed = true;
            let all = std::mem::replace(statements, Vec::new_in(arena));
            for (statement, replacement) in all.into_iter().zip(replacements) {
                match replacement {
                    Some(split) => statements.extend(split),
                    None => statements.push(statement),
                }
            }
        });
        changed
    }
}

fn split<'a>(arena: &'a Arena, statement: &Node<'a>) -> Option<std::vec::Vec<Node<'a>>> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let Some(Node::ExprAssign(assign)) = &expression.expr else {
        return None;
    };
    let target = assign.var.as_ref()?;
    if matches!(target, Node::ExprList(_)) {
        return None;
    }
    let call = funccall::named(assign.expr.as_ref()?, "each", 1)?;
    let Some(Node::Argument(argument)) = call.args.as_deref().and_then(|args| args.first()) else {
        return None;
    };
    let array = argument.expr.as_ref()?;
    if !sideeffect::free(array) || !sideeffect::free(target) {
        return None;
    }
    let (array_text, target_text) = (token_text(array), token_text(target));
    if array_text.contains(&target_text) || target_text.contains(&array_text) {
        return None;
    }
    // a comment inside the statement would be lost
    if comment_text(statement) != token_comments(leading_token(statement)) {
        return None;
    }

    let expressions = vec![
        dim_assign(arena, target, carboncall::int(arena, 1), "current", array),
        dim_assign(arena, target, carboncall::string(arena, "value"), "current", array),
        dim_assign(arena, target, carboncall::int(arena, 0), "key", array),
        dim_assign(arena, target, carboncall::string(arena, "key"), "key", array),
        funccall::new(arena, "next", vec![copy_of(arena, array)]),
    ];
    Some(expression_statements(arena, expressions, statement))
}

/// Builds `$target[dim] = function($array)`.
fn dim_assign<'a>(arena: &'a Arena, target: &Node<'a>, dim: Node<'a>, function: &str, array: &Node<'a>) -> Node<'a> {
    let mut value = funccall::new(arena, function, vec![copy_of(arena, array)]);
    set_leading_trivia(arena, &mut value, tokens::whitespace(arena, " "));
    let equal = tokens::char_token(arena, b'=');
    ExprAssign {
        var: Some(
            ExprArrayDimFetch {
                var: Some(copy_of(arena, target)),
                open_bracket_tkn: Some(tokens::char_token(arena, b'[')),
                dim: Some(dim),
                close_bracket_tkn: Some(tokens::char_token(arena, b']')),
                ..Default::default()
            }
            .node(arena),
        ),
        equal_tkn: Some(tokens::with_trivia(arena, equal, tokens::whitespace(arena, " "))),
        expr: Some(value),
        ..Default::default()
    }
    .node(arena)
}

fn copy_of<'a>(arena: &'a Arena, node: &Node<'a>) -> Node<'a> {
    let mut copy = nodewalk::clone(arena, node);
    set_leading_trivia(arena, &mut copy, None);
    copy
}

#[cfg(test)]
mod tests {
    use super::EachAssignToKeyCurrent;
    use php_parser::version::Version;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&EachAssignToKeyCurrent::default(), source, expected);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php\n$entry = each($values);\n";
        assert_rule(&EachAssignToKeyCurrent::new(Some(Version::new(7, 1))), source, source);
    }

    #[test]
    fn splits_an_each_assignment() {
        check(
            "<?php\nfunction run($values) {\n    $first = 1;\n\n    $entry = each($values);\n}\n",
            "<?php\nfunction run($values) {\n    $first = 1;\n    $entry[1] = current($values);\n    $entry['value'] = current($values);\n    $entry[0] = key($values);\n    $entry['key'] = key($values);\n    next($values);\n}\n",
        );
    }

    #[test]
    fn skips_a_list_target() {
        let source = "<?php\nlist($key, $value) = each($values);\n";
        check(source, source);
    }

    #[test]
    fn skips_a_target_the_array_contains() {
        let source = "<?php\n$values = each($values);\n";
        check(source, source);
    }

    #[test]
    fn skips_an_array_with_side_effects() {
        let source = "<?php\n$entry = each(load());\n";
        check(source, source);
    }

    #[test]
    fn skips_a_while_condition() {
        let source = "<?php\nwhile ($entry = each($values)) {}\n";
        check(source, source);
    }
}
