//! Turns the PHP 8.4 `#[\Deprecated]` attribute into a `@deprecated` docblock
//! tag.

use php_parser::ast::{Arena, Attribute, AttributeGroup, Node, Vec};
use php_parser::token::TokenId;
use php_parser::visitor::leading::leading_token_mut;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::add_tags;
use rustor_base::rule::internal::funccall::plain_string;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token, set_leading_trivia};

/// Replaces `#[\Deprecated('use X', since: '1.5')]` on a method, function,
/// class constant or enum case with `/** @deprecated 1.5 use X */`.
#[derive(Default)]
pub struct DowngradeDeprecatedAttribute;

impl Rule for DowngradeDeprecatedAttribute {
    fn name(&self) -> &'static str {
        "downgrade-deprecated-attribute"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["deprecated"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            changed |= downgrade(arena, node);
            true
        });
        changed
    }
}

/// Walks the attributes of one declaration, turning each readable
/// `#[\Deprecated]` into a tag, reporting whether it changed any.
fn downgrade<'a>(arena: &'a Arena, node: &mut Node<'a>) -> bool {
    let mut changed = false;
    let mut group_index = 0;
    loop {
        let Some(group_count) = attribute_groups(node).map(<[Node<'a>]>::len) else {
            return changed;
        };
        if group_index >= group_count {
            return changed;
        }
        let mut attribute_index = 0;
        let mut group_removed = false;
        loop {
            let Some(groups) = attribute_groups(node) else {
                return changed;
            };
            let Node::AttributeGroup(group) = &groups[group_index] else {
                break;
            };
            let attribute_count = group.attrs.as_ref().map_or(0, |attrs| attrs.len());
            let Some(attribute) = group.attrs.as_ref().and_then(|attrs| attrs.get(attribute_index)) else {
                break;
            };
            attribute_index += 1;
            let Node::Attribute(attribute) = attribute else {
                continue;
            };
            if !is_deprecated(attribute) {
                continue;
            }
            let Some(tag) = deprecated_tag(attribute) else {
                continue;
            };
            if !can_add_tag(node, group_index, group) {
                continue;
            }
            attribute_index -= 1;
            changed = true;
            remove_attribute(arena, node, group_index, attribute_index);
            add_tags(arena, leading_token_mut(node), &[tag]);
            if attribute_count == 1 {
                group_removed = true;
                break;
            }
        }
        if !group_removed {
            group_index += 1;
        }
    }
}

fn attribute_groups<'t, 'a>(node: &'t Node<'a>) -> Option<&'t [Node<'a>]> {
    let groups = match node {
        Node::StmtClassMethod(typed) => &typed.attr_groups,
        Node::StmtFunction(typed) => &typed.attr_groups,
        Node::StmtClassConstList(typed) => &typed.attr_groups,
        Node::StmtEnumCase(typed) => &typed.attr_groups,
        _ => return None,
    };
    Some(groups.as_deref().unwrap_or_default())
}

fn attribute_groups_mut<'t, 'a>(node: &'t mut Node<'a>) -> Option<&'t mut Vec<'a, Node<'a>>> {
    match node {
        Node::StmtClassMethod(typed) => typed.attr_groups.as_mut(),
        Node::StmtFunction(typed) => typed.attr_groups.as_mut(),
        Node::StmtClassConstList(typed) => typed.attr_groups.as_mut(),
        Node::StmtEnumCase(typed) => typed.attr_groups.as_mut(),
        _ => None,
    }
}

fn is_deprecated(attribute: &Attribute<'_>) -> bool {
    let resolved = attribute.name.as_ref().and_then(resolved_name).unwrap_or_default();
    resolved
        .strip_prefix('\\')
        .unwrap_or(resolved)
        .eq_ignore_ascii_case("Deprecated")
}

/// Renders the tag from the message and since arguments, read as literal
/// strings; an argument it cannot read declines the attribute.
fn deprecated_tag(attribute: &Attribute<'_>) -> Option<String> {
    let mut message = String::new();
    let mut since = String::new();
    for (position, argument) in attribute.args.iter().flatten().enumerate() {
        let Node::Argument(argument) = argument else {
            return None;
        };
        let value = literal_string(argument.expr.as_ref()?)?;
        let name = if argument.name.is_some() {
            identifier_name(argument.name.as_ref()).unwrap_or_default()
        } else if position == 0 {
            "message"
        } else {
            "since"
        };
        match name {
            "since" => since = value,
            "message" => message = value,
            _ => {}
        }
    }

    let mut parts = vec!["@deprecated".to_string()];
    for part in [&since, &message] {
        let part = collapse_whitespace(part.trim());
        if !part.is_empty() {
            parts.push(part);
        }
    }
    Some(parts.join(" "))
}

/// Replaces each run of whitespace inside trimmed text with a single space.
fn collapse_whitespace(text: &str) -> String {
    let mut collapsed = String::with_capacity(text.len());
    let mut in_whitespace = false;
    for character in text.chars() {
        if matches!(character, ' ' | '\t' | '\n' | '\r' | '\x0c') {
            in_whitespace = true;
            continue;
        }
        if in_whitespace {
            collapsed.push(' ');
            in_whitespace = false;
        }
        collapsed.push(character);
    }
    collapsed
}

