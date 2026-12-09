//! Renames the form options Symfony 3 renamed - port of Rector's OptionNameRector.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::symfony::{array_item_key, is_form_add_call, options_array, rename_key};

const RENAMED_OPTIONS: &[(&str, &str)] = &[("precision", "scale"), ("virtual", "inherit_data")];

/// Renames `precision` to `scale` and `virtual` to `inherit_data` in the options array of a form `->add()` call.
#[derive(Default)]
pub struct OptionName {
    class_registry: Option<Arc<Registry>>,
}

impl OptionName {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves form builder classes declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        OptionName {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for OptionName {
    fn name(&self) -> &'static str {
        "symfony-option-name"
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
                if !is_form_add_call(call, &resolver, scope) {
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
    use super::OptionName;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&OptionName::new(), source, expected);
    }

    #[test]
    fn renames_precision_to_scale() {
        check(
            r#"<?php
use Symfony\Component\Form\FormBuilderInterface;
class RegistrationFormType
{
    public function buildForm(FormBuilderInterface $builder, array $options)
    {
        $builder->add('price', 'text', array(
            'label' => 'form.price',
            'precision' => 3,
        ));
    }
}"#,
            r#"<?php
use Symfony\Component\Form\FormBuilderInterface;
class RegistrationFormType
{
    public function buildForm(FormBuilderInterface $builder, array $options)
    {
        $builder->add('price', 'text', array(
            'label' => 'form.price',
            'scale' => 3,
        ));
    }
}"#,
        );
    }

    #[test]
    fn renames_virtual_to_inherit_data_on_a_class_implementing_the_builder() {
        check(
            r#"<?php
namespace Symfony\Component\Form;
class FormBuilder implements FormBuilderInterface {}
function build(FormBuilder $builder) {
    $builder->add('address', 'text', ['virtual' => true]);
}"#,
            r#"<?php
namespace Symfony\Component\Form;
class FormBuilder implements FormBuilderInterface {}
function build(FormBuilder $builder) {
    $builder->add('address', 'text', ['inherit_data' => true]);
}"#,
        );
    }

    #[test]
    fn skips_a_receiver_not_proven_to_be_a_form_builder() {
        check(
            r#"<?php
function build($builder) {
    $builder->add('price', 'text', ['precision' => 3]);
}"#,
            r#"<?php
function build($builder) {
    $builder->add('price', 'text', ['precision' => 3]);
}"#,
        );
    }

    #[test]
    fn skips_options_already_renamed() {
        check(
            r#"<?php
use Symfony\Component\Form\FormBuilderInterface;
function build(FormBuilderInterface $builder) {
    $builder->add('price', 'text', ['scale' => 3]);
}"#,
            r#"<?php
use Symfony\Component\Form\FormBuilderInterface;
function build(FormBuilderInterface $builder) {
    $builder->add('price', 'text', ['scale' => 3]);
}"#,
        );
    }
}
