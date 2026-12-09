//! Drops the message types argument Symfony 8.2 removed from the SigningSerializer constructor - port of Rector's
//! RemoveSigningSerializerMessageTypesArgumentRector.

use std::collections::HashSet;

use php_parser::ast::Node;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::objecttype::{self, Resolver, Scope};
use rustor_base::rule::internal::paramremove::remove_items;
use rustor_base::rule::internal::symfony::{is_name, plain_arguments};

const SIGNING_SERIALIZER_CLASS: &str = "Symfony\\Component\\Messenger\\Transport\\Serialization\\SigningSerializer";

/// Drops the third positional argument of `new SigningSerializer(...)` when it is proven an array: a literal, or a
/// variable defined only by an `array` parameter or a literal array assignment. The algorithm string that now sits
/// third is left alone.
pub struct RemoveSigningSerializerMessageTypesArgument;

impl Rule for RemoveSigningSerializerMessageTypesArgument {
    fn name(&self) -> &'static str {
        "remove-signing-serializer-message-types-argument"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut found = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, None);
            objecttype::walk(tree, &mut |node, scope| {
                let Node::ExprNew(new_expr) = node else {
                    return;
                };
                let arguments = new_expr.args.as_deref().unwrap_or_default();
                let class = new_expr.class.as_ref().and_then(resolved_name).unwrap_or_default();
                if arguments.len() < 3 || !is_name(class, SIGNING_SERIALIZER_CLASS) || !plain_arguments(arguments) {
                    return;
                }
                if let Node::Argument(argument) = &arguments[2]
                    && argument
                        .expr
                        .as_ref()
                        .is_some_and(|expr| is_array(&resolver, expr, scope))
                {
                    found.insert(node_address(node));
                }
            });
        }
        if found.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            if found.contains(&node_address(node))
                && let Node::ExprNew(new_expr) = node
            {
                remove_items(
                    arena,
                    &mut new_expr.args,
                    &mut new_expr.separator_tkns,
                    &mut new_expr.close_parenthesis_tkn,
                    &[2],
                );
            }
            true
        });
        true
    }
}

fn is_array<'t, 'a>(resolver: &Resolver<'t, 'a, '_>, expr: &Node<'_>, scope: &Scope<'t, 'a>) -> bool {
    if matches!(expr, Node::ExprArray(_)) {
        return true;
    }
    let Node::ExprVariable(variable) = expr else {
        return false;
    };
    let Some(name) = identifier_name(variable.name.as_ref()) else {
        return false;
    };
    if name == "$this" {
        return false;
    }
    let Some((value, parameter)) = resolver.sole_definition(name, scope) else {
        return false;
    };
    let Some(Node::Parameter(parameter)) = parameter else {
        return matches!(value, Some(Node::ExprArray(_)));
    };
    let Some(Node::Identifier(type_name)) = parameter.r#type.as_ref() else {
        return false;
    };
    if !text(type_name.value).eq_ignore_ascii_case("array") {
        return false;
    }
    matches!(parameter.default_value.as_ref(), None | Some(Node::ExprArray(_)))
}

#[cfg(test)]
mod tests {
    use super::RemoveSigningSerializerMessageTypesArgument;
    use rustor_base::testing::assert_rule;

    #[test]
    fn removes_a_literal_and_a_parameter_array() {
        assert_rule(
            &RemoveSigningSerializerMessageTypesArgument,
            "<?php
use Symfony\\Component\\Messenger\\Transport\\Serialization\\SigningSerializer;
function create($serializer, string $signingKey, array $messageTypes) {
    return [
        new SigningSerializer($serializer, $signingKey, ['App\\Message\\SomeMessage']),
        new SigningSerializer($serializer, $signingKey, $messageTypes, 'sha512'),
    ];
}",
            "<?php
use Symfony\\Component\\Messenger\\Transport\\Serialization\\SigningSerializer;
function create($serializer, string $signingKey, array $messageTypes) {
    return [
        new SigningSerializer($serializer, $signingKey),
        new SigningSerializer($serializer, $signingKey, 'sha512'),
    ];
}",
        );
    }

    #[test]
    fn leaves_the_algorithm_and_named_arguments_untouched() {
        let source = "<?php
use Symfony\\Component\\Messenger\\Transport\\Serialization\\SigningSerializer;
new SigningSerializer($serializer, $signingKey, 'sha512', true);
new SigningSerializer($serializer, $signingKey, algorithm: ['App\\Message\\SomeMessage']);";
        assert_rule(&RemoveSigningSerializerMessageTypesArgument, source, source);
    }

    #[test]
    fn leaves_an_untyped_variable_untouched() {
        let source = "<?php
use Symfony\\Component\\Messenger\\Transport\\Serialization\\SigningSerializer;
function create($serializer, $signingKey, $third) {
    return new SigningSerializer($serializer, $signingKey, $third);
}";
        assert_rule(&RemoveSigningSerializerMessageTypesArgument, source, source);
    }
}