/// Reads a quoted string or a heredoc without escapes or interpolation.
/// Whitespace is collapsed afterwards, so a heredoc's indentation needs no
/// stripping.
fn literal_string(expr: &Node<'_>) -> Option<String> {
    if let Some(text) = plain_string(expr) {
        return Some(text.to_string());
    }
    let Node::ScalarHeredoc(heredoc) = expr else {
        return None;
    };
    let nowdoc = text(heredoc.open_heredoc_tkn.and_then(|token| token.value)).contains('\'');
    let mut joined = String::new();
    for part in heredoc.parts.iter().flatten() {
        let Node::ScalarEncapsedStringPart(string_part) = part else {
            return None;
        };
        let value = text(string_part.value);
        if !nowdoc && value.contains(['\\', '$']) {
            return None;
        }
        joined.push_str(value);
    }
    Some(joined)
}

/// Whether the docblock can take the tag once the attribute is gone: only
/// whitespace and a multi-line docblock may sit before the node.
fn can_add_tag(node: &Node<'_>, group_index: usize, group: &AttributeGroup<'_>) -> bool {
    let mut carrier = leading_token(node);
    if group_index == 0 && group.attrs.as_ref().is_some_and(|attrs| attrs.len() == 1) {
        carrier = group.open_attribute_tkn;
    }
    let Some(free_floating) = carrier.and_then(|carrier| carrier.free_floating) else {
        return false;
    };
    if free_floating.is_empty() {
        return false;
    }
    free_floating.iter().all(|trivia| match trivia.id {
        TokenId::T_WHITESPACE => true,
        TokenId::T_DOC_COMMENT => {
            let lines: std::vec::Vec<&str> = text(trivia.value).split('\n').collect();
            lines.len() >= 2 && lines.last().is_some_and(|last| last.trim() == "*/")
        }
        _ => false,
    })
}

/// Drops the attribute, and its group when it was alone there, handing the
/// leading trivia to whatever follows.
fn remove_attribute<'a>(arena: &'a Arena, node: &mut Node<'a>, group_index: usize, attribute_index: usize) {
    let Some(groups) = attribute_groups_mut(node) else {
        return;
    };
    let Some(Node::AttributeGroup(group)) = groups.get_mut(group_index) else {
        return;
    };
    if let Some(attrs) = group.attrs.as_mut()
        && attrs.len() > 1
    {
        attrs.remove(attribute_index);
        if let Some(separators) = group.separator_tkns.as_mut()
            && !separators.is_empty()
        {
            separators.remove(attribute_index.min(separators.len() - 1));
        }
        if attribute_index == 0 {
            set_leading_trivia(arena, &mut attrs[0], None);
        }
        return;
    }

    let open_trivia = group.open_attribute_tkn.and_then(|token| token.free_floating);
    groups.remove(group_index);
    if group_index == 0 {
        set_leading_trivia(arena, node, open_trivia);
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::*;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradeDeprecatedAttribute, Version::new(8, 5), source, expected);
    }

    #[test]
    fn turns_a_message_and_since_into_the_tag() {
        check(
            "<?php\nclass Fixture\n{\n    #[\\Deprecated(message: 'use someOtherMethod() instead', since: '1.5')]\n    public function someMethod(): void\n    {\n    }\n}",
            "<?php\nclass Fixture\n{\n    /**\n     * @deprecated 1.5 use someOtherMethod() instead\n     */\n    public function someMethod(): void\n    {\n    }\n}",
        );
    }

    #[test]
    fn turns_a_positional_message_on_a_class_constant_into_the_tag() {
        check(
            "<?php\nclass Fixture\n{\n    #[\\Deprecated('use NEW_VALUE instead')]\n    public const OLD_VALUE = 1;\n}",
            "<?php\nclass Fixture\n{\n    /**\n     * @deprecated use NEW_VALUE instead\n     */\n    public const OLD_VALUE = 1;\n}",
        );
    }

    #[test]
    fn collapses_a_nowdoc_message_to_one_line() {
        check(
            "<?php\nclass Fixture\n{\n    #[\\Deprecated(message: <<<'TXT'\n    First line.\n     Second line.\n    TXT)]\n    public function someMethod(): void\n    {\n    }\n}",
            "<?php\nclass Fixture\n{\n    /**\n     * @deprecated First line. Second line.\n     */\n    public function someMethod(): void\n    {\n    }\n}",
        );
    }

    #[test]
    fn adds_a_bare_tag_to_an_existing_docblock() {
        check(
            "<?php\nnamespace App;\n\n/**\n * Runs.\n */\n#[\\Deprecated]\nfunction run()\n{\n}",
            "<?php\nnamespace App;\n\n/**\n * Runs.\n * @deprecated\n */\nfunction run()\n{\n}",
        );
    }

    #[test]
    fn keeps_another_attribute_of_the_group() {
        check(
            "<?php\nclass Fixture\n{\n    #[\\Deprecated, \\Other]\n    public function someMethod(): void\n    {\n    }\n}",
            "<?php\nclass Fixture\n{\n    /**\n     * @deprecated\n     */\n    #[\\Other]\n    public function someMethod(): void\n    {\n    }\n}",
        );
    }

    #[test]
    fn skips_a_message_it_cannot_read() {
        check(
            "<?php\nclass Fixture\n{\n    #[\\Deprecated(self::MESSAGE)]\n    public function someMethod(): void\n    {\n    }\n}",
            "<?php\nclass Fixture\n{\n    #[\\Deprecated(self::MESSAGE)]\n    public function someMethod(): void\n    {\n    }\n}",
        );
    }

    #[test]
    fn skips_another_attribute() {
        check(
            "<?php\nclass Fixture\n{\n    #[\\Override]\n    public function someMethod(): void\n    {\n    }\n}",
            "<?php\nclass Fixture\n{\n    #[\\Override]\n    public function someMethod(): void\n    {\n    }\n}",
        );
    }
}
