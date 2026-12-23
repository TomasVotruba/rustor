//! Replaces ArgumentValueResolverInterface, deprecated in Symfony 6.2, with ValueResolverInterface, moving the
//! supports() check into resolve().

use php_parser::ast::{Node, StmtClass, StmtClassMethod};
use php_parser::token::TokenId;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classmember::parse_members;
use rustor_base::rule::internal::downgrade::is_binary_operation;
use rustor_base::rule::internal::nodeutil::fully_qualified_name;
use rustor_base::rule::internal::nodewalk::{indentation, inspect_mut, leading_token, set_leading_trivia, token_text};
use rustor_base::rule::internal::symfony::{implements_directly, print_node};

const ARGUMENT_VALUE_RESOLVER_INTERFACE: &str =
    "Symfony\\Component\\HttpKernel\\Controller\\ArgumentValueResolverInterface";
const VALUE_RESOLVER_INTERFACE: &str = "Symfony\\Component\\HttpKernel\\Controller\\ValueResolverInterface";

/// Turns a resolver whose supports() is `return $a === $b;` into a ValueResolverInterface whose resolve() starts
/// with `if ($a !== $b) { return []; }`. Another binary operation is negated whole, as `!($a && $b)`.
///
/// Unlike Rector, only a sole return moves, and only when resolve() names its parameters like supports() does.
pub struct ArgumentValueResolverToValueResolver;

impl Rule for ArgumentValueResolverToValueResolver {
    fn name(&self) -> &'static str {
        "argument-value-resolver-to-value-resolver"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            if !implements_directly(class, ARGUMENT_VALUE_RESOLVER_INTERFACE) {
                return true;
            }
            let (Some(supports_index), Some(resolve_index)) =
                (find_method(class, "supports"), find_method(class, "resolve"))
            else {
                return true;
            };
            let statements = class.stmts.as_deref().unwrap_or_default();
            let (Node::StmtClassMethod(supports), resolve_node @ Node::StmtClassMethod(resolve)) =
                (&statements[supports_index], &statements[resolve_index])
            else {
                return true;
            };
            if parameter_names(supports) != parameter_names(resolve) {
                return true;
            }
            let Some(condition) = negated_condition(supports) else {
                return true;
            };
            let Some(Node::StmtStmtList(resolve_body)) = resolve.stmt.as_ref() else {
                return true;
            };
            let indent = match resolve_body
                .stmts
                .as_deref()
                .and_then(<[Node<'a>]>::first)
                .map(indentation)
            {
                Some(indent) if !indent.is_empty() => indent,
                _ => format!("{}    ", indentation(resolve_node)),
            };
            let code =
                format!("function holder()\n{{\n{indent}if ({condition}) {{\n{indent}    return [];\n{indent}}}\n}}");
            let Some(guard) = guard_statement(arena, &code) else {
                return true;
            };
            changed = true;

            for implemented in class.implements.iter_mut().flatten() {
                let resolved = resolved_name(implemented).unwrap_or_default();
                if resolved
                    .strip_prefix('\\')
                    .unwrap_or(resolved)
                    .eq_ignore_ascii_case(ARGUMENT_VALUE_RESOLVER_INTERFACE)
                {
                    let trivia = leading_token(implemented).and_then(|leading| leading.free_floating);
                    *implemented = fully_qualified_name(arena, VALUE_RESOLVER_INTERFACE, trivia);
                }
            }
            let Some(statements) = class.stmts.as_mut() else {
                return true;
            };
            if let Node::StmtClassMethod(resolve) = &mut statements[resolve_index]
                && let Some(Node::StmtStmtList(body)) = resolve.stmt.as_mut()
            {
                body.stmts
                    .get_or_insert_with(|| php_parser::ast::Vec::new_in(arena))
                    .insert(0, guard);
            }
            let removed = statements.remove(supports_index);
            if let Some(next) = statements.get_mut(supports_index) {
                let removed_trivia = leading_token(&removed).and_then(|leading| leading.free_floating);
                if let (Some(next_leading), Some(removed_leading)) = (leading_token(next), leading_token(&removed))
                    && only_whitespace(next_leading.free_floating)
                    && only_whitespace(removed_leading.free_floating)
                {
                    set_leading_trivia(arena, next, removed_trivia);
                }
            }
            true
        });
        changed
    }
}

/// Reads `return A === B;` as `A !== B` and the other way around, and another binary operation as `!(A op B)`.
fn negated_condition(supports: &StmtClassMethod<'_>) -> Option<String> {
    let Some(Node::StmtStmtList(body)) = supports.stmt.as_ref() else {
        return None;
    };
    let [Node::StmtReturn(return_statement)] = body.stmts.as_deref().unwrap_or_default() else {
        return None;
    };
    match return_statement.expr.as_ref()? {
        Node::ExprBinaryIdentical(comparison) => Some(format!(
            "{} !== {}",
            printed(comparison.left.as_ref()?),
            printed(comparison.right.as_ref()?)
        )),
        Node::ExprBinaryNotIdentical(comparison) => Some(format!(
            "{} === {}",
            printed(comparison.left.as_ref()?),
            printed(comparison.right.as_ref()?)
        )),
        expression if is_binary_operation(expression) => Some(format!("!({})", printed(expression))),
        _ => None,
    }
}

