//! Replaces the Response::create() factories Symfony 5.1 deprecated with the constructor.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::is_first_class_callable;
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, identifier_name};
use rustor_base::rule::internal::nodewalk::replace;
use rustor_base::rule::internal::symfony::{is_class_name, new_from_static_call};

const RESPONSE_CLASSES: &[&str] = &[
    "Symfony\\Component\\HttpFoundation\\Response",
    "Symfony\\Component\\HttpFoundation\\JsonResponse",
    "Symfony\\Component\\HttpFoundation\\RedirectResponse",
    "Symfony\\Component\\HttpFoundation\\StreamedResponse",
];

/// Turns `JsonResponse::create($data)` into `new \...\JsonResponse($data)`.
pub struct ResponseCreateToNew;

impl Rule for ResponseCreateToNew {
    fn name(&self) -> &'static str {
        "response-create-to-new"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        replace(root, &mut |node| {
            let Node::ExprStaticCall(call) = node else {
                return None;
            };
            if is_first_class_callable(call.args.as_deref().unwrap_or_default())
                || !identifier_name(call.call.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("create"))
            {
                return None;
            }
            let class_name = RESPONSE_CLASSES.iter().find(|class_name| {
                call.class
                    .as_ref()
                    .is_some_and(|class| is_class_name(class, class_name))
            })?;
            let class = fully_qualified_name(arena, class_name, None);
            changed = true;
            Some(new_from_static_call(arena, call, class))
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::ResponseCreateToNew;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&ResponseCreateToNew, source, expected);
    }

    #[test]
    fn turns_response_factories_into_constructors() {
        check(
            r#"<?php
use Symfony\Component\HttpFoundation\JsonResponse;
use Symfony\Component\HttpFoundation\Response;
function run() {
    $response = Response::create('content', 200);
    return JsonResponse::create(['key' => 'value']);
}"#,
            r#"<?php
use Symfony\Component\HttpFoundation\JsonResponse;
use Symfony\Component\HttpFoundation\Response;
function run() {
    $response = new \Symfony\Component\HttpFoundation\Response('content', 200);
    return new \Symfony\Component\HttpFoundation\JsonResponse(['key' => 'value']);
}"#,
        );
    }

    #[test]
    fn leaves_other_classes_and_methods_untouched() {
        check(
            r#"<?php
use Symfony\Component\HttpFoundation\Response;
$other = \DateTime::create();
$response = Response::fromSomething();
$callable = Response::create(...);"#,
            r#"<?php
use Symfony\Component\HttpFoundation\Response;
$other = \DateTime::create();
$response = Response::fromSomething();
$callable = Response::create(...);"#,
        );
    }
}
