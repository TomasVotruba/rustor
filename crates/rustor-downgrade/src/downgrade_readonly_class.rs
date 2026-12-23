//! Moves the readonly modifier of a class onto its properties and promoted parameters, as PHP before 8.2 cannot
//! declare a readonly class.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::downgrade_readonly_class;
use rustor_base::rule::internal::nodewalk::inspect_mut;

/// Replaces a readonly class with readonly members.
#[derive(Default)]
pub struct DowngradeReadonlyClass;

impl Rule for DowngradeReadonlyClass {
    fn name(&self) -> &'static str {
        "downgrade-readonly-class"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["readonly"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClass(class) = node
                && class.name.is_some()
            {
                changed |= downgrade_readonly_class(context.arena, class);
            }
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeReadonlyClass;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradeReadonlyClass, Version::new(8, 3), source, expected);
    }

    #[test]
    fn moves_readonly_onto_properties_and_promoted_parameters() {
        check(
            "<?php final readonly class SomeClass { private string $foo; public function __construct(private string $bar, string $plain) {} }",
            "<?php final class SomeClass { private readonly string $foo; public function __construct(private readonly string $bar, string $plain) {} }",
        );
    }

    #[test]
    fn hands_a_leading_docblock_to_the_class_keyword() {
        check(
            "<?php
/** Some class. */
readonly class SomeClass
{
    public string $foo;
}",
            "<?php
/** Some class. */
class SomeClass
{
    public readonly string $foo;
}",
        );
    }

    #[test]
    fn skips_static_properties() {
        check(
            "<?php final readonly class SomeClass { public static string $foo; }",
            "<?php final class SomeClass { public static string $foo; }",
        );
    }

    #[test]
    fn skips_an_anonymous_class() {
        let source = "<?php $object = new readonly class { public string $foo; };";
        check(source, source);
    }

    #[test]
    fn skips_a_class_that_is_not_readonly() {
        let source = "<?php final class SomeClass { public string $foo; }";
        check(source, source);
    }
}
