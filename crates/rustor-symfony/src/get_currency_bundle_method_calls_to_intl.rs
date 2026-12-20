//! Turns the Intl resource bundle calls into the static Currencies and Languages calls of Symfony 4.3 - port of
//! Rector's GetCurrencyBundleMethodCallsToIntlRector.
//!
//! Rector drops the call arguments and maps the region bundle onto Currencies; here the arguments are kept, the
//! region bundle and a getLanguageName() call whose arguments do not line up are declined.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Arena, Node};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::funccall::adopt_leading_trivia;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::replace;
use rustor_base::rule::internal::scope::{self, Scope};
use rustor_base::rule::internal::snippet::parse_expression;
use rustor_base::rule::internal::symfony::{is_class_name, is_instance_of_across_assignments, local_assigned_values};
use rustor_base::rule::internal::types::Types;

const INTL: &str = "Symfony\\Component\\Intl\\Intl";

struct Bundle {
    interface_name: &'static str,
    /// The Intl static method returning the bundle.
    factory: &'static str,
    new_class: &'static str,
    /// The old method names, lowercased, with their new names.
    methods: &'static [(&'static str, &'static str)],
}

const BUNDLES: &[Bundle] = &[
    Bundle {
        interface_name: "Symfony\\Component\\Intl\\ResourceBundle\\LanguageBundleInterface",
        factory: "getLanguageBundle",
        new_class: "Symfony\\Component\\Intl\\Languages",
        methods: &[("getlanguagenames", "getNames"), ("getlanguagename", "getName")],
    },
    Bundle {
        interface_name: "Symfony\\Component\\Intl\\ResourceBundle\\CurrencyBundleInterface",
        factory: "getCurrencyBundle",
        new_class: "Symfony\\Component\\Intl\\Currencies",
        methods: &[
            ("getcurrencynames", "getNames"),
            ("getcurrencyname", "getName"),
            ("getcurrencysymbol", "getSymbol"),
            ("getfractiondigits", "getFractionDigits"),
        ],
    },
];

/// Turns `$currencyBundle->getCurrencyNames()` into `\Symfony\Component\Intl\Currencies::getNames()`.
#[derive(Default)]
pub struct GetCurrencyBundleMethodCallsToIntl {
    class_registry: Option<Arc<Registry>>,
}

impl GetCurrencyBundleMethodCallsToIntl {
    /// Proves bundle implementations declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        GetCurrencyBundleMethodCallsToIntl {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for GetCurrencyBundleMethodCallsToIntl {
    fn name(&self) -> &'static str {
        "symfony-get-currency-bundle-method-calls-to-intl"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        // each call to replace, with the new class and method
        let mut replacements: HashMap<usize, (&'static str, &'static str)> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = context.object_types(tree, self.class_registry.as_deref());
            scope::walk(tree, &mut |node, scope| {
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                let Some(method_name) = identifier_name(call.method.as_ref()) else {
                    return;
                };
                let Some(receiver) = call.var.as_ref() else {
                    return;
                };
                let lowered = method_name.to_lowercase();
                for candidate in BUNDLES {
                    let Some((_, new_method)) = candidate.methods.iter().find(|(old, _)| *old == lowered) else {
                        continue;
                    };
                    if !is_bundle(tree, &resolver, receiver, scope, candidate) {
                        continue;
                    }
                    if method_name.eq_ignore_ascii_case("getLanguageName")
                        && call.args.as_ref().is_some_and(|arguments| arguments.len() > 1)
                    {
                        return;
                    }
                    replacements.insert(node_address(node), (candidate.new_class, new_method));
                    return;
                }
            });
        }
        if replacements.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        replace(root, &mut |node| {
            let (new_class, new_method) = replacements.get(&node_address(node)).copied()?;
            let replacement = to_static_call(arena, node, new_class, new_method);
            changed |= replacement.is_some();
            replacement
        });
        changed
    }
}

