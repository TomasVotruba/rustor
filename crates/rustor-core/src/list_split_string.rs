//! Wraps a string destructured by `list()` in `str_split()`, since PHP 7.0
//! `list()` no longer reads the characters of a string. Only a string
//! literal, a concatenation, a string cast, or a variable assigned a string
//! literal by the statement right before counts as a string.

use std::collections::HashSet;

use php_parser::ast::{ExprAssign, Node};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token, rewrite_statements, set_leading_trivia};

/// Rewrites `list($first) = 'abc'` to `list($first) = str_split('abc')`.
#[derive(Default)]
pub struct ListSplitString {
    pub php_version: Option<Version>,
}

impl ListSplitString {
    pub fn new(php_version: Option<Version>) -> Self {
        ListSplitString { php_version }
    }
}

impl Rule for ListSplitString {
    fn name(&self) -> &'static str {
        "list-split-string"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }

        // a variable is known to hold a string only right after a statement
        // assigning it one
        let mut string_variables = HashSet::new();
        rewrite_statements(root, &mut |statements| {
            for pair in statements.windows(2) {
                let Some(name) = string_assignment(&pair[0]) else {
                    continue;
                };
                let Some(assign) = list_assignment(&pair[1]) else {
                    continue;
                };
                if let Some(value @ Node::ExprVariable(variable)) = &assign.expr
                    && identifier_name(variable.name.as_ref()) == Some(name)
                {
                    string_variables.insert(address(value));
                }
            }
        });

        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::ExprAssign(assign) = node else {
                return true;
            };
            if !assign.var.as_ref().is_some_and(is_list) {
                return true;
            }
            let Some(value) = assign.expr.as_ref() else {
                return true;
            };
            let is_known_variable =
                matches!(value, Node::ExprVariable(_)) && string_variables.contains(&address(value));
            if (is_string(value) || is_known_variable)
                && let Some(mut value) = assign.expr.take()
            {
                let trivia = leading_token(&value).and_then(|leading| leading.free_floating);
                set_leading_trivia(arena, &mut value, None);
                let mut call = funccall::new(arena, "str_split", vec![value]);
                set_leading_trivia(arena, &mut call, trivia);
                assign.expr = Some(call);
                changed = true;
            }
            true
        });
        changed
    }
}

fn is_list(expr: &Node<'_>) -> bool {
    matches!(expr, Node::ExprList(_) | Node::ExprArray(_))
}

/// Whether an expression always yields a string.
fn is_string(expr: &Node<'_>) -> bool {
    matches!(
        expr,
        Node::ScalarString(_)
            | Node::ScalarEncapsed(_)
            | Node::ScalarHeredoc(_)
            | Node::ExprBinaryConcat(_)
            | Node::ExprCastString(_)
    )
}

/// The variable name a `$name = <string>;` statement assigns.
fn string_assignment<'a>(statement: &Node<'a>) -> Option<&'a str> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let Some(Node::ExprAssign(assign)) = &expression.expr else {
        return None;
    };
    if !assign.expr.as_ref().is_some_and(is_string) {
        return None;
    }
    let Some(Node::ExprVariable(variable)) = &assign.var else {
        return None;
    };
    identifier_name(variable.name.as_ref())
}

/// The assignment of a `list(...) = <expr>;` statement.
fn list_assignment<'t, 'a>(statement: &'t Node<'a>) -> Option<&'t ExprAssign<'a>> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let Some(Node::ExprAssign(assign)) = &expression.expr else {
        return None;
    };
    assign.var.as_ref().is_some_and(is_list).then_some(&**assign)
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&ListSplitString::default(), source, expected);
    }

    #[test]
    fn splits_a_string_literal() {
        check("<?php list($foo) = 'abcde';", "<?php list($foo) = str_split('abcde');");
    }

    #[test]
    fn splits_a_string_in_a_short_list() {
        check(
            "<?php [$foo, $bar] = \"ab\";",
            "<?php [$foo, $bar] = str_split(\"ab\");",
        );
    }

    #[test]
    fn splits_a_variable_assigned_a_string_right_before() {
        check(
            "<?php\n$string = 'abcde';\nlist($foo) = $string;",
            "<?php\n$string = 'abcde';\nlist($foo) = str_split($string);",
        );
    }

    #[test]
    fn keeps_a_variable_assigned_an_array() {
        let source = "<?php\n$array = ['abcde'];\nlist($foo) = $array;";
        check(source, source);
    }

    #[test]
    fn keeps_a_variable_assigned_a_string_further_up() {
        let source = "<?php\n$string = 'abcde';\nrun($string);\nlist($foo) = $string;";
        check(source, source);
    }

    #[test]
    fn keeps_an_unknown_value() {
        let source = "<?php list($foo) = $value;";
        check(source, source);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php list($foo) = 'abcde';";
        assert_rule(&ListSplitString::new(Some(Version::new(5, 6))), source, source);
    }
}
