//! Splits command strings the way Symfony and Rector do.

/// Whether the byte is whitespace as Go's `\s` reads it.
fn is_space(byte: u8) -> bool {
    matches!(byte, b'\t' | b'\n' | b'\x0c' | b'\r' | b' ')
}

/// The length of a quoted string at the start of input, `"..."` or `'...'`; input holds no backslash.
fn quoted_length(input: &[u8]) -> Option<usize> {
    let quote = *input.first()?;
    if quote != b'"' && quote != b'\'' {
        return None;
    }
    let end = input[1..].iter().position(|&byte| byte == quote)?;
    Some(end + 2)
}

/// Splits a command line the way Symfony's StringInput::tokenize() does. A backslash, which StringInput unescapes,
/// is declined.
pub(super) fn tokenize(input: &[u8]) -> Option<Vec<Vec<u8>>> {
    if input.contains(&b'\\') {
        return None;
    }
    let mut tokens = Vec::new();
    let mut current = Vec::new();
    let mut has_token = false;
    let mut cursor = 0;
    while cursor < input.len() {
        let rest = &input[cursor..];
        let spaces = rest.iter().take_while(|&&byte| is_space(byte)).count();
        if spaces > 0 {
            if has_token {
                tokens.push(std::mem::take(&mut current));
                has_token = false;
            }
            cursor += spaces;
            continue;
        }
        if let Some(consumed) = assigned_quoted(rest, &mut current) {
            has_token = true;
            cursor += consumed;
            continue;
        }
        if let Some(length) = quoted_length(rest) {
            current.extend_from_slice(&rest[1..length - 1]);
            has_token = true;
            cursor += length;
            continue;
        }
        // a single character that is neither whitespace nor a backslash
        current.push(rest[0]);
        has_token = true;
        cursor += 1;
    }
    if has_token {
        tokens.push(current);
    }
    Some(tokens)
}

/// Reads `name="quoted"'parts'` at the start of rest, `^([^="'\s]+?)(=?)((?:quoted)+)`, writing the name, the `=`
/// and the unquoted parts to current; the length read.
fn assigned_quoted(rest: &[u8], current: &mut Vec<u8>) -> Option<usize> {
    let name_length = rest
        .iter()
        .take_while(|&&byte| !matches!(byte, b'=' | b'"' | b'\'') && !is_space(byte))
        .count();
    if name_length == 0 {
        return None;
    }
    let mut cursor = name_length;
    if rest.get(cursor) == Some(&b'=') {
        cursor += 1;
    }
    let quotes_start = cursor;
    while let Some(length) = quoted_length(&rest[cursor..]) {
        cursor += length;
    }
    if cursor == quotes_start {
        return None;
    }
    current.extend_from_slice(&rest[..quotes_start]);
    let mut index = quotes_start;
    while index < cursor {
        let length = quoted_length(&rest[index..])?;
        current.extend_from_slice(&rest[index + 1..index + length - 1]);
        index += length;
    }
    Some(cursor)
}

/// Splits on single spaces as `str_getcsv($value, ' ', '"', '\\')` does and drops the empty parts, as Rector's
/// array_filter() does. Only plain fields and fully double-quoted ones are read; anything else is declined.
pub(super) fn split_by_space(value: &[u8]) -> Option<Vec<Vec<u8>>> {
    if value.contains(&b'\\') {
        return None;
    }
    let fields: Vec<&[u8]> = value.split(|&byte| byte == b' ').collect();
    let parts = join_quoted(&fields)?;
    let mut filtered = Vec::new();
    for part in parts {
        let mut part = part.as_slice();
        if part.starts_with(b"\"") {
            if part.len() < 2 || !part.ends_with(b"\"") || part[1..part.len() - 1].contains(&b'"') {
                return None;
            }
            part = &part[1..part.len() - 1];
        } else if part.contains(&b'"') {
            return None;
        }
        // array_filter() drops "0" as well as ""
        if part.is_empty() || part == b"0" {
            continue;
        }
        filtered.push(part.to_vec());
    }
    Some(filtered)
}

/// Rejoins the space-split fields of a double-quoted field holding spaces; none means an unterminated quote.
fn join_quoted(fields: &[&[u8]]) -> Option<Vec<Vec<u8>>> {
    let mut joined = Vec::new();
    let mut index = 0;
    while index < fields.len() {
        let mut field = fields[index].to_vec();
        if !field.starts_with(b"\"") || (field.len() > 1 && field.ends_with(b"\"")) {
            joined.push(field);
            index += 1;
            continue;
        }
        while field.len() <= 1 || !field.ends_with(b"\"") {
            index += 1;
            let next = fields.get(index)?;
            field.push(b' ');
            field.extend_from_slice(next);
        }
        joined.push(field);
        index += 1;
    }
    Some(joined)
}
