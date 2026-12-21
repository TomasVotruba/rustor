//! Replaces a `sprintf()` call given only its format with the format itself.
//! Only a plain string literal without a `%` is unwrapped.

use php_parser::ast::{Arena, Node};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::{funccall, nodewalk};

/// Replaces `sprintf('value')` with `'value'`.
pub struct UnwrapSprintfOneArgument;

impl Rule for UnwrapSprintfOneArgument {
    fn name(&self) -> &'static str {
        "unwrap-sprintf-one-argument"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["sprintf"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        nodewalk::replace(root, &mut |node| {
            let replacement = unwrap(context.arena, node);
            changed |= replacement.is_some();
            replacement
        });
        changed
    }
}

fn unwrap<'a>(arena: &'a Arena, node: &mut Node<'a>) -> Option<Node<'a>> {
    let call = funccall::named(node, "sprintf", 1)?;
    let Some(Node::Argument(argument)) = call.args.as_ref().and_then(|args| args.first()) else {
        return None;
    };
    let Some(Node::ScalarString(format)) = argument.expr.as_ref() else {
        return None;
    };
    if format.value.unwrap_or_default().contains(&b'%') {
        return None;
    }
    // a comment inside the call goes with it
    let leading = nodewalk::leading_token(node);
    if nodewalk::comment_text(node) != nodewalk::token_comments(leading) {
        return None;
    }
    let trivia = leading.and_then(|token| token.free_floating);

    let Node::ExprFunctionCall(call) = node else {
        return None;
    };
    let mut format = funccall::take_argument_expressions(call).into_iter().next()?;
    nodewalk::set_leading_trivia(arena, &mut format, trivia);
    Some(format)
}

#[cfg(test)]
mod tests {
    use super::UnwrapSprintfOneArgument;
    use rustor_base::testing::assert_rule;

    fn assert(source: &str, expected: &str) {
        assert_rule(&UnwrapSprintfOneArgument, source, expected);
    }

    #[test]
    fn unwraps_a_literal_format() {
        assert("<?php\necho sprintf('value');", "<?php\necho 'value';");
    }

    #[test]
    fn unwraps_a_root_qualified_call() {
        assert("<?php\n$message = \\sprintf(\"done\");", "<?php\n$message = \"done\";");
    }

    #[test]
    fn keeps_a_format_with_an_escaped_percent() {
        assert("<?php\necho sprintf('100%%');", "<?php\necho sprintf('100%%');");
    }

    #[test]
    fn keeps_a_variable_format() {
        assert("<?php\necho sprintf($format);", "<?php\necho sprintf($format);");
    }

    #[test]
    fn keeps_a_call_with_more_arguments() {
        assert(
            "<?php\necho sprintf('value %s', '1');",
            "<?php\necho sprintf('value %s', '1');",
        );
    }

    #[test]
    fn keeps_a_spread_argument() {
        assert(
            "<?php\necho sprintf(...$arguments);",
            "<?php\necho sprintf(...$arguments);",
        );
    }

    #[test]
    fn keeps_a_call_with_a_comment_inside() {
        assert(
            "<?php\necho sprintf(/* greeting */ 'hello');",
            "<?php\necho sprintf(/* greeting */ 'hello');",
        );
    }
}
