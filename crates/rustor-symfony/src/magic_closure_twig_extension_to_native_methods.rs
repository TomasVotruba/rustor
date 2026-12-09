//! Turns the `[$this, 'name']` callables of a Twig extension's functions and filters into first-class callables.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Arena, ExprArray, Node, StmtClass};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classmember::methods_mut;
use rustor_base::rule::internal::nodeutil::move_leading_trivia;
use rustor_base::rule::internal::nodewalk::{comment_text, inspect_mut, replace, token_text};
use rustor_base::rule::internal::phpstring::decode;
use rustor_base::rule::internal::snippet::parse_expression;

const EXTENSION_TYPES: &[&str] = &[
    "Twig\\Extension\\ExtensionInterface",
    "Twig\\Extension\\AbstractExtension",
    "Twig_ExtensionInterface",
    "Twig_Extension",
];

/// Turns `new TwigFunction('resolve', [$this, 'resolve'])` in getFunctions() or getFilters() into
/// `new TwigFunction('resolve', $this->resolve(...))`. Only a callable naming a method the extension declares itself
/// changes.
#[derive(Default)]
pub struct MagicClosureTwigExtensionToNativeMethods {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
}

impl MagicClosureTwigExtensionToNativeMethods {
    /// Skips projects below PHP 8.1, which has no first-class callables, and sees extensions through collected
    /// parents.
    pub fn with_registry(php_version: Option<Version>, class_registry: Arc<Registry>) -> Self {
        MagicClosureTwigExtensionToNativeMethods {
            php_version,
            class_registry: Some(class_registry),
        }
    }

    fn is_extension(&self, class: &StmtClass<'_>) -> bool {
        let parents: Vec<&Node<'_>> = class
            .extends
            .iter()
            .chain(class.implements.as_deref().unwrap_or_default())
            .collect();
        let class_name = attributes_resolved_name(&class.attributes);
        EXTENSION_TYPES.iter().any(|extension_type| {
            parents.iter().any(|parent| {
                resolved_name(parent)
                    .unwrap_or_default()
                    .trim_start_matches('\\')
                    .eq_ignore_ascii_case(extension_type)
            }) || class_name.is_some_and(|class_name| {
                self.class_registry
                    .as_deref()
                    .is_some_and(|registry| registry.is_subtype_of(class_name, extension_type))
            })
        })
    }
}

impl Rule for MagicClosureTwigExtensionToNativeMethods {
    fn name(&self) -> &'static str {
        "magic-closure-twig-extension-to-native-methods"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 1)))
        {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            if !self.is_extension(class) {
                return true;
            }
            let mut methods = methods_mut(class);
            let declared: HashSet<String> = methods
                .iter()
                .filter_map(|method| method.name.as_ref())
                .map(|name| token_text(name).to_lowercase())
                .collect();
            for method in methods.iter_mut() {
                let name = method.name.as_ref().map(token_text).unwrap_or_default().to_lowercase();
                if (name == "getfunctions" || name == "getfilters")
                    && let Some(statement) = method.stmt.as_mut()
                {
                    changed |= convert_callables(arena, statement, &declared);
                }
            }
            true
        });
        changed
    }
}

fn convert_callables<'a>(arena: &'a Arena, statement: &mut Node<'a>, declared: &HashSet<String>) -> bool {
    let mut changed = false;
    replace(statement, &mut |node| {
        let Node::ExprArray(array) = &*node else {
            return None;
        };
        if !comment_text(node).is_empty() {
            return None;
        }
        let method_name = this_callable(array)?;
        if !declared.contains(&method_name.to_lowercase()) {
            return None;
        }
        let mut call = parse_expression(arena, &format!("$this->{method_name}(...)"))?;
        move_leading_trivia(arena, node, &mut call);
        changed = true;
        Some(call)
    });
    changed
}

