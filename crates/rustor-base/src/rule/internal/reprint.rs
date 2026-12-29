//! Lays out an expression the way Rector's printer reprints one it has no original tokens of: php-parser's
//! precedences decide the parentheses, one space goes around each operator.

use php_parser::ast::{Arena, ExprBrackets, IntoNode, Node};
use php_parser::token::Token;

use super::nodewalk::set_leading_trivia;
use super::tokens;

/// The precedence php-parser's printer starts from, looser than any operator.
pub const MAX_PRECEDENCE: i32 = 1000;
/// php-parser's precedence of `!`.
pub const BOOLEAN_NOT: i32 = 30;

macro_rules! binary_slots {
    ($($kind:ident),*) => {
        /// The left operand, operator token and right operand of a binary operation.
        #[allow(clippy::type_complexity)]
        fn binary_slots<'t, 'a>(
            node: &'t mut Node<'a>,
        ) -> Option<(&'t mut Option<Node<'a>>, &'t mut Option<&'a Token<'a>>, &'t mut Option<Node<'a>>)> {
            match node {
                $(Node::$kind(n) => Some((&mut n.left, &mut n.op_tkn, &mut n.right)),)*
                _ => None,
            }
        }
    };
}

binary_slots!(
    ExprBinaryBitwiseAnd,
    ExprBinaryBitwiseOr,
    ExprBinaryBitwiseXor,
    ExprBinaryBooleanAnd,
    ExprBinaryBooleanOr,
    ExprBinaryCoalesce,
    ExprBinaryPipe,
    ExprBinaryConcat,
    ExprBinaryDiv,
    ExprBinaryEqual,
    ExprBinaryGreater,
    ExprBinaryGreaterOrEqual,
    ExprBinaryIdentical,
    ExprBinaryLogicalAnd,
    ExprBinaryLogicalOr,
    ExprBinaryLogicalXor,
    ExprBinaryMinus,
    ExprBinaryMod,
    ExprBinaryMul,
    ExprBinaryNotEqual,
    ExprBinaryNotIdentical,
    ExprBinaryPlus,
    ExprBinaryPow,
    ExprBinaryShiftLeft,
    ExprBinaryShiftRight,
    ExprBinarySmaller,
    ExprBinarySmallerOrEqual,
    ExprBinarySpaceship
);

/// php-parser's precedence of a binary operator, of its left and of its right operand; lower binds tighter.
pub fn binary_precedence(node: &Node<'_>) -> Option<(i32, i32, i32)> {
    Some(match node {
        Node::ExprBinaryPow(_) => (0, 0, 1),
        Node::ExprBinaryMul(_) | Node::ExprBinaryDiv(_) | Node::ExprBinaryMod(_) => (40, 41, 40),
        Node::ExprBinaryPlus(_) | Node::ExprBinaryMinus(_) | Node::ExprBinaryConcat(_) => (50, 51, 50),
        Node::ExprBinaryShiftLeft(_) | Node::ExprBinaryShiftRight(_) => (60, 61, 60),
        Node::ExprBinaryPipe(_) => (65, 66, 65),
        Node::ExprBinarySmaller(_)
        | Node::ExprBinarySmallerOrEqual(_)
        | Node::ExprBinaryGreater(_)
        | Node::ExprBinaryGreaterOrEqual(_) => (70, 70, 70),
        Node::ExprBinaryEqual(_)
        | Node::ExprBinaryNotEqual(_)
        | Node::ExprBinaryIdentical(_)
        | Node::ExprBinaryNotIdentical(_)
        | Node::ExprBinarySpaceship(_) => (80, 80, 80),
        Node::ExprBinaryBitwiseAnd(_) => (90, 91, 90),
        Node::ExprBinaryBitwiseXor(_) => (100, 101, 100),
        Node::ExprBinaryBitwiseOr(_) => (110, 111, 110),
        Node::ExprBinaryBooleanAnd(_) => (120, 121, 120),
        Node::ExprBinaryBooleanOr(_) => (130, 131, 130),
        Node::ExprBinaryCoalesce(_) => (140, 140, 141),
        Node::ExprBinaryLogicalAnd(_) => (190, 191, 190),
        Node::ExprBinaryLogicalXor(_) => (200, 201, 200),
        Node::ExprBinaryLogicalOr(_) => (210, 211, 210),
        _ => return None,
    })
}

