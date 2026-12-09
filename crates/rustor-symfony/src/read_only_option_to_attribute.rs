//! Moves the read_only form option into the attr option - port of Rector's ReadOnlyOptionToAttributeRector.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::symfony::{find_item, is_form_add_call, move_item_under, options_array_mut};

/// Turns `'read_only' => true` in the options of a form `->add()` call into `'attr' => ['readonly' => true]`,
/// joining an `attr` array already there.
#[derive(Default)]
pub struct ReadOnlyOptionToAttribute {
    class_registry: Option<Arc<Registry>>,
}

impl ReadOnlyOptionToAttribute {
    /// Resolves form builder classes declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        ReadOnlyOptionToAttribute {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for ReadOnlyOptionToAttribute {
    fn name(&self) -> &'static str {
        "read-only-option-to-attribute"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        let mut calls = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                if let Node::ExprMethodCall(call) = node
                    && is_form_add_call(call, &resolver, scope)
                {
                    calls.insert(node_address(node));
                }
            });
        }
        if calls.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            if calls.contains(&node_address(node))
                && let Node::ExprMethodCall(call) = node
                && let Some(options) = options_array_mut(call)
                && let Some(index) = find_item(options, "read_only")
            {
                move_item_under(arena, options, index, "attr", "readonly");
                changed = true;
            }
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::ReadOnlyOptionToAttribute;
    use rustor_base::testing::assert_rule;

    #[test]
    fn moves_read_only_into_a_new_attr_option() {
        assert_rule(
            &ReadOnlyOptionToAttribute::default(),
            "<?php
use Symfony\\Component\\Form\\FormBuilderInterface;
function build(FormBuilderInterface $builder) {
    $builder->add('cuid', TextType::class, ['read_only' => true]);
}",
            "<?php
use Symfony\\Component\\Form\\FormBuilderInterface;
function build(FormBuilderInterface $builder) {
    $builder->add('cuid', TextType::class, ['attr' => ['readonly' => true]]);
}",
        );
    }

    #[test]
    fn joins_an_attr_option_already_there() {
        assert_rule(
            &ReadOnlyOptionToAttribute::default(),
            "<?php
use Symfony\\Component\\Form\\FormBuilderInterface;
function build(FormBuilderInterface $builder) {
    $builder->add('cuid', TextType::class, ['read_only' => true, 'attr' => ['one' => 'two']]);
}",
            "<?php
use Symfony\\Component\\Form\\FormBuilderInterface;
function build(FormBuilderInterface $builder) {
    $builder->add('cuid', TextType::class, ['attr' => ['one' => 'two', 'readonly' => true]]);
}",
        );
    }

    #[test]
    fn keeps_a_multi_line_layout() {
        assert_rule(
            &ReadOnlyOptionToAttribute::default(),
            "<?php
use Symfony\\Component\\Form\\FormBuilderInterface;
function build(FormBuilderInterface $builder) {
    $builder->add('cuid', TextType::class, [
        'label' => 'Cuid',
        'read_only' => true,
    ]);
}",
            "<?php
use Symfony\\Component\\Form\\FormBuilderInterface;
function build(FormBuilderInterface $builder) {
    $builder->add('cuid', TextType::class, [
        'label' => 'Cuid',
        'attr' => ['readonly' => true],
    ]);
}",
        );
    }

    #[test]
    fn skips_an_attr_option_that_is_not_an_array_literal() {
        let source = "<?php
use Symfony\\Component\\Form\\FormBuilderInterface;
function build(FormBuilderInterface $builder, array $attributes) {
    $builder->add('cuid', TextType::class, ['read_only' => true, 'attr' => $attributes]);
}";
        assert_rule(&ReadOnlyOptionToAttribute::default(), source, source);
    }

    #[test]
    fn skips_an_unknown_receiver() {
        let source = "<?php
function build($builder) {
    $builder->add('cuid', TextType::class, ['read_only' => true]);
}";
        assert_rule(&ReadOnlyOptionToAttribute::default(), source, source);
    }
}
