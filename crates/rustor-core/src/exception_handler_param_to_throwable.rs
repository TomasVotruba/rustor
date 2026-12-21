//! Widens the `Exception` parameter type of an exception handler to
//! `Throwable`: since PHP 7.0 an uncaught Error reaches the handler too. A
//! function or method counts as a handler when it takes exactly one parameter
//! and its name contains "handle".

use php_parser::ast::Node;
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, text};
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token};

/// Retypes an exception handler's Exception parameter as Throwable.
#[derive(Default)]
pub struct ExceptionHandlerParamToThrowable {
    php_version: Option<Version>,
}

impl ExceptionHandlerParamToThrowable {
    pub fn new(php_version: Option<Version>) -> Self {
        ExceptionHandlerParamToThrowable { php_version }
    }
}

impl Rule for ExceptionHandlerParamToThrowable {
    fn name(&self) -> &'static str {
        "exception-handler-param-to-throwable"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["handle"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let (name, params) = match node {
                Node::StmtFunction(function) => (&function.name, &mut function.params),
                Node::StmtClassMethod(method) => (&method.name, &mut method.params),
                _ => return true,
            };
            let Some(params) = params else {
                return true;
            };
            if params.len() != 1 {
                return true;
            }
            let Some(Node::Identifier(identifier)) = name else {
                return true;
            };
            if !text(identifier.value).to_lowercase().contains("handle") {
                return true;
            }
            let Node::Parameter(param) = &mut params[0] else {
                return true;
            };
            let Some(param_type) = &mut param.r#type else {
                return true;
            };
            let type_slot = match param_type {
                Node::Nullable(nullable) => match &mut nullable.expr {
                    Some(expr) => expr,
                    None => return true,
                },
                other => other,
            };
            let resolved = resolved_name(type_slot).unwrap_or_default();
            if !resolved
                .strip_prefix('\\')
                .unwrap_or(resolved)
                .eq_ignore_ascii_case("Exception")
            {
                return true;
            }
            let trivia = leading_token(type_slot).and_then(|token| token.free_floating);
            *type_slot = fully_qualified_name(arena, "Throwable", trivia);
            changed = true;
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::ExceptionHandlerParamToThrowable;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&ExceptionHandlerParamToThrowable::new(None), source, expected);
    }

    #[test]
    fn retypes_a_handlers_exception_parameter() {
        check(
            "<?php\nfunction handler(\\Exception $exception) {}\n",
            "<?php\nfunction handler(\\Throwable $exception) {}\n",
        );
    }

    #[test]
    fn retypes_a_nullable_imported_exception_in_a_method() {
        check(
            "<?php\nnamespace App;\nuse Exception;\nclass Kernel { public function handleException(?Exception $exception) {} }\n",
            "<?php\nnamespace App;\nuse Exception;\nclass Kernel { public function handleException(?\\Throwable $exception) {} }\n",
        );
    }

    #[test]
    fn skips_a_namespaced_exception_class() {
        check(
            "<?php\nnamespace App;\nfunction handler(Exception $exception) {}\n",
            "<?php\nnamespace App;\nfunction handler(Exception $exception) {}\n",
        );
    }

    #[test]
    fn skips_a_function_not_named_like_a_handler() {
        check(
            "<?php\nfunction report(\\Exception $exception) {}\n",
            "<?php\nfunction report(\\Exception $exception) {}\n",
        );
    }

    #[test]
    fn skips_a_function_with_two_parameters() {
        check(
            "<?php\nfunction handler(\\Exception $exception, $context) {}\n",
            "<?php\nfunction handler(\\Exception $exception, $context) {}\n",
        );
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php\nfunction handler(\\Exception $exception) {}\n";
        assert_rule(
            &ExceptionHandlerParamToThrowable::new(Some(Version::new(5, 6))),
            source,
            source,
        );
    }
}
