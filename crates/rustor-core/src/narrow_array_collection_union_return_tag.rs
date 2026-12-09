//! Rewrites a `@return` tag that unions an item array with a Doctrine collection to the collection generic:
//! `@return LeadEventLog[]|ArrayCollection` becomes `@return ArrayCollection<int, LeadEventLog>`. Only the
//! docblock changes.

use php_parser::ast::{Arena, Node};
use php_parser::token::Token;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::arraydoc::set_tag_type;
use rustor_base::rule::internal::docblock::{
    count_tags, doc_comment, function_leading_token_mut, method_leading_token_mut, parse_tag_line,
};
use rustor_base::rule::internal::nodewalk::inspect_mut;

/// Narrows `Item[]|Collection` return tags to `Collection<int, Item>`.
#[derive(Default)]
pub struct NarrowArrayCollectionUnionReturnTag;

impl Rule for NarrowArrayCollectionUnionReturnTag {
    fn name(&self) -> &'static str {
        "narrow-array-collection-union-return-tag"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let carrier = match node {
                Node::StmtClassMethod(method) => method_leading_token_mut(method),
                Node::StmtFunction(function) => function_leading_token_mut(function),
                _ => return true,
            };
            if let Some(carrier) = carrier {
                changed |= narrow_return_tag(arena, carrier);
            }
            true
        });
        changed
    }
}

fn narrow_return_tag<'a>(arena: &'a Arena, carrier: &mut &'a Token<'a>) -> bool {
    let Some((_, comment)) = doc_comment(Some(carrier)) else {
        return false;
    };
    if count_tags(comment, "@return") != 1 {
        return false;
    }
    let Some(tag) = comment
        .split('\n')
        .filter_map(parse_tag_line)
        .find(|tag| tag.name == "@return")
    else {
        return false;
    };
    collection_generic(&tag.r#type).is_some_and(|generic| set_tag_type(arena, Some(carrier), "@return", "", &generic))
}

/// Turns `Item[]|Collection`, in either order, into `Collection<int, Item>`.
fn collection_generic(type_text: &str) -> Option<String> {
    let members: Vec<&str> = type_text.split('|').collect();
    if members.len() != 2 {
        return None;
    }
    let (mut item_type, mut collection_type) = ("", "");
    for member in members {
        if let Some(item) = member.strip_suffix("[]")
            && is_identifier(item)
        {
            item_type = item;
            continue;
        }
        if is_identifier(member) && is_collection(member) {
            collection_type = member;
        }
    }
    if item_type.is_empty() || collection_type.is_empty() {
        return None;
    }
    Some(format!("{collection_type}<int, {item_type}>"))
}

/// Whether the text is a plain type name, optionally namespaced.
fn is_identifier(name: &str) -> bool {
    let name = name.strip_prefix('\\').unwrap_or(name);
    name.split('\\').all(|segment| {
        let mut characters = segment.chars();
        characters
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
            && characters.all(|character| character.is_ascii_alphanumeric() || character == '_')
    })
}

fn is_collection(name: &str) -> bool {
    let short_name = name.rsplit_once('\\').map_or(name, |(_, short)| short);
    short_name == "Collection" || short_name == "ArrayCollection"
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn method(return_tag: &str, native_type: &str) -> String {
        format!(
            "<?php
class SomeClass
{{
    /**
     * @return {return_tag}
     */
    public function getItems(): {native_type}
    {{
        return $this->items;
    }}
}}"
        )
    }

    #[test]
    fn rule_apply() {
        let cases = [
            (
                "narrows an item array and array collection union",
                method("LeadEventLog[]|ArrayCollection", "ArrayCollection"),
                method("ArrayCollection<int, LeadEventLog>", "ArrayCollection"),
            ),
            (
                "narrows the reversed order",
                method("Collection|Item[]", "Collection"),
                method("Collection<int, Item>", "Collection"),
            ),
            (
                "keeps a qualified collection name and the description",
                method(
                    "\\Doctrine\\Common\\Collections\\Collection|Item[] the items",
                    "Collection",
                ),
                method(
                    "\\Doctrine\\Common\\Collections\\Collection<int, Item> the items",
                    "Collection",
                ),
            ),
            (
                "narrows a function tag",
                "<?php\n/**\n * @return Item[]|Collection\n */\nfunction run()\n{\n}".to_string(),
                "<?php\n/**\n * @return Collection<int, Item>\n */\nfunction run()\n{\n}".to_string(),
            ),
            (
                "skips an already generic collection",
                method("ArrayCollection<int, LeadEventLog>", "ArrayCollection"),
                method("ArrayCollection<int, LeadEventLog>", "ArrayCollection"),
            ),
            (
                "skips a union with a non-collection",
                method("LeadEventLog[]|SomeIterator", "iterable"),
                method("LeadEventLog[]|SomeIterator", "iterable"),
            ),
            (
                "skips a three-member union",
                method("Item[]|Collection|null", "?Collection"),
                method("Item[]|Collection|null", "?Collection"),
            ),
            (
                "skips a generic item array",
                method("array<Item>[]|Collection", "Collection"),
                method("array<Item>[]|Collection", "Collection"),
            ),
        ];
        for (name, source, expected) in cases {
            eprintln!("case: {name}");
            assert_rule(&NarrowArrayCollectionUnionReturnTag, &source, &expected);
        }
    }
}
