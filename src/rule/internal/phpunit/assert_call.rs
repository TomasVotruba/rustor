use php_parser::ast::{Arena, Argument, ExprClassConstFetch, IntoNode, Node, Vec};
use php_parser::token::{Token, TokenId};

use crate::rule::internal::nodeutil::{fully_qualified_name, identifier};
use crate::rule::internal::nodewalk::{leading_token, set_leading_trivia};
use crate::rule::internal::tokens::{self, Trivia, whitespace_only};

use super::call::{call_name, call_of, call_positional_arguments, rename_call};
use super::test_case_call::{inspect_scoped, is_test_case_call};

/// A call to a PHPUnit assertion method: `$this->name()`, `self::name()`,
/// `static::name()` or `parent::name()` inside a test case, or
/// `Assert::name()` / `TestCase::name()` anywhere.
pub struct AssertCall<'t, 'a> {
    arena: &'a Arena,
    /// The method call or static call.
    pub node: &'t mut Node<'a>,
}

/// Calls visit for every assertion call under root, parents before the calls
/// in their arguments.
pub fn inspect_assert_calls<'a>(
    arena: &'a Arena,
    root: &mut Node<'a>,
    visit: &mut dyn FnMut(&mut AssertCall<'_, 'a>),
) {
    inspect_scoped(root, false, &mut |node, in_test_case| {
        if is_test_case_call(node, in_test_case) && call_name(node).is_some() {
            visit(&mut AssertCall { arena, node });
        }
        true
    });
}

/// Whether an expression can take another place in an argument list: only
/// whitespace leads it, no comment that would move along or get lost.
pub fn movable(expression: &Node<'_>) -> bool {
    leading_token(expression).is_some_and(|leading| whitespace_only(leading.free_floating))
}

impl<'a> AssertCall<'_, 'a> {
    /// The called method name as written.
    pub fn name(&self) -> &'a str {
        call_name(self.node).unwrap_or_default()
    }

    /// Whether the method is one of names, ignoring case as PHP does.
    pub fn is_name(&self, names: &[&str]) -> bool {
        let own = self.name();
        names.iter().any(|name| own.eq_ignore_ascii_case(name))
    }

    /// Changes the called method name.
    pub fn rename(&mut self, name: &str) {
        rename_call(self.arena, self.node, name);
    }

    /// The argument expressions, or none unless they are all positional.
    pub fn arguments(&self) -> Option<std::vec::Vec<&Node<'a>>> {
        let arguments = call_positional_arguments(self.node)?;
        arguments
            .into_iter()
            .map(|argument| argument.expr.as_ref())
            .collect()
    }

    /// Replaces the arguments with the expressions build makes of the current
    /// ones. Each argument position keeps the whitespace it had, so a call
    /// spread over lines stays so; positions past the old ones take the last
    /// one's whitespace. False, with nothing changed, when an old argument
    /// carries a comment before it; an expression build takes out of an old
    /// argument must be [`movable`], which the caller checks beforehand.
    pub fn set_arguments_with(
        &mut self,
        build: impl FnOnce(std::vec::Vec<Node<'a>>) -> std::vec::Vec<Node<'a>>,
    ) -> bool {
        let arena = self.arena;
        let Some(parts) = call_of(self.node) else {
            return false;
        };
        if !parts.args.iter().flatten().all(movable) {
            return false;
        }

        let old_arguments = parts.args.take().unwrap_or_else(|| Vec::new_in(arena));
        let old_separators = parts
            .separator_tkns
            .take()
            .unwrap_or_else(|| Vec::new_in(arena));
        let slots: std::vec::Vec<Trivia<'a>> = old_arguments
            .iter()
            .map(|argument| leading_token(argument).and_then(|leading| leading.free_floating))
            .collect();
        let trailing_comma =
            !old_separators.is_empty() && old_separators.len() == old_arguments.len();

        let mut old_expressions = std::vec::Vec::with_capacity(old_arguments.len());
        for argument in old_arguments {
            if let Node::Argument(argument) = argument
                && let Some(expression) = argument.expr.take()
            {
                old_expressions.push(expression);
            }
        }
        let expressions = build(old_expressions);

        let count = expressions.len();
        let mut arguments = Vec::with_capacity_in(count, arena);
        let mut separators = Vec::new_in(arena);
        for (index, mut expression) in expressions.into_iter().enumerate() {
            set_leading_trivia(arena, &mut expression, slot_whitespace(arena, &slots, index));
            if index > 0 {
                separators.push(separator(arena, &old_separators, index - 1));
            }
            arguments.push(
                Argument {
                    expr: Some(expression),
                    ..Default::default()
                }
                .node(arena),
            );
        }
        if trailing_comma && count > 0 {
            separators.push(separator(arena, &old_separators, count - 1));
        }
        *parts.args = Some(arguments);
        *parts.separator_tkns = Some(separators);
        true
    }
}

/// The whitespace for argument position index.
fn slot_whitespace<'a>(arena: &'a Arena, slots: &[Trivia<'a>], index: usize) -> Trivia<'a> {
    if index < slots.len() {
        return slots[index];
    }
    if index > 0 && slots.len() > 1 {
        return slots[slots.len() - 1];
    }
    if index > 0 {
        return tokens::whitespace(arena, " ");
    }
    None
}

/// Reuses the old comma at index, or makes a new one.
fn separator<'a>(arena: &'a Arena, old_separators: &[&'a Token<'a>], index: usize) -> &'a Token<'a> {
    match old_separators.get(index) {
        Some(old) if whitespace_only(old.free_floating) => old,
        _ => tokens::char_token(arena, b','),
    }
}

/// Builds `\Name::class` for a fully qualified class name.
pub fn class_constant<'a>(arena: &'a Arena, class_name: &str) -> Node<'a> {
    ExprClassConstFetch {
        class: Some(fully_qualified_name(arena, class_name, None)),
        double_colon_tkn: Some(tokens::token(arena, TokenId::T_PAAMAYIM_NEKUDOTAYIM, "::")),
        r#const: Some(identifier(arena, TokenId::T_STRING, "class")),
        ..Default::default()
    }
    .node(arena)
}
