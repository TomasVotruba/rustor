//! Drops the `never` return type of an arrow function, which PHP 8.1 cannot
//! declare there.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::name_text;
use rustor_base::rule::internal::nodewalk::inspect_mut;

/// Removes `: never` from arrow functions.
pub struct DowngradeArrowFunctionNeverReturnType;

impl Rule for DowngradeArrowFunctionNeverReturnType {
    fn name(&self) -> &'static str {
        "downgrade-arrow-function-never-return-type"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["never"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, _context: &FileContext<'a>) -> bool {
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::ExprArrowFunction(arrow) = node
                && let Some(name @ Node::Name(_)) = &arrow.return_type
                && name_text(name).eq_ignore_ascii_case("never")
            {
                arrow.colon_tkn = None;
                arrow.return_type = None;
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

    use super::DowngradeArrowFunctionNeverReturnType;
    use rustor_base::testing::assert_rule_as;

    #[test]
    fn applies() {
        let cases = [
            // drops never from an arrow function
            (
                r#"<?php $callable = fn (): never => throw new \RuntimeException();"#,
                r#"<?php $callable = fn () => throw new \RuntimeException();"#,
            ),
            // drops never from a static arrow function argument
            (
                r#"<?php array_map(static fn (int $item): never => throw new \LogicException(), [1]);"#,
                r#"<?php array_map(static fn (int $item) => throw new \LogicException(), [1]);"#,
            ),
            // leaves closures and functions untouched
            (
                r#"<?php $callable = function (): never { throw new \RuntimeException(); }; function fail(): never { throw new \RuntimeException(); }"#,
                r#"<?php $callable = function (): never { throw new \RuntimeException(); }; function fail(): never { throw new \RuntimeException(); }"#,
            ),
            // leaves other return types untouched
            (
                r#"<?php $callable = fn (): int => 1;"#,
                r#"<?php $callable = fn (): int => 1;"#,
            ),
        ];
        for (source, expected) in cases {
            assert_rule_as(
                &DowngradeArrowFunctionNeverReturnType,
                Version::new(8, 2),
                source,
                expected,
            );
        }
    }
}
