//! Adds the getSupportedTypes() method Symfony 7.0 requires of a normalizer or denormalizer.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Node, StmtClass};

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classmember::parse_members;
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::localcallee;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::objecttype::Resolver;
use rustor_base::rule::internal::symfony::{each_class, member_indent};

const CACHEABLE_SUPPORTS_METHOD_INTERFACE: &str =
    "Symfony\\Component\\Serializer\\Normalizer\\CacheableSupportsMethodInterface";

const NORMALIZER_INTERFACES: [&str; 2] = [
    "Symfony\\Component\\Serializer\\Normalizer\\NormalizerInterface",
    "Symfony\\Component\\Serializer\\Normalizer\\DenormalizerInterface",
];

/// Adds `getSupportedTypes(?string $format): array { return ['*' => false]; }` to a normalizer or denormalizer
/// that neither declares nor inherits it, leaving its supports*() result uncached.
#[derive(Default)]
pub struct AddGetSupportedTypesToNormalizer {
    class_registry: Option<Arc<Registry>>,
    collector: Option<Arc<Collector>>,
}

impl AddGetSupportedTypesToNormalizer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves parents and interfaces declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>, collector: Arc<Collector>) -> Self {
        AddGetSupportedTypesToNormalizer {
            class_registry: Some(class_registry),
            collector: Some(collector),
        }
    }
}

impl Rule for AddGetSupportedTypesToNormalizer {
    fn name(&self) -> &'static str {
        "add-get-supported-types-to-normalizer"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut indents: HashMap<usize, String> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let own_collector;
            let collector = match self.collector.as_deref() {
                Some(collector) => collector,
                None => {
                    let mut collector = Collector::new();
                    collector.collect(tree);
                    own_collector = collector;
                    &own_collector
                }
            };
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            each_class(tree, &mut |class, class_name| {
                if is_abstract(class)
                    || !NORMALIZER_INTERFACES
                        .iter()
                        .any(|interface| resolver.is_subtype(class_name, interface))
                    || resolver.is_subtype(class_name, CACHEABLE_SUPPORTS_METHOD_INTERFACE)
                {
                    return;
                }
                if localcallee::method(class, "getSupportedTypes").is_some() {
                    return;
                }
                // a parent class or trait may implement it already, so every one must be known not to
                if collector.declaring_class(class_name, "getSupportedTypes").as_deref() != Some("") {
                    return;
                }
                indents.insert(std::ptr::from_ref(&class.attributes) as usize, member_indent(class));
            });
        }
        if indents.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            let address = node_address(node);
            if let Node::StmtClass(class) = node
                && let Some(indent) = indents.get(&address)
            {
                // right below the last member, as Rector prints it
                let code = format!(
                    "\n{indent}public function getSupportedTypes(?string $format): array\n{indent}{{\n{indent}    \
                     return ['*' => false];\n{indent}}}"
                );
                if let Some(mut members) = parse_members(context.arena, &code)
                    && members.len() == 1
                    && let Some(member) = members.pop()
                {
                    class
                        .stmts
                        .get_or_insert_with(|| php_parser::ast::Vec::new_in(context.arena))
                        .push(member);
                }
            }
            true
        });
        true
    }
}

fn is_abstract(class: &StmtClass<'_>) -> bool {
    class
        .modifiers
        .iter()
        .flatten()
        .any(|modifier| identifier_name(Some(modifier)) == Some("abstract"))
}

#[cfg(test)]
mod tests {
    use super::AddGetSupportedTypesToNormalizer;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&AddGetSupportedTypesToNormalizer::new(), source, expected);
    }

    #[test]
    fn adds_get_supported_types_to_a_normalizer() {
        check(
            "<?php
use Symfony\\Component\\Serializer\\Normalizer\\NormalizerInterface;
final class SomeNormalizer implements NormalizerInterface
{
    public function supportsNormalization($data, ?string $format = null, array $context = []): bool
    {
        return $data instanceof \\stdClass;
    }
}",
            "<?php
use Symfony\\Component\\Serializer\\Normalizer\\NormalizerInterface;
final class SomeNormalizer implements NormalizerInterface
{
    public function supportsNormalization($data, ?string $format = null, array $context = []): bool
    {
        return $data instanceof \\stdClass;
    }
    public function getSupportedTypes(?string $format): array
    {
        return ['*' => false];
    }
}",
        );
    }

    #[test]
    fn adds_get_supported_types_to_a_denormalizer_through_its_parent() {
        check(
            "<?php
use Symfony\\Component\\Serializer\\Normalizer\\DenormalizerInterface;
abstract class ParentDenormalizer implements DenormalizerInterface
{
}
final class SomeDenormalizer extends ParentDenormalizer
{
}",
            "<?php
use Symfony\\Component\\Serializer\\Normalizer\\DenormalizerInterface;
abstract class ParentDenormalizer implements DenormalizerInterface
{
}
final class SomeDenormalizer extends ParentDenormalizer
{
    public function getSupportedTypes(?string $format): array
    {
        return ['*' => false];
    }
}",
        );
    }

    #[test]
    fn leaves_a_normalizer_inheriting_it_cacheable_or_with_an_unknown_parent_untouched() {
        let source = "<?php
use Symfony\\Component\\Serializer\\Normalizer\\CacheableSupportsMethodInterface;
use Symfony\\Component\\Serializer\\Normalizer\\NormalizerInterface;
use Symfony\\Component\\Serializer\\Normalizer\\ObjectNormalizer;
abstract class ParentNormalizer implements NormalizerInterface
{
    public function getSupportedTypes(?string $format): array
    {
        return ['*' => true];
    }
}
final class InheritingNormalizer extends ParentNormalizer
{
}
final class CacheableNormalizer implements NormalizerInterface, CacheableSupportsMethodInterface
{
}
final class VendorNormalizer extends ObjectNormalizer implements NormalizerInterface
{
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_normalizer_using_a_trait_untouched() {
        let source = "<?php
use Symfony\\Component\\Serializer\\Normalizer\\NormalizerInterface;
final class TraitNormalizer implements NormalizerInterface
{
    use SupportedTypesTrait;
}";
        check(source, source);
    }
}
