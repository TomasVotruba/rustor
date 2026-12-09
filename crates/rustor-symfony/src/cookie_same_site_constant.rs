//! Replaces the "same site" string of a Cookie with its constant - port of rector-symfony's
//! CookieSameSiteConstantRector.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::symfony::{
    class_constant, is_class_name, is_identifier, positional_argument, positional_argument_mut, replace_expr,
    string_or_class_value,
};

const COOKIE_CLASS: &str = "Symfony\\Component\\HttpFoundation\\Cookie";

/// The constant of each same-site value.
fn same_site_constant(value: &str) -> Option<&'static str> {
    match value {
        "lax" => Some("SAMESITE_LAX"),
        "strict" => Some("SAMESITE_STRICT"),
        "none" => Some("SAMESITE_NONE"),
        _ => None,
    }
}

/// Rewrites a literal 'lax', 'strict' or 'none' passed as the same-site argument of `new Cookie()`,
/// `Cookie::create()` and `$cookie->withSameSite()` to `\Symfony\Component\HttpFoundation\Cookie::SAMESITE_*`.
#[derive(Default)]
pub struct CookieSameSiteConstant {
    class_registry: Option<Arc<Registry>>,
}

impl CookieSameSiteConstant {
    /// Also matches Cookie subclasses declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        CookieSameSiteConstant {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for CookieSameSiteConstant {
    fn name(&self) -> &'static str {
        "cookie-same-site-constant"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changes: HashMap<usize, (usize, &'static str)> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let (arguments, position) = match node {
                    Node::ExprNew(typed) => {
                        let is_cookie = typed.class.as_ref().is_some_and(|class| {
                            resolver
                                .class_types(class, scope)
                                .is_some_and(|types| resolver.all_subtypes(&types, COOKIE_CLASS))
                        });
                        if !is_cookie {
                            return;
                        }
                        (typed.args.as_deref(), 8)
                    }
                    Node::ExprStaticCall(typed) => {
                        if !is_identifier(typed.call.as_ref(), "create")
                            || !typed
                                .class
                                .as_ref()
                                .is_some_and(|class| is_class_name(class, COOKIE_CLASS))
                        {
                            return;
                        }
                        (typed.args.as_deref(), 8)
                    }
                    Node::ExprMethodCall(typed) => {
                        if !is_identifier(typed.method.as_ref(), "withSameSite") {
                            return;
                        }
                        let is_cookie = typed.var.as_ref().is_some_and(|var| {
                            resolver
                                .object_types(var, scope)
                                .is_some_and(|types| resolver.all_subtypes(&types, COOKIE_CLASS))
                        });
                        if !is_cookie {
                            return;
                        }
                        (typed.args.as_deref(), 0)
                    }
                    _ => return,
                };
                let Some(argument) = positional_argument(arguments.unwrap_or_default(), position) else {
                    return;
                };
                let Some(literal @ Node::ScalarString(_)) = argument.expr.as_ref() else {
                    return;
                };
                if let Some(constant) = string_or_class_value(literal).as_deref().and_then(same_site_constant) {
                    changes.insert(node_address(node), (position, constant));
                }
            });
        }
        if changes.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            let Some((position, constant)) = changes.get(&node_address(node)).copied() else {
                return true;
            };
            let arguments = match node {
                Node::ExprNew(typed) => typed.args.as_mut(),
                Node::ExprStaticCall(typed) => typed.args.as_mut(),
                Node::ExprMethodCall(typed) => typed.args.as_mut(),
                _ => None,
            };
            if let Some(argument) = arguments.and_then(|arguments| positional_argument_mut(arguments, position)) {
                replace_expr(arena, argument, class_constant(arena, COOKIE_CLASS, constant));
            }
            true
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::CookieSameSiteConstant;
    use rustor_base::testing::assert_rule;

    #[test]
    fn leaves_a_constant_untouched() {
        assert_rule(
            &CookieSameSiteConstant::default(),
            r#"<?php
use Symfony\Component\HttpFoundation\Cookie;

function run(Cookie $cookie)
{
    return $cookie->withSameSite(Cookie::SAMESITE_LAX);
}"#,
            r#"<?php
use Symfony\Component\HttpFoundation\Cookie;

function run(Cookie $cookie)
{
    return $cookie->withSameSite(Cookie::SAMESITE_LAX);
}"#,
        );
    }

    #[test]
    fn leaves_an_unknown_receiver_untouched() {
        assert_rule(
            &CookieSameSiteConstant::default(),
            r#"<?php
function run($cookie)
{
    return $cookie->withSameSite('lax');
}"#,
            r#"<?php
function run($cookie)
{
    return $cookie->withSameSite('lax');
}"#,
        );
    }
}
