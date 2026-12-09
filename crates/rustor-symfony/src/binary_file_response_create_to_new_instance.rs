//! Replaces the BinaryFileResponse::create() factory Symfony 5.2 deprecated with the constructor.

use php_parser::ast::{Argument, IntoNode, Node, Vec};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::is_first_class_callable;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::replace;
use rustor_base::rule::internal::snippet::parse_expression;
use rustor_base::rule::internal::symfony::{is_class_name, new_from_static_call};

const BINARY_FILE_RESPONSE_CLASS: &str = "Symfony\\Component\\HttpFoundation\\BinaryFileResponse";

/// Turns `BinaryFileResponse::create($file)` into `new BinaryFileResponse($file)`; a call without arguments passes
/// null, the file the constructor requires.
pub struct BinaryFileResponseCreateToNewInstance;

impl Rule for BinaryFileResponseCreateToNewInstance {
    fn name(&self) -> &'static str {
        "binary-file-response-create-to-new-instance"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        replace(root, &mut |node| {
            let Node::ExprStaticCall(call) = node else {
                return None;
            };
            if is_first_class_callable(call.args.as_deref().unwrap_or_default())
                || !call
                    .class
                    .as_ref()
                    .is_some_and(|class| is_class_name(class, BINARY_FILE_RESPONSE_CLASS))
                || !identifier_name(call.call.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("create"))
            {
                return None;
            }
            changed = true;
            if call.args.as_ref().is_none_or(|arguments| arguments.is_empty()) {
                let null = parse_expression(arena, "null")?;
                let mut arguments = Vec::new_in(arena);
                arguments.push(
                    Argument {
                        expr: Some(null),
                        ..Default::default()
                    }
                    .node(arena),
                );
                call.args = Some(arguments);
            }
            let class = call.class.take()?;
            Some(new_from_static_call(arena, call, class))
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::BinaryFileResponseCreateToNewInstance;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&BinaryFileResponseCreateToNewInstance, source, expected);
    }

    #[test]
    fn keeps_the_argument() {
        check(
            "<?php
use Symfony\\Component\\HttpFoundation\\BinaryFileResponse;
return BinaryFileResponse::create('some_file_path.txt');",
            "<?php
use Symfony\\Component\\HttpFoundation\\BinaryFileResponse;
return new BinaryFileResponse('some_file_path.txt');",
        );
    }

    #[test]
    fn passes_null_without_arguments() {
        check(
            "<?php
use Symfony\\Component\\HttpFoundation\\BinaryFileResponse;
$binaryFileResponse = BinaryFileResponse::create();",
            "<?php
use Symfony\\Component\\HttpFoundation\\BinaryFileResponse;
$binaryFileResponse = new BinaryFileResponse(null);",
        );
    }

    #[test]
    fn leaves_another_class_untouched() {
        let source = "<?php
use Symfony\\Component\\HttpFoundation\\Response;
$response = Response::create();";
        check(source, source);
    }
}
