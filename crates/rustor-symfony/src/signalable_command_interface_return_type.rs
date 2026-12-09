//! Gives handleSignal() of a SignalableCommandInterface the `int|false` return type Symfony 6.3 declares.

use php_parser::ast::{Arena, Node, StmtClassMethod};
use php_parser::token::{Token, TokenId};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classmember::{methods_mut, parse_members};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{
    indentation, inspect, inspect_mut, leading_token, set_leading_trivia, token_text,
};
use rustor_base::rule::internal::symfony::implements_directly;
use rustor_base::rule::internal::tokens;

const SIGNALABLE_COMMAND_INTERFACE: &str = "Symfony\\Component\\Console\\Command\\SignalableCommandInterface";

/// Types `handleSignal()` as `int|false` and ends it with `return false;` in a class implementing
/// SignalableCommandInterface. Only a method without a return type or typed `void` and without a return statement
/// changes, so the appended return is the only one.
pub struct SignalableCommandInterfaceReturnType;

impl Rule for SignalableCommandInterfaceReturnType {
    fn name(&self) -> &'static str {
        "signalable-command-interface-return-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            if !implements_directly(class, SIGNALABLE_COMMAND_INTERFACE) {
                return true;
            }
            for method in methods_mut(class) {
                if matches!(&method.name, Some(Node::Identifier(_)))
                    && identifier_name(method.name.as_ref())
                        .is_some_and(|name| name.eq_ignore_ascii_case("handleSignal"))
                {
                    changed |= add_return_type(arena, method);
                }
            }
            true
        });
        changed
    }
}

fn add_return_type<'a>(arena: &'a Arena, method: &mut StmtClassMethod<'a>) -> bool {
    if !is_void_or_untyped(method.return_type.as_ref()) {
        return false;
    }
    let method_indent = method_indentation(method);
    let Some(Node::StmtStmtList(body)) = method.stmt.as_mut() else {
        return false;
    };
    if has_return(body.stmts.as_deref().unwrap_or_default()) {
        return false;
    }
    let Some(mut members) = parse_members(arena, "function holder(): int|false { return false; }") else {
        return false;
    };
    if members.len() != 1 {
        return false;
    }
    let Some(Node::StmtClassMethod(holder)) = members.pop() else {
        return false;
    };
    let Some(Node::StmtStmtList(holder_body)) = holder.stmt.as_mut() else {
        return false;
    };
    let Some(mut return_statement) = holder_body.stmts.as_mut().and_then(|statements| statements.pop()) else {
        return false;
    };

    if method.return_type.is_none() {
        method.colon_tkn = Some(tokens::char_token(arena, b':'));
    }
    method.return_type = holder.return_type.take();

    let mut body_indent = format!("{method_indent}    ");
    if let Some(first) = body.stmts.as_deref().unwrap_or_default().first() {
        let indent = indentation(first);
        if !indent.is_empty() {
            body_indent = indent;
        }
    }
    let closing = body
        .close_curly_bracket_tkn
        .and_then(|token| token.free_floating)
        .unwrap_or_default();
    let mut leading: std::vec::Vec<Token<'a>> = std::vec::Vec::new();
    if let Some((_, kept)) = closing.split_last() {
        leading.extend_from_slice(kept);
    }
    let ends_with_line_break = leading.last().is_some_and(|last| last.bytes().ends_with(b"\n"));
    let line_break = if ends_with_line_break { "" } else { "\n" };
    let text: &'a str = arena.alloc_str(&format!("{line_break}{body_indent}"));
    leading.push(Token {
        id: TokenId::T_WHITESPACE,
        value: Some(text.as_bytes()),
        position: None,
        free_floating: None,
    });
    set_leading_trivia(arena, &mut return_statement, Some(arena.alloc_slice_copy(&leading)));
    if let Some(close) = body.close_curly_bracket_tkn {
        body.close_curly_bracket_tkn = Some(tokens::with_trivia(
            arena,
            close,
            tokens::whitespace(arena, &format!("\n{method_indent}")),
        ));
    }
    if let Some(statements) = body.stmts.as_mut() {
        statements.push(return_statement);
    } else {
        let mut statements = php_parser::ast::Vec::new_in(arena);
        statements.push(return_statement);
        body.stmts = Some(statements);
    }
    true
}

