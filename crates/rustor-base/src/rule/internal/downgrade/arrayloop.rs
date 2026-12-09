//! Unrolls a PHP 8.4 array search call into a foreach loop.

use std::collections::HashMap;

use php_parser::ast::{Arena, ExprArrowFunction, Node};

use crate::rule::internal::nodeutil::identifier_name;
use crate::rule::internal::nodewalk::{
    comment_text, indentation, inspect, leading_token, rewrite_statements, token_comments,
};
use crate::rule::internal::variablescope::count_variable;

use super::argument::global_call;
use super::node_id;
use super::scope::{counted_name, safe_scope, scopes, variable_names};
use super::snippet::{reindented_source, statements_replacing};

/// How a PHP 8.4 array search function - `array_all()`, `array_any()`,
/// `array_find()`, `array_find_key()` - unrolls into a foreach that sets a
/// result variable and breaks at the first hit.
pub struct ArrayLoop {
    /// The lowercase name of the call.
    pub function: &'static str,
    /// The result before the loop.
    pub initial: &'static str,
    /// Whether the loop looks for the first item failing the callback.
    pub negated: bool,
    /// Renders the value stored on a hit from the value and key variables.
    pub hit: fn(&str, &str) -> String,
    /// Makes the loop bind a key even when the callback takes none.
    pub needs_key: bool,
}

/// Unrolls each `$result = call($array, fn ...)` and `return call($array, fn
/// ...)` statement. The loop runs in the enclosing scope, so it is declined
/// whenever its variables could overwrite one the scope already uses or the
/// arrow function only changed its own copy of.
pub fn rewrite_array_loops<'a>(arena: &'a Arena, root: &mut Node<'a>, array_loop: &ArrayLoop) {
    let mut replacements = HashMap::new();
    {
        let tree: &Node<'a> = root;
        let scopes = scopes(tree);
        inspect(tree, &mut |node| {
            if let Some(scope) = scopes.get(&node_id(node))
                && let Some(statements) = array_loop.unroll(arena, node, scope)
            {
                replacements.insert(node_id(node), statements);
            }
            true
        });
    }
    if replacements.is_empty() {
        return;
    }
    rewrite_statements(root, &mut |statements| {
        if !statements
            .iter()
            .any(|statement| replacements.contains_key(&node_id(statement)))
        {
            return;
        }
        let all = std::mem::replace(statements, php_parser::ast::Vec::new_in(arena));
        for statement in all {
            match replacements.remove(&node_id(&statement)) {
                Some(replacement) => statements.extend(replacement),
                None => statements.push(statement),
            }
        }
    });
}

impl ArrayLoop {
    fn unroll<'a>(
        &self,
        arena: &'a Arena,
        statement: &Node<'a>,
        scope: &Node<'a>,
    ) -> Option<php_parser::ast::Vec<'a, Node<'a>>> {
        let (call, mut target) = match statement {
            Node::StmtExpression(typed) => {
                let Some(Node::ExprAssign(assign)) = &typed.expr else {
                    return None;
                };
                let Some(Node::ExprVariable(variable)) = &assign.var else {
                    return None;
                };
                (
                    assign.expr.as_ref()?,
                    identifier_name(variable.name.as_ref())?.to_string(),
                )
            }
            Node::StmtReturn(typed) => (typed.expr.as_ref()?, String::new()),
            _ => return None,
        };

        let (function_call, _) = global_call(call, &[self.function])?;
        let arguments = function_call.args.as_deref().unwrap_or_default();
        if arguments.len() != 2 || comment_text(call) != token_comments(leading_token(call)) {
            return None;
        }
        let (array, callback) = positional_pair(arguments)?;
        let Node::ExprArrowFunction(arrow) = callback else {
            return None;
        };
        let body = arrow.expr.as_ref()?;
        if arrow.ampersand_tkn.is_some() || has_variable_write(body) {
            return None;
        }
        let (value_name, mut key_name) = arrow_params(arrow)?;
        if !safe_scope(scope) {
            return None;
        }

        for name in [&value_name, &key_name] {
            if !name.is_empty() && count_variable(scope, name) != count_variable(callback, name) {
                return None;
            }
        }
        let names = variable_names(scope);
        if target.is_empty() {
            target = counted_name("found", &names);
        } else if target == value_name
            || target == key_name
            || count_variable(callback, &target) + count_variable(array, &target) > 0
        {
            return None;
        }
        if key_name.is_empty() && self.needs_key {
            key_name = counted_name("idx", &names);
        }

        let indent = indentation(statement);
        let mut condition = reindented_source(arena, body, &indent)?;
        let array_source = reindented_source(arena, array, &indent)?;
        if self.negated {
            condition = negate(body, &condition);
        }
        let binding = if key_name.is_empty() {
            value_name.clone()
        } else {
            format!("{key_name} => {value_name}")
        };

        let mut code = String::new();
        code.push_str(&format!("{target} = {};\n", self.initial));
        code.push_str(&format!("foreach ({array_source} as {binding}) {{\n"));
        code.push_str(&format!("    if ({condition}) {{\n"));
        code.push_str(&format!("        {target} = {};\n", (self.hit)(&value_name, &key_name)));
        code.push_str("        break;\n");
        code.push_str("    }\n");
        code.push_str("}\n");
        if matches!(statement, Node::StmtReturn(_)) {
            code.push_str(&format!("return {target};\n"));
        }
        statements_replacing(arena, &code, statement)
    }
}

