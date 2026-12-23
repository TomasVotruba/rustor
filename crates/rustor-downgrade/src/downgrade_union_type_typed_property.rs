//! Moves a union property type, which PHP 8.0 added, into a `@var` tag - port of Rector's
//! DowngradeUnionTypeTypedPropertyRector.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::{each_class_property, move_property_type_to_doc};

/// Replaces a union property type with a `@var` tag.
pub struct DowngradeUnionTypeTypedProperty;

impl Rule for DowngradeUnionTypeTypedProperty {
    fn name(&self) -> &'static str {
        "downgrade-union-type-typed-property"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["|"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        each_class_property(root, &mut |property, class_name| {
            if matches!(property.r#type, Some(Node::Union(_))) {
                changed |= move_property_type_to_doc(arena, property, class_name);
            }
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeUnionTypeTypedProperty;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradeUnionTypeTypedProperty, Version::new(8, 4), source, expected);
    }

    #[test]
    fn union_typed() {
        check(
            "<?php

class Fixture
{
    public int|string $value;
}",
            "<?php

class Fixture
{
    /**
     * @var int|string
     */
    public $value;
}",
        );
    }

    #[test]
    fn sorts_members_with_false_and_null_last() {
        check(
            "<?php

namespace App;

class Foo
{
    private null|Foo|false|Bar $prop;
}",
            "<?php

namespace App;

class Foo
{
    /**
     * @var \\App\\Bar|\\App\\Foo|false|null
     */
    private $prop;
}",
        );
    }

    #[test]
    fn skip_nullable_and_single_types() {
        check(
            "<?php

class Fixture
{
    public ?int $value;
    public string $name;
}",
            "<?php

class Fixture
{
    public ?int $value;
    public string $name;
}",
        );
    }
}
