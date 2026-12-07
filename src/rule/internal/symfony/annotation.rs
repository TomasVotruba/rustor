//! Reads and prints Doctrine-style annotations of the Sensio and Symfony routing classes.

use crate::rule::internal::docclass::Imports;
use crate::rule::internal::doctrineannotation::{Item, Kind, Replacement, Tag, Value};

pub const SENSIO_ROUTE_CLASS: &str = "Sensio\\Bundle\\FrameworkExtraBundle\\Configuration\\Route";
pub const SENSIO_METHOD_CLASS: &str = "Sensio\\Bundle\\FrameworkExtraBundle\\Configuration\\Method";
pub const SYMFONY_ROUTE_CLASS: &str = "Symfony\\Component\\Routing\\Annotation\\Route";

/// Whether a tag's arguments parsed and its name resolves to class.
pub fn is_annotation_of(tag: &Tag, class: &str, imports: &Imports) -> bool {
    tag.annotation.is_some()
        && imports
            .resolve(&tag.name)
            .is_some_and(|resolved| resolved.eq_ignore_ascii_case(class))
}

/// The items not keyed with key.
pub fn without_key(items: &[Item], key: &str) -> Vec<Item> {
    items
        .iter()
        .filter(|item| item.key_name() != Some(key))
        .cloned()
        .collect()
}

/// Prints `@Name` or `@Name(items)` in Doctrine annotation syntax.
pub fn print_annotation(name: &str, items: &[Item]) -> String {
    if items.is_empty() {
        return format!("@{name}");
    }
    format!("@{name}({})", print_items(items))
}

fn print_items(items: &[Item]) -> String {
    items
        .iter()
        .map(|item| {
            let value = print_value(&item.value);
            match &item.key {
                Some(key) => format!("{}={value}", print_value(key)),
                None => value,
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn print_value(value: &Value) -> String {
    match value.kind {
        Kind::String => format!("\"{}\"", value.text.replace('"', "\"\"")),
        Kind::Null => "null".to_string(),
        Kind::Array => format!("{{{}}}", print_items(&value.items)),
        Kind::Nested => match &value.annotation {
            Some(annotation) => print_annotation(&annotation.name, &annotation.items),
            None => value.text.clone(),
        },
        _ => value.text.clone(),
    }
}

/// The replacement that adds lines at the end of a docblock of line_count lines, before its closing line.
pub fn append_lines(line_count: usize, lines: &[String]) -> Replacement {
    Replacement {
        start_line: line_count.saturating_sub(1),
        end_line: line_count.saturating_sub(2),
        // the closing line's prefix has no space after its `*`
        lines: lines.iter().map(|line| format!(" {line}")).collect(),
    }
}