/// Whether the receiver is a bundle: typed as its interface, the Intl factory call, or a local variable only ever
/// assigned that call.
fn is_bundle<'t, 'a>(
    root: &'t Node<'a>,
    resolver: &Types<'_>,
    receiver: &Node<'_>,
    scope: &Scope<'t, 'a>,
    candidate: &Bundle,
) -> bool {
    if is_instance_of_across_assignments(resolver, receiver, scope, &[candidate.interface_name]) {
        return true;
    }
    if is_factory_call(receiver, candidate) {
        return true;
    }
    let Node::ExprVariable(variable) = receiver else {
        return false;
    };
    let Some(name) = identifier_name(variable.name.as_ref()) else {
        return false;
    };
    let Some(values) = local_assigned_values(Some(root), scope.function, name) else {
        return false;
    };
    !values.is_empty() && values.iter().all(|value| is_factory_call(value, candidate))
}

fn is_factory_call(expr: &Node<'_>, candidate: &Bundle) -> bool {
    let Node::ExprStaticCall(call) = expr else {
        return false;
    };
    if !call.class.as_ref().is_some_and(|class| is_class_name(class, INTL)) {
        return false;
    }
    identifier_name(call.call.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case(candidate.factory))
}

/// Builds `\NewClass::method(...)` carrying the call's arguments.
fn to_static_call<'a>(arena: &'a Arena, node: &mut Node<'a>, new_class: &str, new_method: &str) -> Option<Node<'a>> {
    let mut parsed = parse_expression(arena, &format!("\\{new_class}::{new_method}()"))?;
    let Node::ExprMethodCall(call) = node else {
        return None;
    };
    let Node::ExprStaticCall(static_call) = &mut parsed else {
        return None;
    };
    if call.open_parenthesis_tkn.is_some() {
        static_call.open_parenthesis_tkn = call.open_parenthesis_tkn;
        static_call.close_parenthesis_tkn = call.close_parenthesis_tkn;
    }
    static_call.args = call.args.take();
    static_call.separator_tkns = call.separator_tkns.take();
    adopt_leading_trivia(arena, &mut parsed, node);
    Some(parsed)
}

#[cfg(test)]
mod tests {
    use super::GetCurrencyBundleMethodCallsToIntl;
    use rustor_base::testing::assert_rule;

    #[test]
    fn turns_a_bundle_call_into_a_static_call() {
        assert_rule(
            &GetCurrencyBundleMethodCallsToIntl::default(),
            r#"<?php
$currencyBundle = \Symfony\Component\Intl\Intl::getCurrencyBundle();
$currencyNames = $currencyBundle->getCurrencyNames();"#,
            r#"<?php
$currencyBundle = \Symfony\Component\Intl\Intl::getCurrencyBundle();
$currencyNames = \Symfony\Component\Intl\Currencies::getNames();"#,
        );
    }

    #[test]
    fn keeps_the_arguments_of_a_typed_bundle_call() {
        assert_rule(
            &GetCurrencyBundleMethodCallsToIntl::default(),
            r#"<?php
use Symfony\Component\Intl\ResourceBundle\CurrencyBundleInterface;
function symbol(CurrencyBundleInterface $bundle)
{
    return $bundle->getCurrencySymbol('EUR', 'de');
}"#,
            r#"<?php
use Symfony\Component\Intl\ResourceBundle\CurrencyBundleInterface;
function symbol(CurrencyBundleInterface $bundle)
{
    return \Symfony\Component\Intl\Currencies::getSymbol('EUR', 'de');
}"#,
        );
    }

    #[test]
    fn leaves_get_language_name_with_a_region_untouched() {
        assert_rule(
            &GetCurrencyBundleMethodCallsToIntl::default(),
            r#"<?php
$name = \Symfony\Component\Intl\Intl::getLanguageBundle()->getLanguageName('en', 'GB');"#,
            r#"<?php
$name = \Symfony\Component\Intl\Intl::getLanguageBundle()->getLanguageName('en', 'GB');"#,
        );
    }

    #[test]
    fn leaves_an_unknown_receiver_untouched() {
        assert_rule(
            &GetCurrencyBundleMethodCallsToIntl::default(),
            r#"<?php
function names($bundle)
{
    return $bundle->getCurrencyNames();
}"#,
            r#"<?php
function names($bundle)
{
    return $bundle->getCurrencyNames();
}"#,
        );
    }
}
