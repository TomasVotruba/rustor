//! Small reads and builders over single nodes.

use php_parser::ast::{
    Arena, Attribute, ExprConstFetch, Identifier, IntoNode, NameFullyQualified, NamePart, Node, StmtClassMethod, Vec,
};
use php_parser::token::TokenId;
use php_parser::visitor::nsresolver::resolved_name;

use super::nodewalk::{leading_token, set_leading_trivia};
use super::tokens::{self, Trivia};

/// Text of node or token bytes, empty when they are not UTF-8.
pub fn text(bytes: Option<&[u8]>) -> &str {
    std::str::from_utf8(bytes.unwrap_or_default()).unwrap_or_default()
}

/// The value of an identifier node.
pub fn identifier_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    match node {
        Some(Node::Identifier(identifier)) => Some(text(identifier.value)),
        _ => None,
    }
}

/// Builds an identifier of the given token kind.
pub fn identifier<'a>(arena: &'a Arena, id: TokenId, name: &str) -> Node<'a> {
    let token = tokens::token(arena, id, name);
    Identifier {
        identifier_tkn: Some(token),
        value: token.value,
        ..Default::default()
    }
    .node(arena)
}

/// Builds a name part, with trivia ahead of it.
pub fn name_part<'a>(arena: &'a Arena, name: &str, trivia: Trivia<'a>) -> Node<'a> {
    let token = tokens::with_trivia(arena, tokens::token(arena, TokenId::T_STRING, name), trivia);
    NamePart {
        string_tkn: Some(token),
        value: token.value,
        ..Default::default()
    }
    .node(arena)
}

/// Builds a `\Vendor\Name` node for name, with or without its leading
/// separator, with trivia ahead of it.
pub fn fully_qualified_name<'a>(arena: &'a Arena, name: &str, trivia: Trivia<'a>) -> Node<'a> {
    let mut parts = Vec::new_in(arena);
    for segment in name.strip_prefix('\\').unwrap_or(name).split('\\') {
        let value: &'a str = arena.alloc_str(segment);
        parts.push(
            NamePart {
                value: Some(value.as_bytes()),
                ..Default::default()
            }
            .node(arena),
        );
    }
    let separator = tokens::token(arena, TokenId::T_NS_SEPARATOR, "\\");
    NameFullyQualified {
        ns_separator_tkn: Some(tokens::with_trivia(arena, separator, trivia)),
        parts: Some(parts),
        ..Default::default()
    }
    .node(arena)
}

/// Hands the whitespace and comments before from over to to, for a node that
/// takes from's place.
pub fn move_leading_trivia<'a>(arena: &'a Arena, from: &Node<'a>, to: &mut Node<'a>) {
    if let Some(from_token) = leading_token(from) {
        set_leading_trivia(arena, to, from_token.free_floating);
    }
}

/// Whether one of the attribute groups holds an attribute resolving to the
/// fully qualified class name.
pub fn has_attribute(attribute_groups: &[Node<'_>], class_name: &str) -> bool {
    !attributes(attribute_groups, class_name).is_empty()
}

/// The attributes resolving to the fully qualified class name.
pub fn attributes<'t, 'a>(attribute_groups: &'t [Node<'a>], class_name: &str) -> std::vec::Vec<&'t Attribute<'a>> {
    let mut found = std::vec::Vec::new();
    for group in attribute_groups {
        let Node::AttributeGroup(group) = group else {
            continue;
        };
        for attribute in group.attrs.iter().flatten() {
            let Node::Attribute(attribute) = attribute else {
                continue;
            };
            let resolved = attribute.name.as_ref().and_then(resolved_name).unwrap_or_default();
            if resolved
                .strip_prefix('\\')
                .unwrap_or(resolved)
                .eq_ignore_ascii_case(class_name)
            {
                found.push(&**attribute);
            }
        }
    }
    found
}

/// The parts of a name joined by `\`, without a leading `\`.
pub fn name_text(node: &Node<'_>) -> String {
    let parts = match node {
        Node::Name(name) => name.parts.as_deref(),
        Node::NameFullyQualified(name) => name.parts.as_deref(),
        Node::NameRelative(name) => name.parts.as_deref(),
        _ => return String::new(),
    };
    let values: std::vec::Vec<&str> = parts
        .unwrap_or_default()
        .iter()
        .filter_map(|part| match part {
            Node::NamePart(part) => Some(text(part.value)),
            _ => None,
        })
        .collect();
    values.join("\\")
}

