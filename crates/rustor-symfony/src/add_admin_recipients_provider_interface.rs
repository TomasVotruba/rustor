//! Makes a notifier declaring getAdminRecipients() implement the AdminRecipientsProviderInterface Symfony 8.2 reads
//! it through.

use std::sync::Arc;

use php_parser::ast::{Node, StmtClassMethod};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::localcallee;
use rustor_base::rule::internal::nodeutil::{has_modifier, text};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::objecttype::Resolver;
use rustor_base::rule::internal::symfony::{add_implements, each_class};

const NOTIFIER_INTERFACE: &str = "Symfony\\Component\\Notifier\\NotifierInterface";
const ADMIN_RECIPIENTS_PROVIDER_INTERFACE: &str = "Symfony\\Component\\Notifier\\AdminRecipientsProviderInterface";

/// Adds `\Symfony\Component\Notifier\AdminRecipientsProviderInterface` to a NotifierInterface implementation
/// declaring a public `getAdminRecipients(): array`.
#[derive(Default)]
pub struct AddAdminRecipientsProviderInterface {
    class_registry: Option<Arc<Registry>>,
}

impl AddAdminRecipientsProviderInterface {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves parents and interfaces declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        AddAdminRecipientsProviderInterface {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for AddAdminRecipientsProviderInterface {
    fn name(&self) -> &'static str {
        "add-admin-recipients-provider-interface"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut classes = Vec::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            each_class(tree, &mut |class, class_name| {
                if !resolver.is_subtype(class_name, NOTIFIER_INTERFACE)
                    || resolver.is_subtype(class_name, ADMIN_RECIPIENTS_PROVIDER_INTERFACE)
                {
                    return;
                }
                if localcallee::method(class, "getAdminRecipients").is_some_and(fits_interface) {
                    classes.push(std::ptr::from_ref(&class.attributes) as usize);
                }
            });
        }
        if classes.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            let address = node_address(node);
            if let Node::StmtClass(class) = node
                && classes.contains(&address)
            {
                add_implements(context.arena, class, ADMIN_RECIPIENTS_PROVIDER_INTERFACE);
            }
            true
        });
        true
    }
}

/// Whether the method satisfies the interface's `public function getAdminRecipients(): array`.
fn fits_interface(method: &StmtClassMethod<'_>) -> bool {
    if has_modifier(method, "private") || has_modifier(method, "protected") || has_modifier(method, "static") {
        return false;
    }
    let Some(Node::Identifier(return_type)) = method.return_type.as_ref() else {
        return false;
    };
    if !text(return_type.value).eq_ignore_ascii_case("array") {
        return false;
    }
    method.params.iter().flatten().all(|parameter| {
        matches!(parameter, Node::Parameter(parameter)
            if parameter.default_value.is_some() || parameter.variadic_tkn.is_some())
    })
}

#[cfg(test)]
mod tests {
    use super::AddAdminRecipientsProviderInterface;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&AddAdminRecipientsProviderInterface::new(), source, expected);
    }

    #[test]
    fn adds_the_interface_to_a_notifier_with_get_admin_recipients() {
        check(
            "<?php
use Symfony\\Component\\Notifier\\NotifierInterface;
final class SomeNotifier implements NotifierInterface
{
    public function getAdminRecipients(): array
    {
        return [];
    }
}",
            "<?php
use Symfony\\Component\\Notifier\\NotifierInterface;
final class SomeNotifier implements NotifierInterface, \\Symfony\\Component\\Notifier\\AdminRecipientsProviderInterface
{
    public function getAdminRecipients(): array
    {
        return [];
    }
}",
        );
    }

    #[test]
    fn leaves_a_notifier_already_providing_admin_recipients_untouched() {
        let source = "<?php
use Symfony\\Component\\Notifier\\AdminRecipientsProviderInterface;
use Symfony\\Component\\Notifier\\NotifierInterface;
final class SomeNotifier implements NotifierInterface, AdminRecipientsProviderInterface
{
    public function getAdminRecipients(): array
    {
        return [];
    }
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_class_that_is_no_notifier_untouched() {
        let source = "<?php
final class SomeService
{
    public function getAdminRecipients(): array
    {
        return [];
    }
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_method_without_the_array_return_type_or_with_a_required_parameter_untouched() {
        let source = "<?php
use Symfony\\Component\\Notifier\\NotifierInterface;
final class UntypedNotifier implements NotifierInterface
{
    public function getAdminRecipients()
    {
        return [];
    }
}
final class ParameterNotifier implements NotifierInterface
{
    public function getAdminRecipients(string $channel): array
    {
        return [];
    }
}";
        check(source, source);
    }
}
