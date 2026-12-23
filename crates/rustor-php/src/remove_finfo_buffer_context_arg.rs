//! Drops the `$context` argument of `finfo_buffer()` and `finfo::buffer()`,
//! unused and deprecated in PHP 8.5. A `buffer()` method call is rewritten
//! only when its receiver is a local variable provably holding a `finfo`. A
//! call unpacking its arguments, or whose context argument carries a comment
//! or could have a side effect, is left alone.

use std::collections::HashSet;

use php_parser::ast::{Node, Vec};
use php_parser::token::Token;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall::single_name_part;
use rustor_base::rule::internal::localobject;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{comment_text, inspect_mut, token_comments};
use rustor_base::rule::internal::sideeffect;

/// Removes the context argument of finfo buffer calls.
#[derive(Default)]
pub struct RemoveFinfoBufferContextArg {
    php_version: Option<Version>,
}

impl RemoveFinfoBufferContextArg {
    pub fn new(php_version: Option<Version>) -> Self {
        RemoveFinfoBufferContextArg { php_version }
    }
}

impl Rule for RemoveFinfoBufferContextArg {
    fn name(&self) -> &'static str {
        "remove-finfo-buffer-context-arg"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["finfo"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, _context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 5)))
        {
            return false;
        }

        let mut method_calls = HashSet::new();
        localobject::calls(root, &["finfo"], &mut |call| {
            if identifier_name(call.method.as_ref()).is_some_and(|method| method.eq_ignore_ascii_case("buffer")) {
                method_calls.insert(std::ptr::from_ref(call) as usize);
            }
        });

        let mut changed = false;
        inspect_mut(root, &mut |node| {
            match node {
                Node::ExprFunctionCall(call)
                    if single_name_part(call.function.as_ref())
                        .is_some_and(|part| text(part.value).eq_ignore_ascii_case("finfo_buffer")) =>
                {
                    changed |= without_context(&mut call.args, &mut call.separator_tkns, 3);
                }
                Node::ExprMethodCall(call) if method_calls.contains(&(std::ptr::from_ref(&**call) as usize)) => {
                    changed |= without_context(&mut call.args, &mut call.separator_tkns, 2);
                }
                _ => {}
            }
            true
        });
        changed
    }
}

/// Removes the context argument: the one named `context`, or with no named
/// argument, the one at the context position. Whether it was removed.
fn without_context<'a>(
    args: &mut Option<Vec<'a, Node<'a>>>,
    separators: &mut Option<Vec<'a, &'a Token<'a>>>,
    context_position: usize,
) -> bool {
    let Some(arguments) = args else {
        return false;
    };
    let mut context_index = None;
    let mut has_named = false;
    for (index, argument) in arguments.iter().enumerate() {
        let Node::Argument(argument) = argument else {
            return false;
        };
        if argument.variadic_tkn.is_some() || argument.placeholder_tkn.is_some() || argument.expr.is_none() {
            return false;
        }
        if let Some(name) = identifier_name(argument.name.as_ref()) {
            has_named = true;
            if name.eq_ignore_ascii_case("context") {
                context_index = Some(index);
            }
        }
    }
    if !has_named && arguments.len() == context_position + 1 {
        context_index = Some(context_position);
    }
    let Some(context_index) = context_index.filter(|&index| index >= 1) else {
        return false;
    };
    let Some(separator_list) = separators else {
        return false;
    };
    let Some(separator) = separator_list.get(context_index - 1) else {
        return false;
    };
    let context = &arguments[context_index];
    let Node::Argument(argument) = context else {
        return false;
    };
    if !sideeffect::pure(argument.expr.as_ref())
        || !comment_text(context).is_empty()
        || !token_comments(Some(separator)).is_empty()
    {
        return false;
    }
    arguments.remove(context_index);
    separator_list.remove(context_index - 1);
    true
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::RemoveFinfoBufferContextArg;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveFinfoBufferContextArg::new(None), source, expected);
    }

    #[test]
    fn removes_the_positional_context() {
        check(
            "<?php\nfinfo_buffer($finfo, $contents, FILEINFO_NONE, $context);\n",
            "<?php\nfinfo_buffer($finfo, $contents, FILEINFO_NONE);\n",
        );
    }

    #[test]
    fn removes_the_named_context_before_another_named_argument() {
        check(
            "<?php\nfinfo_buffer($finfo, $contents, context: $context, flags: FILEINFO_NONE);\n",
            "<?php\nfinfo_buffer($finfo, $contents, flags: FILEINFO_NONE);\n",
        );
    }

    #[test]
    fn keeps_a_call_without_a_context() {
        let source = "<?php\nfinfo_buffer($finfo, $contents, FILEINFO_NONE);\n";
        check(source, source);
    }

    #[test]
    fn keeps_a_context_with_a_side_effect() {
        let source = "<?php\nfinfo_buffer($finfo, $contents, FILEINFO_NONE, stream_context_create());\n";
        check(source, source);
    }

    #[test]
    fn keeps_a_call_unpacking_its_arguments() {
        let source = "<?php\nfinfo_buffer(...[$finfo, $contents, FILEINFO_NONE, $context]);\n";
        check(source, source);
    }

    #[test]
    fn removes_the_context_on_a_finfo_parameter() {
        check(
            "<?php
function run(\\finfo $finfo, $contents, $context) {
    $finfo->buffer($contents, FILEINFO_NONE, $context);
}
",
            "<?php
function run(\\finfo $finfo, $contents, $context) {
    $finfo->buffer($contents, FILEINFO_NONE);
}
",
        );
    }

    #[test]
    fn keeps_a_method_call_on_an_unknown_receiver() {
        let source = "<?php
function run($finfo, $contents, $context) {
    $finfo->buffer($contents, FILEINFO_NONE, $context);
}
";
        check(source, source);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php\nfinfo_buffer($finfo, $contents, FILEINFO_NONE, $context);\n";
        assert_rule(
            &RemoveFinfoBufferContextArg::new(Some(Version::new(8, 4))),
            source,
            source,
        );
    }
}
