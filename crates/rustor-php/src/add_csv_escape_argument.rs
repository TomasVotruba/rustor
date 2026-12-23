//! Passes `escape: '\\'` to the CSV functions `fputcsv()`, `fgetcsv()` and
//! `str_getcsv()`, and to the `SplFileObject` methods `fputcsv()`, `fgetcsv()`
//! and `setCsvControl()`, when the call leaves the escape out: PHP 8.4
//! deprecates relying on its default.
//!
//! A method call is rewritten only when its receiver is a local variable
//! provably holding an `SplFileObject`. A call unpacking its arguments or
//! ending in a trailing comma is left alone.

use php_parser::ast::{Arena, Argument, ExprMethodCall, Identifier, IntoNode, Node, ScalarString, Vec as ArenaVec};
use php_parser::token::{Token, TokenId};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall::single_name_part;
use rustor_base::rule::internal::localobject;
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::tokens;

const SPL_FILE_OBJECT_CLASSES: &[&str] = &["splfileobject", "spltempfileobject"];

/// Adds the escape argument to CSV calls that leave it out.
#[derive(Default)]
pub struct AddCsvEscapeArgument {
    php_version: Option<Version>,
}

impl AddCsvEscapeArgument {
    pub fn new(php_version: Option<Version>) -> Self {
        AddCsvEscapeArgument { php_version }
    }
}

impl Rule for AddCsvEscapeArgument {
    fn name(&self) -> &'static str {
        "add-csv-escape-argument"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["csv"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 4)))
        {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;

        let mut method_calls: Vec<*const ExprMethodCall<'a>> = Vec::new();
        localobject::calls(root, SPL_FILE_OBJECT_CLASSES, &mut |call| method_calls.push(call));

        inspect_mut(root, &mut |node| {
            if let Node::ExprFunctionCall(call) = node {
                let position = single_name_part(call.function.as_ref())
                    .and_then(|part| function_escape_position(&text(part.value).to_lowercase()));
                if let Some(position) = position {
                    changed |= add_escape(arena, &mut call.args, &mut call.separator_tkns, position);
                }
            }
            true
        });

        if method_calls.is_empty() {
            return changed;
        }
        inspect_mut(root, &mut |node| {
            if let Node::ExprMethodCall(call) = node
                && method_calls.contains(&(&**call as *const ExprMethodCall<'a>))
            {
                let Some(Node::Identifier(method)) = &call.method else {
                    return true;
                };
                if let Some(position) = method_escape_position(&text(method.value).to_lowercase()) {
                    changed |= add_escape(arena, &mut call.args, &mut call.separator_tkns, position);
                }
            }
            true
        });
        changed
    }
}

/// The zero-based position of a CSV function's escape parameter.
fn function_escape_position(name: &str) -> Option<usize> {
    match name {
        "fputcsv" | "fgetcsv" => Some(4),
        "str_getcsv" => Some(3),
        _ => None,
    }
}

/// The zero-based position of an `SplFileObject` CSV method's escape parameter.
fn method_escape_position(name: &str) -> Option<usize> {
    match name {
        "fputcsv" => Some(3),
        "fgetcsv" | "setcsvcontrol" => Some(2),
        _ => None,
    }
}

/// Appends `escape: '\\'` to the arguments, unless they already reach the
/// escape position or name it.
fn add_escape<'a>(
    arena: &'a Arena,
    args: &mut Option<ArenaVec<'a, Node<'a>>>,
    separators: &mut Option<ArenaVec<'a, &'a Token<'a>>>,
    escape_position: usize,
) -> bool {
    let (Some(arguments), separator_count) = (args.as_mut(), separators.as_ref().map_or(0, |each| each.len())) else {
        return false;
    };
    if arguments.is_empty() || arguments.len() > escape_position || separator_count != arguments.len() - 1 {
        return false;
    }
    for argument in arguments.iter() {
        let Node::Argument(argument) = argument else {
            return false;
        };
        if argument.variadic_tkn.is_some() || argument.placeholder_tkn.is_some() || argument.expr.is_none() {
            return false;
        }
        if matches!(&argument.name, Some(Node::Identifier(name)) if text(name.value).eq_ignore_ascii_case("escape")) {
            return false;
        }
    }

    let name_tkn = spaced_token(arena, TokenId::T_STRING, "escape");
    let value_tkn = spaced_token(arena, TokenId::T_CONSTANT_ENCAPSED_STRING, "'\\\\'");
    arguments.push(
        Argument {
            name: Some(
                Identifier {
                    identifier_tkn: Some(name_tkn),
                    value: name_tkn.value,
                    ..Default::default()
                }
                .node(arena),
            ),
            colon_tkn: Some(tokens::char_token(arena, b':')),
            expr: Some(
                ScalarString {
                    string_tkn: Some(value_tkn),
                    value: value_tkn.value,
                    ..Default::default()
                }
                .node(arena),
            ),
            ..Default::default()
        }
        .node(arena),
    );
    separators
        .get_or_insert_with(|| ArenaVec::new_in(arena))
        .push(tokens::char_token(arena, b','));
    true
}

