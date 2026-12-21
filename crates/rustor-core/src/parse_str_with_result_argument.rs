//! Passes a `$result` argument to a `parse_str($query);` whose next statement
//! reads `get_defined_vars()`, and reads `$result` there instead. Calling
//! parse_str() without a result argument is deprecated in PHP 7.2.
//!
//! A parse_str() not followed by get_defined_vars() is left alone, and so is a
//! file already using a `$result` variable.

use std::collections::HashSet;

use php_parser::ast::{Arena, Argument, ExprVariable, Identifier, IntoNode, Node, Vec};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nodewalk::{inspect, leading_token, replace, rewrite_statements};
use rustor_base::rule::internal::tokens::{self, Trivia};

const RESULT_VARIABLE: &str = "$result";

/// Moves parse_str() output into a `$result` argument.
#[derive(Default)]
pub struct ParseStrWithResultArgument {
    php_version: Option<Version>,
}

impl ParseStrWithResultArgument {
    pub fn new(php_version: Option<Version>) -> Self {
        ParseStrWithResultArgument { php_version }
    }
}

impl Rule for ParseStrWithResultArgument {
    fn name(&self) -> &'static str {
        "parse-str-with-result-argument"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["parse_str"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 2)))
        {
            return false;
        }
        if uses_result_variable(root) {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        rewrite_statements(root, &mut |statements| changed |= rewrite(arena, statements));
        changed
    }
}

fn rewrite<'a>(arena: &'a Arena, statements: &mut Vec<'a, Node<'a>>) -> bool {
    let mut changed = false;
    let mut index = 0;
    while index + 1 < statements.len() {
        if !is_parse_str_call(&statements[index]) {
            index += 1;
            continue;
        }
        let calls = defined_vars_calls(&statements[index + 1]);
        if calls.is_empty() {
            index += 1;
            continue;
        }
        changed = true;
        if let Node::StmtExpression(expression) = &mut statements[index]
            && let Some(Node::ExprFunctionCall(call)) = &mut expression.expr
        {
            call.separator_tkns
                .get_or_insert_with(|| Vec::new_in(arena))
                .push(tokens::char_token(arena, b','));
            call.args.get_or_insert_with(|| Vec::new_in(arena)).push(
                Argument {
                    expr: Some(variable(arena, tokens::whitespace(arena, " "))),
                    ..Default::default()
                }
                .node(arena),
            );
        }
        replace(&mut statements[index + 1], &mut |node| {
            if !calls.contains(&address(node)) {
                return None;
            }
            Some(variable(
                arena,
                leading_token(node).and_then(|token| token.free_floating),
            ))
        });
        index += 2;
    }
    changed
}

/// Whether the statement is `parse_str($query);`.
fn is_parse_str_call(statement: &Node<'_>) -> bool {
    let Node::StmtExpression(expression) = statement else {
        return false;
    };
    expression
        .expr
        .as_ref()
        .is_some_and(|expr| funccall::named(expr, "parse_str", 1).is_some())
}

/// The get_defined_vars() calls of a statement that read its own scope, not
/// that of a nested function.
fn defined_vars_calls(statement: &Node<'_>) -> HashSet<usize> {
    let mut calls = HashSet::new();
    inspect(statement, &mut |node| {
        if matches!(
            node,
            Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_)
        ) {
            return false;
        }
        if funccall::named(node, "get_defined_vars", 0).is_some() {
            calls.insert(address(node));
        }
        true
    });
    calls
}

fn uses_result_variable(root: &Node<'_>) -> bool {
    let mut found = false;
    inspect(root, &mut |node| {
        if let Node::ExprVariable(variable) = node
            && let Some(Node::Identifier(identifier)) = &variable.name
            && identifier.value == Some(RESULT_VARIABLE.as_bytes())
        {
            found = true;
        }
        // compact('result') or a variable variable naming it
        if funccall::plain_string(node) == Some(&RESULT_VARIABLE[1..]) {
            found = true;
        }
        !found
    });
    found
}

fn variable<'a>(arena: &'a Arena, leading: Trivia<'a>) -> Node<'a> {
    let token = tokens::with_trivia(
        arena,
        tokens::token(arena, TokenId::T_VARIABLE, RESULT_VARIABLE),
        leading,
    );
    ExprVariable {
        name: Some(
            Identifier {
                identifier_tkn: Some(token),
                value: token.value,
                ..Default::default()
            }
            .node(arena),
        ),
        ..Default::default()
    }
    .node(arena)
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&ParseStrWithResultArgument::default(), source, expected);
    }

    #[test]
    fn passes_result_and_reads_it_in_the_next_statement() {
        check(
            "<?php\nparse_str($query);\n$data = get_defined_vars();\nparse_str($other);\n$more = get_defined_vars();\n",
            "<?php\nparse_str($query, $result);\n$data = $result;\nparse_str($other, $result);\n$more = $result;\n",
        );
    }

    #[test]
    fn skips_parse_str_not_followed_by_get_defined_vars() {
        let source = "<?php\nparse_str($query);\necho $name;\n";
        check(source, source);
    }

    #[test]
    fn skips_get_defined_vars_of_a_nested_closure() {
        let source = "<?php\nparse_str($query);\n$read = function () { return get_defined_vars(); };\n";
        check(source, source);
    }

    #[test]
    fn skips_a_file_already_using_result() {
        let source = "<?php\n$result = 1;\nparse_str($query);\n$data = get_defined_vars();\n";
        check(source, source);
    }

    #[test]
    fn skips_parse_str_with_a_result_argument() {
        let source = "<?php\nparse_str($query, $data);\n$all = get_defined_vars();\n";
        check(source, source);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php\nparse_str($query);\n$data = get_defined_vars();\n";
        assert_rule(
            &ParseStrWithResultArgument::new(Some(Version::new(7, 1))),
            source,
            source,
        );
    }
}
