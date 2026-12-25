//! Drops the returned value and the `@return` tag of `__set()`, since PHP ignores what it returns. A value that may
//! do something is kept as its own statement. Returns inside nested closures, functions and classes are left alone.

use php_parser::ast::{Arena, IntoNode, Node, StmtExpression, StmtReturn, Vec};
use php_parser::token::TokenId;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::{method_leading_token_mut, remove_tags};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{
    comment_text, inspect_mut, leading_token, set_leading_trivia, token_comments, token_text,
};
use rustor_base::rule::internal::tokens::{self, Trivia};

/// Removes the returned value of `__set()`.
#[derive(Default)]
pub struct RemoveReturnFromMagicSet;

impl Rule for RemoveReturnFromMagicSet {
    fn name(&self) -> &'static str {
        "remove-return-from-magic-set"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["__set"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClassMethod(method) = node
                && identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("__set"))
                && let Some(body @ Node::StmtStmtList(_)) = &mut method.stmt
                && remove_values(arena, body)
            {
                remove_tags(arena, method_leading_token_mut(method), |tag| tag.name == "@return");
                changed = true;
            }
            true
        });
        changed
    }
}

/// Drops the value of every return of the body, and the last return with it.
fn remove_values<'a>(arena: &'a Arena, body: &mut Node<'a>) -> bool {
    let ends_with_value = matches!(last_return(body), Some(last) if last.expr.is_some());
    let changed = rewrite_returns(arena, body);
    // a commented return stays, to keep its comment
    if changed
        && ends_with_value
        && last_return(body).is_some_and(|last| last.expr.is_none() && token_comments(last.return_tkn).is_empty())
        && let Node::StmtStmtList(list) = body
        && let Some(statements) = &mut list.stmts
    {
        statements.pop();
    }
    changed
}

fn last_return<'n, 'a>(body: &'n Node<'a>) -> Option<&'n StmtReturn<'a>> {
    let Node::StmtStmtList(list) = body else {
        return None;
    };
    match list.stmts.as_ref()?.last()? {
        Node::StmtReturn(last) => Some(last),
        _ => None,
    }
}

