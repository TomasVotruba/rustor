//! Splits an isGranted() call given an array of attributes into one call per attribute joined with `||` - port of
//! Rector's AuthorizationCheckerIsGrantedExtractorRector. An array holding a key, a spread or a by-reference item
//! is declined.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Arena, ExprBinaryBooleanOr, ExprMethodCall, IntoNode, Node};
use php_parser::token::TokenId;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classscope::Kind;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{clone, leading_token, replace_with_parent, set_leading_trivia};
use rustor_base::rule::internal::precedence::{BOOLEAN_OR, needs_brackets, wrap};
use rustor_base::rule::internal::scope::{Scope, walk};
use rustor_base::rule::internal::symfony::is_instance_of_across_assignments;
use rustor_base::rule::internal::tokens;
use rustor_base::rule::internal::types::Types;

const AUTHORIZATION_CHECKER: &str = "Symfony\\Component\\Security\\Core\\Authorization\\AuthorizationCheckerInterface";

/// Controllers provide isGranted() on `$this`.
const CONTROLLERS: [&str; 2] = [
    "Symfony\\Bundle\\FrameworkBundle\\Controller\\Controller",
    "Symfony\\Bundle\\FrameworkBundle\\Controller\\AbstractController",
];

/// Turns `isGranted(['ROLE_USER', 'ROLE_ADMIN'])` into `isGranted('ROLE_USER') || isGranted('ROLE_ADMIN')`.
#[derive(Default)]
pub struct AuthorizationCheckerIsGrantedExtractor {
    class_registry: Option<Arc<Registry>>,
}

impl AuthorizationCheckerIsGrantedExtractor {
    pub fn new() -> Self {
        Self::default()
    }

    /// Proves checkers and controllers declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        AuthorizationCheckerIsGrantedExtractor {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for AuthorizationCheckerIsGrantedExtractor {
    fn name(&self) -> &'static str {
        "symfony-authorization-checker-is-granted-extractor"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut calls = HashSet::new();
        {
            let resolver = context.object_types(root, self.class_registry.as_deref());
            walk(root, &mut |node, scope| {
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                if identifier_name(call.method.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("isGranted"))
                    && call
                        .var
                        .as_ref()
                        .is_some_and(|receiver| is_checker(&resolver, receiver, scope))
                {
                    calls.insert(address(call));
                }
            });
        }
        if calls.is_empty() {
            return false;
        }
        let arena = context.arena;
        let bracketed: RefCell<HashMap<usize, bool>> = RefCell::new(HashMap::new());
        replace_with_parent(
            root,
            &mut |child, parent| {
                let Node::ExprMethodCall(call) = child else {
                    return false;
                };
                if !calls.contains(&address(call)) {
                    return false;
                }
                bracketed
                    .borrow_mut()
                    .insert(address(call), needs_brackets(parent, BOOLEAN_OR));
                true
            },
            &mut |child| {
                let Node::ExprMethodCall(call) = child else {
                    return None;
                };
                let wrapped = bracketed.borrow().get(&address(call)).copied().unwrap_or_default();
                let chain = extract(arena, child)?;
                Some(if wrapped { wrap(arena, chain) } else { chain })
            },
        );
        true
    }
}

fn address(call: &ExprMethodCall<'_>) -> usize {
    call as *const ExprMethodCall<'_> as usize
}

/// Proves the receiver an authorization checker, or `$this` in a controller.
fn is_checker<'t, 'a>(resolver: &Types<'_>, receiver: &Node<'_>, scope: &Scope<'t, 'a>) -> bool {
    if let Node::ExprVariable(variable) = receiver
        && identifier_name(variable.name.as_ref()) == Some("$this")
    {
        return scope.kind == Kind::Class
            && CONTROLLERS
                .iter()
                .any(|controller| resolver.is_subtype(&scope.class_name, controller));
    }
    resolver
        .object_types(receiver, scope)
        .is_some_and(|types| types.len() == 1)
        && is_instance_of_across_assignments(resolver, receiver, scope, &[AUTHORIZATION_CHECKER])
}

