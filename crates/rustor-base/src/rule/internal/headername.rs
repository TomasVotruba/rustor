//! Canonical HTTP header names, as Rector's canonical header name rules write them.

use php_parser::ast::{Arena, ScalarEncapsedStringPart, ScalarString};

use crate::rule::internal::nodeutil::text;
use crate::rule::internal::tokens;

/// The canonical form of a lowercase header name, `x-request-id` to `X-Request-Id`; None when the name is no
/// lowercase HTTP token (RFC 9110 section 5.6.2) or already canonical.
pub fn canonical(name: &str) -> Option<String> {
    let is_token_char =
        |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"!#$%&'*+.^_`|~-".contains(&byte);
    if name.is_empty() || !name.bytes().all(is_token_char) {
        return None;
    }
    let mut canonical = String::with_capacity(name.len());
    let mut upper = true;
    for character in name.chars() {
        canonical.push(if upper {
            character.to_ascii_uppercase()
        } else {
            character
        });
        upper = character == '-';
    }
    (canonical != name).then_some(canonical)
}

/// Rewrites the content of a quoted literal holding no escape, reporting whether it did.
pub fn rewrite_literal<'a>(
    arena: &'a Arena,
    string: &mut ScalarString<'a>,
    rewrite: impl Fn(&str) -> Option<String>,
) -> bool {
    let Some(token) = string.string_tkn else {
        return false;
    };
    let raw = text(token.value);
    let Some(open) = raw.find(['\'', '"']) else {
        return false;
    };
    if raw.len() < open + 2 {
        return false;
    }
    let content = &raw[open + 1..raw.len() - 1];
    if content.contains('\\') {
        return false;
    }
    let Some(rewritten) = rewrite(content) else {
        return false;
    };
    let token = tokens::with_value(
        arena,
        token,
        &format!("{}{rewritten}{}", &raw[..=open], &raw[raw.len() - 1..]),
    );
    string.string_tkn = Some(token);
    string.value = token.value;
    true
}

/// [`rewrite_literal`] for the text part of an interpolated string.
pub fn rewrite_part<'a>(
    arena: &'a Arena,
    part: &mut ScalarEncapsedStringPart<'a>,
    rewrite: impl Fn(&str) -> Option<String>,
) -> bool {
    let Some(token) = part.encapsed_str_tkn else {
        return false;
    };
    let raw = text(token.value);
    if raw.contains('\\') {
        return false;
    }
    let Some(rewritten) = rewrite(raw) else {
        return false;
    };
    let token = tokens::with_value(arena, token, &rewritten);
    part.encapsed_str_tkn = Some(token);
    part.value = token.value;
    true
}

#[cfg(test)]
mod tests {
    use super::canonical;

    #[test]
    fn canonicalizes_lowercase_names() {
        assert_eq!(canonical("x-request-id").as_deref(), Some("X-Request-Id"));
        assert_eq!(canonical("etag").as_deref(), Some("Etag"));
        assert_eq!(canonical("X-Request-Id"), None);
        assert_eq!(canonical("ETag"), None);
        assert_eq!(canonical("x request id"), None);
        assert_eq!(canonical(""), None);
    }
}
