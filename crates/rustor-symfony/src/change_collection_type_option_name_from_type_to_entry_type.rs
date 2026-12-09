//! Renames the CollectionType options Symfony 2.7 renamed - port of Rector's
//! ChangeCollectionTypeOptionNameFromTypeToEntryTypeRector.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::symfony::{
    array_item_key, is_collection_type, is_form_add_call, options_array, rename_key,
};

const RENAMED_OPTIONS: &[(&str, &str)] = &[("type", "entry_type"), ("options", "entry_options")];

/// Renames `type` to `entry_type` and `options` to `entry_options` in the options of a form `->add()` call adding a
/// CollectionType.
#[derive(Default)]
pub struct ChangeCollectionTypeOptionNameFromTypeToEntryType {
    class_registry: Option<Arc<Registry>>,
}

impl ChangeCollectionTypeOptionNameFromTypeToEntryType {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves form builder classes declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        ChangeCollectionTypeOptionNameFromTypeToEntryType {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for ChangeCollectionTypeOptionNameFromTypeToEntryType {
    fn name(&self) -> &'static str {
        "change-collection-type-option-name-from-type-to-entry-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut renamed: HashMap<usize, &'static str> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                if !is_form_add_call(call, &resolver, scope) || !is_collection_type(call) {
                    return;
                }
                let Some(options) = options_array(call) else {
                    return;
                };
                for item in options.items.iter().flatten() {
                    let Some((_, key)) = array_item_key(item) else {
                        continue;
                    };
                    if let Some((_, new_key)) = RENAMED_OPTIONS.iter().find(|(old, _)| *old == key) {
                        renamed.insert(node_address(item), new_key);
                    }
                }
            });
        }
        if renamed.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            let address = node_address(node);
            if let Node::ExprArrayItem(item) = node
                && let Some(new_key) = renamed.get(&address)
            {
                rename_key(arena, item, new_key);
            }
            true
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::ChangeCollectionTypeOptionNameFromTypeToEntryType;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(
            &ChangeCollectionTypeOptionNameFromTypeToEntryType::new(),
            source,
            expected,
        );
    }

    #[test]
    fn renames_type_to_entry_type_for_a_collectiontype_class() {
        check(
            "<?php
use Symfony\\Component\\Form\\Extension\\Core\\Type\\CollectionType;
use Symfony\\Component\\Form\\FormBuilderInterface;
function build(FormBuilderInterface $builder) {
    $builder->add('tags', CollectionType::class, [
        'type' => ChoiceType::class,
        'options' => [1, 2],
    ]);
}",
            "<?php
use Symfony\\Component\\Form\\Extension\\Core\\Type\\CollectionType;
use Symfony\\Component\\Form\\FormBuilderInterface;
function build(FormBuilderInterface $builder) {
    $builder->add('tags', CollectionType::class, [
        'entry_type' => ChoiceType::class,
        'entry_options' => [1, 2],
    ]);
}",
        );
    }

    #[test]
    fn renames_options_for_the_collection_type_name() {
        check(
            "<?php
use Symfony\\Component\\Form\\FormBuilderInterface;
function build(FormBuilderInterface $builder) {
    $builder->add('tags', 'collection', ['options' => []]);
}",
            "<?php
use Symfony\\Component\\Form\\FormBuilderInterface;
function build(FormBuilderInterface $builder) {
    $builder->add('tags', 'collection', ['entry_options' => []]);
}",
        );
    }

    #[test]
    fn skips_another_form_type() {
        let source = "<?php
use Symfony\\Component\\Form\\FormBuilderInterface;
function build(FormBuilderInterface $builder) {
    $builder->add('tags', 'text', ['type' => 'choice']);
}";
        check(source, source);
    }

    #[test]
    fn skips_a_call_without_options() {
        let source = "<?php
use Symfony\\Component\\Form\\Extension\\Core\\Type\\CollectionType;
use Symfony\\Component\\Form\\FormBuilderInterface;
function build(FormBuilderInterface $builder) {
    $builder->add('tags', CollectionType::class);
}";
        check(source, source);
    }
}
