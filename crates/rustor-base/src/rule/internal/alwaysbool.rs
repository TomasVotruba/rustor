//! Decides whether a condition always holds or never holds, from its syntax
//! and the native types the flow pass proves: a true/false literal, `===`/`!==`
//! between two such literals, null or two int literals, a type check such as
//! is_int() on a variable of proven kind, and `!` over any of these or over an
//! expression proven to hold an object. As in PHPStan, an object condition is
//! the object, not true, though `!$object` is false. It judges the value only; whether the
//! condition may be dropped is the caller's call.

use php_parser::ast::{ExprFunctionCall, Node};

use super::flow::Kind;
use super::funccall::{is_constant, single_name_part};
use super::nodeutil::text;
use super::types::Types;

/// What a condition is known to evaluate to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Value {
    Unknown,
    True,
    False,
}

impl Value {
    fn from_bool(value: bool) -> Self {
        if value { Value::True } else { Value::False }
    }

    fn negate(self) -> Self {
        match self {
            Value::True => Value::False,
            Value::False => Value::True,
            Value::Unknown => Value::Unknown,
        }
    }
}

/// What a condition always evaluates to, or Unknown.
pub fn evaluate(resolver: &Types<'_>, condition: &Node<'_>) -> Value {
    match condition {
        Node::ExprBrackets(node) => {
            return node
                .expr
                .as_ref()
                .map_or(Value::Unknown, |expr| evaluate(resolver, expr));
        }
        Node::ExprBooleanNot(node) => {
            return node
                .expr
                .as_ref()
                .map_or(Value::Unknown, |expr| truthiness(resolver, expr).negate());
        }
        Node::ExprConstFetch(_) => {
            if is_constant(condition, "true") {
                return Value::True;
            }
            if is_constant(condition, "false") {
                return Value::False;
            }
        }
        Node::ExprBinaryIdentical(node) => return compared(resolver, node.left.as_ref(), node.right.as_ref()),
        Node::ExprBinaryNotIdentical(node) => {
            return compared(resolver, node.left.as_ref(), node.right.as_ref()).negate();
        }
        Node::ExprFunctionCall(call) => return type_check(resolver, call),
        _ => {}
    }
    Value::Unknown
}

/// What an expression always converts to as a bool: an object is always truthy, yet its value is the object, not true.
fn truthiness(resolver: &Types<'_>, expr: &Node<'_>) -> Value {
    match evaluate(resolver, expr) {
        Value::Unknown if resolver.kind(expr) == Kind::Object => Value::True,
        value => value,
    }
}

/// Compares two literals, or null with a variable of proven kind, which is never null.
fn compared<'a>(resolver: &Types<'_>, left: Option<&Node<'a>>, right: Option<&Node<'a>>) -> Value {
    let value = identical(left, right);
    if value != Value::Unknown {
        return value;
    }
    let (Some(left), Some(right)) = (left, right) else {
        return Value::Unknown;
    };
    let variable = if is_constant(left, "null") {
        right
    } else if is_constant(right, "null") {
        left
    } else {
        return Value::Unknown;
    };
    if matches!(variable, Node::ExprVariable(_)) && resolver.kind(variable) != Kind::Unknown {
        return Value::False;
    }
    Value::Unknown
}

/// Compares two literals: true, false, null or plain decimal ints.
pub fn identical(left: Option<&Node<'_>>, right: Option<&Node<'_>>) -> Value {
    match (left.and_then(literal), right.and_then(literal)) {
        (Some(left), Some(right)) => Value::from_bool(left == right),
        _ => Value::Unknown,
    }
}

/// A comparable spelling of a true, false or null constant, or a decimal int
/// literal without leading zeros or separators.
fn literal(expr: &Node<'_>) -> Option<String> {
    for name in ["true", "false", "null"] {
        if is_constant(expr, name) {
            return Some(name.to_string());
        }
    }
    let Node::ScalarLnumber(number) = expr else {
        return None;
    };
    let value = text(number.value);
    if value.is_empty() || (value.len() > 1 && value.starts_with('0')) || !value.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(format!("int:{value}"))
}

