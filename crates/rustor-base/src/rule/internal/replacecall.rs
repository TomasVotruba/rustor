//! Types returned calls of the native functions that give back what they replace in, a string for a string.

use std::collections::HashMap;

use php_parser::ast::{ExprFunctionCall, Node, StmtClassMethod};

use super::funccall::single_name_part;
use super::methodreturn::{collect_returns, is_written};
use super::nativetype::{Kind, Options, Resolver};
use super::nodeutil::{identifier_name, text};
use super::nodewalk::inspect;
use super::{docblock, nativefunction};

/// The type each method return of a replacing call has, when its subject is surely a string: `string`, or `?string`
/// for the `preg_*()` functions. Keyed by the address of the returned expression.
pub fn returned_replacement_types(root: &Node<'_>) -> HashMap<usize, &'static str> {
    let mut types = HashMap::new();
    let resolver = Resolver::with_options(root, &|_| false, Options::STRICT_RETURNS);
    inspect(root, &mut |node| {
        if let Node::StmtClassMethod(method) = node
            && let Some(body) = &method.stmt
        {
            for return_node in collect_returns(body) {
                if let Some(expr) = &return_node.expr
                    && let Some(type_name) = replacement_type(expr, method, &resolver)
                {
                    types.insert(std::ptr::from_ref(expr).addr(), type_name);
                }
            }
        }
        true
    });
    types
}

fn replacement_type(
    expr: &Node<'_>,
    method: &StmtClassMethod<'_>,
    resolver: &Resolver<'_, '_>,
) -> Option<&'static str> {
    let Node::ExprFunctionCall(call) = expr else {
        return None;
    };
    let (subject_index, type_name) = replacing_function(call)?;
    let arguments = call.args.as_deref().unwrap_or_default();
    let positional = arguments.iter().all(|argument| {
        matches!(argument, Node::Argument(argument)
            if argument.name.is_none() && argument.variadic_tkn.is_none() && argument.placeholder_tkn.is_none())
    });
    let Some(Node::Argument(subject)) = arguments.get(subject_index) else {
        return None;
    };
    (positional && is_string(subject.expr.as_ref()?, method, resolver)).then_some(type_name)
}

/// The position of the subject and the type a string subject gives.
fn replacing_function(call: &ExprFunctionCall<'_>) -> Option<(usize, &'static str)> {
    let name = text(single_name_part(call.function.as_ref())?.value).to_ascii_lowercase();
    Some(match name.as_str() {
        "str_replace" | "str_ireplace" => (2, "string"),
        "strtr" | "substr_replace" => (0, "string"),
        "preg_replace" | "preg_replace_callback" => (2, "?string"),
        _ => return None,
    })
}

/// Whether the expression is a string, or a string or null, by its syntax, a native type or the `@param` of a
/// parameter the body never writes, all of which PHPStan reads here.
fn is_string(expr: &Node<'_>, method: &StmtClassMethod<'_>, resolver: &Resolver<'_, '_>) -> bool {
    if let Node::ExprBrackets(brackets) = expr {
        return brackets
            .expr
            .as_ref()
            .is_some_and(|inner| is_string(inner, method, resolver));
    }
    if matches!(expr, Node::ExprBinaryConcat(_))
        || resolver.kind(expr) == Kind::String
        || resolver.nullable_kind(expr) == Kind::String
        || replacement_type(expr, method, resolver).is_some()
        || nativefunction::call_return_type(expr) == Some("string")
    {
        return true;
    }
    let Node::ExprVariable(variable) = expr else {
        return false;
    };
    identifier_name(variable.name.as_ref()).is_some_and(|name| is_documented_string(method, name))
}

fn is_documented_string(method: &StmtClassMethod<'_>, name: &str) -> bool {
    let untyped = method.params.iter().flatten().any(|parameter| {
        matches!(parameter, Node::Parameter(parameter)
            if parameter.r#type.is_none() && parameter.variadic_tkn.is_none()
                && matches!(&parameter.var, Some(Node::ExprVariable(variable))
                    if identifier_name(variable.name.as_ref()) == Some(name)))
    });
    if !untyped || method.stmt.as_ref().is_none_or(|body| is_written(body, name)) {
        return false;
    }
    let Some((_, comment)) = docblock::doc_comment(docblock::method_leading_token(method)) else {
        return false;
    };
    docblock::parse(comment)
        .params
        .iter()
        .find(|tag| tag.name.trim_start_matches('$') == name.trim_start_matches('$'))
        .is_some_and(|tag| {
            matches!(
                tag.r#type.as_str(),
                "string" | "string|null" | "null|string" | "?string"
            )
        })
}

#[cfg(test)]
mod tests {
    use super::returned_replacement_types;
    use crate::testing::with_root;

    fn returned_type(parameter: &str, docblock: &str, body: &str) -> Option<&'static str> {
        let source = format!(
            "<?php\nclass A\n{{\n    {docblock}\n    public function run({parameter})\n    {{\n        {body}\n    }}\n}}"
        );
        let mut found = None;
        with_root(&source, |_, root| {
            found = returned_replacement_types(root).into_values().next()
        });
        found
    }

    #[test]
    fn types_a_string_subject() {
        for (parameter, docblock, body, expected) in [
            ("string $a", "", "return str_replace('a', 'b', $a);", "string"),
            ("?string $a", "", "return str_replace('a', 'b', $a);", "string"),
            ("string $a", "", "return preg_replace('/a/', 'b', $a);", "?string"),
            ("$a", "", "return strtr('x' . $a, []);", "string"),
            ("$a", "", "return str_replace('a', 'b', basename($a));", "string"),
            (
                "$a",
                "/** @param string $a */",
                "return substr_replace($a, 'b', 0);",
                "string",
            ),
        ] {
            assert_eq!(
                returned_type(parameter, docblock, body),
                Some(expected),
                "{parameter} {body}"
            );
        }
    }

    #[test]
    fn leaves_any_other_subject() {
        for (parameter, docblock, body) in [
            ("$a", "", "return str_replace('a', 'b', $a);"),
            ("array $a", "", "return str_replace('a', 'b', $a);"),
            (
                "$a",
                "/** @param string|array $a */",
                "return str_replace('a', 'b', $a);",
            ),
            (
                "$a",
                "/** @param string $a */",
                "$a = $this->b; return str_replace('a', 'b', $a);",
            ),
            ("string $a", "", "return str_replace(...);"),
        ] {
            assert_eq!(returned_type(parameter, docblock, body), None, "{parameter} {body}");
        }
    }
}
