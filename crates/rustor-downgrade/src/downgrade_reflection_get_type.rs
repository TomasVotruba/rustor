//! Guards a `getType()` call on a ReflectionProperty, a method PHP 7.4 added, with a `method_exists()` check.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{
    Arena, ExprConstFetch, ExprTernary, ExprVariable, IntoNode, Name, NamePart, Node, ScalarString, Vec,
};
use php_parser::token::TokenId;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::node_id;
use rustor_base::rule::internal::funccall::{self, single_name_part};
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{clone, leading_token, replace_with_parent, set_leading_trivia};
use rustor_base::rule::internal::precedence;
use rustor_base::rule::internal::scope;
use rustor_base::rule::internal::sideeffect;
use rustor_base::rule::internal::tokens;

/// Wraps `getType()` calls on a ReflectionProperty in a `method_exists()` ternary.
#[derive(Default)]
pub struct DowngradeReflectionGetType {
    registry: Option<Arc<Registry>>,
}

impl DowngradeReflectionGetType {
    /// Resolves ReflectionProperty subclasses declared in other files.
    pub fn with_registry(registry: Arc<Registry>) -> Self {
        Self {
            registry: Some(registry),
        }
    }
}

impl Rule for DowngradeReflectionGetType {
    fn name(&self) -> &'static str {
        "downgrade-reflection-get-type"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["gettype"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut targets = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let resolver = context.object_types(tree, self.registry.as_deref());
            let mut guarded = HashSet::new();
            scope::walk(tree, &mut |node, scope| match node {
                Node::ExprInstanceOf(instance_of) => {
                    if instance_of.class.as_ref().and_then(resolved_name).is_some_and(|name| {
                        name.strip_prefix('\\')
                            .unwrap_or(name)
                            .eq_ignore_ascii_case("ReflectionNamedType")
                    }) && let Some(expr) = &instance_of.expr
                    {
                        guarded.insert(node_id(expr));
                    }
                }
                Node::ExprTernary(ternary) => {
                    if let Some(Node::ExprFunctionCall(call)) = &ternary.cond
                        && let Some(if_true) = &ternary.if_true
                        && single_name_part(call.function.as_ref())
                            .is_some_and(|part| text(part.value).eq_ignore_ascii_case("method_exists"))
                    {
                        guarded.insert(node_id(if_true));
                    }
                }
                Node::ExprMethodCall(call) => {
                    let Some(var) = call.var.as_ref() else {
                        return;
                    };
                    if guarded.contains(&node_id(node)) || !is_get_type(call) || !sideeffect::free(var) {
                        return;
                    }
                    if let Some(names) = resolver.object_types(var, scope)
                        && resolver.all_subtypes(&names, "ReflectionProperty")
                    {
                        targets.insert(node_id(node));
                    }
                }
                _ => {}
            });
        }
        if targets.is_empty() {
            return false;
        }

        let arena = context.arena;
        // whether each picked call needs brackets, by node id
        let picked = RefCell::new(HashMap::new());
        replace_with_parent(
            root,
            &mut |child, parent| {
                if !targets.remove(&node_id(child)) {
                    return false;
                }
                picked.borrow_mut().insert(node_id(child), needs_brackets(parent));
                true
            },
            &mut |node| {
                let bracketed = picked.borrow_mut().remove(&node_id(node))?;
                let ternary = guard(arena, node)?;
                if bracketed {
                    return Some(precedence::wrap(arena, ternary));
                }
                Some(ternary)
            },
        );
        true
    }
}

fn is_get_type(call: &php_parser::ast::ExprMethodCall<'_>) -> bool {
    identifier_name(call.method.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("getType"))
        && !is_first_class_callable(call.args.as_deref().unwrap_or_default())
}

