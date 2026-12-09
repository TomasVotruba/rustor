//! Moves the annotation reader that ValidatorBuilder::enableAnnotationMapping() took until Symfony 5.2 to
//! setDoctrineAnnotationReader().

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{ExprVariable, IntoNode, Node};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{replace, set_leading_trivia};
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::snippet::parse_expression;
use rustor_base::rule::internal::symfony::is_instance_of;

const VALIDATOR_BUILDER_CLASS: &str = "Symfony\\Component\\Validator\\ValidatorBuilder";
const READER_INTERFACE: &str = "Doctrine\\Common\\Annotations\\Reader";

/// Turns `$builder->enableAnnotationMapping($reader)` into
/// `$builder->enableAnnotationMapping(true)->setDoctrineAnnotationReader($reader)`.
///
/// Only a receiver proven a ValidatorBuilder and an argument proven a Reader change.
#[derive(Default)]
pub struct ValidatorBuilderEnableAnnotationMapping {
    class_registry: Option<Arc<Registry>>,
}

impl ValidatorBuilderEnableAnnotationMapping {
    /// Proves receivers and arguments through project classes.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        ValidatorBuilderEnableAnnotationMapping {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for ValidatorBuilderEnableAnnotationMapping {
    fn name(&self) -> &'static str {
        "validator-builder-enable-annotation-mapping"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut calls: HashSet<usize> = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                let arguments = call.args.as_deref().unwrap_or_default();
                if arguments.len() != 1
                    || !identifier_name(call.method.as_ref())
                        .is_some_and(|name| name.eq_ignore_ascii_case("enableAnnotationMapping"))
                {
                    return;
                }
                let Some(Node::Argument(argument)) = arguments.first() else {
                    return;
                };
                let Some(expr) = argument.expr.as_ref() else {
                    return;
                };
                if argument.name.is_some() || argument.variadic_tkn.is_some() {
                    return;
                }
                if call
                    .var
                    .as_ref()
                    .is_some_and(|var| is_instance_of(&resolver, var, scope, &[VALIDATOR_BUILDER_CLASS]))
                    && is_instance_of(&resolver, expr, scope, &[READER_INTERFACE])
                {
                    calls.insert(node_address(node));
                }
            });
        }
        if calls.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        replace(root, &mut |node| {
            if !calls.remove(&node_address(node)) {
                return None;
            }
            let enabled = parse_expression(arena, "true")?;
            let mut setter = parse_expression(arena, "$builder->setDoctrineAnnotationReader($reader)")?;
            let Node::ExprMethodCall(call) = node else {
                return None;
            };
            let Some(Node::Argument(argument)) = call.args.as_mut().and_then(|arguments| arguments.first_mut()) else {
                return None;
            };
            changed = true;
            let mut reader = argument.expr.replace(enabled)?;
            set_leading_trivia(arena, &mut reader, None);
            let Node::ExprMethodCall(setter_call) = &mut setter else {
                return None;
            };
            if let Some(Node::Argument(setter_argument)) =
                setter_call.args.as_mut().and_then(|arguments| arguments.first_mut())
            {
                setter_argument.expr = Some(reader);
            }
            setter_call.var = Some(std::mem::replace(node, ExprVariable::default().node(arena)));
            Some(setter)
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::ValidatorBuilderEnableAnnotationMapping;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&ValidatorBuilderEnableAnnotationMapping::default(), source, expected);
    }

    #[test]
    fn moves_the_reader_to_its_setter() {
        check(
            r#"<?php
use Doctrine\Common\Annotations\Reader;
use Symfony\Component\Validator\ValidatorBuilder;
function run(ValidatorBuilder $builder, Reader $reader) {
    $builder->enableAnnotationMapping($reader);
}"#,
            r#"<?php
use Doctrine\Common\Annotations\Reader;
use Symfony\Component\Validator\ValidatorBuilder;
function run(ValidatorBuilder $builder, Reader $reader) {
    $builder->enableAnnotationMapping(true)->setDoctrineAnnotationReader($reader);
}"#,
        );
    }

    #[test]
    fn leaves_a_bool_and_an_unproven_reader_untouched() {
        let source = r#"<?php
use Symfony\Component\Validator\ValidatorBuilder;
function run(ValidatorBuilder $builder, $variable) {
    $builder->enableAnnotationMapping(true);
    $builder->enableAnnotationMapping($variable);
}"#;
        check(source, source);
    }
}
