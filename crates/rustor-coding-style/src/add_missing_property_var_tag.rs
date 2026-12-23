//! Turns a property docblock whose sole content is a bare type into a `@var`
//! tag: `/** Foo */` above a property becomes `/** @var Foo */`.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::{comment_index, property_leading_token_mut, update};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::inspect_mut;

/// Lowercase words that are types despite carrying no uppercase letter or
/// type punctuation, so they are not mistaken for prose.
const BUILTIN_TYPES: [&str; 22] = [
    "int", "integer", "string", "bool", "boolean", "float", "double", "array", "object", "mixed", "callable",
    "iterable", "self", "static", "parent", "void", "null", "false", "true", "resource", "scalar", "number",
];

/// Adds a `@var` tag to a property whose docblock is a bare type.
pub struct AddMissingPropertyVarTag;

impl Rule for AddMissingPropertyVarTag {
    fn name(&self) -> &'static str {
        "add-missing-property-var-tag"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtPropertyList(property) = node else {
                return true;
            };
            let Some(carrier) = property_leading_token_mut(property) else {
                return true;
            };
            let free_floating = carrier.free_floating.unwrap_or_default();
            let Some(doc_index) = comment_index(free_floating) else {
                return true;
            };
            if let Some(updated) = add_var_tag(text(free_floating[doc_index].value)) {
                update(arena, carrier, doc_index, &updated);
                changed = true;
            }
            true
        });
        changed
    }
}

/// Prepends `@var ` to a docblock whose only content is a bare type, or none
/// when it holds anything else.
fn add_var_tag(doc_comment: &str) -> Option<String> {
    let mut lines: Vec<String> = doc_comment.split('\n').map(str::to_string).collect();
    let mut content: Option<(usize, String)> = None;
    for (index, line) in lines.iter().enumerate() {
        let stripped = strip_scaffolding(line);
        if stripped.is_empty() {
            continue;
        }
        if content.is_some() {
            return None;
        }
        content = Some((index, stripped.to_string()));
    }
    let (content_index, content) = content?;
    if !is_bare_type(&content) {
        return None;
    }
    lines[content_index] = lines[content_index].replacen(&content, &format!("@var {content}"), 1);
    Some(lines.join("\n"))
}

/// Removes a docblock line's comment framing - the `/**` opener, the `*/`
/// closer and the leading `*` - leaving the text it carries.
fn strip_scaffolding(line: &str) -> &str {
    let trimmed = line.trim();
    let trimmed = trimmed.strip_prefix("/**").unwrap_or(trimmed);
    let trimmed = trimmed.strip_prefix("/*").unwrap_or(trimmed);
    let trimmed = trimmed.strip_suffix("*/").unwrap_or(trimmed);
    trimmed.trim_start_matches('*').trim()
}

/// Whether text is a single token shaped like a type. An all-lowercase word
/// that is not a known builtin is prose, not a type.
fn is_bare_type(text: &str) -> bool {
    if !matches_type_shape(text.as_bytes()) {
        return false;
    }
    let lower_word = !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_lowercase());
    !lower_word || BUILTIN_TYPES.contains(&text)
}

/// An optional `?` followed by one or more members joined by `|` or `&`.
fn matches_type_shape(bytes: &[u8]) -> bool {
    let mut position = usize::from(bytes.first() == Some(&b'?'));
    loop {
        let Some(end) = type_member_end(bytes, position) else {
            return false;
        };
        match bytes.get(end) {
            None => return true,
            Some(b'|' | b'&') => position = end + 1,
            Some(_) => return false,
        }
    }
}

/// The end of a type member at position: an optional leading `\`, name
/// segments joined by `\` and any trailing `[]` markers.
fn type_member_end(bytes: &[u8], mut position: usize) -> Option<usize> {
    if bytes.get(position) == Some(&b'\\') {
        position += 1;
    }
    position = identifier_end(bytes, position)?;
    while bytes.get(position) == Some(&b'\\') {
        position = identifier_end(bytes, position + 1)?;
    }
    while bytes.get(position) == Some(&b'[') && bytes.get(position + 1) == Some(&b']') {
        position += 2;
    }
    Some(position)
}

