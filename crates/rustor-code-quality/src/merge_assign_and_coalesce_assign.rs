//! Merges an assign of a call and the following `??=` of the same variable: `$value = $call->get(); $value ??= 1;`
//! becomes `$value = $call->get() ?? 1;`. Only calls, as `??` on a property or an item would run `__isset()` or
//! `offsetExists()`. The default must not read the variable, and no comment between the two may get lost.

use php_parser::ast::{Arena, ExprAssign, ExprAssignCoalesce, ExprBinaryCoalesce, IntoNode, Node, StmtExpression};
use php_parser::token::TokenId;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{comment_text, inspect, leading_token, rewrite_statements, token_comments};
use rustor_base::rule::internal::{precedence, tokens};

/// Merges an assigned call with the `??=` after it.
#[derive(Default)]
pub struct MergeAssignAndCoalesceAssign;

impl Rule for MergeAssignAndCoalesceAssign {
    fn name(&self) -> &'static str {
        "merge-assign-and-coalesce-assign"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["??="]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        rewrite_statements(root, &mut |statements| {
            let mut index = 0;
            while index + 1 < statements.len() {
                if can_merge(&statements[index], &statements[index + 1]) {
                    let mut removed = statements.remove(index + 1);
                    merge(context.arena, &mut statements[index], &mut removed);
                    changed = true;
                }
                index += 1;
            }
        });
        changed
    }
}

fn can_merge(statement: &Node<'_>, next: &Node<'_>) -> bool {
    let (Some((expression, assign)), Some(coalesce)) = (call_assign(statement), coalesce_assign(next)) else {
        return false;
    };
    let (Some(name), Some(default)) = (variable_name(assign.var.as_ref()), coalesce.expr.as_ref()) else {
        return false;
    };
    // a comment before the default moves along with it, any other one next to `??=` would be lost
    variable_name(coalesce.var.as_ref()) == Some(name)
        && comment_text(next) == comment_text(default)
        && token_comments(expression.semi_colon_tkn).is_empty()
        && !reads_variable(default, name)
}

/// The assign of a call to a variable, without a docblock: its `@var` describes the value before the fallback.
fn call_assign<'n, 'a>(statement: &'n Node<'a>) -> Option<(&'n StmtExpression<'a>, &'n ExprAssign<'a>)> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let Some(Node::ExprAssign(assign)) = &expression.expr else {
        return None;
    };
    let arguments = match assign.expr.as_ref()? {
        Node::ExprMethodCall(call) => &call.args,
        Node::ExprNullsafeMethodCall(call) => &call.args,
        Node::ExprStaticCall(call) => &call.args,
        Node::ExprFunctionCall(call) => &call.args,
        _ => return None,
    };
    if is_first_class_callable(arguments.as_deref().unwrap_or_default()) || !ends_with_semicolon(expression) {
        return None;
    }
    (!token_comments(leading_token(statement)).contains("/**")).then_some((expression, assign))
}

fn coalesce_assign<'n, 'a>(statement: &'n Node<'a>) -> Option<&'n ExprAssignCoalesce<'a>> {
    match statement {
        Node::StmtExpression(expression) if ends_with_semicolon(expression) => match &expression.expr {
            Some(Node::ExprAssignCoalesce(assign)) => Some(assign),
            _ => None,
        },
        _ => None,
    }
}

/// Not with a closing tag, that has to stay.
fn ends_with_semicolon(expression: &StmtExpression<'_>) -> bool {
    expression.semi_colon_tkn.is_some_and(|token| text(token.value) == ";")
}

fn is_first_class_callable(arguments: &[Node<'_>]) -> bool {
    matches!(arguments, [Node::Argument(argument)] if argument.variadic_tkn.is_some() && argument.expr.is_none())
}

fn variable_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    match node {
        Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()),
        _ => None,
    }
}

fn reads_variable(node: &Node<'_>, name: &str) -> bool {
    let mut found = false;
    inspect(node, &mut |node| {
        found |= variable_name(Some(node)) == Some(name);
        !found
    });
    found
}

