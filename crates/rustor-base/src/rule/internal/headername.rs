//! Spells lowercase HTTP header names in their canonical form, e.g. `x-request-id` as `X-Request-Id`.

use php_parser::ast::{Arena, ScalarString};

use super::tokens;

/// The canonical form of a name of lowercase token characters (RFC 9110, section 5.6.2). None when the name is
/// canonical already or holds any other character.
pub fn canonical(name: &str) -> Option<String> {
    let is_lowercase_token = |byte: u8| {
        byte.is_ascii_lowercase()
            || byte.is_ascii_digit()
            || matches!(byte, b'!' | b'#'..=b'\'' | b'*' | b'+')
            || matches!(byte, b'-' | b'.' | b'^' | b'_' | b'`' | b'|' | b'~')
    };
    if !name.bytes().all(is_lowercase_token) {
        return None;
    }
    let mut starts_word = true;
    let canonical: String = name
        .chars()
        .map(|character| {
            let spelled = if starts_word {
                character.to_ascii_uppercase()
            } else {
                character
            };
            starts_word = character == '-';
            spelled
        })
        .collect();
    (canonical != name).then_some(canonical)
}

/// The header line, e.g. `x-request-id: abc`, with its name in canonical form.
pub fn canonical_line(line: &str) -> Option<String> {
    let (name, value) = line.split_once(':')?;
    Some(format!("{}:{value}", canonical(name)?))
}

/// The quoted literal with its body changed, None when the body is left alone.
pub fn change_literal(literal: &ScalarString<'_>, change: fn(&str) -> Option<String>) -> Option<String> {
    let raw = std::str::from_utf8(literal.string_tkn?.bytes()).ok()?;
    let quote = raw.chars().next().filter(|quote| matches!(quote, '\'' | '"'))?;
    let body = raw.strip_prefix(quote)?.strip_suffix(quote)?;
    Some(format!("{quote}{}{quote}", change(body)?))
}

/// Writes another raw text to the literal, quotes included.
pub fn set_literal<'a>(arena: &'a Arena, literal: &mut ScalarString<'a>, raw: &str) {
    if let Some(token) = literal.string_tkn {
        let replaced = tokens::with_value(arena, token, raw);
        literal.string_tkn = Some(replaced);
        literal.value = replaced.value;
    }
}

#[cfg(test)]
mod tests {
    use super::{canonical, canonical_line};

    #[test]
    fn uppercases_each_word_of_a_lowercase_name() {
        assert_eq!(canonical("x-request-id").as_deref(), Some("X-Request-Id"));
        assert_eq!(canonical("vary").as_deref(), Some("Vary"));
        assert_eq!(canonical("x_a.b").as_deref(), Some("X_a.b"));
    }

    #[test]
    fn leaves_any_other_name() {
        for name in ["", "ETag", "X-Request-Id", "x request id", "1-2", "x(a)", "x,a", "x\\a"] {
            assert_eq!(canonical(name), None, "{name}");
        }
    }

    #[test]
    fn changes_only_the_name_of_a_line() {
        assert_eq!(canonical_line("vary: a:b").as_deref(), Some("Vary: a:b"));
        assert_eq!(canonical_line("vary"), None);
        assert_eq!(canonical_line("vary : a"), None);
    }
}
