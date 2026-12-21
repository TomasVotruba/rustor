//! Rewrites `list($key, $value) = each($array);`, deprecated in PHP 7.2, as
//! `$key = key($array); $value = current($array); next($array);`, dropping
//! the `key()` or the `current()` call for the list slot left empty. The array
//! is then read up to three times, so it must be free of side effects, and
//! the list must hold plain positional targets.

use php_parser::ast::{Arena, ExprAssign, IntoNode, Node, Vec};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::{
    clone, comment_text, expression_statements, leading_token, rewrite_statements, set_leading_trivia, token_comments,
};
use rustor_base::rule::internal::{funccall, sideeffect, tokens};

/// Splits a `list() = each()` assignment into `key()`, `current()` and
/// `next()` calls.
#[derive(Default)]
pub struct ListEachToKeyCurrent {
    pub php_version: Option<Version>,
}

impl ListEachToKeyCurrent {
    pub fn new(php_version: Option<Version>) -> Self {
        ListEachToKeyCurrent { php_version }
    }
}

impl Rule for ListEachToKeyCurrent {
    fn name(&self) -> &'static str {
        "list-each-to-key-current"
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
        rewrite_statements(root, &mut |statements| {
            let all = std::mem::replace(statements, Vec::new_in(arena));
            for statement in all {
                match split(arena, &statement) {
                    Some(replacement) => {
                        statements.extend(replacement);
                        changed = true;
                    }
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
    let Some(Node::ExprList(list)) = &assign.var else {
        return None;
    };
    let items = list.items.as_deref().unwrap_or_default();
    if items.len() != 2 {
        return None;
    }
    let mut each_call = assign.expr.as_ref()?;
    if let Node::ExprErrorSuppress(suppress) = each_call {
        each_call = suppress.expr.as_ref()?;
    }
    let call = funccall::named(each_call, "each", 1)?;
    let Some(Node::Argument(argument)) = call.args.as_deref().and_then(<[Node<'a>]>::first) else {
        return None;
    };
    let array = argument.expr.as_ref()?;
    if !sideeffect::free(array) {
        return None;
    }
    let key_target = target(&items[0])?;
    let value_target = target(&items[1])?;
    if key_target.is_none() && value_target.is_none() {
        return None;
    }
    // a comment inside the statement would be lost
    if comment_text(statement) != token_comments(leading_token(statement)) {
        return None;
    }

    let mut expressions = std::vec::Vec::new();
    if let Some(key_target) = key_target {
        expressions.push(assign_call(arena, key_target, "key", array));
    }
    if let Some(value_target) = value_target {
        expressions.push(assign_call(arena, value_target, "current", array));
        expressions.push(funccall::new(arena, "next", vec![copy_of(arena, array)]));
    }
    Some(expression_statements(arena, expressions, statement))
}

/// Reads a list slot: its plain, side-effect free variable, or none for an
/// empty slot.
fn target<'t, 'a>(item: &'t Node<'a>) -> Option<Option<&'t Node<'a>>> {
    let Node::ExprArrayItem(item) = item else {
        return None;
    };
    if item.key.is_some() || item.ampersand_tkn.is_some() || item.ellipsis_tkn.is_some() {
        return None;
    }
    let Some(value) = &item.val else {
        return Some(None);
    };
    if !sideeffect::free(value) {
        return None;
    }
    Some(Some(value))
}

fn assign_call<'a>(arena: &'a Arena, variable: &Node<'a>, function: &str, array: &Node<'a>) -> Node<'a> {
    let mut call = funccall::new(arena, function, vec![copy_of(arena, array)]);
    set_leading_trivia(arena, &mut call, tokens::whitespace(arena, " "));
    ExprAssign {
        var: Some(copy_of(arena, variable)),
        equal_tkn: Some(tokens::with_trivia(
            arena,
            tokens::char_token(arena, b'='),
            tokens::whitespace(arena, " "),
        )),
        expr: Some(call),
        ..Default::default()
    }
    .node(arena)
}

fn copy_of<'a>(arena: &'a Arena, node: &Node<'a>) -> Node<'a> {
    let mut copy = clone(arena, node);
    set_leading_trivia(arena, &mut copy, None);
    copy
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&ListEachToKeyCurrent::default(), source, expected);
    }

    #[test]
    fn splits_a_key_and_value_list() {
        check(
            "<?php\nfunction run($values) {\n    $first = 1;\n\n    list($key, $value) = each($values);\n}\n",
            "<?php\nfunction run($values) {\n    $first = 1;\n    $key = key($values);\n    $value = current($values);\n    next($values);\n}\n",
        );
    }

    #[test]
    fn takes_only_the_key() {
        check(
            "<?php\nlist($key,) = each($this->values);\n",
            "<?php\n$key = key($this->values);\n",
        );
    }

    #[test]
    fn takes_only_the_value_from_a_short_list_behind_at() {
        check(
            "<?php\n[, $value] = @each($values);\n",
            "<?php\n$value = current($values);\nnext($values);\n",
        );
    }

    #[test]
    fn keeps_a_leading_comment() {
        check(
            "<?php\n// read\nlist($key, $value) = each($values);\n",
            "<?php\n// read\n$key = key($values);\n$value = current($values);\nnext($values);\n",
        );
    }

    #[test]
    fn skips_an_array_with_side_effects() {
        let source = "<?php\nlist($key, $value) = each(load());\n";
        check(source, source);
    }

    #[test]
    fn skips_a_keyed_list() {
        let source = "<?php\nlist('a' => $key, 'b' => $value) = each($values);\n";
        check(source, source);
    }

    #[test]
    fn skips_a_while_condition() {
        let source = "<?php\nwhile (list($key, $value) = each($values)) {}\n";
        check(source, source);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php\nlist($key, $value) = each($values);\n";
        assert_rule(&ListEachToKeyCurrent::new(Some(Version::new(7, 1))), source, source);
    }
}