fn is_first_class_callable(arguments: &[Node<'_>]) -> bool {
    arguments.iter().any(|argument| {
        matches!(argument, Node::Argument(argument) if argument.variadic_tkn.is_some() && argument.expr.is_none())
    })
}

/// Builds `method_exists($var, 'getType') ? $var->getType() : null`, moving the call out of its slot.
fn guard<'a>(arena: &'a Arena, slot: &mut Node<'a>) -> Option<Node<'a>> {
    let Node::ExprMethodCall(call) = &*slot else {
        return None;
    };
    let mut receiver = clone(arena, call.var.as_ref()?);
    let leading_trivia = leading_token(slot).and_then(|leading| leading.free_floating);
    if leading_token(slot).is_some() {
        set_leading_trivia(arena, slot, tokens::whitespace(arena, " "));
    }
    if leading_token(&receiver).is_some() {
        set_leading_trivia(arena, &mut receiver, None);
    }
    let method_name = tokens::token(arena, TokenId::T_CONSTANT_ENCAPSED_STRING, "'getType'");
    let method_name = ScalarString {
        string_tkn: Some(method_name),
        value: method_name.value,
        ..Default::default()
    }
    .node(arena);
    let mut condition = funccall::new(arena, "method_exists", vec![receiver, method_name]);
    set_leading_trivia(arena, &mut condition, leading_trivia);

    let null = tokens::with_trivia(
        arena,
        tokens::token(arena, TokenId::T_STRING, "null"),
        tokens::whitespace(arena, " "),
    );
    let mut parts = Vec::new_in(arena);
    parts.push(
        NamePart {
            string_tkn: Some(null),
            value: null.value,
            ..Default::default()
        }
        .node(arena),
    );
    let if_false = ExprConstFetch {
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
    let call = std::mem::replace(slot, ExprVariable::default().node(arena));
    Some(
        ExprTernary {
            cond: Some(condition),
            question_tkn: Some(spaced(arena, b'?')),
            if_true: Some(call),
            colon_tkn: Some(spaced(arena, b':')),
            if_false: Some(if_false),
            ..Default::default()
        }
        .node(arena),
    )
}

fn spaced<'a>(arena: &'a Arena, character: u8) -> &'a php_parser::token::Token<'a> {
    tokens::with_trivia(
        arena,
        tokens::char_token(arena, character),
        tokens::whitespace(arena, " "),
    )
}

/// Whether a ternary put in place of the call must be parenthesized: anywhere but a slot delimited on both sides
/// or loosest by itself.
fn needs_brackets(parent: &Node<'_>) -> bool {
    !matches!(
        parent,
        Node::StmtIf(_)
            | Node::StmtElseIf(_)
            | Node::StmtWhile(_)
            | Node::StmtSwitch(_)
            | Node::StmtReturn(_)
            | Node::StmtExpression(_)
            | Node::StmtEcho(_)
            | Node::Argument(_)
            | Node::ExprBrackets(_)
            | Node::ExprArrayItem(_)
            | Node::ExprAssign(_)
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::version::Version;

    use super::DowngradeReflectionGetType;
    use rustor_base::classresolver::Registry;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(
            &DowngradeReflectionGetType::with_registry(Arc::new(Registry::new())),
            Version::new(8, 4),
            source,
            expected,
        );
    }

    #[test]
    fn guards_a_call_in_a_condition() {
        check(
            "<?php function run(\\ReflectionProperty $property) { if ($property->getType()) { return true; } }",
            "<?php function run(\\ReflectionProperty $property) { if (method_exists($property, 'getType') ? $property->getType() : null) { return true; } }",
        );
    }

    #[test]
    fn parenthesizes_a_guarded_call_inside_an_operator() {
        check(
            "<?php function run(\\ReflectionProperty $property) { return $property->getType() !== null; }",
            "<?php function run(\\ReflectionProperty $property) { return (method_exists($property, 'getType') ? $property->getType() : null) !== null; }",
        );
    }

    #[test]
    fn parenthesizes_a_guarded_call_that_is_called_on() {
        check(
            "<?php function run(\\ReflectionProperty $property) { return $property->getType()->getName(); }",
            "<?php function run(\\ReflectionProperty $property) { return (method_exists($property, 'getType') ? $property->getType() : null)->getName(); }",
        );
    }

    #[test]
    fn leaves_an_already_guarded_call_untouched() {
        let source = "<?php function run(\\ReflectionProperty $property) { return method_exists($property, 'getType') ? $property->getType() : null; }";
        check(source, source);
    }

    #[test]
    fn leaves_an_instanceof_check_untouched() {
        let source = "<?php use ReflectionNamedType; function run(\\ReflectionProperty $property) { return $property->getType() instanceof ReflectionNamedType; }";
        check(source, source);
    }

    #[test]
    fn leaves_another_reflection_class_untouched() {
        let source = "<?php function run(\\ReflectionParameter $parameter) { return $parameter->getType(); }";
        check(source, source);
    }

    #[test]
    fn leaves_an_unknown_receiver_untouched() {
        let source = "<?php function run($property) { return $property->getType(); }";
        check(source, source);
    }
}
