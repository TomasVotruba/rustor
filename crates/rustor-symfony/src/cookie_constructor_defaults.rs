//! Updates the Cookie constructor defaults Symfony 4.2 changed - port of rector-symfony's
//! CookieConstructorDefaultsRector.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::funccall::is_constant;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::symfony::{
    constant, positional_argument, positional_argument_mut, replace_expr, single_quoted_string,
};

const COOKIE_CLASS: &str = "Symfony\\Component\\HttpFoundation\\Cookie";

const SECURE_POSITION: usize = 5;
const SAME_SITE_POSITION: usize = 8;

/// Turns a positional `$secure` false into null and a `$sameSite` null into 'lax' in `new Cookie(...)`, keeping the
/// pre-4.2 behaviour explicit.
#[derive(Default)]
pub struct CookieConstructorDefaults {
    class_registry: Option<Arc<Registry>>,
}

impl CookieConstructorDefaults {
    /// Also matches Cookie subclasses declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        CookieConstructorDefaults {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for CookieConstructorDefaults {
    fn name(&self) -> &'static str {
        "cookie-constructor-defaults"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changes: HashMap<usize, (bool, bool)> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Node::ExprNew(new_expr) = node else {
                    return;
                };
                let Some(class) = new_expr.class.as_ref() else {
                    return;
                };
                let is_cookie = resolver
                    .class_types(class, scope)
                    .is_some_and(|types| resolver.all_subtypes(&types, COOKIE_CLASS));
                if !is_cookie {
                    return;
                }
                let arguments = new_expr.args.as_deref().unwrap_or_default();
                let secure = positional_argument(arguments, SECURE_POSITION)
                    .and_then(|argument| argument.expr.as_ref())
                    .is_some_and(|expr| is_constant(expr, "false"));
                let same_site = positional_argument(arguments, SAME_SITE_POSITION)
                    .and_then(|argument| argument.expr.as_ref())
                    .is_some_and(|expr| is_constant(expr, "null"));
                if secure || same_site {
                    changes.insert(node_address(node), (secure, same_site));
                }
            });
        }
        if changes.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            let Some((secure, same_site)) = changes.get(&node_address(node)).copied() else {
                return true;
            };
            let Node::ExprNew(new_expr) = node else {
                return true;
            };
            let Some(arguments) = new_expr.args.as_mut() else {
                return true;
            };
            if secure && let Some(argument) = positional_argument_mut(arguments, SECURE_POSITION) {
                replace_expr(arena, argument, constant(arena, "null"));
            }
            if same_site && let Some(argument) = positional_argument_mut(arguments, SAME_SITE_POSITION) {
                replace_expr(arena, argument, single_quoted_string(arena, "lax"));
            }
            true
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::CookieConstructorDefaults;
    use rustor_base::testing::assert_rule;

    #[test]
    fn leaves_a_cookie_without_those_arguments_untouched() {
        assert_rule(
            &CookieConstructorDefaults::default(),
            r#"<?php
use Symfony\Component\HttpFoundation\Cookie;

$cookie = new Cookie('name', 'value');"#,
            r#"<?php
use Symfony\Component\HttpFoundation\Cookie;

$cookie = new Cookie('name', 'value');"#,
        );
    }

    #[test]
    fn leaves_named_arguments_untouched() {
        assert_rule(
            &CookieConstructorDefaults::default(),
            r#"<?php
use Symfony\Component\HttpFoundation\Cookie;

$cookie = new Cookie('name', 'value', 0, '/', null, secure: false, sameSite: null);"#,
            r#"<?php
use Symfony\Component\HttpFoundation\Cookie;

$cookie = new Cookie('name', 'value', 0, '/', null, secure: false, sameSite: null);"#,
        );
    }

    #[test]
    fn leaves_another_class_untouched() {
        assert_rule(
            &CookieConstructorDefaults::default(),
            r#"<?php
$cookie = new Cookie('name', 'value', 0, '/', null, false, true, false, null);"#,
            r#"<?php
$cookie = new Cookie('name', 'value', 0, '/', null, false, true, false, null);"#,
        );
    }
}
