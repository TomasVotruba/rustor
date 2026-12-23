//! Wraps an interpolated string or a magic constant read by offset, which PHP 8.0 allowed, in parentheses
//! older versions parse: `"$str"[0]` becomes `("$str")[0]` - port of Rector's
//! DowngradeDereferenceableOperationRector.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::precedence::wrap;

/// Puts parentheses around an interpolated string or magic constant read by offset.
pub struct DowngradeDereferenceableOperation;

impl Rule for DowngradeDereferenceableOperation {
    fn name(&self) -> &'static str {
        "downgrade-dereferenceable-operation"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["\"", "<<<", "__"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::ExprArrayDimFetch(dim_fetch) = node
                && dim_fetch.dim.is_some()
                && matches!(
                    dim_fetch.var,
                    Some(Node::ScalarEncapsed(_) | Node::ScalarMagicConstant(_))
                )
                && let Some(var) = dim_fetch.var.take()
            {
                dim_fetch.var = Some(wrap(context.arena, var));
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

    use super::DowngradeDereferenceableOperation;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradeDereferenceableOperation, Version::new(8, 4), source, expected);
    }

    #[test]
    fn wraps_an_interpolated_string() {
        check(
            "<?php\n\nfunction getFirstChar(string $str, string $suffix = '')\n{\n    return \"$str$suffix\"[0];\n}",
            "<?php\n\nfunction getFirstChar(string $str, string $suffix = '')\n{\n    return (\"$str$suffix\")[0];\n}",
        );
    }

    #[test]
    fn wraps_an_interpolated_string_in_an_arrow_function() {
        check(
            "<?php $first = fn (string $str) => \"$str\"[0];",
            "<?php $first = fn (string $str) => (\"$str\")[0];",
        );
    }

    #[test]
    fn wraps_a_magic_constant() {
        check(
            "<?php var_dump(__DIR__[0] === '/');",
            "<?php var_dump((__DIR__)[0] === '/');",
        );
    }

    #[test]
    fn wraps_the_innermost_of_nested_offsets_only() {
        check("<?php echo \"$str\"[0][1];", "<?php echo (\"$str\")[0][1];");
    }

    #[test]
    fn skips_plain_string_constant_parentheses_and_append() {
        let source = "<?php\necho \"Foo\"[0];\necho FOO[0];\necho (__FILE__)[0];\necho (\"$str\")[0];\necho $str[0];";
        check(source, source);
    }
}
