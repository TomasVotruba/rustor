//! Replaces the PropertyPathMapper Symfony 5.2 deprecated, passed to a form builder's setDataMapper(), with a
//! DataMapper over a PropertyPathAccessor.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::symfony::{
    is_class_name, is_identifier, is_instance_of, new_property_path_data_mapper,
};

const PROPERTY_PATH_MAPPER_CLASS: &str = "Symfony\\Component\\Form\\Extension\\Core\\DataMapper\\PropertyPathMapper";

/// FormConfigBuilderInterface and the Symfony types known to implement it.
const BUILDER_CLASSES: &[&str] = &[
    "Symfony\\Component\\Form\\FormConfigBuilderInterface",
    "Symfony\\Component\\Form\\FormBuilderInterface",
    "Symfony\\Component\\Form\\FormConfigBuilder",
    "Symfony\\Component\\Form\\FormBuilder",
];

/// Turns `$builder->setDataMapper(new PropertyPathMapper())` into
/// `$builder->setDataMapper(new \...\DataMapper(new \...\PropertyPathAccessor()))`.
///
/// Only a receiver proven a form config builder and a PropertyPathMapper created in place change - Rector replaces
/// any argument it cannot prove a data mapper.
#[derive(Default)]
pub struct FormBuilderSetDataMapper {
    class_registry: Option<Arc<Registry>>,
}

impl FormBuilderSetDataMapper {
    pub fn new() -> Self {
        Self::default()
    }

    /// Proves receivers through project classes.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        FormBuilderSetDataMapper {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for FormBuilderSetDataMapper {
    fn name(&self) -> &'static str {
        "form-builder-set-data-mapper"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut arguments: HashSet<usize> = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                let call_arguments = call.args.as_deref().unwrap_or_default();
                if call_arguments.len() != 1 || !is_identifier(call.method.as_ref(), "setDataMapper") {
                    return;
                }
                let Node::Argument(argument) = &call_arguments[0] else {
                    return;
                };
                if argument.variadic_tkn.is_some() {
                    return;
                }
                let Some(Node::ExprNew(new_mapper)) = argument.expr.as_ref() else {
                    return;
                };
                if !new_mapper
                    .class
                    .as_ref()
                    .is_some_and(|class| is_class_name(class, PROPERTY_PATH_MAPPER_CLASS))
                {
                    return;
                }
                if call
                    .var
                    .as_ref()
                    .is_some_and(|receiver| is_instance_of(&resolver, receiver, scope, BUILDER_CLASSES))
                {
                    arguments.insert(node_address(&call_arguments[0]));
                }
            });
        }
        if arguments.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let address = node_address(node);
            if let Node::Argument(argument) = node
                && arguments.contains(&address)
                && let Some(expr) = argument.expr.take()
            {
                argument.expr = Some(match new_property_path_data_mapper(arena, expr) {
                    Ok(data_mapper) => {
                        changed = true;
                        data_mapper
                    }
                    Err(expr) => expr,
                });
            }
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::FormBuilderSetDataMapper;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&FormBuilderSetDataMapper::new(), source, expected);
    }

    #[test]
    fn replaces_the_property_path_mapper() {
        check(
            "<?php
use Symfony\\Component\\Form\\Extension\\Core\\DataMapper\\PropertyPathMapper;
use Symfony\\Component\\Form\\FormConfigBuilderInterface;
function run(FormConfigBuilderInterface $builder) {
    $builder->setDataMapper(new PropertyPathMapper());
}",
            "<?php
use Symfony\\Component\\Form\\Extension\\Core\\DataMapper\\PropertyPathMapper;
use Symfony\\Component\\Form\\FormConfigBuilderInterface;
function run(FormConfigBuilderInterface $builder) {
    $builder->setDataMapper(new \\Symfony\\Component\\Form\\Extension\\Core\\DataMapper\\DataMapper(new \\Symfony\\Component\\Form\\Extension\\Core\\DataAccessor\\PropertyPathAccessor()));
}",
        );
    }

    #[test]
    fn leaves_another_data_mapper_and_an_unproven_builder_untouched() {
        check(
            "<?php
use Symfony\\Component\\Form\\Extension\\Core\\DataMapper\\PropertyPathMapper;
use Symfony\\Component\\Form\\FormBuilderInterface;
function run(FormBuilderInterface $builder, $other) {
    $builder->setDataMapper($this);
    $other->setDataMapper(new PropertyPathMapper());
}",
            "<?php
use Symfony\\Component\\Form\\Extension\\Core\\DataMapper\\PropertyPathMapper;
use Symfony\\Component\\Form\\FormBuilderInterface;
function run(FormBuilderInterface $builder, $other) {
    $builder->setDataMapper($this);
    $other->setDataMapper(new PropertyPathMapper());
}",
        );
    }
}