fn identifier_end(bytes: &[u8], position: usize) -> Option<usize> {
    let first = *bytes.get(position)?;
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return None;
    }
    let length = bytes[position..]
        .iter()
        .take_while(|byte| byte.is_ascii_alphanumeric() || **byte == b'_')
        .count();
    Some(position + length)
}

#[cfg(test)]
mod tests {
    use super::AddMissingPropertyVarTag;
    use rustor_base::testing::assert_rule;

    #[test]
    fn applies() {
        let cases = [
            // adds @var to a single line bare type
            (
                "<?php\nclass A {\n    /** EntityManagerInterface */\n    protected $em;\n}",
                "<?php\nclass A {\n    /** @var EntityManagerInterface */\n    protected $em;\n}",
            ),
            // adds @var to a multi line bare type
            (
                "<?php\nclass A {\n    /**\n     * Foo\n     */\n    private $foo;\n}",
                "<?php\nclass A {\n    /**\n     * @var Foo\n     */\n    private $foo;\n}",
            ),
            // adds @var to a bare builtin type
            (
                "<?php\nclass A {\n    /** int */\n    private $count;\n}",
                "<?php\nclass A {\n    /** @var int */\n    private $count;\n}",
            ),
            // adds @var to a fully qualified type
            (
                "<?php\nclass A {\n    /** \\Vendor\\Pkg\\Foo */\n    private $foo;\n}",
                "<?php\nclass A {\n    /** @var \\Vendor\\Pkg\\Foo */\n    private $foo;\n}",
            ),
            // adds @var to a nullable type
            (
                "<?php\nclass A {\n    /** ?Foo */\n    private $foo;\n}",
                "<?php\nclass A {\n    /** @var ?Foo */\n    private $foo;\n}",
            ),
            // adds @var to a union type
            (
                "<?php\nclass A {\n    /** Foo|Bar */\n    private $foo;\n}",
                "<?php\nclass A {\n    /** @var Foo|Bar */\n    private $foo;\n}",
            ),
            // adds @var to an array type
            (
                "<?php\nclass A {\n    /** Foo[] */\n    private $items;\n}",
                "<?php\nclass A {\n    /** @var Foo[] */\n    private $items;\n}",
            ),
            // adds @var even when a native type is present
            (
                "<?php\nclass A {\n    /** Foo */\n    private Foo $foo;\n}",
                "<?php\nclass A {\n    /** @var Foo */\n    private Foo $foo;\n}",
            ),
            // leaves a prose comment untouched
            (
                "<?php\nclass A {\n    /** the entity manager */\n    protected $em;\n}",
                "<?php\nclass A {\n    /** the entity manager */\n    protected $em;\n}",
            ),
            // leaves a single lowercase word that is not a type
            (
                "<?php\nclass A {\n    /** todo */\n    private $foo;\n}",
                "<?php\nclass A {\n    /** todo */\n    private $foo;\n}",
            ),
            // leaves a docblock that already has @var
            (
                "<?php\nclass A {\n    /** @var Foo */\n    private $foo;\n}",
                "<?php\nclass A {\n    /** @var Foo */\n    private $foo;\n}",
            ),
            // leaves an annotation untouched
            (
                "<?php\nclass A {\n    /** @Assert\\NotNull */\n    private $foo;\n}",
                "<?php\nclass A {\n    /** @Assert\\NotNull */\n    private $foo;\n}",
            ),
            // leaves a type followed by a description
            (
                "<?php\nclass A {\n    /** Foo the manager */\n    private $foo;\n}",
                "<?php\nclass A {\n    /** Foo the manager */\n    private $foo;\n}",
            ),
            // leaves a property without a docblock
            (
                "<?php\nclass A {\n    private $foo;\n}",
                "<?php\nclass A {\n    private $foo;\n}",
            ),
        ];
        for (source, expected) in cases {
            assert_rule(&AddMissingPropertyVarTag, source, expected);
        }
    }
}
