//! Adds an empty `defaults` to a Symfony route annotation without one, as the PartialUpdateTestRector of Rector's
//! partial value docblock update test does.

use php_parser::ast::{Arena, Node};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docclass::{self, Imports};
use rustor_base::rule::internal::doctrineannotation::{self, Item, Kind, Replacement, Value};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::symfony::{is_annotation_of, print_annotation};

const ROUTE_CLASS: &str = r"Symfony\Component\Routing\Annotation\Route";

/// Appends `defaults={}` to the first `@Route` of a method docblock.
pub struct PartialUpdateTest;

impl Rule for PartialUpdateTest {
    fn name(&self) -> &'static str {
        "partial-update-test"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let imports = docclass::collect(root);
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if matches!(node, Node::StmtClassMethod(_)) {
                changed |= add_defaults(context.arena, node, &imports);
            }
            true
        });
        changed
    }
}

fn add_defaults<'a>(arena: &'a Arena, node: &mut Node<'a>, imports: &Imports) -> bool {
    let Some((doc_index, comment)) = doctrineannotation::doc_comment(node) else {
        return false;
    };
    let Some(doc) = doctrineannotation::parse(comment) else {
        return false;
    };
    let tags = doc.tags();
    let Some(tag) = tags.iter().find(|tag| is_annotation_of(tag, ROUTE_CLASS, imports)) else {
        return false;
    };
    let Some(annotation) = tag.annotation.as_ref() else {
        return false;
    };
    if annotation.items.iter().any(|item| item.key_name() == Some("defaults")) {
        return false;
    }
    let value = |kind, text: &str| Value {
        kind,
        text: text.to_string(),
        items: Vec::new(),
        annotation: None,
    };
    let mut items = annotation.items.clone();
    items.push(Item {
        key: Some(Box::new(value(Kind::Identifier, "defaults"))),
        value: value(Kind::Array, ""),
    });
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
    true
}

#[cfg(test)]
mod tests {
    use super::PartialUpdateTest;
    use rustor_base::testing::assert_rule;

    #[test]
    fn adds_empty_defaults_to_the_route() {
        assert_rule(
            &PartialUpdateTest,
            "<?php
use Symfony\\Component\\Routing\\Annotation\\Route;
final class SomeController
{
    /**
     * @Since(\"6.4.0.1\")
     * @Route(\"/run\", name=\"run\", methods={\"POST\"})
     *
     * @return SomeJsonResponse
     */
    public function run()
    {
    }
}",
            "<?php
use Symfony\\Component\\Routing\\Annotation\\Route;
final class SomeController
{
    /**
     * @Since(\"6.4.0.1\")
     * @Route(\"/run\", name=\"run\", methods={\"POST\"}, defaults={})
     *
     * @return SomeJsonResponse
     */
    public function run()
    {
    }
}",
        );
    }

    #[test]
    fn skips_a_route_with_defaults_and_another_route_class() {
        for route_class in ["Symfony\\Component\\Routing\\Annotation\\Route", "App\\Route"] {
            let defaults = if route_class.starts_with("App") {
                ""
            } else {
                ", defaults={}"
            };
            let source = format!(
                "<?php
use {route_class};
final class SomeController
{{
    /**
     * @Route(\"/run\"{defaults})
     */
    public function run()
    {{
    }}
}}"
            );
            assert_rule(&PartialUpdateTest, &source, &source);
        }
    }
}
