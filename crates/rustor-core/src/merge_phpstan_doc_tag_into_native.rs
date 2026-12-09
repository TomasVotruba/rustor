//! Promotes a `@phpstan-var`, `@phpstan-param` or `@phpstan-return` tag to
//! its native `@var`, `@param` or `@return` tag, dropping the weaker native
//! tag it overrules and keeping that tag's description when the promoted one
//! has none.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Arena, Node};
use php_parser::token::Token;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::{
    TagLine, doc_comment, function_leading_token_mut, method_leading_token_mut, parse_tag_line,
    property_leading_token_mut, update,
};
use rustor_base::rule::internal::nodewalk::inspect_mut;

const PHPSTAN_PREFIX: &str = "@phpstan-";

/// Merges phpstan doc tags into their native counterparts.
pub struct MergePhpstanDocTagIntoNative;

impl Rule for MergePhpstanDocTagIntoNative {
    fn name(&self) -> &'static str {
        "merge-phpstan-doc-tag-into-native"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let carrier = match node {
                Node::StmtPropertyList(node) => property_leading_token_mut(node),
                Node::StmtClassMethod(node) => method_leading_token_mut(node),
                Node::StmtFunction(node) => function_leading_token_mut(node),
                Node::StmtClassConstList(node) => {
                    if node.attr_groups.as_ref().is_some_and(|groups| !groups.is_empty()) {
                        None
                    } else if let Some(modifiers) = node.modifiers.as_mut().filter(|modifiers| !modifiers.is_empty()) {
                        match &mut modifiers[0] {
                            Node::Identifier(modifier) => modifier.identifier_tkn.as_mut(),
                            _ => None,
                        }
                    } else {
                        node.const_tkn.as_mut()
                    }
                }
                _ => None,
            };
            if let Some(carrier) = carrier {
                changed |= merge_on(arena, carrier);
            }
            true
        });
        changed
    }
}

fn merge_on<'a>(arena: &'a Arena, carrier: &mut &'a Token<'a>) -> bool {
    let Some((doc_index, comment)) = doc_comment(Some(carrier)) else {
        return false;
    };
    let Some(merged) = merge(comment) else {
        return false;
    };
    update(arena, carrier, doc_index, &merged);
    true
}

/// A typed tag of the docblock, spanning its line and the description lines
/// continuing it.
struct DocTag {
    key: String,
    line: usize,
    end: usize,
    phpstan: bool,
    tag: TagLine,
}

/// Rewrites the docblock text, or none when there is nothing to promote or
/// the layout is one it does not follow.
fn merge(comment: &str) -> Option<String> {
    let lines: Vec<&str> = comment.split('\n').collect();
    if lines.len() == 1 {
        return merge_single_line(comment);
    }
    if lines.len() < 3 {
        return None;
    }

    let tags = read_tags(&lines)?;
    let mut natives: HashMap<&str, Vec<&DocTag>> = HashMap::new();
    let mut promoted: Vec<&DocTag> = Vec::new();
    for tag in &tags {
        if !tag.phpstan {
            natives.entry(&tag.key).or_default().push(tag);
            continue;
        }
        if promoted.iter().any(|other| other.key == tag.key) {
            return None;
        }
        promoted.push(tag);
    }
    if promoted.is_empty() {
        return None;
    }

    let mut removed: HashSet<usize> = HashSet::new();
    let mut replaced: HashMap<usize, String> = HashMap::new();
    for phpstan_tag in promoted {
        let matching = natives
            .get(phpstan_tag.key.as_str())
            .map(Vec::as_slice)
            .unwrap_or_default();
        if matching.len() > 1 {
            return None;
        }
        let mut renamed = lines[phpstan_tag.line].replacen(PHPSTAN_PREFIX, "@", 1);
        let Some(native_tag) = matching.first() else {
            replaced.insert(phpstan_tag.line, renamed);
            continue;
        };

        let native_has_continuation = native_tag.end > native_tag.line;
        if native_has_continuation && phpstan_tag.tag.description.is_empty() {
            // the description continues below the native tag, so the promoted
            // type moves into the native line and the phpstan line goes
            if phpstan_tag.line != native_tag.end + 1 {
                return None;
            }
            let line = lines[native_tag.line];
            let native_type = &native_tag.tag.r#type;
            if native_type.is_empty() {
                return None;
            }
            let type_start = line.find(native_type.as_str())?;
            let rewritten = format!(
                "{}{}{}",
                &line[..type_start],
                phpstan_tag.tag.r#type,
                &line[type_start + native_type.len()..]
            );
            replaced.insert(native_tag.line, rewritten);
            removed.insert(phpstan_tag.line);
            continue;
        }

        removed.extend(native_tag.line..=native_tag.end);
        if phpstan_tag.tag.description.is_empty() && !native_tag.tag.description.is_empty() {
            renamed = format!(
                "{} {}",
                renamed.trim_end_matches([' ', '\t']),
                native_tag.tag.description
            );
        }
        replaced.insert(phpstan_tag.line, renamed);
    }

    let mut merged: Vec<String> = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        if removed.contains(&index) {
            continue;
        }
        merged.push(replaced.remove(&index).unwrap_or_else(|| line.to_string()));
    }

    // a removed native tag can leave a blank line right under the opener
    while merged.len() > 2 && is_blank(&merged[1]) {
        merged.remove(1);
    }
    Some(merged.join("\n"))
}

/// Renames the lone phpstan tag of a one-line docblock.
fn merge_single_line(comment: &str) -> Option<String> {
    let tag = parse_tag_line(comment)?;
    match tag.name.as_str() {
        "@phpstan-var" | "@phpstan-param" | "@phpstan-return" if balanced(&tag.description) => {
            Some(comment.replacen(PHPSTAN_PREFIX, "@", 1))
        }
        _ => None,
    }
}

