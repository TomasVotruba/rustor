//! Replaces the Sensio route annotation with the Symfony one - port of Rector's
//! ReplaceSensioRouteAnnotationWithSymfonyRector.

use php_parser::ast::{Arena, Node};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docclass::{self, Imports};
use rustor_base::rule::internal::doctrineannotation::{
    self, Item, Kind, Replacement, doc_comment, trailing_lines, update_doc_comment,
};
use rustor_base::rule::internal::nodeutil::has_modifier;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::symfony::{
    SENSIO_ROUTE_CLASS, SYMFONY_ROUTE_CLASS, append_lines, is_annotation_of, print_annotation, without_key,
};

/// Turns every Sensio `@Route` of a class or public method docblock into `@\Symfony\Component\Routing\Annotation\Route`,
/// without the deprecated `service` option and moved to the end of the docblock as Rector does. A class route left
/// with no path but "/" is dropped.
pub struct ReplaceSensioRouteAnnotationWithSymfony;

impl Rule for ReplaceSensioRouteAnnotationWithSymfony {
    fn name(&self) -> &'static str {
        "replace-sensio-route-annotation-with-symfony"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let imports = docclass::collect(root);
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            match node {
                Node::StmtClass(_) => changed |= replace_routes(arena, node, true, &imports),
                Node::StmtClassMethod(method)
                    if !has_modifier(method, "private") && !has_modifier(method, "protected") =>
                {
                    changed |= replace_routes(arena, node, false, &imports);
                }
                _ => {}
            }
            true
        });
        changed
    }
}

fn replace_routes<'a>(arena: &'a Arena, node: &mut Node<'a>, is_class: bool, imports: &Imports) -> bool {
    let Some((doc_index, comment)) = doc_comment(node) else {
        return false;
    };
    let Some(doc) = doctrineannotation::parse(comment) else {
        return false;
    };
    let mut replacements: Vec<Replacement> = Vec::new();
    let mut appended: Vec<String> = Vec::new();
    for tag in doc.tags() {
        if !is_annotation_of(&tag, SENSIO_ROUTE_CLASS, imports) {
            continue;
        }
        replacements.push(Replacement {
            start_line: tag.start_line,
            end_line: tag.end_line,
            lines: trailing_lines(&tag),
        });
        let items = without_key(
            tag.annotation
                .as_ref()
                .map(|annotation| &annotation.items[..])
                .unwrap_or_default(),
            "service",
        );
        if is_class && is_empty_route(&items) {
            continue;
        }
        appended.push(print_annotation(&format!("\\{SYMFONY_ROUTE_CLASS}"), &items));
    }
    if replacements.is_empty() {
        return false;
    }
    if !appended.is_empty() {
        replacements.push(append_lines(comment.matches('\n').count() + 1, &appended));
    }
    let rewritten = doc.rewrite(&replacements);
    update_doc_comment(arena, node, doc_index, &rewritten);
    true
}

/// Whether a route has no options or only the "/" path.
fn is_empty_route(items: &[Item]) -> bool {
    if items.is_empty() {
        return true;
    }
    if items.len() != 1 || items[0].key.is_some() {
        return false;
    }
    let value = &items[0].value;
    value.kind == Kind::String && value.text == "/"
}

#[cfg(test)]
mod tests {
    use super::ReplaceSensioRouteAnnotationWithSymfony;
    use rustor_base::testing::assert_rule;

    #[test]
    fn replaces_the_sensio_route_of_a_method() {
        assert_rule(
            &ReplaceSensioRouteAnnotationWithSymfony,
            r#"<?php
use Sensio\Bundle\FrameworkExtraBundle\Configuration\Route;
final class SomeController
{
    /**
     * @Route("/first", name="first", service="some_service")
     * @Route("/second")
     */
    public function run()
    {
    }
}"#,
            r#"<?php
use Sensio\Bundle\FrameworkExtraBundle\Configuration\Route;
final class SomeController
{
    /**
     * @\Symfony\Component\Routing\Annotation\Route("/first", name="first")
     * @\Symfony\Component\Routing\Annotation\Route("/second")
     */
    public function run()
    {
    }
}"#,
        );
    }

    #[test]
    fn moves_the_route_after_other_tags() {
        assert_rule(
            &ReplaceSensioRouteAnnotationWithSymfony,
            r#"<?php
use Sensio\Bundle\FrameworkExtraBundle\Configuration\Route;
final class SomeController
{
    /**
     * @Route("/run")
     * @Template("run.html.twig")
     */
    public function run()
    {
    }
}"#,
            r#"<?php
use Sensio\Bundle\FrameworkExtraBundle\Configuration\Route;
final class SomeController
{
    /**
     * @Template("run.html.twig")
     * @\Symfony\Component\Routing\Annotation\Route("/run")
     */
    public function run()
    {
    }
}"#,
        );
    }

    #[test]
    fn drops_an_empty_class_route() {
        assert_rule(
            &ReplaceSensioRouteAnnotationWithSymfony,
            r#"<?php
use Sensio\Bundle\FrameworkExtraBundle\Configuration\Route;
/**
 * @Route("/", service="some_service")
 */
final class SomeController
{
}"#,
            r#"<?php
use Sensio\Bundle\FrameworkExtraBundle\Configuration\Route;
final class SomeController
{
}"#,
        );
    }

    #[test]
    fn skips_a_private_method() {
        assert_rule(
            &ReplaceSensioRouteAnnotationWithSymfony,
            r#"<?php
use Sensio\Bundle\FrameworkExtraBundle\Configuration\Route;
final class SomeController
{
    /**
     * @Route("/run")
     */
    private function run()
    {
    }
}"#,
            r#"<?php
use Sensio\Bundle\FrameworkExtraBundle\Configuration\Route;
final class SomeController
{
    /**
     * @Route("/run")
     */
    private function run()
    {
    }
}"#,
        );
    }
}