/// The method name of `[$this, 'name']`.
fn this_callable(array: &ExprArray<'_>) -> Option<String> {
    let items = array.items.as_deref().unwrap_or_default();
    if items.len() != 2 {
        return None;
    }
    let mut values = Vec::with_capacity(2);
    for item in items {
        let Node::ExprArrayItem(item) = item else {
            return None;
        };
        if item.key.is_some() || item.ellipsis_tkn.is_some() || item.ampersand_tkn.is_some() {
            return None;
        }
        values.push(item.val.as_ref()?);
    }
    if !matches!(values[0], Node::ExprVariable(_)) || token_text(values[0]) != "$this" {
        return None;
    }
    let Node::ScalarString(literal) = values[1] else {
        return None;
    };
    let (name, _) = decode(literal.value.unwrap_or_default())?;
    let name = String::from_utf8(name).ok()?;
    (!name.is_empty()).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::MagicClosureTwigExtensionToNativeMethods;
    use rustor_base::testing::assert_rule;

    #[test]
    fn turns_a_function_callable_into_a_first_class_callable() {
        assert_rule(
            &MagicClosureTwigExtensionToNativeMethods::default(),
            r#"<?php
use Twig\Extension\AbstractExtension;
use Twig\TwigFunction;

final class TerminologyExtension extends AbstractExtension
{
    public function getFunctions(): array
    {
        return [
            new TwigFunction('resolve', [$this, 'resolve']),
        ];
    }

    public function resolve($value)
    {
        return $value + 100;
    }
}"#,
            r#"<?php
use Twig\Extension\AbstractExtension;
use Twig\TwigFunction;

final class TerminologyExtension extends AbstractExtension
{
    public function getFunctions(): array
    {
        return [
            new TwigFunction('resolve', $this->resolve(...)),
        ];
    }

    public function resolve($value)
    {
        return $value + 100;
    }
}"#,
        );
    }

    #[test]
    fn turns_a_filter_callable_into_a_first_class_callable() {
        assert_rule(
            &MagicClosureTwigExtensionToNativeMethods::default(),
            r#"<?php
final class PriceExtension extends \Twig\Extension\AbstractExtension
{
    public function getFilters(): array
    {
        return [new \Twig\TwigFilter('price', [$this, 'formatPrice'])];
    }

    private function formatPrice($value)
    {
    }
}"#,
            r#"<?php
final class PriceExtension extends \Twig\Extension\AbstractExtension
{
    public function getFilters(): array
    {
        return [new \Twig\TwigFilter('price', $this->formatPrice(...))];
    }

    private function formatPrice($value)
    {
    }
}"#,
        );
    }

    #[test]
    fn leaves_an_external_class_callable_untouched() {
        assert_rule(
            &MagicClosureTwigExtensionToNativeMethods::default(),
            r#"<?php
use Twig\Extension\AbstractExtension;
use Twig\TwigFunction;

final class SkipExternalNonStaticMethod extends AbstractExtension
{
    public function getFunctions(): array
    {
        return [
            new TwigFunction('resolve', [ExternalResolverService::class, 'resolve']),
        ];
    }
}"#,
            r#"<?php
use Twig\Extension\AbstractExtension;
use Twig\TwigFunction;

final class SkipExternalNonStaticMethod extends AbstractExtension
{
    public function getFunctions(): array
    {
        return [
            new TwigFunction('resolve', [ExternalResolverService::class, 'resolve']),
        ];
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_callable_to_an_undeclared_method_untouched() {
        assert_rule(
            &MagicClosureTwigExtensionToNativeMethods::default(),
            r#"<?php
final class MagicExtension extends \Twig\Extension\AbstractExtension
{
    public function getFunctions(): array
    {
        return [new \Twig\TwigFunction('magic', [$this, 'magic'])];
    }
}"#,
            r#"<?php
final class MagicExtension extends \Twig\Extension\AbstractExtension
{
    public function getFunctions(): array
    {
        return [new \Twig\TwigFunction('magic', [$this, 'magic'])];
    }
}"#,
        );
    }
}