/// php-parser's precedence of a prefix operator.
fn prefix_precedence(node: &Node<'_>) -> Option<i32> {
    Some(match node {
        Node::ExprClone(_) => -10,
        Node::ExprBitwiseNot(_)
        | Node::ExprUnaryPlus(_)
        | Node::ExprUnaryMinus(_)
        | Node::ExprCastArray(_)
        | Node::ExprCastBool(_)
        | Node::ExprCastDouble(_)
        | Node::ExprCastInt(_)
        | Node::ExprCastObject(_)
        | Node::ExprCastString(_)
        | Node::ExprCastUnset(_)
        | Node::ExprErrorSuppress(_) => 10,
        Node::ExprBooleanNot(_) => BOOLEAN_NOT,
        Node::ExprAssignReference(_) => 160,
        Node::ExprYieldFrom(_) => 170,
        Node::ExprYield(_) => 175,
        Node::ExprPrint(_) => 180,
        Node::ExprInclude(_) | Node::ExprIncludeOnce(_) | Node::ExprRequire(_) | Node::ExprRequireOnce(_) => 220,
        Node::ExprArrowFunction(_) => 230,
        Node::ExprThrow(_) => 240,
        _ if is_assignment(node) => 160,
        _ => return None,
    })
}

/// Whether php-parser parenthesizes an expression printed with the given precedence, and the one of the
/// operator left of it.
fn needs_parentheses(node: &Node<'_>, precedence: i32, lhs_precedence: i32) -> bool {
    if let Some((own, _, _)) = binary_precedence(node) {
        return own >= precedence;
    }
    match node {
        Node::ExprTernary(_) => 150 >= precedence,
        Node::ExprInstanceOf(_) => 20 >= precedence,
        _ => prefix_precedence(node).is_some_and(|own| own >= lhs_precedence),
    }
}

/// Whether Rector's printer reprints an operand of `&&` or `||` binding looser than them.
fn is_loose_boolean_operand(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::ExprAssignReference(_)
            | Node::ExprTernary(_)
            | Node::ExprPrint(_)
            | Node::ExprYield(_)
            | Node::ExprYieldFrom(_)
    ) || (is_assignment(node) && !matches!(node, Node::ExprAssign(_)))
}

/// Lays out a binary operation the way Rector's printer reprints one it has no original tokens of: one
/// space around the operator, the operations among its operands reprinted too, parentheses only where
/// php-parser's precedence needs them. A parenthesized assignment on the left keeps its parentheses.
pub fn reprint_binary<'a>(arena: &'a Arena, node: &mut Node<'a>, lhs_precedence: i32) {
    let Some((_, left_precedence, right_precedence)) = binary_precedence(node) else {
        return;
    };
    let boolean = matches!(node, Node::ExprBinaryBooleanAnd(_) | Node::ExprBinaryBooleanOr(_));
    let Some((left, operator, right)) = binary_slots(node) else {
        return;
    };
    if let Some(operand) = left.take() {
        let wrapped_assign =
            matches!(operand, Node::ExprBrackets(_)) && matches!(unwrapped(&operand), Node::ExprAssign(_));
        let mut operand = if wrapped_assign {
            let mut assign = unwrap_brackets(operand);
            set_leading_trivia(arena, &mut assign, None);
            brackets(arena, assign)
        } else {
            let inner = unwrapped(&operand);
            let reprinted = binary_precedence(inner).is_some()
                || matches!(inner, Node::ExprAssign(_))
                || (boolean && is_loose_boolean_operand(inner));
            print_operand(arena, operand, reprinted, left_precedence, left_precedence)
        };
        set_leading_trivia(arena, &mut operand, None);
        *left = Some(operand);
    }
    if let Some(token) = *operator {
        *operator = Some(tokens::with_trivia(
            arena,
            canonical_operator(arena, token),
            tokens::whitespace(arena, " "),
        ));
    }
    if let Some(operand) = right.take() {
        let inner = unwrapped(&operand);
        let reprinted = binary_precedence(inner).is_some()
            || matches!(inner, Node::ExprAssign(_))
            || (boolean && is_loose_boolean_operand(inner));
        let mut operand = print_operand(arena, operand, reprinted, right_precedence, lhs_precedence);
        set_leading_trivia(arena, &mut operand, tokens::whitespace(arena, " "));
        *right = Some(operand);
    }
}

/// Prints an operand in a slot of the given precedences without its own parentheses, adding them back where
/// php-parser needs them; `reprinted` lays out the operand anew, as Rector's printer does for one it reprints.
/// An operand printed as it was keeps the parentheses of a ternary.
pub fn print_operand<'a>(
    arena: &'a Arena,
    operand: Node<'a>,
    reprinted: bool,
    precedence: i32,
    lhs_precedence: i32,
) -> Node<'a> {
    let had_parentheses = matches!(operand, Node::ExprBrackets(_));
    let mut operand = unwrap_brackets(operand);
    let wrap = needs_parentheses(&operand, precedence, lhs_precedence)
        || (!reprinted && had_parentheses && matches!(operand, Node::ExprTernary(_)));
    if reprinted {
        layout(arena, &mut operand, if wrap { MAX_PRECEDENCE } else { lhs_precedence });
    }
    if wrap {
        set_leading_trivia(arena, &mut operand, None);
        return brackets(arena, operand);
    }
    operand
}

