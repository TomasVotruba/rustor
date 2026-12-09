//! Turns a string form type into its class reference - port of Rector's StringFormTypeToClassRector.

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
    class_reference, form_type_class, is_form_add_call, positional_argument, positional_argument_mut,
};
use rustor_base::servicemap::ServiceMap;

/// Replaces `$builder->add('name', 'text')` with `$builder->add('name', \...\TextType::class)`.
///
/// Besides the core type names, a custom type is known by the alias of its `form.type` tag in the Symfony
/// container XML.
#[derive(Default)]
pub struct StringFormTypeToClass {
    class_registry: Option<Arc<Registry>>,
    service_map: Option<Arc<ServiceMap>>,
}

impl StringFormTypeToClass {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves form builder classes declared in other files, and custom form types aliased in the container.
    pub fn with_registry(class_registry: Option<Arc<Registry>>, service_map: Option<Arc<ServiceMap>>) -> Self {
        StringFormTypeToClass {
            class_registry,
            service_map,
        }
    }

    /// Maps the alias of each `form.type` tagged service to its class; a custom alias wins over a core name, as in
    /// Rector.
    fn custom_form_types(&self) -> HashMap<String, String> {
        let mut class_by_alias = HashMap::new();
        let Some(service_map) = self.service_map.as_deref() else {
            return class_by_alias;
        };
        for service in service_map.services_by_tag("form.type") {
            let Some(tag) = service.tag("form.type") else {
                continue;
            };
            for attribute in &tag.data {
                if attribute.name == "alias" && !service.class.is_empty() {
                    class_by_alias.insert(attribute.value.clone(), service.class.clone());
                }
            }
        }
        class_by_alias
    }
}

impl Rule for StringFormTypeToClass {
    fn name(&self) -> &'static str {
        "string-form-type-to-class"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let custom_types = self.custom_form_types();
        let mut classes: HashMap<usize, String> = HashMap::new();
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
                let Some(name) = positional_argument(call.args.as_deref().unwrap_or_default(), 1)
                    .and_then(|argument| argument.expr.as_ref())
                    .and_then(string_value)
                else {
                    return;
                };
                let name = String::from_utf8_lossy(&name).into_owned();
                if let Some(class) = custom_types.get(name.strip_prefix("form.type.").unwrap_or(&name)) {
                    classes.insert(node_address(node), class.clone());
                    return;
                }
                if let Some(class) = form_type_class(&name) {
                    classes.insert(node_address(node), class.to_string());
                }
            });
        }
        if classes.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Some(class) = classes.get(&node_address(node)) else {
                return true;
            };
            if let Node::ExprMethodCall(call) = node
                && let Some(argument) = positional_argument_mut(call.args.as_deref_mut().unwrap_or_default(), 1)
            {
                let replaced = argument.expr.take();
                argument.expr = Some(class_reference(arena, class, replaced.as_ref()));
                changed = true;
            }
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::StringFormTypeToClass;
    use rustor_base::servicemap::ServiceMap;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&StringFormTypeToClass::new(), source, expected);
    }

    #[test]
    fn apply_with_container() {
        let service_map = ServiceMap::parse(
            r#"<container><services>
    <service id="vich_uploader.form.type.image" class="Vich\UploaderBundle\Form\Type\VichImageType">
        <tag name="form.type" alias="vich_image"/>
    </service>
</services></container>"#,
        )
        .expect("container parses");
        assert_rule(
            &StringFormTypeToClass::with_registry(None, Some(Arc::new(service_map))),
            r#"<?php
use Symfony\Component\Form\FormBuilderInterface;
function build(FormBuilderInterface $builder) {
    $builder->add('image', 'vich_image');
    $builder->add('other', 'unknown_image');
}"#,
            r#"<?php
use Symfony\Component\Form\FormBuilderInterface;
function build(FormBuilderInterface $builder) {
    $builder->add('image', \Vich\UploaderBundle\Form\Type\VichImageType::class);
    $builder->add('other', 'unknown_image');
}"#,
        );
    }

    #[test]
    fn turns_a_core_type_name_into_its_class() {
        check(
            r#"<?php
use Symfony\Component\Form\FormBuilderInterface;
function build(FormBuilderInterface $builder) {
    $builder->add('task', 'text');
}"#,
            r#"<?php
use Symfony\Component\Form\FormBuilderInterface;
function build(FormBuilderInterface $builder) {
    $builder->add('task', \Symfony\Component\Form\Extension\Core\Type\TextType::class);
}"#,
        );
    }

    #[test]
    fn drops_the_form_type_prefix() {
        check(
            r#"<?php
use Symfony\Component\Form\FormBuilderInterface;
function build(FormBuilderInterface $builder) {
    $builder->add('task', 'form.type.choice', ['label' => 'Task']);
}"#,
            r#"<?php
use Symfony\Component\Form\FormBuilderInterface;
function build(FormBuilderInterface $builder) {
    $builder->add('task', \Symfony\Component\Form\Extension\Core\Type\ChoiceType::class, ['label' => 'Task']);
}"#,
        );
    }

    #[test]
    fn skips_a_custom_type_name_only_the_container_knows() {
        check(
            r#"<?php
use Symfony\Component\Form\FormBuilderInterface;
function build(FormBuilderInterface $builder) {
    $builder->add('task', 'app_custom');
}"#,
            r#"<?php
use Symfony\Component\Form\FormBuilderInterface;
function build(FormBuilderInterface $builder) {
    $builder->add('task', 'app_custom');
}"#,
        );
    }

    #[test]
    fn skips_an_unknown_receiver() {
        check(
            r#"<?php
function build($builder) {
    $builder->add('task', 'text');
}"#,
            r#"<?php
function build($builder) {
    $builder->add('task', 'text');
}"#,
        );
    }
}
