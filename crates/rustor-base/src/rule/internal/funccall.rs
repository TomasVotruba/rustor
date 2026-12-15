//! Checks shared by the rules that match a global function call.

use php_parser::ast::{Arena, Argument, ExprFunctionCall, IntoNode, Name, NamePart, Node, Vec as ArenaVec};
use php_parser::token::TokenId;

use super::nodeutil::text;
use super::nodewalk::{leading_token, set_leading_trivia};
use super::tokens;

/// The node as a call to the named global function taking exactly
/// argument_count arguments, none of them named, spread or a placeholder.
///
/// The name matches unqualified or root-qualified, and without regard to
/// case, as PHP resolves function names.
pub fn named<'t, 'a>(node: &'t Node<'a>, name: &str, argument_count: usize) -> Option<&'t ExprFunctionCall<'a>> {
    let Node::ExprFunctionCall(call) = node else {
        return None;
    };
    let arguments = call.args.as_deref().unwrap_or_default();
    if arguments.len() != argument_count {
        return None;
    }

    let part = single_name_part(call.function.as_ref())?;
    if !text(part.value).eq_ignore_ascii_case(name) {
        return None;
    }

    for argument in arguments {
        let Node::Argument(argument) = argument else {
            return None;
        };
        if argument.name.is_some() || argument.variadic_tkn.is_some() || argument.expr.is_none() {
            return None;
        }
    }
    Some(call)
}

/// The sole part of a one-part name, unqualified or root-qualified.
pub fn single_name_part<'t, 'a>(function: Option<&'t Node<'a>>) -> Option<&'t NamePart<'a>> {
    let parts = match function? {
        Node::Name(name) => name.parts.as_deref(),
        Node::NameFullyQualified(name) => name.parts.as_deref(),
        _ => return None,
    };
    match parts.unwrap_or_default() {
        [Node::NamePart(part)] => Some(part),
        _ => None,
    }
}

/// Whether an expression is the named constant, in any casing.
pub fn is_constant(expr: &Node<'_>, name: &str) -> bool {
    let Node::ExprConstFetch(const_fetch) = expr else {
        return false;
    };
    single_name_part(const_fetch.r#const.as_ref()).is_some_and(|part| text(part.value).eq_ignore_ascii_case(name))
}

/// The text of a quoted string literal written without escapes or
/// interpolation, so its value is exactly the bytes between the quotes.
pub fn plain_string<'a>(expr: &Node<'a>) -> Option<&'a str> {
    let Node::ScalarString(literal) = expr else {
        return None;
    };
    if literal.minus_tkn.is_some() {
        return None;
    }
    let raw = text(literal.value);
    let bytes = raw.as_bytes();
    if bytes.len() < 2 || bytes[0] != bytes[bytes.len() - 1] || (bytes[0] != b'\'' && bytes[0] != b'"') {
        return None;
    }
    let inner = &raw[1..raw.len() - 1];
    if inner.contains(['\\', '$']) {
        return None;
    }
    Some(inner)
}

/// Moves the argument expressions out of a call, leaving it without any.
pub fn take_argument_expressions<'a>(call: &mut ExprFunctionCall<'a>) -> Vec<Node<'a>> {
    let mut expressions = Vec::new();
    for argument in call.args.take().into_iter().flatten() {
        if let Node::Argument(argument) = argument
            && let Some(expression) = argument.expr.take()
        {
            expressions.push(expression);
        }
    }
    expressions
}

/// Moves the leading trivia of the operand being dropped onto the expression
/// that survives it, so a yoda comparison's leading whitespace and comments
/// are kept.
pub fn adopt_leading_trivia<'a>(arena: &'a Arena, kept: &mut Node<'a>, dropped: &Node<'a>) {
    if let Some(dropped_leading) = leading_token(dropped) {
        set_leading_trivia(arena, kept, dropped_leading.free_floating);
    }
}

