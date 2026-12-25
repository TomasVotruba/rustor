//! The kind every item of a non-empty array has, read off its docblock type.

use super::flow::Kind;

/// The kind every item of a non-empty array holds, read from a docblock type:
/// an `array{...}` or `list{...}` shape with a required key, a
/// `non-empty-list<T>` or a `non-empty-array<K, T>`. As PHPStan's `end()`,
/// `reset()` and `current()` on such an array return an item, not false.
pub fn non_empty_item_kind(doc_type: &str) -> Kind {
    let doc_type = doc_type.trim();
    let lower = doc_type.to_ascii_lowercase();
    for generic in ["non-empty-list<", "non-empty-array<"] {
        if lower.starts_with(generic) && lower.ends_with('>') {
            let inner = &doc_type[generic.len()..doc_type.len() - 1];
            return split_top_level(inner, ',')
                .last()
                .map_or(Kind::Unknown, |item| doc_kind(item));
        }
    }
    let Some(inner) = ["array{", "list{"]
        .iter()
        .find(|shape| lower.starts_with(*shape) && lower.ends_with('}'))
        .map(|shape| &doc_type[shape.len()..doc_type.len() - 1])
    else {
        return Kind::Unknown;
    };
    // an unsealed shape may hold other items, a quoted key may hide a colon,
    // and `array{...}|array{...}` is a union rather than one shape
    if inner.contains("...") || inner.contains(['\'', '"']) || !is_balanced(inner) {
        return Kind::Unknown;
    }
    let mut required = false;
    let mut kind = None;
    for item in split_top_level(inner, ',') {
        let item = item.trim();
        if item.is_empty() {
            continue;
        }
        let value = match split_top_level(item, ':').as_slice() {
            [value] => {
                required = true;
                *value
            }
            [key, value] => {
                required |= !key.trim_end().ends_with('?');
                *value
            }
            _ => return Kind::Unknown,
        };
        let item_kind = doc_kind(value);
        if item_kind == Kind::Unknown || kind.is_some_and(|kind| kind != item_kind) {
            return Kind::Unknown;
        }
        kind = Some(item_kind);
    }
    if required {
        kind.unwrap_or_default()
    } else {
        Kind::Unknown
    }
}

/// Whether every bracket of a docblock type closes after it opens.
fn is_balanced(text: &str) -> bool {
    let mut depth = 0;
    for character in text.chars() {
        match character {
            '<' | '(' | '{' | '[' => depth += 1,
            '>' | ')' | '}' | ']' => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            _ => {}
        }
    }
    depth == 0
}

/// Splits a docblock type on a separator outside brackets.
fn split_top_level(text: &str, separator: char) -> std::vec::Vec<&str> {
    let mut parts = std::vec::Vec::new();
    let mut depth = 0;
    let mut start = 0;
    for (index, character) in text.char_indices() {
        match character {
            '<' | '(' | '{' | '[' => depth += 1,
            '>' | ')' | '}' | ']' => depth -= 1,
            _ if character == separator && depth == 0 => {
                parts.push(&text[start..index]);
                start = index + character.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(&text[start..]);
    parts
}

/// The kind a docblock type of a scalar or an array guarantees, or unknown.
fn doc_kind(doc_type: &str) -> Kind {
    let doc_type = doc_type.trim().to_ascii_lowercase();
    let base = doc_type.split(['<', '{']).next().unwrap_or_default();
    match base {
        "string"
        | "non-empty-string"
        | "non-falsy-string"
        | "truthy-string"
        | "numeric-string"
        | "literal-string"
        | "lowercase-string"
        | "non-empty-lowercase-string"
        | "uppercase-string"
        | "class-string" => Kind::String,
        "int" | "integer" | "positive-int" | "negative-int" | "non-negative-int" | "non-positive-int"
        | "non-zero-int" => Kind::Int,
        "float" | "double" => Kind::Float,
        "bool" | "boolean" | "true" | "false" => Kind::Bool,
        "array" | "list" | "non-empty-array" | "non-empty-list" => Kind::Array,
        _ => Kind::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_item_kind_of_a_non_empty_array_doc_type() {
        let cases = [
            ("array{0: string, 1: string}", Kind::String),
            ("array{string, non-empty-string}", Kind::String),
            ("list{int<0, max>, positive-int}", Kind::Int),
            ("array{a?: int, b: int}", Kind::Int),
            ("non-empty-list<string>", Kind::String),
            ("non-empty-array<string, array<int>>", Kind::Array),
            ("array{a?: int}", Kind::Unknown),
            ("array{}", Kind::Unknown),
            ("array{0: string, 1: int}", Kind::Unknown),
            ("array{0: string, ...}", Kind::Unknown),
            ("array{'a:b': string}", Kind::Unknown),
            ("array{0: string|int}", Kind::Unknown),
            ("array{0: callable(): string}", Kind::Unknown),
            ("list<string>", Kind::Unknown),
            ("array<string>", Kind::Unknown),
            ("array{0: string}|null", Kind::Unknown),
            ("array{0: string}|array{1: string}", Kind::Unknown),
        ];
        for (doc_type, expected) in cases {
            assert_eq!(non_empty_item_kind(doc_type), expected, "{doc_type}");
        }
    }
}
