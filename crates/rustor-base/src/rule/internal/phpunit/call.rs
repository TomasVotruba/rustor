use php_parser::ast::{Arena, Argument, ExprMethodCall, ExprStaticCall, ExprVariable, IntoNode, Node, Vec};
use php_parser::token::{Token, TokenId};

use crate::rule::internal::callarg;
use crate::rule::internal::nodeutil::{fully_qualified_name, identifier, identifier_name};
use crate::rule::internal::nodewalk::{clone, leading_token, set_leading_trivia};
use crate::rule::internal::tokens::{self, Trivia};

use super::ASSERT_CLASS;

/// Uniform access to the name and arguments of a method call or a static call.
pub struct CallParts<'t, 'a> {
    pub method: &'t mut Option<Node<'a>>,
    pub args: &'t mut Option<Vec<'a, Node<'a>>>,
    pub separator_tkns: &'t mut Option<Vec<'a, &'a Token<'a>>>,
    pub close_parenthesis_tkn: &'t mut Option<&'a Token<'a>>,
}

/// The parts of a method call or static call.
pub fn call_of<'t, 'a>(node: &'t mut Node<'a>) -> Option<CallParts<'t, 'a>> {
    match node {
        Node::ExprMethodCall(call) => Some(CallParts {
            method: &mut call.method,
            args: &mut call.args,
            separator_tkns: &mut call.separator_tkns,
            close_parenthesis_tkn: &mut call.close_parenthesis_tkn,
        }),
        Node::ExprStaticCall(call) => Some(CallParts {
            method: &mut call.call,
            args: &mut call.args,
            separator_tkns: &mut call.separator_tkns,
            close_parenthesis_tkn: &mut call.close_parenthesis_tkn,
        }),
        _ => None,
    }
}

impl<'a> CallParts<'_, 'a> {
    /// Replaces the call's arguments, laid out by [`reprint_arguments`].
    pub fn set_arguments_on_one_line(&mut self, arena: &'a Arena, arguments: std::vec::Vec<Node<'a>>) {
        let mut arguments = Vec::from_iter_in(arguments, arena);
        *self.separator_tkns = Some(reprint_arguments(arena, &mut arguments, self.close_parenthesis_tkn));
        *self.args = Some(arguments);
    }
}

/// The method name node and arguments of a method call or static call.
pub(super) fn read_call<'t, 'a>(node: &'t Node<'a>) -> Option<(Option<&'t Node<'a>>, &'t [Node<'a>])> {
    match node {
        Node::ExprMethodCall(call) => Some((call.method.as_ref(), call.args.as_deref().unwrap_or_default())),
        Node::ExprStaticCall(call) => Some((call.call.as_ref(), call.args.as_deref().unwrap_or_default())),
        _ => None,
    }
}

/// The literal method name of a method, nullsafe method or static call, and
/// none for a computed name or another node.
pub fn call_name<'a>(call: &Node<'a>) -> Option<&'a str> {
    match call {
        Node::ExprMethodCall(typed) => identifier_name(typed.method.as_ref()),
        Node::ExprNullsafeMethodCall(typed) => identifier_name(typed.method.as_ref()),
        Node::ExprStaticCall(typed) => identifier_name(typed.call.as_ref()),
        _ => None,
    }
}

/// Sets the literal method name of a method, nullsafe method or static call.
pub fn rename_call<'a>(arena: &'a Arena, call: &mut Node<'a>, name: &str) {
    let method = match call {
        Node::ExprMethodCall(typed) => &mut typed.method,
        Node::ExprNullsafeMethodCall(typed) => &mut typed.method,
        Node::ExprStaticCall(typed) => &mut typed.call,
        _ => return,
    };
    let Some(Node::Identifier(identifier)) = method else {
        return;
    };
    let value: &'a str = arena.alloc_str(name);
    identifier.value = Some(value.as_bytes());
    if let Some(token) = identifier.identifier_tkn {
        identifier.identifier_tkn = Some(tokens::with_value(arena, token, name));
    }
}

/// The arguments of a method or static call whose name is one of names
/// (case-insensitive), or none for any other node and for a first-class
/// callable `name(...)`.
pub fn call_arguments<'t, 'a>(node: &'t Node<'a>, names: &[&str]) -> Option<&'t [Node<'a>]> {
    let (method, arguments) = read_call(node)?;
    if callarg::is_first_class_callable(arguments) {
        return None;
    }
    let name = identifier_name(method)?;
    names
        .iter()
        .any(|candidate| name.eq_ignore_ascii_case(candidate))
        .then_some(arguments)
}