fn guard_statement<'a>(arena: &'a php_parser::ast::Arena, code: &str) -> Option<Node<'a>> {
    let mut members = parse_members(arena, code)?;
    if members.len() != 1 {
        return None;
    }
    let Some(Node::StmtClassMethod(method)) = members.pop() else {
        return None;
    };
    let Some(Node::StmtStmtList(body)) = method.stmt.as_mut() else {
        return None;
    };
    let mut statements = body.stmts.take()?;
    if statements.len() != 1 {
        return None;
    }
    statements.pop()
}

fn parameter_names(method: &StmtClassMethod<'_>) -> String {
    method
        .params
        .iter()
        .flatten()
        .filter_map(|parameter| match parameter {
            Node::Parameter(parameter) => Some(parameter.var.as_ref().map(token_text).unwrap_or_default()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join(",")
}

fn only_whitespace(trivia: Option<&[php_parser::token::Token<'_>]>) -> bool {
    trivia
        .unwrap_or_default()
        .iter()
        .all(|item| item.id == TokenId::T_WHITESPACE)
}

fn find_method(class: &StmtClass<'_>, name: &str) -> Option<usize> {
    class.stmts.iter().flatten().position(|statement| {
        matches!(statement, Node::StmtClassMethod(method)
            if method.name.as_ref().is_some_and(|method_name| token_text(method_name).eq_ignore_ascii_case(name)))
    })
}

fn printed(node: &Node<'_>) -> String {
    print_node(node).trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::ArgumentValueResolverToValueResolver;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&ArgumentValueResolverToValueResolver, source, expected);
    }

    #[test]
    fn moves_an_identical_check_into_resolve() {
        check(
            "<?php
use Symfony\\Component\\HttpKernel\\Controller\\ArgumentValueResolverInterface;

final class Replace implements ArgumentValueResolverInterface
{
    public function supports(Request $request, ArgumentMetadata $argument): bool
    {
        return $request->get('id') === 'foo';
    }

    public function resolve(Request $request, ArgumentMetadata $argument): iterable
    {
        return ['bar'];
    }
}",
            "<?php
use Symfony\\Component\\HttpKernel\\Controller\\ArgumentValueResolverInterface;

final class Replace implements \\Symfony\\Component\\HttpKernel\\Controller\\ValueResolverInterface
{
    public function resolve(Request $request, ArgumentMetadata $argument): iterable
    {
        if ($request->get('id') !== 'foo') {
            return [];
        }
        return ['bar'];
    }
}",
        );
    }

    #[test]
    fn negates_a_not_identical_check() {
        check(
            "<?php
use Symfony\\Component\\HttpKernel\\Controller\\ArgumentValueResolverInterface;

final class ReplaceNoneIdentical implements ArgumentValueResolverInterface
{
    public function supports(Request $request, ArgumentMetadata $argument): bool
    {
        return $request->get('id') !== 'foo';
    }

    public function resolve(Request $request, ArgumentMetadata $argument): iterable
    {
        return ['bar'];
    }
}",
            "<?php
use Symfony\\Component\\HttpKernel\\Controller\\ArgumentValueResolverInterface;

final class ReplaceNoneIdentical implements \\Symfony\\Component\\HttpKernel\\Controller\\ValueResolverInterface
{
    public function resolve(Request $request, ArgumentMetadata $argument): iterable
    {
        if ($request->get('id') === 'foo') {
            return [];
        }
        return ['bar'];
    }
}",
        );
    }

    #[test]
    fn negates_a_compound_supports_check_whole() {
        check(
            "<?php
use Symfony\\Component\\HttpKernel\\Controller\\ArgumentValueResolverInterface;

final class NegateBooleanAnd implements ArgumentValueResolverInterface
{
    public function supports(Request $request, ArgumentMetadata $argument): bool
    {
        return $argument->isNullable() && $request->attributes->has('id');
    }

    public function resolve(Request $request, ArgumentMetadata $argument): iterable
    {
        return [$request->attributes->get('id')];
    }
}",
            "<?php
use Symfony\\Component\\HttpKernel\\Controller\\ArgumentValueResolverInterface;

final class NegateBooleanAnd implements \\Symfony\\Component\\HttpKernel\\Controller\\ValueResolverInterface
{
    public function resolve(Request $request, ArgumentMetadata $argument): iterable
    {
        if (!($argument->isNullable() && $request->attributes->has('id'))) {
            return [];
        }
        return [$request->attributes->get('id')];
    }
}",
        );
    }
}