/// The indentation of the method's first line.
fn method_indentation(method: &StmtClassMethod<'_>) -> String {
    let mut bytes = std::vec::Vec::new();
    let leading = first_method_token(method);
    for trivia in leading.and_then(|token| token.free_floating).unwrap_or_default() {
        bytes.extend_from_slice(trivia.bytes());
    }
    let Some(newline) = bytes.iter().rposition(|&byte| byte == b'\n') else {
        return String::new();
    };
    let indent = &bytes[newline + 1..];
    if !indent.iter().all(|&byte| byte == b' ' || byte == b'\t') {
        return String::new();
    }
    String::from_utf8_lossy(indent).into_owned()
}

/// The first token of the method, ahead of its attributes and modifiers.
fn first_method_token<'a>(method: &StmtClassMethod<'a>) -> Option<&'a Token<'a>> {
    if let Some(group) = method.attr_groups.as_deref().unwrap_or_default().first() {
        return leading_token(group);
    }
    if let Some(modifier) = method.modifiers.as_deref().unwrap_or_default().first() {
        return leading_token(modifier);
    }
    method.function_tkn
}

fn is_void_or_untyped(return_type: Option<&Node<'_>>) -> bool {
    let Some(return_type) = return_type else {
        return true;
    };
    let Node::Name(name) = return_type else {
        return false;
    };
    match name.parts.as_deref().unwrap_or_default() {
        [part] => token_text(part).eq_ignore_ascii_case("void"),
        _ => false,
    }
}

/// Whether the method body itself holds a return statement, outside nested closures and functions.
fn has_return(statements: &[Node<'_>]) -> bool {
    let mut found = false;
    for statement in statements {
        inspect(statement, &mut |node| {
            match node {
                Node::StmtReturn(_) => found = true,
                Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => {
                    return false;
                }
                _ => {}
            }
            !found
        });
    }
    found
}

#[cfg(test)]
mod tests {
    use super::SignalableCommandInterfaceReturnType;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&SignalableCommandInterfaceReturnType, source, expected);
    }

    #[test]
    fn types_a_void_handle_signal_and_returns_false_after_its_comment() {
        check(
            r#"<?php
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Command\SignalableCommandInterface;
class PaymentCommand extends Command implements SignalableCommandInterface
{
    public function handleSignal(int $signal): void
    {
        // do something
    }
}"#,
            r#"<?php
use Symfony\Component\Console\Command\Command;
use Symfony\Component\Console\Command\SignalableCommandInterface;
class PaymentCommand extends Command implements SignalableCommandInterface
{
    public function handleSignal(int $signal): int|false
    {
        // do something
        return false;
    }
}"#,
        );
    }

    #[test]
    fn types_an_untyped_handle_signal_after_its_statements() {
        check(
            r#"<?php
use Symfony\Component\Console\Command\SignalableCommandInterface;
class PaymentCommand implements SignalableCommandInterface
{
    public function handleSignal(int $signal)
    {
        $this->stop();
    }
}"#,
            r#"<?php
use Symfony\Component\Console\Command\SignalableCommandInterface;
class PaymentCommand implements SignalableCommandInterface
{
    public function handleSignal(int $signal): int|false
    {
        $this->stop();
        return false;
    }
}"#,
        );
    }

    #[test]
    fn leaves_an_already_typed_handle_signal_untouched() {
        check(
            r#"<?php
use Symfony\Component\Console\Command\SignalableCommandInterface;
class SkipPaymentCommand implements SignalableCommandInterface
{
    public function handleSignal(int $signal): int|false
    {
        return SIGTERM;
    }
}"#,
            r#"<?php
use Symfony\Component\Console\Command\SignalableCommandInterface;
class SkipPaymentCommand implements SignalableCommandInterface
{
    public function handleSignal(int $signal): int|false
    {
        return SIGTERM;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_class_without_the_interface_untouched() {
        check(
            r#"<?php
class SomeClass
{
    public function handleSignal(int $signal): void
    {
    }
}"#,
            r#"<?php
class SomeClass
{
    public function handleSignal(int $signal): void
    {
    }
}"#,
        );
    }
}
