//! Drops the return type of `__clone()`, which PHP 8.0 allowed only as `void` and earlier versions reject.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect_mut;

/// Removes the return type declaration from every `__clone()` method.
pub struct RemoveReturnTypeFromClone;

impl Rule for RemoveReturnTypeFromClone {
    fn name(&self) -> &'static str {
        "downgrade-remove-return-type-from-clone"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["__clone"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, _context: &FileContext<'a>) -> bool {
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClassMethod(method) = node else {
                return true;
            };
            if method.return_type.is_none() {
                return true;
            }
            if identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("__clone")) {
                method.return_type = None;
                method.colon_tkn = None;
                changed = true;
            }
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::RemoveReturnTypeFromClone;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&RemoveReturnTypeFromClone, Version::new(8, 0), source, expected);
    }

    #[test]
    fn removes_the_void_return_type_of_clone() {
        check(
            "<?php\nfinal class SomeClass\n{\n    public function __clone(): void\n    {\n    }\n}",
            "<?php\nfinal class SomeClass\n{\n    public function __clone()\n    {\n    }\n}",
        );
    }

    #[test]
    fn matches_the_method_name_in_any_case() {
        check(
            "<?php\ntrait SomeTrait\n{\n    public function __CLONE(): void {}\n}",
            "<?php\ntrait SomeTrait\n{\n    public function __CLONE() {}\n}",
        );
    }

    #[test]
    fn keeps_return_types_of_other_methods() {
        check(
            "<?php\nclass SomeClass\n{\n    public function copy(): void {}\n    public function __clone() {}\n}",
            "<?php\nclass SomeClass\n{\n    public function copy(): void {}\n    public function __clone() {}\n}",
        );
    }
}