/// The positional arguments of a method or static call, see
/// [`callarg::positional_arguments`], and none for any other node.
pub fn call_positional_arguments<'t, 'a>(node: &'t Node<'a>) -> Option<std::vec::Vec<&'t Argument<'a>>> {
    let (_, arguments) = read_call(node)?;
    callarg::positional_arguments(arguments)
}

/// Renames a method or static call and swaps its arguments, keeping the
/// name's trivia and the call's parentheses.
pub fn rewrite_call<'a>(
    arena: &'a Arena,
    node: &mut Node<'a>,
    name: &str,
    arguments: std::vec::Vec<Node<'a>>,
    separators: std::vec::Vec<&'a Token<'a>>,
) {
    let Some(parts) = call_of(node) else {
        return;
    };
    *parts.args = Some(Vec::from_iter_in(arguments, arena));
    *parts.separator_tkns = Some(Vec::from_iter_in(separators, arena));
    rename_call(arena, node, name);
}

/// Renames a method or static call and swaps its arguments the way Rector's
/// format-preserving printer lays them out: a single argument replacing a
/// single one takes over its place, trivia and trailing comma; any other count
/// reprints the arguments on one line; the call keeps its place in the chain.
pub fn rewrite_call_in_place<'a>(
    arena: &'a Arena,
    node: &mut Node<'a>,
    name: &str,
    mut arguments: std::vec::Vec<Node<'a>>,
) {
    if call_of(node).is_none() {
        return;
    }
    rename_call(arena, node, name);
    let Some(mut parts) = call_of(node) else {
        return;
    };
    if let (Some(old), 1) = (parts.args.as_mut().filter(|old| old.len() == 1), arguments.len()) {
        let mut replacing = arguments.remove(0);
        if let Some(replaced) = leading_token(&old[0])
            && leading_token(&replacing).is_some()
        {
            set_leading_trivia(arena, &mut replacing, replaced.free_floating);
        }
        old[0] = replacing;
        return;
    }
    parts.set_arguments_on_one_line(arena, arguments);
    if let Some(method) = parts.method.as_mut()
        && let Some(leading) = leading_token(method)
    {
        set_leading_trivia(arena, method, without_whitespace(arena, leading.free_floating));
    }
    let open = match node {
        Node::ExprMethodCall(call) => &mut call.open_parenthesis_tkn,
        Node::ExprStaticCall(call) => &mut call.open_parenthesis_tkn,
        _ => return,
    };
    strip_whitespace(arena, open);
}

/// Joins a method call to the one before it in the chain, `->method('a')->with(1)`, as Rector's printer does
/// when it reprints the whole call. A comment ahead of the arrow keeps the call on its line.
pub fn join_call_to_chain<'a>(arena: &'a Arena, node: &mut Node<'a>) {
    if let Node::ExprMethodCall(call) = node
        && let Some(arrow) = call.object_operator_tkn
        && without_whitespace(arena, arrow.free_floating).is_none()
    {
        call.object_operator_tkn = Some(tokens::with_trivia(arena, arrow, None));
    }
}

/// Lays out rebuilt call arguments the way Rector prints them: `(first,
/// second)` on one line with no trailing comma. It returns the separators to
/// store on the call; comments in the arguments are kept.
pub fn reprint_arguments<'a>(
    arena: &'a Arena,
    arguments: &mut [Node<'a>],
    close_parenthesis: &mut Option<&'a Token<'a>>,
) -> Vec<'a, &'a Token<'a>> {
    let mut separators = Vec::with_capacity_in(arguments.len(), arena);
    for (index, argument) in arguments.iter_mut().enumerate() {
        if let Some(leading) = leading_token(argument) {
            let kept = leading
                .free_floating
                .unwrap_or_default()
                .iter()
                .filter(|trivia| trivia.id != TokenId::T_WHITESPACE);
            let trivia: std::vec::Vec<Token<'a>> = if index > 0 {
                tokens::whitespace(arena, " ")
                    .unwrap_or_default()
                    .iter()
                    .chain(kept)
                    .copied()
                    .collect()
            } else {
                kept.copied().collect()
            };
            set_leading_trivia(arena, argument, trivia_of(arena, &trivia));
        }
        if index > 0 {
            separators.push(tokens::char_token(arena, b','));
        }
    }
    strip_whitespace(arena, close_parenthesis);
    separators
}