fn spaced_token<'a>(arena: &'a Arena, id: TokenId, value: &str) -> &'a Token<'a> {
    tokens::with_trivia(arena, tokens::token(arena, id, value), tokens::whitespace(arena, " "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn assert_rewritten(source: &str, expected: &str) {
        assert_rule(&AddCsvEscapeArgument::default(), source, expected);
    }

    #[test]
    fn adds_the_escape_to_str_getcsv() {
        assert_rewritten(
            "<?php\nstr_getcsv($string, separator: ',', enclosure: '\"');\n",
            "<?php\nstr_getcsv($string, separator: ',', enclosure: '\"', escape: '\\\\');\n",
        );
    }

    #[test]
    fn adds_the_escape_to_fputcsv() {
        assert_rewritten(
            "<?php\nfputcsv($handle, $fields);\n",
            "<?php\nfputcsv($handle, $fields, escape: '\\\\');\n",
        );
    }

    #[test]
    fn keeps_a_call_passing_the_escape_by_position() {
        assert_rewritten(
            "<?php\nfgetcsv($handle, null, ',', '\"', '');\n",
            "<?php\nfgetcsv($handle, null, ',', '\"', '');\n",
        );
    }

    #[test]
    fn keeps_a_call_naming_the_escape() {
        assert_rewritten(
            "<?php\nstr_getcsv($string, escape: '');\n",
            "<?php\nstr_getcsv($string, escape: '');\n",
        );
    }

    #[test]
    fn keeps_a_call_unpacking_its_arguments() {
        assert_rewritten(
            "<?php\nstr_getcsv(...$arguments);\n",
            "<?php\nstr_getcsv(...$arguments);\n",
        );
    }

    #[test]
    fn adds_the_escape_on_a_new_spl_file_object() {
        assert_rewritten(
            "<?php\nfunction run($fields) {\n    $file = new \\SplFileObject('a.csv');\n    $file->fputcsv($fields);\n}\n",
            "<?php\nfunction run($fields) {\n    $file = new \\SplFileObject('a.csv');\n    $file->fputcsv($fields, escape: '\\\\');\n}\n",
        );
    }

    #[test]
    fn adds_the_escape_on_an_spl_file_object_parameter() {
        assert_rewritten(
            "<?php\nfunction run(SplFileObject $file) {\n    $file->setCsvControl(';');\n}\n",
            "<?php\nfunction run(SplFileObject $file) {\n    $file->setCsvControl(';', escape: '\\\\');\n}\n",
        );
    }

    #[test]
    fn keeps_a_method_call_on_an_unknown_receiver() {
        assert_rewritten(
            "<?php\nfunction run($file, $fields) {\n    $file->fputcsv($fields);\n}\n",
            "<?php\nfunction run($file, $fields) {\n    $file->fputcsv($fields);\n}\n",
        );
    }

    #[test]
    fn keeps_a_method_call_on_a_reassigned_variable() {
        assert_rewritten(
            "<?php\nfunction run($fields) {\n    $file = new \\SplFileObject('a.csv');\n    $file = $fields;\n    $file->fputcsv($fields);\n}\n",
            "<?php\nfunction run($fields) {\n    $file = new \\SplFileObject('a.csv');\n    $file = $fields;\n    $file->fputcsv($fields);\n}\n",
        );
    }

    #[test]
    fn keeps_a_namespaced_class_of_the_same_name() {
        assert_rewritten(
            "<?php\nnamespace App;\nfunction run(SplFileObject $file) {\n    $file->setCsvControl(';');\n}\n",
            "<?php\nnamespace App;\nfunction run(SplFileObject $file) {\n    $file->setCsvControl(';');\n}\n",
        );
    }
}