/// Lays out an operation Rector's printer reprints: a binary operation, an assignment or a ternary.
fn layout<'a>(arena: &'a Arena, node: &mut Node<'a>, lhs_precedence: i32) {
    if binary_precedence(node).is_some() {
        reprint_binary(arena, node, lhs_precedence);
        return;
    }
    if let Node::ExprTernary(ternary) = node {
        if let Some(cond) = ternary.cond.take() {
            let mut cond = print_operand(arena, cond, false, 150, 150);
            set_leading_trivia(arena, &mut cond, None);
            ternary.cond = Some(cond);
        }
        let space = || tokens::whitespace(arena, " ");
        if let Some(question) = ternary.question_tkn {
            ternary.question_tkn = Some(tokens::with_trivia(arena, question, space()));
        }
        let has_if_true = ternary.if_true.is_some();
        if let Some(if_true) = ternary.if_true.as_mut() {
            set_leading_trivia(arena, if_true, space());
        }
        if let Some(colon) = ternary.colon_tkn {
            ternary.colon_tkn = Some(tokens::with_trivia(
                arena,
                colon,
                if has_if_true { space() } else { None },
            ));
        }
        if let Some(if_false) = ternary.if_false.take() {
            let mut if_false = print_operand(arena, if_false, false, 150, lhs_precedence);
            set_leading_trivia(arena, &mut if_false, space());
            ternary.if_false = Some(if_false);
        }
        return;
    }
    if let Some((equal, expr)) = assignment_slots(node) {
        if let Some(token) = *equal {
            *equal = Some(tokens::with_trivia(arena, token, tokens::whitespace(arena, " ")));
        }
        if let Some(value) = expr.take() {
            let mut value = print_operand(arena, value, false, 160, lhs_precedence);
            set_leading_trivia(arena, &mut value, tokens::whitespace(arena, " "));
            *expr = Some(value);
        }
    }
}

macro_rules! assignment_slots {
    ($($kind:ident),*) => {
        /// The operator token and assigned value of an assignment other than by reference.
        fn assignment_slots<'t, 'a>(node: &'t mut Node<'a>) -> Option<(&'t mut Option<&'a Token<'a>>, &'t mut Option<Node<'a>>)> {
            match node {
                $(Node::$kind(n) => Some((&mut n.equal_tkn, &mut n.expr)),)*
                _ => None,
            }
        }

        /// Whether the node is an assignment other than by reference.
        fn is_assignment(node: &Node<'_>) -> bool {
            matches!(node, $(Node::$kind(_))|*)
        }
    };
}

assignment_slots!(
    ExprAssign,
    ExprAssignBitwiseAnd,
    ExprAssignBitwiseOr,
    ExprAssignBitwiseXor,
    ExprAssignCoalesce,
    ExprAssignConcat,
    ExprAssignDiv,
    ExprAssignMinus,
    ExprAssignMod,
    ExprAssignMul,
    ExprAssignPlus,
    ExprAssignPow,
    ExprAssignShiftLeft,
    ExprAssignShiftRight
);

/// The operator as php-parser prints it: `and`, `or` and `xor` in lower case, `<>` as `!=`.
fn canonical_operator<'a>(arena: &'a Arena, token: &'a Token<'a>) -> &'a Token<'a> {
    let value = token.value.map(String::from_utf8_lossy).unwrap_or_default();
    let canonical = match value.to_ascii_lowercase().as_str() {
        "<>" => "!=",
        lower @ ("and" | "or" | "xor") if value != lower => lower,
        _ => return token,
    }
    .to_string();
    tokens::with_value(arena, token, &canonical)
}

/// The expression inside any parentheses around it.
pub fn unwrapped<'t, 'a>(node: &'t Node<'a>) -> &'t Node<'a> {
    let mut node = node;
    while let Node::ExprBrackets(brackets) = node
        && let Some(inner) = brackets.expr.as_ref()
    {
        node = inner;
    }
    node
}

/// Takes the expression out of any parentheses around it, as php-parser keeps none in its tree.
pub fn unwrap_brackets(node: Node<'_>) -> Node<'_> {
    let mut node = node;
    loop {
        match node {
            Node::ExprBrackets(brackets) => match brackets.expr.take() {
                Some(inner) => node = inner,
                None => return Node::ExprBrackets(brackets),
            },
            other => return other,
        }
    }
}

fn brackets<'a>(arena: &'a Arena, expr: Node<'a>) -> Node<'a> {
    ExprBrackets {
        open_parenthesis_tkn: Some(tokens::char_token(arena, b'(')),
        expr: Some(expr),
        close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
        ..Default::default()
    }
    .node(arena)
}