/// The two plain positional arguments of a call.
fn positional_pair<'t, 'a>(arguments: &'t [Node<'a>]) -> Option<(&'t Node<'a>, &'t Node<'a>)> {
    let mut expressions = Vec::new();
    for argument in arguments {
        let Node::Argument(argument) = argument else {
            return None;
        };
        if argument.name.is_some() || argument.variadic_tkn.is_some() || argument.ampersand_tkn.is_some() {
            return None;
        }
        expressions.push(argument.expr.as_ref()?);
    }
    Some((expressions[0], expressions[1]))
}

/// The value and optional key variable of an arrow function taking one or two
/// plain parameters, by value and without defaults.
fn arrow_params(arrow: &ExprArrowFunction<'_>) -> Option<(String, String)> {
    let params = arrow.params.as_deref().unwrap_or_default();
    if params.is_empty() || params.len() > 2 {
        return None;
    }
    let mut names = Vec::new();
    for parameter in params {
        let Node::Parameter(parameter) = parameter else {
            return None;
        };
        if parameter.ampersand_tkn.is_some()
            || parameter.variadic_tkn.is_some()
            || parameter.default_value.is_some()
            || parameter.attr_groups.as_ref().is_some_and(|groups| !groups.is_empty())
        {
            return None;
        }
        let Some(Node::ExprVariable(variable)) = &parameter.var else {
            return None;
        };
        let name = identifier_name(variable.name.as_ref())?;
        if name == "$this" {
            return None;
        }
        names.push(name.to_string());
    }
    let key = if names.len() == 2 { names.pop()? } else { String::new() };
    Some((names.pop()?, key))
}

/// Whether an expression assigns, increments or references a variable - a
/// change the arrow function kept to its own copy.
fn has_variable_write(expression: &Node<'_>) -> bool {
    let mut found = false;
    inspect(expression, &mut |node| {
        if found || matches!(node, Node::ExprClosure(_) | Node::ExprArrowFunction(_)) {
            return false;
        }
        let kind = node.kind();
        found = kind.starts_with("ExprAssign") || kind.starts_with("ExprPre") || kind.starts_with("ExprPost");
        !found
    });
    found
}

/// Renders `!condition`, in parentheses unless the condition is a single
/// operand.
fn negate(expression: &Node<'_>, condition: &str) -> String {
    match expression {
        Node::ExprFunctionCall(_)
        | Node::ExprMethodCall(_)
        | Node::ExprNullsafeMethodCall(_)
        | Node::ExprStaticCall(_)
        | Node::ExprVariable(_)
        | Node::ExprPropertyFetch(_)
        | Node::ExprNullsafePropertyFetch(_)
        | Node::ExprStaticPropertyFetch(_)
        | Node::ExprArrayDimFetch(_)
        | Node::ExprConstFetch(_)
        | Node::ExprClassConstFetch(_)
        | Node::ExprBrackets(_)
        | Node::ExprIsset(_)
        | Node::ExprEmpty(_)
        | Node::ExprBooleanNot(_) => format!("!{condition}"),
        _ => format!("!({condition})"),
    }
}