/// Builds a call to a global function, its arguments separated by `, `.
pub fn new<'a>(arena: &'a Arena, name: &str, arguments: Vec<Node<'a>>) -> Node<'a> {
    let token = tokens::token(arena, TokenId::T_STRING, name);
    let mut parts = ArenaVec::new_in(arena);
    parts.push(
        NamePart {
            string_tkn: Some(token),
            value: token.value,
            ..Default::default()
        }
        .node(arena),
    );
    let mut args = ArenaVec::new_in(arena);
    let mut separators = ArenaVec::new_in(arena);
    for (index, mut argument) in arguments.into_iter().enumerate() {
        if index > 0 {
            separators.push(tokens::char_token(arena, b','));
            if leading_token(&argument).is_some() {
                set_leading_trivia(arena, &mut argument, tokens::whitespace(arena, " "));
            }
        }
        args.push(
            Argument {
                expr: Some(argument),
                ..Default::default()
            }
            .node(arena),
        );
    }
    ExprFunctionCall {
        function: Some(
            Name {
                parts: Some(parts),
                ..Default::default()
            }
            .node(arena),
        ),
        open_parenthesis_tkn: Some(tokens::char_token(arena, b'(')),
        args: (!args.is_empty()).then_some(args),
        separator_tkns: (!separators.is_empty()).then_some(separators),
        close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
        ..Default::default()
    }
    .node(arena)
}

/// Renames a call to a one-part function name, keeping its trivia.
pub fn rename<'a>(arena: &'a Arena, call: &mut ExprFunctionCall<'a>, name: &str) {
    let parts = match call.function.as_mut() {
        Some(Node::Name(function)) => function.parts.as_mut(),
        Some(Node::NameFullyQualified(function)) => function.parts.as_mut(),
        _ => None,
    };
    let Some(parts) = parts else {
        return;
    };
    let [Node::NamePart(part)] = parts.as_mut_slice() else {
        return;
    };
    let value: &'a str = arena.alloc_str(name);
    part.value = Some(value.as_bytes());
    if let Some(token) = part.string_tkn {
        part.string_tkn = Some(tokens::with_value(arena, token, name));
    }
}

/// Wraps an expression in `!`, handing the operator the expression's leading
/// trivia.
pub fn negated<'a>(arena: &'a Arena, mut expr: Node<'a>) -> Node<'a> {
    let trivia = leading_token(&expr).and_then(|leading| leading.free_floating);
    set_leading_trivia(arena, &mut expr, None);
    php_parser::ast::ExprBooleanNot {
        exclamation_tkn: Some(tokens::with_trivia(arena, tokens::char_token(arena, b'!'), trivia)),
        expr: Some(expr),
        ..Default::default()
    }
    .node(arena)
}

/// The line break and indentation ahead of the last argument, when every argument after the first starts a line.
fn own_line_trivia<'a>(call: &ExprFunctionCall<'a>) -> super::tokens::Trivia<'a> {
    let (_, rest) = call.args.as_deref()?.split_first()?;
    let mut last = None;
    for argument in rest {
        let trivia = leading_token(argument)?.free_floating;
        let starts_line = trivia?.iter().any(|item| item.bytes().contains(&b'\n'));
        if !starts_line || !tokens::whitespace_only(trivia) {
            return None;
        }
        last = trivia;
    }
    last
}

/// Adds `true` as the last argument of a call, keeping a trailing comma after
/// it when the call had one. Arguments each on their own line get `true` on its own line too.
pub fn append_true<'a>(arena: &'a Arena, call: &mut ExprFunctionCall<'a>) {
    let trivia = own_line_trivia(call).or_else(|| tokens::whitespace(arena, " "));
    let mut parts = ArenaVec::new_in(arena);
    parts.push(super::nodeutil::name_part(arena, "true", trivia));
    let constant = php_parser::ast::ExprConstFetch {
        r#const: Some(
            Name {
                parts: Some(parts),
                ..Default::default()
            }
            .node(arena),
        ),
        ..Default::default()
    }
    .node(arena);
    call.args.get_or_insert_with(|| ArenaVec::new_in(arena)).push(
        Argument {
            expr: Some(constant),
            ..Default::default()
        }
        .node(arena),
    );
    call.separator_tkns
        .get_or_insert_with(|| ArenaVec::new_in(arena))
        .push(tokens::char_token(arena, b','));
}
