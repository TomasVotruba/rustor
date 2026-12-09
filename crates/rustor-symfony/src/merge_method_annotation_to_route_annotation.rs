//! Merges the Sensio method annotation into the Symfony route - port of Rector's
//! MergeMethodAnnotationToRouteAnnotationRector.

use std::collections::HashMap;

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docclass::{self, Imports};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::doctrineannotation::{self, Item, Kind, Replacement, Tag, Value};
use rustor_base::rule::internal::nodeutil::has_modifier;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::symfony::{
    SENSIO_METHOD_CLASS, SYMFONY_ROUTE_CLASS, is_annotation_of, print_annotation,
};

/// Moves the HTTP methods of a Sensio `@Method` on a public method into `methods={...}` of each Symfony `@Route`
/// lacking one, and drops `@Method`.
pub struct MergeMethodAnnotationToRouteAnnotation;

impl Rule for MergeMethodAnnotationToRouteAnnotation {
    fn name(&self) -> &'static str {
        "merge-method-annotation-to-route-annotation"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut comments: HashMap<usize, (usize, String)> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let imports = docclass::collect(tree);
            inspect(tree, &mut |node| {
                if let Node::StmtClassMethod(method) = node
                    && !has_modifier(method, "private")
                    && !has_modifier(method, "protected")
                    && let Some(merged) = merge_methods(node, &imports)
                {
                    comments.insert(node_address(node), merged);
                }
                true
            });
        }
        if comments.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            if let Some((doc_index, comment)) = comments.get(&node_address(node)) {
                doctrineannotation::update_doc_comment(arena, node, *doc_index, comment);
            }
            true
        });
        true
    }
}

/// The doc comment index and rewritten text of a method whose `@Method` merges into its routes.
fn merge_methods(method: &Node<'_>, imports: &Imports) -> Option<(usize, String)> {
    let (doc_index, comment) = doctrineannotation::doc_comment(method)?;
    let doc = doctrineannotation::parse(comment)?;
    let tags = doc.tags();
    let mut method_tag: Option<&Tag> = None;
    let mut routes: Vec<&Tag> = Vec::new();
    for tag in &tags {
        if method_tag.is_none() && is_annotation_of(tag, SENSIO_METHOD_CLASS, imports) {
            method_tag = Some(tag);
        } else if is_annotation_of(tag, SYMFONY_ROUTE_CLASS, imports) {
            routes.push(tag);
        }
    }
    let method_tag = method_tag?;
    if routes.is_empty() {
        return None;
    }
    let methods = http_methods(&method_tag.annotation.as_ref()?.items)?;

    let mut replacements = vec![Replacement {
        start_line: method_tag.start_line,
        end_line: method_tag.end_line,
        lines: doctrineannotation::trailing_lines(method_tag),
    }];
    for route in routes {
        let Some(annotation) = route.annotation.as_ref() else {
            continue;
        };
        if has_key(&annotation.items, "methods") {
            continue;
        }
        let mut items = annotation.items.clone();
        items.push(Item {
            key: Some(Box::new(Value {
                kind: Kind::Identifier,
                text: "methods".to_string(),
                items: Vec::new(),
                annotation: None,
            })),
            value: methods.clone(),
        });
        let mut line = print_annotation(&route.name, &items);
        if !route.trailing.is_empty() {
            line.push(' ');
            line.push_str(&route.trailing);
        }
        replacements.push(Replacement {
            start_line: route.start_line,
            end_line: route.end_line,
            lines: vec![line],
        });
    }
    Some((doc_index, doc.rewrite(&replacements)))
}

/// Reads `methods={...}` or the unkeyed value of `@Method`, a single string becoming a list of one.
fn http_methods(items: &[Item]) -> Option<Value> {
    if let Some(item) = items.iter().find(|item| item.key_name() == Some("methods")) {
        return (item.value.kind == Kind::Array).then(|| item.value.clone());
    }
    let item = items.iter().find(|item| item.key.is_none())?;
    match item.value.kind {
        Kind::Array => Some(item.value.clone()),
        Kind::String => Some(Value {
            kind: Kind::Array,
            text: String::new(),
            items: vec![Item {
                key: None,
                value: item.value.clone(),
            }],
            annotation: None,
        }),
        _ => None,
    }
}

fn has_key(items: &[Item], key: &str) -> bool {
    items.iter().any(|item| item.key_name() == Some(key))
}

#[cfg(test)]
mod tests {
    use super::MergeMethodAnnotationToRouteAnnotation;
    use rustor_base::testing::assert_rule;

    #[test]
    fn merges_the_methods_into_the_route() {
        assert_rule(
            &MergeMethodAnnotationToRouteAnnotation,
            r#"<?php
use Sensio\Bundle\FrameworkExtraBundle\Configuration\Method;
use Symfony\Component\Routing\Annotation\Route;
class DefaultController
{
    /**
     * @Route("/show/{id}", name="show")
     * @Method({"GET", "HEAD"})
     * @Template("show.html.twig")
     */
    public function show($id)
    {
    }
}"#,
            r#"<?php
use Sensio\Bundle\FrameworkExtraBundle\Configuration\Method;
use Symfony\Component\Routing\Annotation\Route;
class DefaultController
{
    /**
     * @Route("/show/{id}", name="show", methods={"GET", "HEAD"})
     * @Template("show.html.twig")
     */
    public function show($id)
    {
    }
}"#,
        );
    }

    #[test]
    fn turns_a_single_method_into_a_list() {
        assert_rule(
            &MergeMethodAnnotationToRouteAnnotation,
            r#"<?php
use Sensio\Bundle\FrameworkExtraBundle\Configuration\Method;
use Symfony\Component\Routing\Annotation\Route;
class DefaultController
{
    /**
     * @Route("/first")
     * @Route("/second", methods={"PUT"})
     * @Method("POST")
     */
    public function post($id)
    {
    }
}"#,
            r#"<?php
use Sensio\Bundle\FrameworkExtraBundle\Configuration\Method;
use Symfony\Component\Routing\Annotation\Route;
class DefaultController
{
    /**
     * @Route("/first", methods={"POST"})
     * @Route("/second", methods={"PUT"})
     */
    public function post($id)
    {
    }
}"#,
        );
    }

    #[test]
    fn skips_without_a_symfony_route() {
        assert_rule(
            &MergeMethodAnnotationToRouteAnnotation,
            r#"<?php
use Sensio\Bundle\FrameworkExtraBundle\Configuration\Method;
class DefaultController
{
    /**
     * @Method({"GET", "HEAD"})
     */
    public function show($id)
    {
    }
}"#,
            r#"<?php
use Sensio\Bundle\FrameworkExtraBundle\Configuration\Method;
class DefaultController
{
    /**
     * @Method({"GET", "HEAD"})
     */
    public function show($id)
    {
    }
}"#,
        );
    }
}
