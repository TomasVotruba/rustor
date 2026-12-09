//! Moves the max_length form option into the attr option - port of Rector's MaxLengthSymfonyFormOptionToAttrRector.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::objecttype::{Resolver, walk};
use rustor_base::rule::internal::symfony::{
    find_item, is_instance_of, move_item_under, options_array, options_array_mut,
};

/// Turns `'max_length' => 123` in the options of a form factory or builder `->create()`/`->add()` call into
/// `'attr' => ['maxlength' => 123]`. Rector joins an `attrs` option, not `attr`; this joins `attr` when present, as
/// Symfony reads it, and `attrs` otherwise to match Rector.
#[derive(Default)]
pub struct MaxLengthSymfonyFormOptionToAttr {
    class_registry: Option<Arc<Registry>>,
}

impl MaxLengthSymfonyFormOptionToAttr {
    /// Resolves form classes declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        MaxLengthSymfonyFormOptionToAttr {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for MaxLengthSymfonyFormOptionToAttr {
    fn name(&self) -> &'static str {
        "max-length-symfony-form-option-to-attr"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut moves: HashMap<usize, (usize, &'static str)> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            walk(tree, &mut |node, scope| {
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                let name = identifier_name(call.method.as_ref()).unwrap_or_default();
                if !name.eq_ignore_ascii_case("create") && !name.eq_ignore_ascii_case("add") {
                    return;
                }
                if !call.var.as_ref().is_some_and(|var| {
                    is_instance_of(
                        &resolver,
                        var,
                        scope,
                        &[
                            "Symfony\\Component\\Form\\FormFactoryInterface",
                            "Symfony\\Component\\Form\\FormBuilderInterface",
                        ],
                    )
                }) {
                    return;
                }
                let Some(options) = options_array(call) else {
                    return;
                };
                let Some(index) = find_item(options, "max_length") else {
                    return;
                };
                let key = if find_item(options, "attr").is_none() && find_item(options, "attrs").is_some() {
                    "attrs"
                } else {
                    "attr"
                };
                moves.insert(node_address(node), (index, key));
            });
        }
        if moves.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            let Some(&(index, key)) = moves.get(&node_address(node)) else {
                return true;
            };
            if let Node::ExprMethodCall(call) = node
                && let Some(options) = options_array_mut(call)
            {
                move_item_under(arena, options, index, key, "maxlength");
            }
            true
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::MaxLengthSymfonyFormOptionToAttr;
    use rustor_base::testing::assert_rule;

    #[test]
    fn moves_max_length_of_a_factory_create_call_into_attr() {
        assert_rule(
            &MaxLengthSymfonyFormOptionToAttr::default(),
            r#"<?php
use Symfony\Component\Form\FormFactoryInterface;
function build(FormFactoryInterface $factory) {
    $form = $factory->create('name', 'text', [
        'max_length' => 123,
    ]);
}"#,
            r#"<?php
use Symfony\Component\Form\FormFactoryInterface;
function build(FormFactoryInterface $factory) {
    $form = $factory->create('name', 'text', [
        'attr' => ['maxlength' => 123],
    ]);
}"#,
        );
    }

    #[test]
    fn joins_an_attr_option_already_there() {
        assert_rule(
            &MaxLengthSymfonyFormOptionToAttr::default(),
            r#"<?php
use Symfony\Component\Form\FormBuilderInterface;
function build(FormBuilderInterface $builder) {
    $builder->add('name', 'text', ['max_length' => 123, 'attr' => ['class' => 'wide']]);
}"#,
            r#"<?php
use Symfony\Component\Form\FormBuilderInterface;
function build(FormBuilderInterface $builder) {
    $builder->add('name', 'text', ['attr' => ['class' => 'wide', 'maxlength' => 123]]);
}"#,
        );
    }

    #[test]
    fn skips_a_form_call_without_max_length() {
        assert_rule(
            &MaxLengthSymfonyFormOptionToAttr::default(),
            r#"<?php
use Symfony\Component\Form\FormBuilderInterface;
function build(FormBuilderInterface $builder) {
    $builder->add('name', 'text', ['label' => 'Name']);
}"#,
            r#"<?php
use Symfony\Component\Form\FormBuilderInterface;
function build(FormBuilderInterface $builder) {
    $builder->add('name', 'text', ['label' => 'Name']);
}"#,
        );
    }

    #[test]
    fn skips_an_unknown_receiver() {
        assert_rule(
            &MaxLengthSymfonyFormOptionToAttr::default(),
            r#"<?php
function build($factory) {
    $factory->create('name', 'text', ['max_length' => 123]);
}"#,
            r#"<?php
function build($factory) {
    $factory->create('name', 'text', ['max_length' => 123]);
}"#,
        );
    }
}
