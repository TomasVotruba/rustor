//! Turns the string parent of a form type into its class reference - port of Rector's FormTypeGetParentRector.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::string_value;
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::symfony::{class_reference, form_type_class};

/// The base class a method returning a type name belongs to.
fn method_parent(method_name: &str) -> Option<&'static str> {
    match method_name.to_lowercase().as_str() {
        "getparent" => Some("Symfony\\Component\\Form\\AbstractType"),
        "getextendedtype" => Some("Symfony\\Component\\Form\\AbstractTypeExtension"),
        _ => None,
    }
}

/// Replaces `return 'collection';` in `getParent()` of a form type, or in `getExtendedType()` of a type extension,
/// with the core type's class.
#[derive(Default)]
pub struct FormTypeGetParent {
    class_registry: Option<Arc<Registry>>,
}

impl FormTypeGetParent {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves form type hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        FormTypeGetParent {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for FormTypeGetParent {
    fn name(&self) -> &'static str {
        "form-type-get-parent"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut classes: HashMap<usize, &'static str> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Node::StmtClass(class) = node else {
                    return;
                };
                for statement in class.stmts.iter().flatten() {
                    let Node::StmtClassMethod(method) = statement else {
                        continue;
                    };
                    let Some(name) = method.name.as_ref().filter(|name| matches!(name, Node::Identifier(_))) else {
                        continue;
                    };
                    let Some(parent) = identifier_name(Some(name)).and_then(method_parent) else {
                        continue;
                    };
                    if !resolver.is_subtype(&scope.class_name, parent) {
                        continue;
                    }
                    inspect(statement, &mut |child| {
                        if let Node::StmtReturn(returned) = child
                            && let Some(class) = returned
                                .expr
                                .as_ref()
                                .and_then(string_value)
                                .and_then(|name| String::from_utf8(name).ok())
                                .and_then(|name| form_type_class(&name))
                        {
                            classes.insert(node_address(child), class);
                        }
                        true
                    });
                }
            });
        }
        if classes.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            let address = node_address(node);
            if let Node::StmtReturn(returned) = node
                && let Some(class) = classes.get(&address)
            {
                returned.expr = Some(class_reference(arena, class, returned.expr.as_ref()));
            }
            true
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::FormTypeGetParent;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&FormTypeGetParent::new(), source, expected);
    }

    #[test]
    fn turns_the_parent_type_name_into_its_class() {
        check(
            "<?php
use Symfony\\Component\\Form\\AbstractType;
class PermissionCollectionType extends AbstractType
{
    public function getName()
    {
        return 'some_name';
    }

    public function getParent()
    {
        return 'collection';
    }
}",
            "<?php
use Symfony\\Component\\Form\\AbstractType;
class PermissionCollectionType extends AbstractType
{
    public function getName()
    {
        return 'some_name';
    }

    public function getParent()
    {
        return \\Symfony\\Component\\Form\\Extension\\Core\\Type\\CollectionType::class;
    }
}",
        );
    }

    #[test]
    fn turns_the_extended_type_of_an_extension_into_its_class() {
        check(
            "<?php
use Symfony\\Component\\Form\\AbstractTypeExtension;
class TypeExtension extends AbstractTypeExtension
{
    public function getExtendedType()
    {
        return 'form';
    }
}",
            "<?php
use Symfony\\Component\\Form\\AbstractTypeExtension;
class TypeExtension extends AbstractTypeExtension
{
    public function getExtendedType()
    {
        return \\Symfony\\Component\\Form\\Extension\\Core\\Type\\FormType::class;
    }
}",
        );
    }

    #[test]
    fn skips_get_extended_type_in_a_form_type() {
        check(
            "<?php
use Symfony\\Component\\Form\\AbstractType;
class SomeType extends AbstractType
{
    public function getExtendedType()
    {
        return 'form';
    }
}",
            "<?php
use Symfony\\Component\\Form\\AbstractType;
class SomeType extends AbstractType
{
    public function getExtendedType()
    {
        return 'form';
    }
}",
        );
    }

    #[test]
    fn skips_a_class_that_is_not_a_form_type() {
        check(
            "<?php
class SomeType
{
    public function getParent()
    {
        return 'collection';
    }
}",
            "<?php
class SomeType
{
    public function getParent()
    {
        return 'collection';
    }
}",
        );
    }
}
