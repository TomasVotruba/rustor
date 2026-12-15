//! Answers whether an expression is a bool from its syntax alone: reco has no
//! type inference, so only shapes that yield a bool whatever their operands
//! count.

use php_parser::ast::{
    Arena, ExprBinaryEqual, ExprBinaryIdentical, ExprBinaryNotEqual, ExprBinaryNotIdentical, ExprBooleanNot,
    ExprBrackets, ExprCastBool, ExprFunctionCall, IntoNode, Node,
};
use php_parser::token::{Token, TokenId};

use super::funccall;
use super::nodeutil::text;
use super::nodewalk::{leading_token, set_leading_trivia};
use super::tokens::{self, Trivia};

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
    "hash_equals",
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

/// The logical negation of an expression: a comparison flips its operator, a
/// `!` drops it, keeping a bool through a cast, and anything else gets a `!`,
/// bracketed when its precedence needs it.
pub fn negate<'a>(arena: &'a Arena, expr: Node<'a>) -> Node<'a> {
    match expr {
        Node::ExprBinaryIdentical(node) => ExprBinaryNotIdentical {
            left: node.left.take(),
            op_tkn: Some(operator(arena, node.op_tkn, TokenId::T_IS_NOT_IDENTICAL, "!==")),
            right: node.right.take(),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinaryNotIdentical(node) => ExprBinaryIdentical {
            left: node.left.take(),
            op_tkn: Some(operator(arena, node.op_tkn, TokenId::T_IS_IDENTICAL, "===")),
            right: node.right.take(),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinaryEqual(node) => ExprBinaryNotEqual {
            left: node.left.take(),
            op_tkn: Some(operator(arena, node.op_tkn, TokenId::T_IS_NOT_EQUAL, "!=")),
            right: node.right.take(),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBinaryNotEqual(node) => ExprBinaryEqual {
            left: node.left.take(),
            op_tkn: Some(operator(arena, node.op_tkn, TokenId::T_IS_EQUAL, "==")),
            right: node.right.take(),
            ..Default::default()
        }
        .node(arena),
        Node::ExprBrackets(node)
            if matches!(
                node.expr,
                Some(
                    Node::ExprBinaryIdentical(_)
                        | Node::ExprBinaryNotIdentical(_)
                        | Node::ExprBinaryEqual(_)
                        | Node::ExprBinaryNotEqual(_)
                )
            ) =>
        {
            node.expr = node.expr.take().map(|inner| negate(arena, inner));
            Node::ExprBrackets(node)
        }
        Node::ExprBooleanNot(node) => {
            let Some(mut inner) = node.expr.take() else {
                return Node::ExprBooleanNot(node);
            };
            if leading_token(&inner).is_some()
                && let Some(exclamation) = node.exclamation_tkn
            {
                set_leading_trivia(arena, &mut inner, exclamation.free_floating);
            }
            cast(arena, inner)
        }
        expr => {
            let needs_brackets = !matches!(expr, Node::ExprInstanceOf(_)) && !is_atomic(&expr);
            let (exclamation, operand) = prefixed(arena, tokens::char_token(arena, b'!'), expr, needs_brackets, None);
            ExprBooleanNot {
                exclamation_tkn: Some(exclamation),
                expr: Some(operand),
                ..Default::default()
            }
            .node(arena)
        }
    }
}

/// The expression itself when it is already a bool, and a `(bool)` cast of it
/// otherwise, bracketed when its precedence needs it. The result keeps the
/// expression's leading trivia.
pub fn cast<'a>(arena: &'a Arena, expr: Node<'a>) -> Node<'a> {
    if is_bool(&expr) {
        return expr;
    }
    let needs_brackets = !is_atomic(&expr);
    let cast_token = tokens::token(arena, TokenId::T_BOOL_CAST, "(bool)");
    let (cast_token, operand) = prefixed(arena, cast_token, expr, needs_brackets, tokens::whitespace(arena, " "));
    ExprCastBool {
        cast_tkn: Some(cast_token),
        expr: Some(operand),
        ..Default::default()
    }
    .node(arena)
}

/// A replacement comparison operator token keeping the trivia of the one it
/// replaces.
fn operator<'a>(arena: &'a Arena, original: Option<&'a Token<'a>>, id: TokenId, value: &str) -> &'a Token<'a> {
    let replacement = tokens::token(arena, id, value);
    match original {
        Some(original) => tokens::with_trivia(arena, replacement, original.free_floating),
        None => replacement,
    }
}

/// Moves the expression's leading trivia onto the prefix token that now
/// precedes it, brackets the expression when asked, and returns the prefix with
/// the operand to put after it, separated from it by the given spacing.
fn prefixed<'a>(
    arena: &'a Arena,
    prefix: &'a Token<'a>,
    mut expr: Node<'a>,
    needs_brackets: bool,
    spacing: Trivia<'a>,
) -> (&'a Token<'a>, Node<'a>) {
    let mut prefix = prefix;
    let has_leading = leading_token(&expr).is_some();
    if let Some(leading) = leading_token(&expr) {
        prefix = tokens::with_trivia(arena, prefix, leading.free_floating);
        set_leading_trivia(arena, &mut expr, None);
    }
    if !needs_brackets {
        if has_leading {
            set_leading_trivia(arena, &mut expr, spacing);
        }
        return (prefix, expr);
    }
    let brackets = ExprBrackets {
        open_parenthesis_tkn: Some(tokens::with_trivia(arena, tokens::char_token(arena, b'('), spacing)),
        expr: Some(expr),
        close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
        ..Default::default()
    }
    .node(arena);
    (prefix, brackets)
}

/// Whether a prefix operator can be put in front of an expression without
/// brackets.
fn is_atomic(expr: &Node<'_>) -> bool {
    matches!(
        expr,
        Node::ExprVariable(_)
            | Node::ExprPropertyFetch(_)
            | Node::ExprNullsafePropertyFetch(_)
            | Node::ExprStaticPropertyFetch(_)
            | Node::ExprArrayDimFetch(_)
            | Node::ExprFunctionCall(_)
            | Node::ExprMethodCall(_)
            | Node::ExprNullsafeMethodCall(_)
            | Node::ExprStaticCall(_)
            | Node::ExprConstFetch(_)
            | Node::ExprClassConstFetch(_)
            | Node::ExprIsset(_)
            | Node::ExprEmpty(_)
            | Node::ExprBrackets(_)
            | Node::ExprBooleanNot(_)
            | Node::ExprCastBool(_)
            | Node::ScalarLnumber(_)
            | Node::ScalarDnumber(_)
            | Node::ScalarString(_)
    )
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