/// Unwraps a single attribute in place, and builds the `||` chain of copies for more.
fn extract<'a>(arena: &'a Arena, node: &mut Node<'a>) -> Option<Node<'a>> {
    let Node::ExprMethodCall(call) = node else {
        return None;
    };
    let arguments = call.args.as_mut().filter(|arguments| !arguments.is_empty())?;
    let plain = arguments.iter().all(|argument| {
        matches!(argument, Node::Argument(argument)
            if argument.name.is_none()
                && argument.variadic_tkn.is_none()
                && argument.placeholder_tkn.is_none()
                && argument.expr.is_some())
    });
    if !plain {
        return None;
    }
    let Node::Argument(first) = &mut arguments[0] else {
        return None;
    };
    let array_node = first.expr.as_mut()?;
    let leading_trivia = leading_token(array_node).and_then(|leading| leading.free_floating);
    let Node::ExprArray(array) = array_node else {
        return None;
    };
    let items = array.items.as_deref_mut().unwrap_or_default();
    let valid = items.iter().all(|item| {
        matches!(item, Node::ExprArrayItem(item)
            if item.key.is_none() && item.ellipsis_tkn.is_none() && item.ampersand_tkn.is_none() && item.val.is_some())
    });
    if !valid || items.is_empty() {
        return None;
    }
    let mut values: Vec<Node<'a>> = items
        .iter_mut()
        .filter_map(|item| match item {
            Node::ExprArrayItem(item) => item.val.take(),
            _ => None,
        })
        .collect();
    for value in &mut values {
        set_leading_trivia(arena, value, leading_trivia);
    }
    if values.len() == 1 {
        first.expr = values.pop();
        return None;
    }

    let mut chain: Option<Node<'a>> = None;
    for value in values {
        let mut copy = clone(arena, node);
        if let Node::ExprMethodCall(copy_call) = &mut copy
            && let Some(Node::Argument(argument)) = copy_call.args.as_mut().and_then(|arguments| arguments.first_mut())
        {
            argument.expr = Some(value);
        }
        chain = Some(match chain {
            None => copy,
            Some(left) => {
                set_leading_trivia(arena, &mut copy, tokens::whitespace(arena, " "));
                let operator = tokens::with_trivia(
                    arena,
                    tokens::token(arena, TokenId::T_BOOLEAN_OR, "||"),
                    tokens::whitespace(arena, " "),
                );
                ExprBinaryBooleanOr {
                    left: Some(left),
                    op_tkn: Some(operator),
                    right: Some(copy),
                    ..Default::default()
                }
                .node(arena)
            }
        });
    }
    chain
}

#[cfg(test)]
mod tests {
    use super::AuthorizationCheckerIsGrantedExtractor;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&AuthorizationCheckerIsGrantedExtractor::new(), source, expected);
    }

    #[test]
    fn splits_the_attributes_of_a_checker() {
        check(
            r#"<?php
use Symfony\Component\Security\Core\Authorization\AuthorizationCheckerInterface;
class MultiArrayValue
{
    public function run(AuthorizationCheckerInterface $authorizationChecker)
    {
        $authorizationChecker->isGranted(['a']);
        $authorizationChecker->isGranted(['a', 'b', 'c']);
    }
}"#,
            r#"<?php
use Symfony\Component\Security\Core\Authorization\AuthorizationCheckerInterface;
class MultiArrayValue
{
    public function run(AuthorizationCheckerInterface $authorizationChecker)
    {
        $authorizationChecker->isGranted('a');
        $authorizationChecker->isGranted('a') || $authorizationChecker->isGranted('b') || $authorizationChecker->isGranted('c');
    }
}"#,
        );
    }

    #[test]
    fn splits_is_granted_of_a_controller_and_keeps_the_subject() {
        check(
            r#"<?php
use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;
class AccessController extends AbstractController
{
    public function someMethod($post)
    {
        if (!$this->isGranted(['ROLE_USER', 'ROLE_ADMIN'], $post)) {
        }
    }
}"#,
            r#"<?php
use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;
class AccessController extends AbstractController
{
    public function someMethod($post)
    {
        if (!($this->isGranted('ROLE_USER', $post) || $this->isGranted('ROLE_ADMIN', $post))) {
        }
    }
}"#,
        );
    }

    #[test]
    fn leaves_named_arguments_other_values_and_other_classes_untouched() {
        let source = r#"<?php
use Symfony\Component\Security\Core\Authorization\AuthorizationCheckerInterface;
class Skip
{
    public function run(AuthorizationCheckerInterface $authorizationChecker, string $value, DifferentClass $different)
    {
        $authorizationChecker->isGranted(subject: 'test', attribute: ['a']);
        $authorizationChecker->isGranted($value);
        $different->isGranted(['a', 'b']);
        $this->isGranted(['a', 'b']);
    }
}"#;
        check(source, source);
    }
}