/// Whether a class method carries the named modifier, in any casing.
pub fn has_modifier(method: &StmtClassMethod<'_>, name: &str) -> bool {
    method.modifiers.iter().flatten().any(|modifier| {
        matches!(modifier, Node::Identifier(identifier) if text(identifier.value).eq_ignore_ascii_case(name))
    })
}

/// Whether a method cannot carry a return type: the constructor, destructor
/// or `__clone`.
pub fn is_return_type_forbidden(method: &StmtClassMethod<'_>) -> bool {
    identifier_name(method.name.as_ref()).is_some_and(|name| {
        ["__construct", "__destruct", "__clone"]
            .iter()
            .any(|forbidden| name.eq_ignore_ascii_case(forbidden))
    })
}

/// Whether a variable name, `$` included, is a superglobal: global state any
/// call can read, so a write to it is never dead.
pub fn is_superglobal(name: &str) -> bool {
    matches!(
        name,
        "$GLOBALS" | "$_SERVER" | "$_GET" | "$_POST" | "$_FILES" | "$_COOKIE" | "$_SESSION" | "$_REQUEST" | "$_ENV"
    )
}

/// Whether a constant fetch is the unqualified literal true or false.
pub fn is_boolean_constant(node: &ExprConstFetch<'_>) -> bool {
    let Some(Node::Name(name)) = &node.r#const else {
        return false;
    };
    match name.parts.as_deref().unwrap_or_default() {
        [Node::NamePart(part)] => {
            let value = text(part.value);
            value.eq_ignore_ascii_case("true") || value.eq_ignore_ascii_case("false")
        }
        _ => false,
    }
}

/// Whether a method's docblock carries an `@return` tag in any form.
pub fn has_return_docblock(method: &StmtClassMethod<'_>) -> bool {
    has_return_annotation(super::docblock::method_leading_token(method))
}

/// Whether the token's comments carry an `@return` tag, analyser-specific
/// variants such as `@phpstan-return` included.
pub fn has_return_annotation(carrier: Option<&php_parser::token::Token<'_>>) -> bool {
    carrier
        .and_then(|carrier| carrier.free_floating)
        .unwrap_or_default()
        .iter()
        .any(|comment| contains_return_tag(comment.value.unwrap_or_default()))
}

/// Whether the method's docblock has an `@return` tag, a plain `@return void`
/// aside.
pub fn has_non_void_return_docblock(method: &StmtClassMethod<'_>) -> bool {
    super::docblock::method_leading_token(method)
        .and_then(|carrier| carrier.free_floating)
        .unwrap_or_default()
        .iter()
        .flat_map(|comment| comment.value.unwrap_or_default().split(|byte| *byte == b'\n'))
        .filter(|line| contains_return_tag(line))
        .any(|line| {
            !super::docblock::parse_tag_line(&String::from_utf8_lossy(line))
                .is_some_and(|tag| tag.name == "@return" && tag.r#type.eq_ignore_ascii_case("void"))
        })
}

/// Matches `@(?:[A-Za-z0-9_-]+-)?return\b` by hand.
fn contains_return_tag(comment: &[u8]) -> bool {
    let is_tag_byte = |byte: &u8| byte.is_ascii_alphanumeric() || *byte == b'_' || *byte == b'-';
    comment.iter().enumerate().any(|(at, byte)| {
        if *byte != b'@' {
            return false;
        }
        let run = &comment[at + 1..];
        let run_length = run.iter().take_while(|byte| is_tag_byte(byte)).count();
        (6..=run_length).any(|end| {
            let prefix = &run[..end];
            let tagged = prefix == b"return" || (prefix.len() > 7 && prefix.ends_with(b"-return"));
            let boundary = run
                .get(end)
                .is_none_or(|next| !(next.is_ascii_alphanumeric() || *next == b'_'));
            tagged && boundary
        })
    })
}
