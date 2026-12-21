//! Drops the value of a `return` inside `__construct()`, since `new` discards
//! it. A value with no side effect is dropped (`return true;` becomes
//! `return;`); one that may do something is kept as its own statement ahead of
//! a bare `return;`. Returns inside nested closures, functions and classes are
//! left alone.

use std::collections::HashSet;

use php_parser::ast::{Arena, IntoNode, Node, StmtExpression, StmtReturn, Vec};
use php_parser::token::TokenId;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{comment_text, inspect, inspect_mut, set_leading_trivia};
use rustor_base::rule::internal::sideeffect;
use rustor_base::rule::internal::tokens::{self, Trivia};

/// Removes the useless return value of a constructor.
#[derive(Default)]
pub struct RemoveConstructReturnValue;

impl RemoveConstructReturnValue {
    pub fn new() -> Self {
        RemoveConstructReturnValue
    }
}

impl Rule for RemoveConstructReturnValue {
    fn name(&self) -> &'static str {
        "remove-construct-return-value"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["__construct"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClassMethod(method) = node
                && identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("__construct"))
                && let Some(body @ Node::StmtStmtList(_)) = &mut method.stmt
            {
                let nested = nested_returns(body);
                changed |= rewrite_returns(arena, body, &nested);
            }
            true
        });
        changed
    }
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

/// The returns of every closure, function and class inside the constructor,
/// which belong to that inner scope.
fn nested_returns(body: &Node<'_>) -> HashSet<usize> {
    let mut nested = HashSet::new();
    inspect(body, &mut |node| {
        if matches!(node, Node::ExprClosure(_) | Node::StmtFunction(_) | Node::StmtClass(_)) {
            inspect(node, &mut |inner| {
                if matches!(inner, Node::StmtReturn(_)) {
                    nested.insert(address(inner));
                }
                true
            });
        }
        true
    });
    nested
}

/// Splits each impure `return expr;` sitting in a statement list into
/// `expr; return;` and drops every pure return value in place. An impure
/// return outside a statement list is left untouched. Reports whether anything changed.
fn rewrite_returns<'a>(arena: &'a Arena, body: &mut Node<'a>, nested: &HashSet<usize>) -> bool {
    let mut changed = false;
    inspect_mut(body, &mut |node| {
        let is_nested = nested.contains(&address(node));
        match node {
            Node::StmtStmtList(list) => changed |= split(arena, &mut list.stmts, nested),
            Node::StmtCase(case) => changed |= split(arena, &mut case.stmts, nested),
            Node::StmtDefault(default) => changed |= split(arena, &mut default.stmts, nested),
            Node::StmtReturn(return_node)
                if !is_nested
                    && return_node.expr.is_some()
                    && sideeffect::pure(return_node.expr.as_ref())
                    && return_node
                        .expr
                        .as_ref()
                        .is_some_and(|expr| comment_text(expr).is_empty()) =>
            {
                return_node.expr = None;
                changed = true;
            }
            _ => {}
        }
        true
    });
    changed
}

fn split<'a>(arena: &'a Arena, statements: &mut Option<Vec<'a, Node<'a>>>, nested: &HashSet<usize>) -> bool {
    let Some(statements) = statements else {
        return false;
    };
    let splits = |statement: &Node<'_>| match statement {
        Node::StmtReturn(return_node) => {
            !nested.contains(&address(statement))
                && return_node
                    .expr
                    .as_ref()
                    .is_some_and(|expr| !sideeffect::pure(Some(expr)) && comment_text(expr).is_empty())
        }
        _ => false,
    };
    if !statements.iter().any(splits) {
        return false;
    }
    let all = std::mem::replace(statements, Vec::new_in(arena));
    for statement in all {
        if !splits(&statement) {
            statements.push(statement);
            continue;
        }
        let Node::StmtReturn(return_node) = statement else {
            continue;
        };
        split_return(arena, return_node, statements);
    }
    true
}

/// Turns `return expr;` into `expr;` followed by `return;` on its own line,
/// the expression taking over the return's leading trivia.
fn split_return<'a>(arena: &'a Arena, return_node: &mut StmtReturn<'a>, statements: &mut Vec<'a, Node<'a>>) {
    let leading = return_node.return_tkn.and_then(|token| token.free_floating);
    let Some(mut expr) = return_node.expr.take() else {
        return;
    };
    set_leading_trivia(arena, &mut expr, leading);
    statements.push(
        StmtExpression {
            expr: Some(expr),
            semi_colon_tkn: return_node.semi_colon_tkn,
            ..Default::default()
        }
        .node(arena),
    );
    statements.push(
        StmtReturn {
            return_tkn: Some(tokens::with_trivia(
                arena,
                tokens::token(arena, TokenId::T_RETURN, "return"),
                tokens::whitespace(arena, &line_break_indent(leading)),
            )),
            semi_colon_tkn: Some(tokens::char_token(arena, b';')),
            ..Default::default()
        }
        .node(arena),
    );
}

/// A line break plus the indentation the original return sat at, or a single
/// space when it shared its line with other code.
fn line_break_indent(leading: Trivia<'_>) -> String {
    for trivia in leading.unwrap_or_default().iter().rev() {
        if trivia.id != TokenId::T_WHITESPACE {
            continue;
        }
        let value = String::from_utf8_lossy(trivia.bytes());
        if let Some(line_break) = value.rfind('\n') {
            return format!("\n{}", &value[line_break + 1..]);
        }
    }
    " ".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveConstructReturnValue::new(), source, expected);
    }

    #[test]
    fn drops_a_constant_return_value_and_splits_a_call() {
        check(
            r"<?php
class SomeClass
{
    public function __construct()
    {
        if (rand(0, 1)) {
            $this->init();
            return true;
        }

        if (rand(2, 3)) {
            return parent::construct();
        }

        $this->execute();
    }
}",
            r"<?php
class SomeClass
{
    public function __construct()
    {
        if (rand(0, 1)) {
            $this->init();
            return;
        }

        if (rand(2, 3)) {
            parent::construct();
            return;
        }

        $this->execute();
    }
}",
        );
    }

    #[test]
    fn drops_a_variable_return_value() {
        check(
            "<?php\nclass SomeClass\n{\n    public function __construct()\n    {\n        return $this;\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function __construct()\n    {\n        return;\n    }\n}",
        );
    }

    #[test]
    fn drops_a_pure_value_of_a_braceless_return() {
        check(
            "<?php\nclass SomeClass\n{\n    public function __construct($value)\n    {\n        if ($value) return 1;\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function __construct($value)\n    {\n        if ($value) return;\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_call_in_a_braceless_return() {
        let source = "<?php\nclass SomeClass\n{\n    public function __construct($value)\n    {\n        if ($value) return $this->init();\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_return_inside_a_closure() {
        let source = "<?php\nclass SomeClass\n{\n    public function __construct()\n    {\n        $this->callback = function () {\n            return 1;\n        };\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_return_inside_an_anonymous_class() {
        let source = "<?php\nclass SomeClass\n{\n    public function __construct()\n    {\n        $this->value = new class {\n            public function run()\n            {\n                return 1;\n            }\n        };\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_the_return_value_of_another_method() {
        let source = "<?php\nclass SomeClass\n{\n    public function run()\n    {\n        return 1;\n    }\n}";
        check(source, source);
    }
}
