//! Downgrades the array of allowed tags `strip_tags()` accepts since PHP 7.4 to the `'<a><p>'` string older
//! versions expect. An array literal is joined outright; a variable, property or constant that may hold either is
//! joined behind an `is_array()` check.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::source;
use rustor_base::rule::internal::funccall::{is_constant, single_name_part};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::snippet::{parse_expression, replacement};

/// Turns the allowed-tags array of `strip_tags()` into a string.
pub struct StripTagsCallWithArray;

impl Rule for StripTagsCallWithArray {
    fn name(&self) -> &'static str {
        "downgrade-strip-tags-call-with-array"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["strip_tags"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::ExprFunctionCall(call) = node else {
                return true;
            };
            if !single_name_part(call.function.as_ref())
                .is_some_and(|part| text(part.value).eq_ignore_ascii_case("strip_tags"))
            {
                return true;
            }
            let Some(Node::Argument(argument)) = call.args.as_deref_mut().and_then(|args| args.get_mut(1)) else {
                return true;
            };
            if argument.name.is_some() || argument.variadic_tkn.is_some() {
                return true;
            }
            let Some(expr) = &mut argument.expr else {
                return true;
            };
            if let Some(code) = allowed_tags_string(expr)
                && let Some(parsed) = parse_expression(context.arena, &code)
            {
                *expr = replacement(context.arena, parsed, expr);
                changed = true;
            }
            true
        });
        changed
    }
}

/// The code of the string expression standing in for the allowed tags argument, or none when it needs none.
fn allowed_tags_string(allowed_tags: &Node<'_>) -> Option<String> {
    let tags = source(allowed_tags);
    match allowed_tags {
        Node::ExprArray(_) => Some(joined_tags(&tags)),
        Node::ExprConstFetch(_) if is_constant(allowed_tags, "null") => None,
        Node::ExprConstFetch(_) | Node::ExprVariable(_) | Node::ExprPropertyFetch(_) | Node::ExprClassConstFetch(_) => {
            Some(format!(
                "{tags} !== null && is_array({tags}) ? {} : {tags}",
                joined_tags(&tags)
            ))
        }
        _ => None,
    }
}

/// `'<' . implode('><', $tags) . '>'`.
fn joined_tags(tags: &str) -> String {
    format!("'<' . implode('><', {tags}) . '>'")
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::StripTagsCallWithArray;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&StripTagsCallWithArray, Version::new(8, 4), source, expected);
    }

    #[test]
    fn joins_an_array_literal() {
        check(
            "<?php strip_tags($string, ['a', 'p']);",
            "<?php strip_tags($string, '<' . implode('><', ['a', 'p']) . '>');",
        );
    }

    #[test]
    fn joins_a_variable_behind_an_is_array_check() {
        check(
            "<?php strip_tags($string, $tags);",
            "<?php strip_tags($string, $tags !== null && is_array($tags) ? '<' . implode('><', $tags) . '>' : $tags);",
        );
    }

    #[test]
    fn joins_a_class_constant_behind_an_is_array_check() {
        check(
            "<?php strip_tags($string, self::SOME_CONST);",
            "<?php strip_tags($string, self::SOME_CONST !== null && is_array(self::SOME_CONST) ? '<' . implode('><', self::SOME_CONST) . '>' : self::SOME_CONST);",
        );
    }

    #[test]
    fn leaves_a_string_untouched() {
        check(
            "<?php strip_tags($string, '<a><p>');",
            "<?php strip_tags($string, '<a><p>');",
        );
    }

    #[test]
    fn leaves_null_untouched() {
        check("<?php strip_tags($string, null);", "<?php strip_tags($string, null);");
    }

    #[test]
    fn leaves_a_call_without_allowed_tags_untouched() {
        check("<?php strip_tags($string);", "<?php strip_tags($string);");
    }
}