/// Answers an is_*() call on a variable of proven kind.
fn type_check(resolver: &Types<'_>, call: &ExprFunctionCall<'_>) -> Value {
    let Some(part) = single_name_part(call.function.as_ref()) else {
        return Value::Unknown;
    };
    let [Node::Argument(argument)] = call.args.as_deref().unwrap_or_default() else {
        return Value::Unknown;
    };
    if argument.variadic_tkn.is_some() || argument.ampersand_tkn.is_some() || argument.name.is_some() {
        return Value::Unknown;
    }
    // only a typed parameter: a computed operand such as count() could throw
    let Some(expr @ Node::ExprVariable(_)) = argument.expr.as_ref() else {
        return Value::Unknown;
    };
    let kind = resolver.kind(expr);
    if kind == Kind::Unknown {
        return Value::Unknown;
    }

    match text(part.value).to_lowercase().as_str() {
        "is_int" | "is_integer" => Value::from_bool(kind == Kind::Int),
        "is_float" => Value::from_bool(kind == Kind::Float),
        "is_bool" => Value::from_bool(kind == Kind::Bool),
        "is_array" => Value::from_bool(kind == Kind::Array),
        // a string may hold a number
        "is_numeric" if kind == Kind::String => Value::Unknown,
        "is_numeric" => Value::from_bool(kind.is_number()),
        "is_scalar" => Value::from_bool(kind != Kind::Array && kind != Kind::Object),
        "is_string" => Value::from_bool(kind == Kind::String),
        "is_object" => Value::from_bool(kind == Kind::Object),
        "is_null" => Value::False,
        _ => Value::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use php_parser::ast::Node;

    use super::{Value, evaluate};
    use crate::rule::internal::types::{FileTypes, Types};
    use crate::testing::with_root;

    #[test]
    fn evaluates_conditions() {
        let cases = [
            ("true", Value::True),
            ("!false", Value::True),
            ("new Foo()", Value::Unknown),
            ("$object", Value::Unknown),
            ("!new Foo()", Value::False),
            ("!$object", Value::False),
            ("!!$object", Value::True),
            ("true === true", Value::True),
            ("1 === 2", Value::False),
            ("null !== null", Value::False),
            ("01 === 1", Value::Unknown),
            ("is_int($number)", Value::True),
            ("!is_int($number)", Value::False),
            ("is_string($number)", Value::False),
            ("is_numeric($number)", Value::True),
            ("is_string($name)", Value::True),
            ("is_scalar($name)", Value::True),
            ("is_numeric($name)", Value::Unknown),
            ("is_int($untyped)", Value::Unknown),
            ("is_int(count($number))", Value::Unknown),
            ("$number > 1", Value::Unknown),
            ("is_object($object)", Value::True),
            ("is_scalar($object)", Value::False),
            ("is_object($maybe)", Value::Unknown),
            ("is_object($items)", Value::Unknown),
            ("is_object($legacy)", Value::True),
            ("$number === null", Value::False),
            ("null !== $name", Value::True),
            ("$object !== null", Value::True),
            ("$maybe === null", Value::Unknown),
            ("$untyped === null", Value::Unknown),
            ("$defaulted === null", Value::Unknown),
        ];
        for (condition, expected) in cases {
            let source = format!(
                "<?php\nfunction run(int $number, string $name, $untyped, \\stdClass $object, ?Foo $maybe, iterable $items, integer $legacy, int $defaulted = null)\n{{\n    if ({condition}) {{\n    }}\n}}"
            );
            let actual = with_root(&source, |_, root| {
                let resolver = Types::new(FileTypes::alone(root), None);
                let Node::Root(file) = &*root else {
                    panic!("root node");
                };
                let Some(Node::StmtFunction(function)) = file.stmts.as_ref().and_then(|stmts| stmts.first()) else {
                    panic!("function");
                };
                let Some(Node::StmtIf(if_node)) = function.stmts.as_ref().and_then(|stmts| stmts.first()) else {
                    panic!("if");
                };
                evaluate(&resolver, if_node.cond.as_ref().expect("condition"))
            });
            assert_eq!(actual, expected, "{condition}");
        }
    }
}