/// Wraps each expression in an argument, laid out by [`reprint_arguments`].
pub fn wrap_arguments<'a>(
    arena: &'a Arena,
    exprs: std::vec::Vec<Node<'a>>,
    close_parenthesis: &mut Option<&'a Token<'a>>,
) -> (Vec<'a, Node<'a>>, Vec<'a, &'a Token<'a>>) {
    let mut arguments = Vec::from_iter_in(exprs.into_iter().map(|expr| wrap(arena, expr)), arena);
    let separators = reprint_arguments(arena, &mut arguments, close_parenthesis);
    (arguments, separators)
}

/// Builds `$this->name(arguments)`, separated by `, `, with whatever trivia
/// led each expression dropped.
pub fn new_this_call<'a>(arena: &'a Arena, name: &str, arguments: std::vec::Vec<Node<'a>>) -> Node<'a> {
    let (args, separators) = fresh_arguments(arena, arguments);
    ExprMethodCall {
        var: Some(
            ExprVariable {
                name: Some(identifier(arena, TokenId::T_VARIABLE, "$this")),
                ..Default::default()
            }
            .node(arena),
        ),
        object_operator_tkn: Some(tokens::token(arena, TokenId::T_OBJECT_OPERATOR, "->")),
        method: Some(identifier(arena, TokenId::T_STRING, name)),
        open_parenthesis_tkn: Some(tokens::char_token(arena, b'(')),
        args: Some(args),
        separator_tkns: Some(separators),
        close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
        ..Default::default()
    }
    .node(arena)
}

/// Builds `name(arguments)` on the class of a static call, e.g. `self::`, and on `$this` for any other call, the
/// arguments laid out as in [`new_this_call`].
pub fn new_call_like<'a>(
    arena: &'a Arena,
    call: &Node<'a>,
    name: &str,
    arguments: std::vec::Vec<Node<'a>>,
) -> Node<'a> {
    let mut new_call = new_this_call(arena, name, arguments);
    let (Node::ExprStaticCall(like), Node::ExprMethodCall(built)) = (call, &mut new_call) else {
        return new_call;
    };
    let Some(mut class) = like.class.as_ref().map(|class| clone(arena, class)) else {
        return new_call;
    };
    set_leading_trivia(arena, &mut class, None);
    ExprStaticCall {
        class: Some(class),
        double_colon_tkn: Some(tokens::token(arena, TokenId::T_PAAMAYIM_NEKUDOTAYIM, "::")),
        call: built.method.take(),
        open_parenthesis_tkn: built.open_parenthesis_tkn,
        args: built.args.take(),
        separator_tkns: built.separator_tkns.take(),
        close_parenthesis_tkn: built.close_parenthesis_tkn,
        ..Default::default()
    }
    .node(arena)
}

/// Builds `\PHPUnit\Framework\Assert::name(arguments)`, the arguments laid
/// out as in [`new_this_call`].
pub fn new_static_assert_call<'a>(arena: &'a Arena, name: &str, arguments: std::vec::Vec<Node<'a>>) -> Node<'a> {
    let (args, separators) = fresh_arguments(arena, arguments);
    ExprStaticCall {
        class: Some(fully_qualified_name(arena, ASSERT_CLASS, None)),
        double_colon_tkn: Some(tokens::token(arena, TokenId::T_PAAMAYIM_NEKUDOTAYIM, "::")),
        call: Some(identifier(arena, TokenId::T_STRING, name)),
        open_parenthesis_tkn: Some(tokens::char_token(arena, b'(')),
        args: Some(args),
        separator_tkns: Some(separators),
        close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
        ..Default::default()
    }
    .node(arena)
}

/// Wraps each expression in an argument, separated by `, `, with whatever
/// trivia led each expression dropped.
fn fresh_arguments<'a>(
    arena: &'a Arena,
    exprs: std::vec::Vec<Node<'a>>,
) -> (Vec<'a, Node<'a>>, Vec<'a, &'a Token<'a>>) {
    let mut arguments = Vec::with_capacity_in(exprs.len(), arena);
    let mut separators = Vec::new_in(arena);
    for (index, mut expr) in exprs.into_iter().enumerate() {
        if index > 0 {
            separators.push(tokens::char_token(arena, b','));
            set_leading_trivia(arena, &mut expr, tokens::whitespace(arena, " "));
        } else {
            set_leading_trivia(arena, &mut expr, None);
        }
        arguments.push(wrap(arena, expr));
    }
    (arguments, separators)
}

