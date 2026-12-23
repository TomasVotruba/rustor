//! Moves a `mixed` property type, which PHP 8.0 added, into a `@var` tag - port of Rector's
//! DowngradeMixedTypeTypedPropertyRector.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::{each_class_property, move_property_type_to_doc};
use rustor_base::rule::internal::nodeutil::name_text;

/// Replaces `public mixed $value;` with a `@var mixed` tagged `public $value;`.
#[derive(Default)]
pub struct DowngradeMixedTypeTypedProperty;

impl Rule for DowngradeMixedTypeTypedProperty {
    fn name(&self) -> &'static str {
        "downgrade-mixed-type-typed-property"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["mixed"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        each_class_property(root, &mut |property, class_name| {
            let is_mixed = match &property.r#type {
                Some(type_node @ Node::Name(_)) => name_text(type_node).eq_ignore_ascii_case("mixed"),
                _ => false,
            };
            if is_mixed {
                changed |= move_property_type_to_doc(arena, property, class_name);
            }
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeMixedTypeTypedProperty;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradeMixedTypeTypedProperty, Version::new(8, 4), source, expected);
    }

    #[test]
    fn mixed_typed() {
        check(
            "<?php

class MixedTyped
{
    public mixed $value;
}",
            "<?php

class MixedTyped
{
    /**
     * @var mixed
     */
    public $value;
}",
        );
    }

    #[test]
    fn keeps_existing_var_tag() {
        check(
            "<?php

class MixedTyped
{
    /**
     * @var mixed
     */
    private mixed $prop;
}",
            "<?php

class MixedTyped
{
    /**
     * @var mixed
     */
    private $prop;
}",
        );
    }

    #[test]
    fn skip_other_types() {
        let source = "<?php

class SkipNonMixed
{
    private string $prop;
    private $untyped;
}";
        check(source, source);
    }
}
