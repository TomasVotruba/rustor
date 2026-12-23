//! Removes `JSON_THROW_ON_ERROR`, the json flag PHP 7.3 added. A `json_encode()` or `json_decode()` statement
//! outside a try block is followed by a `json_last_error()` check throwing instead.

use php_parser::ast::{Arena, ExprFunctionCall, Node, Vec};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::{
    Parent, clean_flags, defined_guarded, has_constant, in_try_block, node_id, remove_constants, statements_after,
    take_close_tag,
};
use rustor_base::rule::internal::funccall::single_name_part;
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{indentation, inspect, rewrite_statements};
use rustor_base::rule::internal::tokens;

const CONSTANTS: &[&str] = &["JSON_THROW_ON_ERROR"];

/// Drops the PHP 7.3 json flag.
#[derive(Default)]
pub struct DowngradePhp73JsonConst;

impl Rule for DowngradePhp73JsonConst {
    fn name(&self) -> &'static str {
        "downgrade-php73-json-const"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["json_throw_on_error"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let guarded = defined_guarded(root, CONSTANTS);
        let in_try = in_try_block(root);
        let mut changed = false;
        rewrite_statements(root, &mut |statements| {
            let original = std::mem::replace(statements, Vec::new_in(arena));
            for mut statement in original {
                let id = node_id(&statement);
                let indent = indentation(&statement);
                let check = match &mut statement {
                    Node::StmtExpression(_) if guarded.contains(&id) || in_try.contains(&id) => None,
                    Node::StmtExpression(expression) => rewrite(arena, expression, &indent),
                    _ => None,
                };
                statements.push(statement);
                if let Some(check) = check {
                    statements.extend(check);
                    changed = true;
                }
            }
        });
        inspect(root, &mut |node| {
            changed |= has_constant(node, CONSTANTS);
            !changed
        });
        remove_constants(arena, root, CONSTANTS);
        changed
    }
}

/// Cleans the flag off the json call of the statement and returns the error check to put after it.
fn rewrite<'a>(
    arena: &'a Arena,
    expression: &mut php_parser::ast::StmtExpression<'a>,
    indent: &str,
) -> Option<Vec<'a, Node<'a>>> {
    let call = json_call(expression.expr.as_mut()?)?;
    let mut check = error_check(arena, indent)?;
    for argument_node in call.args.iter_mut().flatten() {
        let parent = match &*argument_node {
            Node::Argument(argument) => match &argument.expr {
                Some(expr) => Parent::of(argument_node, expr),
                None => continue,
            },
            _ => continue,
        };
        if let Node::Argument(argument) = argument_node
            && let Some(expr) = argument.expr.as_mut()
            && let Some(cleaned) = clean_flags(arena, expr, parent, CONSTANTS)
        {
            argument.expr = Some(cleaned);
        }
    }
    let tail = take_close_tag(arena, expression);
    if !tail.is_empty()
        && let Some(Node::StmtIf(if_statement)) = check.first_mut()
        && let Some(Node::StmtStmtList(list)) = if_statement.stmt.as_mut()
        && let Some(closing) = list.close_curly_bracket_tkn
    {
        let value = format!("{}{tail}", text(closing.value));
        list.close_curly_bracket_tkn = Some(tokens::with_value(arena, closing, &value));
    }
    Some(check)
}

/// Matches a `json_encode()` or `json_decode()` call, alone or assigned, with the flag among its arguments.
fn json_call<'t, 'a>(mut expr: &'t mut Node<'a>) -> Option<&'t mut ExprFunctionCall<'a>> {
    if let Node::ExprAssign(assign) = expr {
        expr = assign.expr.as_mut()?;
    }
    let Node::ExprFunctionCall(call) = expr else {
        return None;
    };
    let name = text(single_name_part(call.function.as_ref())?.value).to_ascii_lowercase();
    if name != "json_encode" && name != "json_decode" {
        return None;
    }
    for argument_node in call.args.iter().flatten() {
        let Node::Argument(argument) = argument_node else {
            return None;
        };
        if argument.variadic_tkn.is_some() {
            return None;
        }
        if argument.expr.as_ref().is_some_and(|expr| has_constant(expr, CONSTANTS)) {
            return Some(call);
        }
    }
    None
}

/// Parses the `json_last_error()` check put after the statement, at its indentation.
fn error_check<'a>(arena: &'a Arena, indent: &str) -> Option<Vec<'a, Node<'a>>> {
    let code = format!(
        "if (json_last_error() !== JSON_ERROR_NONE) {{\n{indent}    throw new \\Exception(json_last_error_msg());\n{indent}}}"
    );
    statements_after(arena, &code, indent)
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradePhp73JsonConst;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradePhp73JsonConst, Version::new(8, 4), source, expected);
    }

    #[test]
    fn replaces_a_lone_flag_with_0() {
        check(
            r"<?php $decoder = new Decoder($connection, true, 512, \JSON_THROW_ON_ERROR);",
            "<?php $decoder = new Decoder($connection, true, 512, 0);",
        );
    }

    #[test]
    fn adds_an_error_check_after_a_json_call() {
        check(
            "<?php
function encode($value)
{
    $json = json_encode($value, JSON_UNESCAPED_SLASHES | JSON_THROW_ON_ERROR);
    return $json;
}",
            r"<?php
function encode($value)
{
    $json = json_encode($value, JSON_UNESCAPED_SLASHES);
    if (json_last_error() !== JSON_ERROR_NONE) {
        throw new \Exception(json_last_error_msg());
    }
    return $json;
}",
        );
    }

    #[test]
    fn only_drops_the_flag_inside_a_try_block() {
        check(
            r"<?php
try {
    $payload = json_decode($json, null, 512, JSON_THROW_ON_ERROR);
} catch (\Exception $exception) {
}",
            r"<?php
try {
    $payload = json_decode($json, null, 512, 0);
} catch (\Exception $exception) {
}",
        );
    }

    #[test]
    fn checks_the_error_in_a_closure_inside_a_try_block() {
        check(
            "<?php
try {
    $decode = function ($json) {
        json_decode($json, null, 512, JSON_THROW_ON_ERROR);
    };
} finally {
}",
            r"<?php
try {
    $decode = function ($json) {
        json_decode($json, null, 512, 0);
        if (json_last_error() !== JSON_ERROR_NONE) {
            throw new \Exception(json_last_error_msg());
        }
    };
} finally {
}",
        );
    }

    #[test]
    fn leaves_the_flag_under_a_defined_check() {
        let source = r"<?php if (\defined('JSON_THROW_ON_ERROR')) { $options = $options & ~\JSON_THROW_ON_ERROR; }";
        check(source, source);
    }

    #[test]
    fn leaves_other_flags_alone() {
        let source = "<?php json_encode($value, JSON_HEX_TAG);";
        check(source, source);
    }
}
