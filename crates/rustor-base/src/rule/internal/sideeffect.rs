//! Answers whether an expression can be evaluated twice, or dropped, without
//! changing what the program does. The judgement is syntactic: a magic
//! `__get` or an `ArrayAccess` reached through an operand runs code it cannot
//! see.

use php_parser::ast::{ExprFunctionCall, Node};

use super::funccall::single_name_part;
use super::nodeutil::text;
use super::nodewalk::inspect;

/// Built-in functions that only compute a value from their arguments.
const PURE_FUNCTIONS: &[&str] = &[
    "array_key_exists",
    "count",
    "in_array",
    "is_array",
    "is_bool",
    "is_float",
    "is_int",
    "is_integer",
    "is_null",
    "is_numeric",
    "is_object",
    "is_resource",
    "is_scalar",
    "is_string",
    "key_exists",
    "sizeof",
    "strlen",
];

/// Whether evaluating an expression twice is the same as evaluating it once:
/// only the fetch forms and the literal keys that can appear inside them.
pub fn free(node: &Node<'_>) -> bool {
    match node {
        Node::ExprVariable(variable) => matches!(variable.name, Some(Node::Identifier(_))),
        Node::ExprPropertyFetch(fetch) => {
            matches!(fetch.prop, Some(Node::Identifier(_))) && fetch.var.as_ref().is_some_and(free)
        }
        Node::ExprArrayDimFetch(fetch) => {
            if fetch.dim.as_ref().is_some_and(|dim| !free(dim)) {
                return false;
            }
            fetch.var.as_ref().is_some_and(free)
        }
        Node::ExprStaticPropertyFetch(fetch) => {
            matches!(fetch.prop, Some(Node::ExprVariable(_))) && is_name(fetch.class.as_ref())
        }
        Node::ScalarString(_) | Node::ScalarLnumber(_) | Node::ScalarDnumber(_) => true,
        Node::ExprConstFetch(_) | Node::ExprClassConstFetch(_) => true,
        _ => false,
    }
}

/// Whether evaluating an expression can be dropped entirely: [`free`]
/// extended with the operators, literals, casts, isset/empty checks and pure
/// built-in calls a condition is usually made of. A missing node is pure.
pub fn pure(node: Option<&Node<'_>>) -> bool {
    pure_with(node, &is_pure_function)
}

/// [`pure`], apart from the variables and properties it writes: for an expression that moves but still runs once.
pub fn pure_but_writes(node: Option<&Node<'_>>) -> bool {
    judge(node, &is_pure_function, true)
}

fn is_pure_function(name: &str) -> bool {
    PURE_FUNCTIONS
        .iter()
        .any(|function| name.eq_ignore_ascii_case(function))
}

/// [`pure`], with the built-ins taken as pure picked by name.
pub fn pure_with(node: Option<&Node<'_>>, is_pure_function: &dyn Fn(&str) -> bool) -> bool {
    judge(node, is_pure_function, false)
}

fn judge(node: Option<&Node<'_>>, is_pure_function: &dyn Fn(&str) -> bool, allow_writes: bool) -> bool {
    let pure = |node: Option<&Node<'_>>| judge(node, is_pure_function, allow_writes);
    let Some(node) = node else {
        return true;
    };
    if free(node) {
        return true;
    }
    if let Some((left, right)) = binary_operands(node) {
        return pure(left) && pure(right);
    }
    if let Some((target, value)) = write_operands(node) {
        return allow_writes && pure(target) && pure(value);
    }

    match node {
        Node::ExprVariable(variable) => matches!(variable.name, Some(Node::Identifier(_))),
        Node::ScalarMagicConstant(_) => true,
        Node::ExprBrackets(n) => pure(n.expr.as_ref()),
        Node::ExprBooleanNot(n) => pure(n.expr.as_ref()),
        Node::ExprBitwiseNot(n) => pure(n.expr.as_ref()),
        Node::ExprUnaryMinus(n) => pure(n.expr.as_ref()),
        Node::ExprUnaryPlus(n) => pure(n.expr.as_ref()),
        Node::ExprErrorSuppress(n) => pure(n.expr.as_ref()),
        Node::ExprCastArray(n) => pure(n.expr.as_ref()),
        Node::ExprCastBool(n) => pure(n.expr.as_ref()),
        Node::ExprCastDouble(n) => pure(n.expr.as_ref()),
        Node::ExprCastInt(n) => pure(n.expr.as_ref()),
        Node::ExprCastString(n) => pure(n.expr.as_ref()),
        Node::ExprCastObject(n) => pure(n.expr.as_ref()),
        Node::ExprInstanceOf(n) => pure(n.expr.as_ref()) && (is_name(n.class.as_ref()) || pure(n.class.as_ref())),
        Node::ExprTernary(n) => pure(n.cond.as_ref()) && pure(n.if_true.as_ref()) && pure(n.if_false.as_ref()),
        Node::ExprIsset(n) => n.vars.iter().flatten().all(|variable| pure(Some(variable))),
        Node::ExprEmpty(n) => pure(n.expr.as_ref()),
        Node::ExprArray(array) => array.items.iter().flatten().all(|item| {
            let Node::ExprArrayItem(item) = item else {
                return true;
            };
            // spreading a Traversable iterates it
            item.ellipsis_tkn.is_none()
                && item.ampersand_tkn.is_none()
                && pure(item.key.as_ref())
                && pure(item.val.as_ref())
        }),
        Node::ExprFunctionCall(call) => is_pure_call(call, is_pure_function, &pure),
        _ => false,
    }
}