/// Reads the `@var`, `@param` and `@return` tags and their phpstan variants.
/// A phpstan tag must sit on one line of its own, with a whole type.
fn read_tags(lines: &[&str]) -> Option<Vec<DocTag>> {
    let mut tags = Vec::new();
    for index in 1..lines.len() - 1 {
        let line = lines[index];
        let Some(mut tag) = parse_tag_line(line) else {
            continue;
        };
        let (native, phpstan) = match tag.name.strip_prefix(PHPSTAN_PREFIX) {
            Some(rest) => {
                let native = format!("@{rest}");
                let Some(renamed) = parse_tag_line(&line.replacen(PHPSTAN_PREFIX, "@", 1)) else {
                    continue;
                };
                tag = renamed;
                (native, true)
            }
            None => (tag.name.clone(), false),
        };
        if !matches!(native.as_str(), "@var" | "@param" | "@return") {
            continue;
        }

        let mut end = index;
        while end + 1 < lines.len() - 1 && is_continuation(lines[end + 1]) {
            end += 1;
        }
        if phpstan
            && (end > index
                || tag.r#type.is_empty()
                || !balanced(&tag.r#type)
                || (native == "@param" && tag.variable.is_empty()))
        {
            return None;
        }
        tags.push(DocTag {
            key: format!("{native} {}", tag.variable_name()),
            line: index,
            end,
            phpstan,
            tag,
        });
    }
    Some(tags)
}

fn is_continuation(line: &str) -> bool {
    let text = line.trim().trim_start_matches('*').trim();
    !text.is_empty() && !text.starts_with('@') && !text.starts_with('/')
}

fn is_blank(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.is_empty() || trimmed == "*"
}

fn balanced(type_text: &str) -> bool {
    let mut depth = 0;
    for character in type_text.chars() {
        match character {
            '<' | '{' | '(' | '[' => depth += 1,
            '>' | '}' | ')' | ']' => depth -= 1,
            _ => {}
        }
    }
    depth == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn merges_the_phpstan_var() {
        assert_rule(
            &MergePhpstanDocTagIntoNative,
            "<?php\n\nfinal class SomeClass\n{\n    /**\n     * @var Collection\n     *\n     * @phpstan-var Collection<int, string>\n     */\n    private $items;\n}",
            "<?php\n\nfinal class SomeClass\n{\n    /**\n     * @var Collection<int, string>\n     */\n    private $items;\n}",
        );
    }

    #[test]
    fn renames_a_lone_phpstan_var() {
        assert_rule(
            &MergePhpstanDocTagIntoNative,
            "<?php\n\nfinal class SomeClass\n{\n    /**\n     * @phpstan-var Collection<int, string>\n     */\n    private $items;\n}",
            "<?php\n\nfinal class SomeClass\n{\n    /**\n     * @var Collection<int, string>\n     */\n    private $items;\n}",
        );
    }

    #[test]
    fn merges_params_and_return() {
        assert_rule(
            &MergePhpstanDocTagIntoNative,
            "<?php\n\nfinal class SomeClass\n{\n    /**\n     * @param array $values\n     * @phpstan-param array<int, string> $values\n     *\n     * @return array\n     * @phpstan-return array<int, string>\n     */\n    public function process($values)\n    {\n        return $values;\n    }\n}",
            "<?php\n\nfinal class SomeClass\n{\n    /**\n     * @param array<int, string> $values\n     *\n     * @return array<int, string>\n     */\n    public function process($values)\n    {\n        return $values;\n    }\n}",
        );
    }

    #[test]
    fn keeps_the_native_description() {
        assert_rule(
            &MergePhpstanDocTagIntoNative,
            "<?php\n\nfinal class SomeClass\n{\n    /**\n     * @return array some items\n     * @phpstan-return list<string>\n     */\n    public function items(): array\n    {\n    }\n}",
            "<?php\n\nfinal class SomeClass\n{\n    /**\n     * @return list<string> some items\n     */\n    public function items(): array\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_multi_line_native_description() {
        assert_rule(
            &MergePhpstanDocTagIntoNative,
            "<?php\n\nfinal class SomeClass\n{\n    /**\n     * @param string|array $pattern Optional regex\n     *                       spanning a line.\n     * @phpstan-param string|list<string> $pattern\n     */\n    public function layer($pattern)\n    {\n    }\n}",
            "<?php\n\nfinal class SomeClass\n{\n    /**\n     * @param string|list<string> $pattern Optional regex\n     *                       spanning a line.\n     */\n    public function layer($pattern)\n    {\n    }\n}",
        );
    }

    #[test]
    fn renames_a_one_line_docblock() {
        assert_rule(
            &MergePhpstanDocTagIntoNative,
            "<?php\n\nfinal class SomeClass\n{\n    /** @phpstan-var list<int> */\n    private $items;\n}",
            "<?php\n\nfinal class SomeClass\n{\n    /** @var list<int> */\n    private $items;\n}",
        );
    }

    #[test]
    fn leaves_a_docblock_without_phpstan_tags() {
        let source =
            "<?php\n\nfinal class SomeClass\n{\n    /**\n     * @var Collection\n     */\n    private $items;\n}";
        assert_rule(&MergePhpstanDocTagIntoNative, source, source);
    }

    #[test]
    fn leaves_a_multi_line_phpstan_type() {
        let source = "<?php\n\nfinal class SomeClass\n{\n    /**\n     * @phpstan-var array{\n     *     a: int\n     * }\n     */\n    private $items;\n}";
        assert_rule(&MergePhpstanDocTagIntoNative, source, source);
    }
}
