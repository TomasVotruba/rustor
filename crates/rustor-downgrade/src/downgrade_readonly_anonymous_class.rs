//! Moves the readonly modifier of an anonymous class onto its properties and promoted parameters, as PHP before
//! 8.2 cannot declare a readonly class.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::downgrade_readonly_class;
use rustor_base::rule::internal::nodewalk::inspect_mut;

/// Replaces a readonly anonymous class with readonly members.
#[derive(Default)]
pub struct DowngradeReadonlyAnonymousClass;

impl Rule for DowngradeReadonlyAnonymousClass {
    fn name(&self) -> &'static str {
        "downgrade-readonly-anonymous-class"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["readonly"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClass(class) = node
                && class.name.is_none()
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

    use super::DowngradeReadonlyAnonymousClass;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradeReadonlyAnonymousClass, Version::new(8, 3), source, expected);
    }

    #[test]
    fn moves_readonly_onto_the_properties_of_an_anonymous_class() {
        check(
            "<?php $object = new readonly class { public string $foo; };",
            "<?php $object = new class { public readonly string $foo; };",
        );
    }

    #[test]
    fn handles_a_parenthesised_anonymous_class() {
        check(
            "<?php (new readonly class { public function __construct(private int $id) {} });",
            "<?php (new class { public function __construct(private readonly int $id) {} });",
        );
    }

    #[test]
    fn skips_a_named_class() {
        let source = "<?php final readonly class SomeClass { public string $foo; }";
        check(source, source);
    }
}