/// Whether a call is to a known pure built-in with plain, pure arguments.
fn is_pure_call(
    call: &ExprFunctionCall<'_>,
    is_pure_function: &dyn Fn(&str) -> bool,
    pure: &dyn Fn(Option<&Node<'_>>) -> bool,
) -> bool {
    let Some(part) = single_name_part(call.function.as_ref()) else {
        return false;
    };
    if !is_pure_function(text(part.value)) {
        return false;
    }
    call.args.iter().flatten().all(|argument| {
        matches!(argument, Node::Argument(argument)
            if argument.variadic_tkn.is_none() && argument.ampersand_tkn.is_none()
                && argument.expr.is_some() && pure(argument.expr.as_ref()))
    })
}

fn is_name(node: Option<&Node<'_>>) -> bool {
    matches!(
        node,
        Some(Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_))
    )
}

/// Both sides of a binary operator expression.
fn binary_operands<'t, 'a>(node: &'t Node<'a>) -> Option<(Option<&'t Node<'a>>, Option<&'t Node<'a>>)> {
    let (left, right) = match node {
        Node::ExprBinaryBitwiseAnd(n) => (&n.left, &n.right),
        Node::ExprBinaryBitwiseOr(n) => (&n.left, &n.right),
        Node::ExprBinaryBitwiseXor(n) => (&n.left, &n.right),
        Node::ExprBinaryBooleanAnd(n) => (&n.left, &n.right),
        Node::ExprBinaryBooleanOr(n) => (&n.left, &n.right),
        Node::ExprBinaryCoalesce(n) => (&n.left, &n.right),
        Node::ExprBinaryConcat(n) => (&n.left, &n.right),
        Node::ExprBinaryDiv(n) => (&n.left, &n.right),
        Node::ExprBinaryEqual(n) => (&n.left, &n.right),
        Node::ExprBinaryGreater(n) => (&n.left, &n.right),
        Node::ExprBinaryGreaterOrEqual(n) => (&n.left, &n.right),
        Node::ExprBinaryIdentical(n) => (&n.left, &n.right),
        Node::ExprBinaryLogicalAnd(n) => (&n.left, &n.right),
        Node::ExprBinaryLogicalOr(n) => (&n.left, &n.right),
        Node::ExprBinaryLogicalXor(n) => (&n.left, &n.right),
        Node::ExprBinaryMinus(n) => (&n.left, &n.right),
        Node::ExprBinaryMod(n) => (&n.left, &n.right),
        Node::ExprBinaryMul(n) => (&n.left, &n.right),
        Node::ExprBinaryNotEqual(n) => (&n.left, &n.right),
        Node::ExprBinaryNotIdentical(n) => (&n.left, &n.right),
        Node::ExprBinaryPlus(n) => (&n.left, &n.right),
        Node::ExprBinaryPow(n) => (&n.left, &n.right),
        Node::ExprBinaryShiftLeft(n) => (&n.left, &n.right),
        Node::ExprBinaryShiftRight(n) => (&n.left, &n.right),
        Node::ExprBinarySmaller(n) => (&n.left, &n.right),
        Node::ExprBinarySmallerOrEqual(n) => (&n.left, &n.right),
        Node::ExprBinarySpaceship(n) => (&n.left, &n.right),
        _ => return None,
    };
    Some((left.as_ref(), right.as_ref()))
}

