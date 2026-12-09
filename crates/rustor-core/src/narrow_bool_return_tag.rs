//! Narrows `bool` in a union `@return` tag to `false` or `true` when the native union return type allows only
//! that one of them: `@return bool|string[]` on `: false|array` becomes `@return false|string[]`. Only the
//! docblock changes.

use php_parser::ast::{Arena, Node};
use php_parser::token::Token;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::{
    self, count_tags, doc_comment, function_leading_token_mut, method_leading_token_mut, parse_tag_line, type_to_string,
};
use rustor_base::rule::internal::nodewalk::inspect_mut;

/// Narrows `bool` in union return tags to the native boolean constant.
#[derive(Default)]
pub struct NarrowBoolReturnTag;

impl Rule for NarrowBoolReturnTag {
    fn name(&self) -> &'static str {
        "narrow-bool-return-tag"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let (return_type, carrier) = match node {
                Node::StmtClassMethod(method) => {
                    let return_type = native_constant(method.return_type.as_ref());
                    (return_type, method_leading_token_mut(method))
                }
                Node::StmtFunction(function) => {
                    let return_type = native_constant(function.return_type.as_ref());
                    (return_type, function_leading_token_mut(function))
                }
                _ => return true,
            };
            if let (Some(constant), Some(carrier)) = (return_type, carrier) {
                changed |= narrow_return_tag(arena, carrier, constant);
            }
            true
        });
        changed
    }
}

fn native_constant(return_type: Option<&Node<'_>>) -> Option<&'static str> {
    let return_type = return_type?;
    if !matches!(return_type, Node::Union(_)) {
        return None;
    }
    native_bool_constant(&type_to_string(return_type))
}

fn narrow_return_tag<'a>(arena: &'a Arena, carrier: &mut &'a Token<'a>, constant: &str) -> bool {
    let Some((doc_index, comment)) = doc_comment(Some(carrier)) else {
        return false;
    };
    if count_tags(comment, "@return") != 1 {
        return false;
    }
    let mut lines: Vec<String> = comment.split('\n').map(str::to_string).collect();
    for index in 0..lines.len() {
        let Some(tag) = parse_tag_line(&lines[index]).filter(|tag| tag.name == "@return") else {
            continue;
        };
        let Some(narrowed) = narrow_type(&tag.r#type, constant) else {
            return false;
        };
        let line = &lines[index];
        let Some(tag_start) = line.find("@return") else {
            return false;
        };
        let Some(type_start) = line[tag_start..].find(tag.r#type.as_str()) else {
            return false;
        };
        let type_start = type_start + tag_start;
        lines[index] = format!(
            "{}{narrowed}{}",
            &line[..type_start],
            &line[type_start + tag.r#type.len()..]
        );
        docblock::update(arena, carrier, doc_index, &lines.join("\n"));
        return true;
    }
    false
}

/// `false` or `true` when a native union return type allows exactly that one boolean value.
fn native_bool_constant(native_type: &str) -> Option<&'static str> {
    if native_type.contains(['(', ')', '&']) {
        return None;
    }
    let members = docblock::type_members(native_type);
    if members.iter().any(|member| member == "bool") {
        return None;
    }
    let has_false = members.iter().any(|member| member == "false");
    let has_true = members.iter().any(|member| member == "true");
    match (has_false, has_true) {
        (true, false) => Some("false"),
        (false, true) => Some("true"),
        _ => None,
    }
}

/// Swaps the top-level `bool` members of a union docblock type for the constant, unless the union already
/// holds the constant.
fn narrow_type(type_text: &str, constant: &str) -> Option<String> {
    let mut members = split_union(type_text);
    if members.len() < 2 {
        return None;
    }
    let mut changed = false;
    for member in &mut members {
        let lowered = member.to_lowercase();
        if lowered == constant {
            return None;
        }
        if lowered == "bool" {
            *member = constant;
            changed = true;
        }
    }
    changed.then(|| members.join("|"))
}

/// Splits a docblock type at its top-level `|` separators, keeping generics and shapes whole.
fn split_union(type_text: &str) -> Vec<&str> {
    let mut members = Vec::new();
    let (mut depth, mut start) = (0, 0);
    for (index, character) in type_text.char_indices() {
        match character {
            '<' | '{' | '(' | '[' => depth += 1,
            '>' | '}' | ')' | ']' => depth -= 1,
            '|' if depth == 0 => {
                members.push(&type_text[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    members.push(&type_text[start..]);
    members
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
    public function run(): {native_type}
    {{
        return false;
    }}
}}"
        )
    }

    #[test]
    fn rule_apply() {
        let cases = [
            (
                "narrows bool to false",
                method("bool|string[]", "false|array"),
                method("false|string[]", "false|array"),
            ),
            (
                "narrows bool to true",
                method("bool|int[]", "true|array"),
                method("true|int[]", "true|array"),
            ),
            (
                "keeps generics whole",
                method("array<int|bool, string>|bool", "false|array"),
                method("array<int|bool, string>|false", "false|array"),
            ),
            (
                "narrows a function tag",
                "<?php\n/**\n * @return bool|string[]\n */\nfunction run(): false|array\n{\n    return false;\n}"
                    .to_string(),
                "<?php\n/**\n * @return false|string[]\n */\nfunction run(): false|array\n{\n    return false;\n}"
                    .to_string(),
            ),
            (
                "leaves a native bool untouched",
                method("bool|string[]", "bool|array"),
                method("bool|string[]", "bool|array"),
            ),
            (
                "leaves native false and true untouched",
                method("bool|string[]", "false|true|array"),
                method("bool|string[]", "false|true|array"),
            ),
            (
                "leaves a tag already holding the constant untouched",
                method("false|bool|string[]", "false|array"),
                method("false|bool|string[]", "false|array"),
            ),
            (
                "leaves a tag without bool untouched",
                method("string[]|null", "false|array"),
                method("string[]|null", "false|array"),
            ),
            (
                "leaves a non-union tag untouched",
                method("bool", "false|array"),
                method("bool", "false|array"),
            ),
        ];
        for (name, source, expected) in cases {
            eprintln!("case: {name}");
            assert_rule(&NarrowBoolReturnTag, &source, &expected);
        }
    }
}
