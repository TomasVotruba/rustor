//! Answers whether an expression is a bool from its syntax alone: reco has no
//! type inference, so only shapes that yield a bool whatever their operands
//! count.

use php_parser::ast::{ExprFunctionCall, Node};

use super::funccall;
use super::nodeutil::text;

/// Native functions, lowercased, that return bool on every supported PHP
/// version.
const BOOL_FUNCTIONS: &[&str] = &[
    "array_key_exists",
    "class_exists",
    "ctype_alnum",
    "ctype_alpha",
    "ctype_digit",
    "ctype_lower",
    "ctype_space",
    "ctype_upper",
    "ctype_xdigit",
    "defined",
    "enum_exists",
    "file_exists",
    "function_exists",
    "in_array",
    "interface_exists",
    "is_a",
    "is_array",
    "is_bool",
    "is_callable",
    "is_countable",
    "is_dir",
    "is_double",
    "is_executable",
    "is_file",
    "is_finite",
    "is_float",
    "is_infinite",
    "is_int",
    "is_integer",
    "is_iterable",
    "is_link",
    "is_long",
    "is_nan",
    "is_null",
    "is_numeric",
    "is_object",
    "is_readable",
    "is_resource",
    "is_scalar",
    "is_string",
    "is_subclass_of",
    "is_uploaded_file",
    "is_writable",
    "is_writeable",
    "key_exists",
    "method_exists",
    "property_exists",
    "str_contains",
    "str_ends_with",
    "str_starts_with",
    "trait_exists",
];

/// Whether an expression is the `true` literal, in any casing.
pub fn is_true(expr: &Node<'_>) -> bool {
    funccall::is_constant(expr, "true")
}

/// Whether an expression is the `false` literal, in any casing.
pub fn is_false(expr: &Node<'_>) -> bool {
    funccall::is_constant(expr, "false")
}

/// Whether an expression always evaluates to a bool, judged from its syntax.
pub fn is_bool(expr: &Node<'_>) -> bool {
    match expr {
        Node::ExprBrackets(brackets) => brackets.expr.as_ref().is_some_and(is_bool),
        Node::ExprBooleanNot(_)
        | Node::ExprBinaryBooleanAnd(_)
        | Node::ExprBinaryBooleanOr(_)
        | Node::ExprBinaryLogicalAnd(_)
        | Node::ExprBinaryLogicalOr(_)
        | Node::ExprBinaryLogicalXor(_)
        | Node::ExprBinaryIdentical(_)
        | Node::ExprBinaryNotIdentical(_)
        | Node::ExprBinaryEqual(_)
        | Node::ExprBinaryNotEqual(_)
        | Node::ExprBinarySmaller(_)
        | Node::ExprBinarySmallerOrEqual(_)
        | Node::ExprBinaryGreater(_)
        | Node::ExprBinaryGreaterOrEqual(_)
        | Node::ExprInstanceOf(_)
        | Node::ExprIsset(_)
        | Node::ExprEmpty(_)
        | Node::ExprCastBool(_) => true,
        Node::ExprConstFetch(_) => is_true(expr) || is_false(expr),
        Node::ExprFunctionCall(call) => is_bool_function_call(call),
        _ => false,
    }
}

/// Whether a call invokes a native bool function. A first-class callable
/// `in_array(...)` yields a Closure, so it does not count.
fn is_bool_function_call(call: &ExprFunctionCall<'_>) -> bool {
    let Some(part) = funccall::single_name_part(call.function.as_ref()) else {
        return false;
    };
    let name = text(part.value).to_ascii_lowercase();
    if !BOOL_FUNCTIONS.contains(&name.as_str()) {
        return false;
    }
    !call.args.iter().flatten().any(|argument| {
        matches!(argument, Node::Argument(argument) if argument.variadic_tkn.is_some() && argument.expr.is_none())
    })
}

#[cfg(test)]
mod tests {
    use super::is_bool;
    use crate::testing::with_expression;

    #[test]
    fn is_bool_judges_syntax() {
        let cases = [
            ("$a === $b", true),
            ("$a <= $b", true),
            ("!$a", true),
            ("$a && $b", true),
            ("$a xor $b", true),
            ("$a instanceof Foo", true),
            ("isset($a)", true),
            ("empty($a)", true),
            ("(bool) $a", true),
            ("TRUE", true),
            ("(is_array($a))", true),
            ("\\in_array($a, $b)", true),
            ("$a", false),
            ("$a <=> $b", false),
            ("$a ?? false", false),
            ("null", false),
            ("$this->isValid()", false),
            ("count($a)", false),
            ("in_array(...)", false),
            ("Foo\\is_array($a)", false),
        ];
        for (expression, expected) in cases {
            assert_eq!(with_expression(expression, is_bool), expected, "{expression}");
        }
    }
}
