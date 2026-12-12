//! Finds the route of a controller action, as an attribute or an annotation.

use std::collections::HashMap;

use php_parser::ast::{Attribute, Node, StmtClassMethod};
use php_parser::visitor::nsresolver::resolved_name;

use super::array::array_items;
use crate::rule::internal::callarg::string_value;
use crate::rule::internal::docblock;
use crate::rule::internal::docclass::Imports;
use crate::rule::internal::doctrineannotation::{self, Annotation, Kind};
use crate::rule::internal::nodeutil::identifier_name;

/// The Route annotation and attribute classes, lowercased.
const ROUTE_CLASSES: &[&str] = &[
    "symfony\\component\\routing\\annotation\\route",
    "symfony\\component\\routing\\attribute\\route",
];

/// The first `#[Route]` attribute or `@Route` annotation of a method.
pub enum Route<'t, 'a> {
    Attribute(&'t Attribute<'a>),
    Annotation(Annotation),
}

/// The route of a method, the attribute first.
pub fn method_route<'t, 'a>(method: &'t StmtClassMethod<'a>, imports: &Imports) -> Option<Route<'t, 'a>> {
    find_attribution(method, ROUTE_CLASSES, imports)
}

/// The route of a method, matching only the `Symfony\Component\Routing\Annotation\Route` class, like Rector's
/// `SymfonyAnnotation::ROUTE`.
pub fn method_annotation_route<'t, 'a>(method: &'t StmtClassMethod<'a>, imports: &Imports) -> Option<Route<'t, 'a>> {
    find_attribution(method, &ROUTE_CLASSES[..1], imports)
}

/// Whether a method carries an attribute or an annotation of one of the classes, given lowercased.
pub fn has_attribution(method: &StmtClassMethod<'_>, classes: &[&str], imports: &Imports) -> bool {
    find_attribution(method, classes, imports).is_some()
}

fn find_attribution<'t, 'a>(
    method: &'t StmtClassMethod<'a>,
    classes: &[&str],
    imports: &Imports,
) -> Option<Route<'t, 'a>> {
    for group in method.attr_groups.iter().flatten() {
        let Node::AttributeGroup(group) = group else {
            continue;
        };
        for attribute in group.attrs.iter().flatten() {
            let Node::Attribute(attribute) = attribute else {
                continue;
            };
            let resolved = attribute.name.as_ref().and_then(resolved_name).unwrap_or_default();
            let lowered = resolved.strip_prefix('\\').unwrap_or(resolved).to_lowercase();
            if classes.contains(&lowered.as_str()) {
                return Some(Route::Attribute(attribute));
            }
        }
    }
    let (_, comment) = docblock::doc_comment(docblock::method_leading_token(method))?;
    let parsed = doctrineannotation::parse(comment)?;
    for tag in parsed.tags() {
        if imports
            .resolve(&tag.name)
            .is_some_and(|name| classes.contains(&name.to_lowercase().as_str()))
        {
            let annotation = tag.annotation.unwrap_or(Annotation {
                name: tag.name,
                items: Vec::new(),
            });
            return Some(Route::Annotation(annotation));
        }
    }
    None
}

impl Route<'_, '_> {
    /// Maps each route parameter to the regex its `requirements` option sets, for string keys and values.
    pub fn requirements(&self) -> HashMap<String, String> {
        let mut requirements = HashMap::new();
        match self {
            Route::Annotation(annotation) => {
                for item in &annotation.items {
                    if item.key_name() != Some("requirements") || item.value.kind != Kind::Array {
                        continue;
                    }
                    for requirement in &item.value.items {
                        if let Some(name) = requirement.key_name()
                            && requirement.value.kind == Kind::String
                        {
                            requirements.insert(name.to_string(), requirement.value.text.clone());
                        }
                    }
                }
            }
            Route::Attribute(attribute) => {
                for argument in attribute.args.iter().flatten() {
                    let Node::Argument(argument) = argument else {
                        continue;
                    };
                    if identifier_name(argument.name.as_ref()) != Some("requirements") {
                        continue;
                    }
                    let Some(items) = argument.expr.as_ref().and_then(array_items) else {
                        continue;
                    };
                    for item in items {
                        let name = item.key.as_ref().and_then(string_value);
                        let regex = item.val.as_ref().and_then(string_value);
                        if let (Some(name), Some(regex)) = (name, regex) {
                            requirements.insert(
                                String::from_utf8_lossy(&name).into_owned(),
                                String::from_utf8_lossy(&regex).into_owned(),
                            );
                        }
                    }
                }
            }
        }
        requirements
    }
}
