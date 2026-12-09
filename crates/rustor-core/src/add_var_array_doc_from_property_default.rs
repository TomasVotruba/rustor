//! Adds a `@var` array docblock to a private `array` property from its default value: `private array $names =
//! ['Jim', 'Rohn'];` gets `@var string[]`. Only a private property is touched, as a child class cannot assign it
//! a wider value.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::arraydoc::{self, Literals, VarWrites};
use rustor_base::rule::internal::{docclass, localcallee};

pub struct AddVarArrayDocFromPropertyDefault;

impl Rule for AddVarArrayDocFromPropertyDefault {
    fn name(&self) -> &'static str {
        "add-var-array-doc-from-property-default"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let imports = docclass::collect(root);
        let literals = Literals {
            imports: Some(&imports),
            keep_sole_constant: true,
        };
        let mut writes = VarWrites::default();
        let mut changed = false;
        localcallee::each_class(root, &mut |_, class| {
            for property in arraydoc::untyped_array_properties(class) {
                let Some(Node::ExprArray(array)) = property.default else {
                    continue;
                };
                if !property.is_private() {
                    continue;
                }
                if let Some(typ) = literals.array(array) {
                    changed = true;
                    writes.set_var_type(&property, &typ);
                }
            }
        });
        arraydoc::write_var_tags(context.arena, root, &writes);
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn adds_string_list() {
        assert_rule(
            &AddVarArrayDocFromPropertyDefault,
            r#"<?php

final class SomeClass
{
    private array $names = ['Jim', 'Rohn'];
}"#,
            r#"<?php

final class SomeClass
{
    /**
     * @var string[]
     */
    private array $names = ['Jim', 'Rohn'];
}"#,
        );
    }

    #[test]
    fn overrides_a_dummy_array_tag() {
        assert_rule(
            &AddVarArrayDocFromPropertyDefault,
            r#"<?php

final class SomeClass
{
    /**
     * @var array
     */
    private array $names = ['Jim', 'Rohn'];
}"#,
            r#"<?php

final class SomeClass
{
    /**
     * @var string[]
     */
    private array $names = ['Jim', 'Rohn'];
}"#,
        );
    }

    #[test]
    fn keeps_the_int_key_of_nested_arrays() {
        assert_rule(
            &AddVarArrayDocFromPropertyDefault,
            r#"<?php

final class SomeClass
{
    private array $array = [
        'a' => [
            'b' => [
                ['c' => 'e', 'f' => 1],
                ['d' => 2],
            ],
        ],
    ];
}"#,
            r#"<?php

final class SomeClass
{
    /**
     * @var array<string, array<string, array<int, array<string, int|string>>>>
     */
    private array $array = [
        'a' => [
            'b' => [
                ['c' => 'e', 'f' => 1],
                ['d' => 2],
            ],
        ],
    ];
}"#,
        );
    }

    #[test]
    fn widens_empty_nested_arrays_to_mixed() {
        assert_rule(
            &AddVarArrayDocFromPropertyDefault,
            r#"<?php

final class SomeClass
{
    private array $queryParts = [
        'select' => [],
        'from' => [],
    ];
}"#,
            r#"<?php

final class SomeClass
{
    /**
     * @var array<string, mixed[]>
     */
    private array $queryParts = [
        'select' => [],
        'from' => [],
    ];
}"#,
        );
    }

    #[test]
    fn prints_class_strings_of_known_classes() {
        assert_rule(
            &AddVarArrayDocFromPropertyDefault,
            r#"<?php
use DateTime;
use stdClass;
final class SomeClass
{
    private array $dependencies = [stdClass::class, DateTime::class];
}"#,
            r#"<?php
use DateTime;
use stdClass;
final class SomeClass
{
    /**
     * @var array<class-string<\DateTime>|class-string<\stdClass>>
     */
    private array $dependencies = [stdClass::class, DateTime::class];
}"#,
        );
    }

    #[test]
    fn keeps_a_sole_constant() {
        assert_rule(
            &AddVarArrayDocFromPropertyDefault,
            r#"<?php

final class SomeClass
{
    private array $flags = ['enabled' => true];
}"#,
            r#"<?php

final class SomeClass
{
    /**
     * @var array<string, true>
     */
    private array $flags = ['enabled' => true];
}"#,
        );
    }

    #[test]
    fn skips_an_empty_default() {
        let source = r#"<?php

final class SomeClass
{
    private array $names = [];
}"#;
        assert_rule(&AddVarArrayDocFromPropertyDefault, source, source);
    }

    #[test]
    fn skips_a_non_private_property() {
        let source = r#"<?php

final class SomeClass
{
    protected array $names = ['Jim'];
}"#;
        assert_rule(&AddVarArrayDocFromPropertyDefault, source, source);
    }

    #[test]
    fn skips_several_properties_in_one_list() {
        let source = r#"<?php

final class SomeClass
{
    private array $names, $surnames = ['Jim', 'Rohn'];
}"#;
        assert_rule(&AddVarArrayDocFromPropertyDefault, source, source);
    }

    #[test]
    fn skips_an_untyped_property() {
        let source = r#"<?php

final class SomeClass
{
    private $names = ['Jim', 'Rohn'];
}"#;
        assert_rule(&AddVarArrayDocFromPropertyDefault, source, source);
    }

    #[test]
    fn skips_a_useful_tag() {
        let source = r#"<?php

final class SomeClass
{
    /**
     * @var list<string>
     */
    private array $names = ['Jim'];
}"#;
        assert_rule(&AddVarArrayDocFromPropertyDefault, source, source);
    }

    #[test]
    fn skips_a_non_constant_value() {
        let source = r#"<?php

final class SomeClass
{
    private array $names = [PHP_EOL];
}"#;
        assert_rule(&AddVarArrayDocFromPropertyDefault, source, source);
    }
}