/// Splits each `return expr;` that may do something into `expr; return;` and drops every other value in place.
/// Outside a statement list there is no room for the split, so such a return is left alone.
fn rewrite_returns<'a>(arena: &'a Arena, body: &mut Node<'a>) -> bool {
    let mut changed = false;
    inspect_mut(body, &mut |node| {
        match node {
            Node::ExprClosure(_) | Node::StmtFunction(_) | Node::StmtClass(_) => return false,
            Node::StmtStmtList(list) => changed |= split(arena, &mut list.stmts),
            Node::StmtCase(case) => changed |= split(arena, &mut case.stmts),
            Node::StmtDefault(default) => changed |= split(arena, &mut default.stmts),
            Node::StmtReturn(return_node)
                if return_node
                    .expr
                    .as_ref()
                    .is_some_and(|expr| is_droppable(expr) && comment_text(expr).is_empty()) =>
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

/// Whether Rector drops the value: a variable, a literal, a constant or an array of these.
fn is_droppable(expr: &Node<'_>) -> bool {
    match expr {
        Node::ExprVariable(_) => true,
        Node::ExprBrackets(brackets) => brackets.expr.as_ref().is_some_and(is_droppable),
        _ => is_constant(expr),
    }
}

fn is_constant(expr: &Node<'_>) -> bool {
    match expr {
        Node::ScalarString(_)
        | Node::ScalarLnumber(_)
        | Node::ScalarDnumber(_)
        | Node::ScalarMagicConstant(_)
        | Node::ExprConstFetch(_) => true,
        Node::ExprClassConstFetch(fetch) => {
            matches!(fetch.r#const, Some(Node::Identifier(_)))
                && match &fetch.class {
                    Some(Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_)) => !fetch
                        .class
                        .as_ref()
                        .map(token_text)
                        .unwrap_or_default()
                        .eq_ignore_ascii_case("static"),
                    _ => false,
                }
        }
        Node::ExprUnaryMinus(unary) => unary.expr.as_ref().is_some_and(is_constant),
        Node::ExprUnaryPlus(unary) => unary.expr.as_ref().is_some_and(is_constant),
        Node::ExprArray(array) => array.items.iter().flatten().all(|item| match item {
            Node::ExprArrayItem(item) => {
                item.ellipsis_tkn.is_none()
                    && matches!(item.key, None | Some(Node::ScalarString(_) | Node::ScalarLnumber(_)))
                    && item.val.as_ref().is_none_or(is_constant)
            }
            _ => true,
        }),
        _ => false,
    }
}

fn split<'a>(arena: &'a Arena, statements: &mut Option<Vec<'a, Node<'a>>>) -> bool {
    let Some(statements) = statements else {
        return false;
    };
    let splits = |statement: &Node<'_>| match statement {
        Node::StmtReturn(return_node) => return_node
            .expr
            .as_ref()
            .is_some_and(|expr| !is_droppable(expr) && token_comments(leading_token(expr)).is_empty()),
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

/// Turns `return expr;` into `expr;` followed by `return;` on its own line, the expression taking over the leading
/// trivia of the return.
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

/// A line break plus the indentation the original return sat at, or a single space when it shared its line.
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
    use super::RemoveReturnFromMagicSet;
    use rustor_base::testing::assert_rule;

    /// Runs the rule on a class with `__set()` of the docblock and body.
    fn check(before: (&str, &str), after: (&str, &str)) {
        let class = |(doc, body): (&str, &str)| {
            format!(
                "<?php\nclass SomeClass\n{{\n{doc}    public function __set(string $name, mixed $value)\n    {{\n{body}    }}\n}}"
            )
        };
        assert_rule(&RemoveReturnFromMagicSet, &class(before), &class(after));
    }

    fn check_body(before: &str, after: &str) {
        check(("", before), ("", after));
    }

    #[test]
    fn removes_the_return_of_a_call_and_the_tag() {
        check(
            (
                "    /**\n     * @return $this\n     */\n",
                "        return $this->addUpdatedField(strtolower($name), $value);\n",
            ),
            ("", "        $this->addUpdatedField(strtolower($name), $value);\n"),
        );
    }

    #[test]
    fn keeps_the_rest_of_the_docblock() {
        check(
            (
                "    /**\n     * Store the field\n     *\n     * @param mixed $value\n     * @return $this\n     */\n",
                "        $this->data[$name] = $value;\n\n        return $this;\n",
            ),
            (
                "    /**\n     * Store the field\n     *\n     * @param mixed $value\n     */\n",
                "        $this->data[$name] = $value;\n",
            ),
        );
    }

    #[test]
    fn keeps_the_early_exit_of_a_nested_return() {
        check_body(
            "        if ($name === 'first') {
            // set first
            return $this->setFirst($value);
        }

        if ($name === 'second') {
            return false;
        }

        $this->data[$name] = $value;
",
            "        if ($name === 'first') {
            // set first
            $this->setFirst($value);
            return;
        }

        if ($name === 'second') {
            return;
        }

        $this->data[$name] = $value;
",
        );
    }

    #[test]
    fn keeps_an_assign() {
        check_body(
            "        return $this->data[$name] = $value;\n",
            "        $this->data[$name] = $value;\n",
        );
    }

    #[test]
    fn keeps_the_comment_of_a_dropped_value() {
        check_body(
            "        $this->data[$name] = $value;\n        // fluent\n        return $this;\n",
            "        $this->data[$name] = $value;\n        // fluent\n        return;\n",
        );
    }

    #[test]
    fn drops_constant_values_only() {
        check_body(
            "        if ($name) {\n            return ['key' => -1, self::NAME];\n        }\n\n        return [$this->run()];\n",
            "        if ($name) {\n            return;\n        }\n\n        [$this->run()];\n",
        );
    }

    #[test]
    fn keeps_a_call_in_a_braceless_return() {
        let body = "        if ($name) return $this->run();\n";
        check_body(body, body);
    }

    #[test]
    fn keeps_an_empty_return_and_nested_scopes() {
        let body = "        if ($name === 'id') {
            return;
        }

        $this->data[$name] = function () use ($value) {
            return $value;
        };
        $this->object = new class {
            public function run()
            {
                return 1;
            }
        };
";
        check_body(body, body);
    }

    #[test]
    fn keeps_other_and_abstract_methods() {
        let source = "<?php
abstract class SomeClass
{
    /**
     * @return $this
     */
    abstract public function __set(string $name, mixed $value);

    /**
     * @return $this
     */
    public function set(string $name, mixed $value)
    {
        return $this->addField($name, $value);
    }
}";
        assert_rule(&RemoveReturnFromMagicSet, source, source);
    }
}
