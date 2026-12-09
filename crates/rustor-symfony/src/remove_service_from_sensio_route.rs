//! Drops the deprecated service option of a Sensio route annotation - port of Rector's
//! RemoveServiceFromSensioRouteRector.

use php_parser::ast::{Arena, Node};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docclass::{self, Imports};
use rustor_base::rule::internal::doctrineannotation::{self, Replacement};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::symfony::{SENSIO_ROUTE_CLASS, is_annotation_of, print_annotation, without_key};

/// Removes `service="..."` from the first Sensio `@Route` of a class or method docblock.
pub struct RemoveServiceFromSensioRoute;

impl Rule for RemoveServiceFromSensioRoute {
    fn name(&self) -> &'static str {
        "remove-service-from-sensio-route"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let imports = docclass::collect(root);
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if matches!(node, Node::StmtClass(_) | Node::StmtClassMethod(_)) {
                changed |= remove_service(arena, node, &imports);
            }
            true
        });
        changed
    }
}

fn remove_service<'a>(arena: &'a Arena, node: &mut Node<'a>, imports: &Imports) -> bool {
    let Some((doc_index, comment)) = doctrineannotation::doc_comment(node) else {
        return false;
    };
    let Some(doc) = doctrineannotation::parse(comment) else {
        return false;
    };
    for tag in doc.tags() {
        if !is_annotation_of(&tag, SENSIO_ROUTE_CLASS, imports) {
            continue;
        }
        let Some(annotation) = tag.annotation.as_ref() else {
            return false;
        };
        let items = without_key(&annotation.items, "service");
        if items.len() == annotation.items.len() {
            return false;
        }
        let mut line = print_annotation(&tag.name, &items);
        if !tag.trailing.is_empty() {
            line.push(' ');
            line.push_str(&tag.trailing);
        }
        let replacement = Replacement {
            start_line: tag.start_line,
            end_line: tag.end_line,
            lines: vec![line],
        };
        doctrineannotation::update_doc_comment(arena, node, doc_index, &doc.rewrite(&[replacement]));
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::RemoveServiceFromSensioRoute;
    use rustor_base::testing::assert_rule;

    #[test]
    fn removes_the_service_option() {
        assert_rule(
            &RemoveServiceFromSensioRoute,
            "<?php
use Sensio\\Bundle\\FrameworkExtraBundle\\Configuration\\Route;
final class SomeController
{
    /**
     * @Route(\"/run\", name=\"run\", service=\"some_service\")
     */
    public function run()
    {
    }
}",
            "<?php
use Sensio\\Bundle\\FrameworkExtraBundle\\Configuration\\Route;
final class SomeController
{
    /**
     * @Route(\"/run\", name=\"run\")
     */
    public function run()
    {
    }
}",
        );
    }

    #[test]
    fn drops_the_parentheses_with_nothing_left() {
        assert_rule(
            &RemoveServiceFromSensioRoute,
            "<?php
use Sensio\\Bundle\\FrameworkExtraBundle\\Configuration\\Route;
/**
 * @Route(service=\"some_service\")
 */
final class SomeController
{
}",
            "<?php
use Sensio\\Bundle\\FrameworkExtraBundle\\Configuration\\Route;
/**
 * @Route
 */
final class SomeController
{
}",
        );
    }

    #[test]
    fn skips_the_symfony_route() {
        let source = "<?php
use Symfony\\Component\\Routing\\Annotation\\Route;
final class SomeController
{
    /**
     * @Route(\"/run\", service=\"some_service\")
     */
    public function run()
    {
    }
}";
        assert_rule(&RemoveServiceFromSensioRoute, source, source);
    }
}
