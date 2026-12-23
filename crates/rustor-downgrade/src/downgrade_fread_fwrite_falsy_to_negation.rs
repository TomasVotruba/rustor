//! Turns a `fread()` or `fwrite()` result compared `=== false` into a
//! negation, as before PHP 7.4 both report a failure by a falsy value rather
//! than `false` alone.

use php_parser::ast::{Arena, Node};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall::{adopt_leading_trivia, is_constant, negated, single_name_part};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk;

/// Replaces `fread(...) === false` with `!fread(...)`.
#[derive(Default)]
pub struct DowngradeFreadFwriteFalsyToNegation;

impl Rule for DowngradeFreadFwriteFalsyToNegation {
    fn name(&self) -> &'static str {
        "downgrade-fread-fwrite-falsy-to-negation"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["fread", "fwrite"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        nodewalk::replace(root, &mut |node| {
            let negation = as_negation(context.arena, node);
            changed |= negation.is_some();
            negation
        });
        changed
    }
}

fn as_negation<'a>(arena: &'a Arena, node: &mut Node<'a>) -> Option<Node<'a>> {
    let Node::ExprBinaryIdentical(identical) = node else {
        return None;
    };
    let (left, right) = (identical.left.as_ref()?, identical.right.as_ref()?);
    if is_read_or_write(left) {
        if !is_constant(right, "false") {
            return None;
        }
        return Some(negated(arena, identical.left.take()?));
    }
    if is_read_or_write(right) && is_constant(left, "false") {
        let mut kept = identical.right.take()?;
        adopt_leading_trivia(arena, &mut kept, left);
        return Some(negated(arena, kept));
    }
    None
}

fn is_read_or_write(expr: &Node<'_>) -> bool {
    let Node::ExprFunctionCall(call) = expr else {
        return false;
    };
    single_name_part(call.function.as_ref()).is_some_and(|part| {
        let name = text(part.value);
        name.eq_ignore_ascii_case("fread") || name.eq_ignore_ascii_case("fwrite")
    })
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeFreadFwriteFalsyToNegation;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(
            &DowngradeFreadFwriteFalsyToNegation,
            Version::new(8, 4),
            source,
            expected,
        );
    }

    #[test]
    fn negates_fread_compared_to_false() {
        check(
            "<?php\nfread($handle, $length) === false;",
            "<?php\n!fread($handle, $length);",
        );
    }

    #[test]
    fn negates_a_yoda_fwrite_comparison() {
        check("<?php\nfalse === fwrite($fp, '1');", "<?php\n!fwrite($fp, '1');");
    }

    #[test]
    fn leaves_a_comparison_to_another_value_untouched() {
        let source = "<?php fread($handle, $length) === $value;";
        check(source, source);
    }

    #[test]
    fn leaves_another_function_untouched() {
        let source = "<?php strpos('test', 't') === false;";
        check(source, source);
    }
}
