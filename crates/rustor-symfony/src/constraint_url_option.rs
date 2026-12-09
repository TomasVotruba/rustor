//! Turns `'checkDNS' => true` of a Url constraint into `Url::CHECK_DNS_TYPE_ANY`.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{ExprNew, Node};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::string_value;
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::funccall::is_constant;
use rustor_base::rule::internal::nodewalk::replace;
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::snippet;
use rustor_base::rule::internal::symfony::is_instance_of_across_assignments;

const URL_CONSTRAINT: &str = "Symfony\\Component\\Validator\\Constraints\\Url";

/// Rewrites the checkDNS option of `new Url([...])`.
#[derive(Default)]
pub struct ConstraintUrlOption {
    class_registry: Option<Arc<Registry>>,
}

impl ConstraintUrlOption {
    /// Proves Url subclasses declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        ConstraintUrlOption {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for ConstraintUrlOption {
    fn name(&self) -> &'static str {
        "symfony-constraint-url-option"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut replacements: HashMap<usize, Node<'a>> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Node::ExprNew(new_expr) = node else {
                    return;
                };
                if !is_instance_of_across_assignments(&resolver, node, scope, &[URL_CONSTRAINT]) {
                    return;
                }
                let Some(value) = check_dns_value(new_expr) else {
                    return;
                };
                if !is_constant(value, "true") {
                    return;
                }
                let Some(constant) =
                    snippet::parse_expression(arena, &format!("\\{URL_CONSTRAINT}::CHECK_DNS_TYPE_ANY"))
                else {
                    return;
                };
                replacements.insert(node_address(value), snippet::replacement(arena, constant, value));
            });
        }
        if replacements.is_empty() {
            return false;
        }
        replace(root, &mut |node| replacements.remove(&node_address(node)));
        true
    }
}

/// The value of the first checkDNS item of an array argument.
fn check_dns_value<'t, 'a>(new_expr: &'t ExprNew<'a>) -> Option<&'t Node<'a>> {
    for argument in new_expr.args.iter().flatten() {
        let Node::Argument(argument) = argument else {
            continue;
        };
        let Some(Node::ExprArray(array)) = argument.expr.as_ref() else {
            continue;
        };
        for item in array.items.iter().flatten() {
            let Node::ExprArrayItem(item) = item else {
                continue;
            };
            let Some(key) = item.key.as_ref() else {
                continue;
            };
            if string_value(key).as_deref() != Some(b"checkDNS".as_slice()) {
                continue;
            }
            return item.val.as_ref();
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn turns_check_dns_true_into_the_constant() {
        assert_rule(
            &ConstraintUrlOption::default(),
            "<?php
use Symfony\\Component\\Validator\\Constraints\\Url;
$constraint = new Url(['checkDNS' => true]);",
            "<?php
use Symfony\\Component\\Validator\\Constraints\\Url;
$constraint = new Url(['checkDNS' => \\Symfony\\Component\\Validator\\Constraints\\Url::CHECK_DNS_TYPE_ANY]);",
        );
    }

    #[test]
    fn leaves_check_dns_false_untouched() {
        let source = "<?php
use Symfony\\Component\\Validator\\Constraints\\Url;
$constraint = new Url(['checkDNS' => false]);";
        assert_rule(&ConstraintUrlOption::default(), source, source);
    }

    #[test]
    fn leaves_another_url_class_untouched() {
        let source = "<?php
namespace App;
$constraint = new Url(['checkDNS' => true]);";
        assert_rule(&ConstraintUrlOption::default(), source, source);
    }
}
