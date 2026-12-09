//! Keeps the http default protocol of a UrlType form field, which Symfony 8.0 drops.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::Node;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::positional_arguments;
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::symfony::{
    append_argument, append_option, is_form_add_call, lacks_option, new_array_item, new_short_array, options_array_mut,
    single_quoted_string,
};

const URL_TYPE_CLASS: &str = "Symfony\\Component\\Form\\Extension\\Core\\Type\\UrlType";
const DEFAULT_PROTOCOL: &str = "default_protocol";

/// What a matched call gets.
#[derive(Clone, Copy)]
enum Change {
    /// A new options array argument.
    OptionsArgument,
    /// The option added to its literal options array.
    Option,
}

/// Turns `$builder->add('website', UrlType::class)` into
/// `$builder->add('website', UrlType::class, ['default_protocol' => 'http'])`, adding the option to a literal options
/// array that lacks it.
#[derive(Default)]
pub struct AddDefaultProtocolToUrlType {
    class_registry: Option<Arc<Registry>>,
}

impl AddDefaultProtocolToUrlType {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves form builder classes declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        AddDefaultProtocolToUrlType {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for AddDefaultProtocolToUrlType {
    fn name(&self) -> &'static str {
        "add-default-protocol-to-url-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changes: HashMap<usize, Change> = HashMap::new();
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
                let Some(arguments) = positional_arguments(call.args.as_deref().unwrap_or_default()) else {
                    return;
                };
                if !arguments[1].expr.as_ref().is_some_and(is_url_type) {
                    return;
                }
                if arguments.len() == 2 {
                    changes.insert(node_address(node), Change::OptionsArgument);
                    return;
                }
                let Some(Node::ExprArray(options)) = arguments[2].expr.as_ref() else {
                    return;
                };
                if lacks_option(options, DEFAULT_PROTOCOL) {
                    changes.insert(node_address(node), Change::Option);
                }
            });
        }
        if changes.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            let address = node_address(node);
            let Node::ExprMethodCall(call) = node else {
                return true;
            };
            match changes.get(&address) {
                Some(Change::OptionsArgument) => {
                    let item = new_array_item(arena, DEFAULT_PROTOCOL, single_quoted_string(arena, "http"));
                    let options = new_short_array(arena, vec![item]);
                    append_argument(arena, &mut call.args, &mut call.separator_tkns, options);
                }
                Some(Change::Option) => {
                    if let Some(options) = options_array_mut(call) {
                        append_option(arena, options, DEFAULT_PROTOCOL, single_quoted_string(arena, "http"));
                    }
                }
                None => {}
            }
            true
        });
        true
    }
}

/// Whether the form type is `UrlType::class`.
fn is_url_type(expr: &Node<'_>) -> bool {
    let Node::ExprClassConstFetch(fetch) = expr else {
        return false;
    };
    let resolved = fetch.class.as_ref().and_then(resolved_name).unwrap_or_default();
    identifier_name(fetch.r#const.as_ref()).is_some_and(|constant| constant.eq_ignore_ascii_case("class"))
        && resolved
            .strip_prefix('\\')
            .unwrap_or(resolved)
            .eq_ignore_ascii_case(URL_TYPE_CLASS)
}

#[cfg(test)]
mod tests {
    use super::AddDefaultProtocolToUrlType;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&AddDefaultProtocolToUrlType::new(), source, expected);
    }

    #[test]
    fn adds_the_http_default_protocol_to_url_type_fields() {
        check(
            "<?php
use Symfony\\Component\\Form\\AbstractType;
use Symfony\\Component\\Form\\Extension\\Core\\Type\\UrlType;
use Symfony\\Component\\Form\\FormBuilderInterface;
final class UrlTypeForm extends AbstractType
{
    public function buildForm(FormBuilderInterface $builder, array $options): void
    {
        $builder->add('website', UrlType::class, [
            'required' => false,
        ]);
        $builder->add('blog', UrlType::class);
        $builder->add('homepage', UrlType::class, []);
        $builder->add('shop', UrlType::class, ['required' => false]);
    }
}",
            "<?php
use Symfony\\Component\\Form\\AbstractType;
use Symfony\\Component\\Form\\Extension\\Core\\Type\\UrlType;
use Symfony\\Component\\Form\\FormBuilderInterface;
final class UrlTypeForm extends AbstractType
{
    public function buildForm(FormBuilderInterface $builder, array $options): void
    {
        $builder->add('website', UrlType::class, [
            'required' => false,
            'default_protocol' => 'http',
        ]);
        $builder->add('blog', UrlType::class, ['default_protocol' => 'http']);
        $builder->add('homepage', UrlType::class, ['default_protocol' => 'http']);
        $builder->add('shop', UrlType::class, ['required' => false, 'default_protocol' => 'http']);
    }
}",
        );
    }

    #[test]
    fn leaves_set_protocols_computed_options_and_other_types_untouched() {
        let source = "<?php
use Symfony\\Component\\Form\\Extension\\Core\\Type\\TextType;
use Symfony\\Component\\Form\\Extension\\Core\\Type\\UrlType;
use Symfony\\Component\\Form\\FormBuilderInterface;
function build(FormBuilderInterface $builder, array $options, string $key): void
{
    $builder->add('website', UrlType::class, ['default_protocol' => null]);
    $builder->add('blog', UrlType::class, $options['url_options']);
    $builder->add('shop', UrlType::class, [$key => 'https']);
    $builder->add('name', TextType::class);
}";
        check(source, source);
    }

    #[test]
    fn leaves_an_add_call_on_an_unknown_object_untouched() {
        let source = "<?php
use Symfony\\Component\\Form\\Extension\\Core\\Type\\UrlType;
$builder->add('website', UrlType::class);";
        check(source, source);
    }
}
