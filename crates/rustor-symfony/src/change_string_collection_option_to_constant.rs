//! Turns the string entry type of a CollectionType into its class reference - port of Rector's
//! ChangeStringCollectionOptionToConstantRector.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::string_value;
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::symfony::{
    array_item_key, class_reference, form_type_class, is_collection_type, is_form_add_call, options_array,
};

/// Replaces `'type' => 'choice'` (or `'entry_type'`) in the options of a form `->add()` call adding a CollectionType
/// with the core type's class.
#[derive(Default)]
pub struct ChangeStringCollectionOptionToConstant {
    class_registry: Option<Arc<Registry>>,
}

impl ChangeStringCollectionOptionToConstant {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves form builder classes declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        ChangeStringCollectionOptionToConstant {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for ChangeStringCollectionOptionToConstant {
    fn name(&self) -> &'static str {
        "change-string-collection-option-to-constant"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut classes: HashMap<usize, &'static str> = HashMap::new();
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
                    let Some((array_item, key)) = array_item_key(item) else {
                        continue;
                    };
                    if key != "type" && key != "entry_type" {
                        continue;
                    }
                    // a class reference already, or a type only the container knows
                    let Some(name) = array_item.val.as_ref().and_then(string_value) else {
                        return;
                    };
                    let Some(class) = std::str::from_utf8(&name).ok().and_then(form_type_class) else {
                        return;
                    };
                    classes.insert(node_address(item), class);
                }
            });
        }
        if classes.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            let address = node_address(node);
            if let Node::ExprArrayItem(item) = node
                && let Some(class) = classes.get(&address)
            {
                item.val = Some(class_reference(arena, class, item.val.as_ref()));
            }
            true
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::ChangeStringCollectionOptionToConstant;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&ChangeStringCollectionOptionToConstant::new(), source, expected);
    }

    #[test]
    fn turns_the_entry_type_of_a_collection_into_its_class() {
        check(
            "<?php
use Symfony\\Component\\Form\\Extension\\Core\\Type\\CollectionType;
use Symfony\\Component\\Form\\FormBuilderInterface;
function build(FormBuilderInterface $builder) {
    $builder->add('tags', CollectionType::class, [
        'type' => 'choice',
    ]);
    $builder->add('tags', 'collection', ['entry_type' => 'text']);
}",
            "<?php
use Symfony\\Component\\Form\\Extension\\Core\\Type\\CollectionType;
use Symfony\\Component\\Form\\FormBuilderInterface;
function build(FormBuilderInterface $builder) {
    $builder->add('tags', CollectionType::class, [
        'type' => \\Symfony\\Component\\Form\\Extension\\Core\\Type\\ChoiceType::class,
    ]);
    $builder->add('tags', 'collection', ['entry_type' => \\Symfony\\Component\\Form\\Extension\\Core\\Type\\TextType::class]);
}",
        );
    }

    #[test]
    fn skips_a_class_reference_already() {
        check(
            "<?php
use Symfony\\Component\\Form\\Extension\\Core\\Type\\CollectionType;
use Symfony\\Component\\Form\\FormBuilderInterface;
function build(FormBuilderInterface $builder) {
    $builder->add('tags', CollectionType::class, ['type' => CheckboxType::class]);
}",
            "<?php
use Symfony\\Component\\Form\\Extension\\Core\\Type\\CollectionType;
use Symfony\\Component\\Form\\FormBuilderInterface;
function build(FormBuilderInterface $builder) {
    $builder->add('tags', CollectionType::class, ['type' => CheckboxType::class]);
}",
        );
    }

    #[test]
    fn skips_a_type_other_than_collection() {
        check(
            "<?php
use Symfony\\Component\\Form\\FormBuilderInterface;
function build(FormBuilderInterface $builder) {
    $builder->add('tags', 'text', ['type' => 'choice']);
}",
            "<?php
use Symfony\\Component\\Form\\FormBuilderInterface;
function build(FormBuilderInterface $builder) {
    $builder->add('tags', 'text', ['type' => 'choice']);
}",
        );
    }
}