/// Moves the default of the `??=` behind the assigned call.
fn merge<'a>(arena: &'a Arena, statement: &mut Node<'a>, removed: &mut Node<'a>) {
    let (Node::StmtExpression(expression), Node::StmtExpression(removed)) = (statement, removed) else {
        return;
    };
    let (Some(Node::ExprAssign(assign)), Some(Node::ExprAssignCoalesce(coalesce))) =
        (&mut expression.expr, &mut removed.expr)
    else {
        return;
    };
    let operator = tokens::with_trivia(
        arena,
        tokens::token(arena, TokenId::T_COALESCE, "??"),
        tokens::whitespace(arena, " "),
    );
    let default = coalesce.expr.take().map(|default| match precedence::level(&default) {
        // a looser prefix operator needs no brackets on the right, as Rector prints it
        precedence::TERNARY | precedence::LOGICAL_OR | precedence::LOGICAL_XOR | precedence::LOGICAL_AND => {
            precedence::wrap(arena, default)
        }
        _ => default,
    });
    assign.expr = Some(
        ExprBinaryCoalesce {
            left: assign.expr.take(),
            op_tkn: Some(operator),
            right: default,
            ..Default::default()
        }
        .node(arena),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(
            &MergeAssignAndCoalesceAssign,
            &format!("<?php\n{source}\n"),
            &format!("<?php\n{expected}\n"),
        );
    }

    fn check_skip(source: &str) {
        check(source, source);
    }

    #[test]
    fn keep_comment_above_assign() {
        check(
            r#"// previous character
$value = $cursor->peek();
$value ??= 'default';

return $value;"#,
            r#"// previous character
$value = $cursor->peek() ?? 'default';

return $value;"#,
        );
    }

    #[test]
    fn merge_method_call() {
        check(
            r#"$charBefore   = $cursor->peek(-1);
$charBefore ??= "\n";

$cursor->advance();

$charAfter = $cursor->getCurrentCharacter();
$charAfter ??= "\n";

return [$charBefore, $charAfter];"#,
            r#"$charBefore   = $cursor->peek(-1) ?? "\n";

$cursor->advance();

$charAfter = $cursor->getCurrentCharacter() ?? "\n";

return [$charBefore, $charAfter];"#,
        );
    }

    #[test]
    fn other_calls() {
        check(
            r#"$first = strrchr($cursor, '.');
$first ??= 'first';

$second = self::create();
$second ??= 'second';

$third = $cursor?->next();
$third ??= 'third';

return [$first, $second, $third];"#,
            r#"$first = strrchr($cursor, '.') ?? 'first';

$second = self::create() ?? 'second';

$third = $cursor?->next() ?? 'third';

return [$first, $second, $third];"#,
        );
    }

    #[test]
    fn skip_comment_on_coalesce_assign() {
        check_skip(
            r#"$value = $cursor->peek();
// end of line
$value ??= 'default';

return $value;"#,
        );
    }

    #[test]
    fn skip_different_variable() {
        check_skip(
            r#"$value = $cursor->peek();
$other ??= 'default';

return [$value, $other];"#,
        );
    }

    #[test]
    fn skip_first_class_callable() {
        check_skip(
            r#"$value = $cursor->peek(...);
$value ??= 'default';

return $value;"#,
        );
    }

    #[test]
    fn skip_property_and_array_dim_fetch() {
        check_skip(
            r#"$value = $cursor->magic;
$value ??= 'default';

$item = $cursor['key'];
$item ??= 'default';

return [$value, $item];"#,
        );
    }

    #[test]
    fn skip_statement_in_between() {
        check_skip(
            r#"$value = $cursor->peek();
$cursor->advance();
$value ??= 'default';

return $value;"#,
        );
    }

    #[test]
    fn skip_var_doc() {
        check_skip(
            r#"/** @var string|null $value */
$value = $cursor->peek();
$value ??= 'default';

return $value;"#,
        );
    }

    #[test]
    fn skip_variable_in_default() {
        check_skip(
            r#"$value = $cursor->peek();
$value ??= $cursor->fallback($value);

return $value;"#,
        );
    }

    #[test]
    fn ternary_default() {
        check(
            r#"$value = $cursor->peek();
$value ??= $cursor->isEnd() ? 'end' : 'middle';

return $value;"#,
            r#"$value = $cursor->peek() ?? ($cursor->isEnd() ? 'end' : 'middle');

return $value;"#,
        );
    }

    #[test]
    fn merges_only_the_first_of_two_defaults() {
        check(
            "$value = get();\n$value ??= 1;\n$value ??= 2;",
            "$value = get() ?? 1;\n$value ??= 2;",
        );
    }

    #[test]
    fn skips_a_default_reading_the_variable_in_a_string_or_a_closure() {
        check_skip("$value = get();\n$value ??= \"a $value\";");
        check_skip("$value = get();\n$value ??= fn () => $value;");
    }

    #[test]
    fn skips_a_comment_that_would_be_lost() {
        check_skip("$value = get(); // the value\n$value ??= 1;");
        check_skip("$value = get();\n$value /* fallback */ ??= 1;");
    }

    #[test]
    fn skips_a_closing_tag() {
        check_skip("$value = get() ?>\n<?php $value ??= 1;");
    }
}
