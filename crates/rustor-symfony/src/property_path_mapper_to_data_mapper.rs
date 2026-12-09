//! Replaces the PropertyPathMapper Symfony 5.2 deprecated with a DataMapper over a PropertyPathAccessor.

use php_parser::ast::{ExprVariable, IntoNode, Node};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::replace;
use rustor_base::rule::internal::symfony::{is_class_name, new_property_path_data_mapper};

const PROPERTY_PATH_MAPPER_CLASS: &str = "Symfony\\Component\\Form\\Extension\\Core\\DataMapper\\PropertyPathMapper";

/// Turns `new PropertyPathMapper($accessor)` into `new \...\DataMapper(new \...\PropertyPathAccessor($accessor))`.
pub struct PropertyPathMapperToDataMapper;

impl Rule for PropertyPathMapperToDataMapper {
    fn name(&self) -> &'static str {
        "property-path-mapper-to-data-mapper"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        replace(root, &mut |node| {
            let Node::ExprNew(new_mapper) = node else {
                return None;
            };
            if !new_mapper
                .class
                .as_ref()
                .is_some_and(|class| is_class_name(class, PROPERTY_PATH_MAPPER_CLASS))
            {
                return None;
            }
            changed = true;
            let new_mapper = std::mem::replace(node, ExprVariable::default().node(arena));
            match new_property_path_data_mapper(arena, new_mapper) {
                Ok(data_mapper) => Some(data_mapper),
                Err(original) => Some(original),
            }
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::PropertyPathMapperToDataMapper;
    use rustor_base::testing::assert_rule;

    #[test]
    fn wraps_the_accessor_argument() {
        assert_rule(
            &PropertyPathMapperToDataMapper,
            "<?php
use Symfony\\Component\\Form\\Extension\\Core\\DataMapper\\PropertyPathMapper;
use Symfony\\Component\\PropertyAccess\\PropertyAccessor;
return new PropertyPathMapper(new PropertyAccessor());",
            "<?php
use Symfony\\Component\\Form\\Extension\\Core\\DataMapper\\PropertyPathMapper;
use Symfony\\Component\\PropertyAccess\\PropertyAccessor;
return new \\Symfony\\Component\\Form\\Extension\\Core\\DataMapper\\DataMapper(new \\Symfony\\Component\\Form\\Extension\\Core\\DataAccessor\\PropertyPathAccessor(new PropertyAccessor()));",
        );
    }

    #[test]
    fn builds_the_accessor_without_arguments() {
        assert_rule(
            &PropertyPathMapperToDataMapper,
            "<?php
use Symfony\\Component\\Form\\Extension\\Core\\DataMapper\\PropertyPathMapper;
return new PropertyPathMapper;",
            "<?php
use Symfony\\Component\\Form\\Extension\\Core\\DataMapper\\PropertyPathMapper;
return new \\Symfony\\Component\\Form\\Extension\\Core\\DataMapper\\DataMapper(new \\Symfony\\Component\\Form\\Extension\\Core\\DataAccessor\\PropertyPathAccessor());",
        );
    }

    #[test]
    fn leaves_another_class_untouched() {
        let source = "<?php
return new \\Symfony\\Component\\Form\\Extension\\Core\\DataMapper\\DataMapper();";
        assert_rule(&PropertyPathMapperToDataMapper, source, source);
    }
}
