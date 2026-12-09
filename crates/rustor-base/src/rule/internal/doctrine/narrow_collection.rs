//! Narrows a docblock union of a Collection with arrays, iterables or
//! ArrayCollection to a generic Collection.

use super::class_like::is_doc_class_spelled;
use super::doc_type::{DocTag, DocType, DocTypeKind};
use super::{ARRAY_COLLECTION_CLASS, COLLECTION_CLASS};
use crate::rule::internal::docclass::Imports;

/// Narrows a docblock type mixing a Collection with an array, iterable,
/// ArrayCollection or null to a generic Collection, as Rector's
/// UnionCollectionTagValueNodeNarrower does. native_collection tells that the
/// native type is Collection already, so null and a nullable wrapper go too.
pub fn narrow_collection_union(tag: &mut DocTag, native_collection: bool, imports: &Imports) -> bool {
    let doc_type = &mut tag.r#type;
    if doc_type.kind == DocTypeKind::Generic && native_collection && doc_type.name == "iterable" {
        doc_type.name = collection_name();
        doc_type.raw.clear();
        add_int_key_if_missing(doc_type);
        return true;
    }
    if doc_type.kind == DocTypeKind::Nullable {
        if !native_collection {
            return false;
        }
        let mut inner = doc_type.types[0].clone();
        add_int_key_if_missing(&mut inner);
        if inner.kind == DocTypeKind::Generic && !inner.name.ends_with("Collection") {
            inner.name = collection_name();
            inner.raw.clear();
        }
        tag.r#type = inner;
        return true;
    }
    narrow_union(tag, native_collection, imports)
}

fn narrow_union(tag: &mut DocTag, native_collection: bool, imports: &Imports) -> bool {
    let union = &tag.r#type;
    if union.kind != DocTypeKind::Union && union.kind != DocTypeKind::Intersection {
        return false;
    }
    let has_collection = union
        .types
        .iter()
        .any(|member| is_collection_identifier(member, imports));
    // A generic iterable becomes a Collection only next to one, never in a plain union like
    // `iterable<string>|string`, as rector-doctrine #577.
    let collection_context = has_collection
        || native_collection
        || union
            .types
            .iter()
            .any(|member| is_doc_class_spelled(&member.name, ARRAY_COLLECTION_CLASS, imports));

    let (mut changed, mut has_array, mut has_generic_iterable) = (false, false, false);
    let (mut array_value, mut array_key): (Option<DocType>, Option<DocType>) = (None, None);
    let mut kept = Vec::new();
    for member in &union.types {
        let mut member = member.clone();
        if member.kind == DocTypeKind::Generic && member.name == "array" {
            has_array = true;
            match member.types.as_slice() {
                [key, value] => (array_key, array_value) = (Some(key.clone()), Some(value.clone())),
                [value] => array_value = Some(value.clone()),
                _ => {}
            }
        } else if member.kind == DocTypeKind::Array {
            has_array = true;
            array_value = Some(member.types[0].clone());
        } else if member.kind == DocTypeKind::Identifier && member.name == "null" && native_collection {
            changed = true;
            continue;
        } else if member.kind == DocTypeKind::Identifier
            && is_doc_class_spelled(&member.name, ARRAY_COLLECTION_CLASS, imports)
        {
            member = DocType::identifier(&collection_name());
            changed = true;
        } else if member.kind == DocTypeKind::Generic
            && ((member.name == "iterable" && collection_context)
                || is_doc_class_spelled(&member.name, ARRAY_COLLECTION_CLASS, imports))
        {
            member.name = collection_name();
            member.raw.clear();
            (changed, has_generic_iterable) = (true, true);
        }
        kept.push(member);
    }
    if (!has_array || !has_collection) && !changed {
        return false;
    }

    if has_collection && has_generic_iterable {
        kept.retain(|member| !is_collection_identifier(member, imports));
    }
    if let Some(array_value) = array_value {
        let array_key = array_key.unwrap_or_else(|| DocType::identifier("int"));
        tag.r#type = DocType::generic(&collection_name(), vec![array_key, array_value]);
        return true;
    }
    kept.retain(|member| !member.is_identifier("array") && (!native_collection || !member.is_identifier("null")));
    match kept.len() {
        0 => false,
        1 => {
            tag.r#type = kept.remove(0);
            true
        }
        _ => {
            tag.r#type.types = kept;
            tag.r#type.raw.clear();
            true
        }
    }
}

fn collection_name() -> String {
    format!("\\{COLLECTION_CLASS}")
}

/// Gives a single-argument generic the `int` key.
fn add_int_key_if_missing(doc_type: &mut DocType) {
    if doc_type.kind != DocTypeKind::Generic || doc_type.types.len() != 1 {
        return;
    }
    doc_type.types.insert(0, DocType::identifier("int"));
    doc_type.raw.clear();
}

fn is_collection_identifier(doc_type: &DocType, imports: &Imports) -> bool {
    doc_type.kind == DocTypeKind::Identifier
        && (is_doc_class_spelled(&doc_type.name, COLLECTION_CLASS, imports)
            || is_doc_class_spelled(&doc_type.name, ARRAY_COLLECTION_CLASS, imports))
}

#[cfg(test)]
mod tests {
    use super::narrow_collection_union;
    use crate::rule::internal::docclass;
    use crate::rule::internal::doctrine::{DocTag, DocType};
    use crate::testing::with_root;

    #[test]
    fn narrows_collection_unions() {
        let cases = [
            (
                "ArrayCollection<int>|null",
                false,
                "\\Doctrine\\Common\\Collections\\Collection<int>|null",
            ),
            ("Collection<int>|null", true, "Collection<int>"),
            (
                "Collection|int[]",
                false,
                "\\Doctrine\\Common\\Collections\\Collection<int, int>",
            ),
            (
                "Collection|array<string, Item>",
                false,
                "\\Doctrine\\Common\\Collections\\Collection<string, Item>",
            ),
            (
                "(Collection & iterable<Item>)",
                false,
                "\\Doctrine\\Common\\Collections\\Collection<Item>",
            ),
            (
                "iterable<Item>",
                true,
                "\\Doctrine\\Common\\Collections\\Collection<int, Item>",
            ),
            (
                "?iterable<Item>",
                true,
                "\\Doctrine\\Common\\Collections\\Collection<int, Item>",
            ),
            ("?Collection<Item>", false, ""),
            ("Item[]|null", false, ""),
            ("Collection<int, Item>", true, ""),
            ("iterable<string>|string", false, ""),
            ("iterable<Item>|Item[]", false, ""),
            (
                "iterable<Item>|null",
                true,
                "\\Doctrine\\Common\\Collections\\Collection<Item>",
            ),
        ];
        let source = "<?php namespace App; use Doctrine\\Common\\Collections\\Collection; use Doctrine\\Common\\Collections\\ArrayCollection;";
        with_root(source, |_, root| {
            let imports = docclass::collect(root);
            for (type_text, native_collection, expected) in cases {
                let mut tag = DocTag {
                    name: "@var".to_string(),
                    variable: String::new(),
                    r#type: DocType::parse(type_text).expect("parses"),
                    first: true,
                };
                let changed = narrow_collection_union(&mut tag, native_collection, &imports);
                assert_eq!(changed, !expected.is_empty(), "{type_text}");
                if changed {
                    assert_eq!(tag.r#type.to_string(), expected, "{type_text}");
                }
            }
        });
    }
}