fn wrap<'a>(arena: &'a Arena, expr: Node<'a>) -> Node<'a> {
    Argument {
        expr: Some(expr),
        ..Default::default()
    }
    .node(arena)
}

fn trivia_of<'a>(arena: &'a Arena, trivia: &[Token<'a>]) -> Trivia<'a> {
    (!trivia.is_empty()).then(|| &*arena.alloc_slice_copy(trivia))
}

fn without_whitespace<'a>(arena: &'a Arena, trivia: Trivia<'a>) -> Trivia<'a> {
    let kept: std::vec::Vec<Token<'a>> = trivia
        .unwrap_or_default()
        .iter()
        .filter(|each| each.id != TokenId::T_WHITESPACE)
        .copied()
        .collect();
    trivia_of(arena, &kept)
}

fn strip_whitespace<'a>(arena: &'a Arena, slot: &mut Option<&'a Token<'a>>) {
    if let Some(token) = *slot {
        *slot = Some(tokens::with_trivia(
            arena,
            token,
            without_whitespace(arena, token.free_floating),
        ));
    }
}

#[cfg(test)]
mod tests {
    use php_parser::ast::Node;

    use super::{call_arguments, new_static_assert_call, new_this_call, rewrite_call_in_place};
    use crate::rule::internal::nodewalk::clone;
    use crate::rule::internal::phpunit::is_test_case_call;
    use crate::testing::{print, with_expression, with_root};

    #[test]
    fn reads_call_arguments_and_test_case_calls() {
        let cases = [
            ("$this->assertSame(1, 2)", true, true, 2),
            ("self::ASSERTSAME(1, 2)", true, true, 2),
            ("static::assertSame(1, 2)", true, true, 2),
            (r"\PHPUnit\Framework\Assert::assertSame(1)", true, true, 1),
            ("$other->assertSame(1, 2)", true, false, 2),
            ("Foo::assertSame(1, 2)", true, false, 2),
            ("$this->assertSame(...)", false, true, 0),
            ("$this->assertEquals(1, 2)", false, true, 0),
        ];
        for (source, named, assert_call, count) in cases {
            with_expression(source, |call| {
                let arguments = call_arguments(call, &["assertSame"]);
                assert_eq!(arguments.is_some(), named, "{source}");
                assert_eq!(arguments.map_or(0, <[Node<'_>]>::len), count, "{source}");
                assert_eq!(is_test_case_call(call, true), assert_call, "{source}");
            });
        }
    }

    #[test]
    fn rewrites_calls_in_place() {
        let cases = [
            ("$this->assertSame(\n    1,\n    $a\n);", "$this->assertTrue($a);"),
            ("$this->assertSame(\n    $a\n);", "$this->assertTrue(\n    $a\n);"),
        ];
        for (source, expected) in cases {
            let printed = with_root(&format!("<?php {source}"), |arena, root| {
                let Node::Root(file) = root else { panic!("root") };
                let Some(Node::StmtExpression(statement)) = file.stmts.as_deref_mut().and_then(|s| s.first_mut())
                else {
                    panic!("statement");
                };
                let call = statement.expr.as_mut().expect("call");
                let Node::ExprMethodCall(typed) = &*call else {
                    panic!("method call")
                };
                let last = clone(
                    arena,
                    typed.args.as_deref().and_then(<[Node<'_>]>::last).expect("argument"),
                );
                rewrite_call_in_place(arena, call, "assertTrue", vec![last]);
                print(root)
            });
            assert_eq!(printed, format!("<?php {expected}"));
        }
    }

    #[test]
    fn builds_new_calls() {
        let printed = with_root("<?php\n$a;\n$b;", |arena, root| {
            let Node::Root(file) = root else { panic!("root") };
            let statements = file.stmts.as_deref().unwrap_or_default();
            let expressions: Vec<Node<'_>> = statements
                .iter()
                .filter_map(|statement| match statement {
                    Node::StmtExpression(statement) => statement.expr.as_ref().map(|expr| clone(arena, expr)),
                    _ => None,
                })
                .collect();
            let this_call = new_this_call(
                arena,
                "assertSame",
                expressions.iter().map(|e| clone(arena, e)).collect(),
            );
            let static_call = new_static_assert_call(arena, "assertSame", expressions);
            format!("{} {}", print(&this_call), print(&static_call))
        });
        assert_eq!(
            printed,
            r"<?php $this->assertSame($a, $b) <?php \PHPUnit\Framework\Assert::assertSame($a, $b)"
        );
    }
}