/// The target and the value of an assignment, `++` or `--`.
fn write_operands<'t, 'a>(node: &'t Node<'a>) -> Option<(Option<&'t Node<'a>>, Option<&'t Node<'a>>)> {
    let (target, value) = match node {
        Node::ExprAssign(n) => (&n.var, n.expr.as_ref()),
        Node::ExprAssignBitwiseAnd(n) => (&n.var, n.expr.as_ref()),
        Node::ExprAssignBitwiseOr(n) => (&n.var, n.expr.as_ref()),
        Node::ExprAssignBitwiseXor(n) => (&n.var, n.expr.as_ref()),
        Node::ExprAssignCoalesce(n) => (&n.var, n.expr.as_ref()),
        Node::ExprAssignConcat(n) => (&n.var, n.expr.as_ref()),
        Node::ExprAssignDiv(n) => (&n.var, n.expr.as_ref()),
        Node::ExprAssignMinus(n) => (&n.var, n.expr.as_ref()),
        Node::ExprAssignMod(n) => (&n.var, n.expr.as_ref()),
        Node::ExprAssignMul(n) => (&n.var, n.expr.as_ref()),
        Node::ExprAssignPlus(n) => (&n.var, n.expr.as_ref()),
        Node::ExprAssignPow(n) => (&n.var, n.expr.as_ref()),
        Node::ExprAssignReference(n) => (&n.var, n.expr.as_ref()),
        Node::ExprAssignShiftLeft(n) => (&n.var, n.expr.as_ref()),
        Node::ExprAssignShiftRight(n) => (&n.var, n.expr.as_ref()),
        Node::ExprPreInc(n) => (&n.var, None),
        Node::ExprPreDec(n) => (&n.var, None),
        Node::ExprPostInc(n) => (&n.var, None),
        Node::ExprPostDec(n) => (&n.var, None),
        _ => return None,
    };
    Some((target.as_ref(), value))
}

/// Whether the node itself writes a variable or property: an assignment, `++` or `--`.
pub fn is_write(node: &Node<'_>) -> bool {
    write_operands(node).is_some()
}

/// Whether the value holds, at any depth, a call, a write or a construct that must not run twice,
/// e.g. `(object) []` or a closure, which create a new object each time.
pub fn has_side_effect(node: &Node<'_>) -> bool {
    let mut found = false;
    inspect(node, &mut |child| {
        found |= matches!(
            child,
            Node::ExprFunctionCall(_)
                | Node::ExprMethodCall(_)
                | Node::ExprNullsafeMethodCall(_)
                | Node::ExprStaticCall(_)
                | Node::ExprNew(_)
                | Node::ExprClone(_)
                | Node::ExprCastObject(_)
                | Node::ExprClosure(_)
                | Node::ExprArrowFunction(_)
                | Node::ExprAssign(_)
                | Node::ExprAssignBitwiseAnd(_)
                | Node::ExprAssignBitwiseOr(_)
                | Node::ExprAssignBitwiseXor(_)
                | Node::ExprAssignCoalesce(_)
                | Node::ExprAssignConcat(_)
                | Node::ExprAssignDiv(_)
                | Node::ExprAssignMinus(_)
                | Node::ExprAssignMod(_)
                | Node::ExprAssignMul(_)
                | Node::ExprAssignPlus(_)
                | Node::ExprAssignPow(_)
                | Node::ExprAssignReference(_)
                | Node::ExprAssignShiftLeft(_)
                | Node::ExprAssignShiftRight(_)
                | Node::ExprPreInc(_)
                | Node::ExprPreDec(_)
                | Node::ExprPostInc(_)
                | Node::ExprPostDec(_)
                | Node::ExprYield(_)
                | Node::ExprYieldFrom(_)
                | Node::ExprInclude(_)
                | Node::ExprIncludeOnce(_)
                | Node::ExprRequire(_)
                | Node::ExprRequireOnce(_)
                | Node::ExprEval(_)
                | Node::ExprPrint(_)
                | Node::ExprShellExec(_)
        );
        !found
    });
    found
}

#[cfg(test)]
mod tests {
    use super::{pure, pure_but_writes};
    use crate::testing::with_expression;

    #[test]
    fn pure_judges_syntax() {
        let cases = [
            ("$value", true),
            ("$this->items['key']", true),
            ("Foo::$bar", true),
            ("!$value && $other === 1", true),
            ("isset($value['key']) || empty($other)", true),
            ("count($items) > 0", true),
            ("$value instanceof Foo", true),
            ("[1, 'key' => $value]", true),
            ("(int) $value ? 'a' : 'b'", true),
            ("$value = 1", false),
            ("$value++", false),
            ("$this->run()", false),
            ("run()", false),
            ("count(run())", false),
            ("new Foo()", false),
            ("[...$items]", false),
            ("$$name", false),
        ];
        for (expression, expected) in cases {
            assert_eq!(
                with_expression(expression, |node| pure(Some(node))),
                expected,
                "{expression}"
            );
        }
    }

    #[test]
    fn pure_but_writes_allows_only_the_writes() {
        let cases = [
            ("$value++", true),
            ("$value && ($other = $items[0])", true),
            ("count($items ??= []) > 0", true),
            ("$value = run()", false),
            ("$this->run()", false),
        ];
        for (expression, expected) in cases {
            assert_eq!(
                with_expression(expression, |node| pure_but_writes(Some(node))),
                expected,
                "{expression}"
            );
        }
    }
}
