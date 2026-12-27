//! Decodes a quoted PHP string literal to its value and encodes a value back,
//! the way Rector's printer writes a string whose value it changed. Values are
//! bytes, as a PHP string need not be valid UTF-8.

/// The value of a single- or double-quoted literal and its quote. A
/// double-quoted one holding a `$` or a `\u{}` escape is rejected.
pub fn decode(raw: &[u8]) -> Option<(Vec<u8>, u8)> {
    decode_with(raw, false)
}

/// [`decode`] reading a double-quoted literal that holds an escaped `\$` or a
/// `$` no name follows, as code passed in a string does.
pub fn decode_allowing_dollar(raw: &[u8]) -> Option<(Vec<u8>, u8)> {
    decode_with(raw, true)
}

fn decode_with(raw: &[u8], allow_dollar: bool) -> Option<(Vec<u8>, u8)> {
    let (&quote, &last) = (raw.first()?, raw.last()?);
    if raw.len() < 2 || quote != last || (quote != b'\'' && quote != b'"') {
        return None;
    }
    let body = &raw[1..raw.len() - 1];
    let mut value = Vec::with_capacity(body.len());
    if quote == b'\'' {
        let mut index = 0;
        while index < body.len() {
            if body[index] == b'\\' && matches!(body.get(index + 1), Some(b'\\' | b'\'')) {
                index += 1;
            }
            value.push(body[index]);
            index += 1;
        }
        return Some((value, quote));
    }
    if !allow_dollar && body.contains(&b'$') {
        return None;
    }

    let mut index = 0;
    while index < body.len() {
        let character = body[index];
        if character != b'\\' || index + 1 == body.len() {
            value.push(character);
            index += 1;
            continue;
        }
        let next = body[index + 1];
        if let Some(simple) = simple_escape(next) {
            value.push(simple);
            index += 2;
            continue;
        }
        match next {
            b'0'..=b'7' => {
                let mut end = index + 1;
                while end < body.len() && end < index + 4 && matches!(body[end], b'0'..=b'7') {
                    end += 1;
                }
                let number = body[index + 1..end]
                    .iter()
                    .fold(0u32, |number, digit| number * 8 + u32::from(digit - b'0'));
                value.push(number as u8);
                index = end;
            }
            b'x' if index + 2 < body.len() && body[index + 2].is_ascii_hexdigit() => {
                let mut end = index + 3;
                if end < body.len() && body[end].is_ascii_hexdigit() {
                    end += 1;
                }
                let number = body[index + 2..end]
                    .iter()
                    .fold(0u8, |number, &digit| number * 16 + hex_digit(digit));
                value.push(number);
                index = end;
            }
            b'u' if index + 2 < body.len() && body[index + 2] == b'{' => return None,
            _ => {
                value.push(character);
                index += 1;
            }
        }
    }
    Some((value, quote))
}

fn simple_escape(character: u8) -> Option<u8> {
    Some(match character {
        b'n' => b'\n',
        b't' => b'\t',
        b'r' => b'\r',
        b'v' => 0x0b,
        b'e' => 0x1b,
        b'f' => 0x0c,
        b'\\' => b'\\',
        b'$' => b'$',
        b'"' => b'"',
        _ => return None,
    })
}

fn hex_digit(digit: u8) -> u8 {
    match digit {
        b'0'..=b'9' => digit - b'0',
        b'a'..=b'f' => digit - b'a' + 10,
        _ => digit - b'A' + 10,
    }
}

/// Writes a value as a literal in the given quote. Single quotes escape a
/// quote, and a backslash only where it would otherwise read as an escape;
/// double quotes escape the C control characters, and write any other control
/// character or a byte outside valid UTF-8 as a `\x` escape.
pub fn encode(value: &[u8], quote: u8) -> Vec<u8> {
    let mut raw = Vec::with_capacity(value.len() + 2);
    raw.push(quote);
    let mut index = 0;
    while index < value.len() {
        let character = value[index];
        if quote == b'\'' {
            let escape_backslash = character == b'\\'
                && (index + 1 == value.len()
                    || value[index + 1] == b'\''
                    || value[index + 1] == b'\\'
                    || (index > 0 && value[index - 1] == b'\\'));
            if character == b'\'' || escape_backslash {
                raw.push(b'\\');
            }
            raw.push(character);
            index += 1;
            continue;
        }
        if character >= 0x80 {
            let size = utf8_sequence_length(&value[index..]);
            if size > 0 {
                raw.extend_from_slice(&value[index..index + size]);
                index += size;
            } else {
                raw.extend_from_slice(format!("\\x{character:x}").as_bytes());
                index += 1;
            }
            continue;
        }
        match double_quoted_escape(character) {
            Some(escaped) => raw.extend_from_slice(escaped.as_bytes()),
            None if character < 0x20 => raw.extend_from_slice(format!("\\x{character:x}").as_bytes()),
            None => raw.push(character),
        }
        index += 1;
    }
    raw.push(quote);
    raw
}

/// The length of the valid UTF-8 sequence the bytes start with, 0 for none.
fn utf8_sequence_length(bytes: &[u8]) -> usize {
    let width = match bytes[0] {
        0xc2..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf4 => 4,
        _ => return 0,
    };
    match bytes.get(..width).map(std::str::from_utf8) {
        Some(Ok(_)) => width,
        _ => 0,
    }
}

/// The value of a literal stretch of a heredoc body. It reads the escapes a
/// double-quoted string does, except `\"`, which a heredoc keeps as written.
/// An invalid `\u{}` escape is rejected.
pub fn decode_heredoc(body: &[u8]) -> Option<Vec<u8>> {
    let mut value = Vec::with_capacity(body.len());
    let mut index = 0;
    while index < body.len() {
        let character = body[index];
        if character != b'\\' || index + 1 == body.len() {
            value.push(character);
            index += 1;
            continue;
        }
        let next = body[index + 1];
        if next != b'"'
            && let Some(simple) = simple_escape(next)
        {
            value.push(simple);
            index += 2;
            continue;
        }
        match next {
            b'0'..=b'7' => {
                let mut end = index + 1;
                while end < body.len() && end < index + 4 && matches!(body[end], b'0'..=b'7') {
                    end += 1;
                }
                let number = body[index + 1..end]
                    .iter()
                    .fold(0u32, |number, digit| number * 8 + u32::from(digit - b'0'));
                value.push(number as u8);
                index = end;
            }
            b'x' if index + 2 < body.len() && body[index + 2].is_ascii_hexdigit() => {
                let mut end = index + 3;
                if end < body.len() && body[end].is_ascii_hexdigit() {
                    end += 1;
                }
                let number = body[index + 2..end]
                    .iter()
                    .fold(0u8, |number, &digit| number * 16 + hex_digit(digit));
                value.push(number);
                index = end;
            }
            b'u' if index + 2 < body.len() && body[index + 2] == b'{' => {
                let digits_start = index + 3;
                let closing = body[digits_start..].iter().position(|&byte| byte == b'}')?;
                if closing == 0 {
                    return None;
                }
                let digits = &body[digits_start..digits_start + closing];
                let code_point = std::str::from_utf8(digits)
                    .ok()
                    .filter(|digits| digits.bytes().all(|byte| byte.is_ascii_hexdigit()))
                    .and_then(|digits| u32::from_str_radix(digits, 16).ok())
                    .filter(|&code_point| code_point <= 0x10ffff)?;
                let character = char::from_u32(code_point).unwrap_or(char::REPLACEMENT_CHARACTER);
                let mut buffer = [0u8; 4];
                value.extend_from_slice(character.encode_utf8(&mut buffer).as_bytes());
                index = digits_start + closing + 1;
            }
            _ => {
                value.push(character);
                index += 1;
            }
        }
    }
    Some(value)
}

/// Writes a value as a heredoc body the way Rector's printer does: newlines
/// stay as they are, a tab, form feed, vertical tab, `$`, backslash and a lone
/// carriage return are escaped, and any other control character or a byte
/// outside valid UTF-8 is written as a `\x` escape.
pub fn encode_heredoc(value: &[u8]) -> Vec<u8> {
    let mut raw = Vec::with_capacity(value.len());
    let mut index = 0;
    while index < value.len() {
        let character = value[index];
        if character >= 0x80 {
            let size = utf8_sequence_length(&value[index..]);
            if size > 0 {
                raw.extend_from_slice(&value[index..index + size]);
                index += size;
            } else {
                raw.extend_from_slice(format!("\\x{character:02x}").as_bytes());
                index += 1;
            }
            continue;
        }
        match character {
            b'\r' if value.get(index + 1) != Some(&b'\n') => raw.extend_from_slice(b"\\r"),
            b'\n' | b'\r' => raw.push(character),
            b'\t' | 0x0c | 0x0b | b'$' | b'\\' => {
                raw.extend_from_slice(double_quoted_escape(character).unwrap_or_default().as_bytes());
            }
            _ if character < 0x20 => raw.extend_from_slice(format!("\\x{character:02x}").as_bytes()),
            _ => raw.push(character),
        }
        index += 1;
    }
    raw
}

fn double_quoted_escape(character: u8) -> Option<&'static str> {
    Some(match character {
        b'\n' => "\\n",
        b'\r' => "\\r",
        b'\t' => "\\t",
        0x0c => "\\f",
        0x0b => "\\v",
        b'\\' => "\\\\",
        b'$' => "\\$",
        b'"' => "\\\"",
        _ => return None,
    })
}

/// Whether text parses like Go's `strconv.ParseFloat` after trimming spaces: a
/// decimal or hexadecimal float, an infinity or NaN, in range.
pub fn parses_as_float(text: &str) -> bool {
    let trimmed = text.trim();
    let unsigned = trimmed.strip_prefix(['+', '-']).unwrap_or(trimmed);
    let lower = unsigned.to_ascii_lowercase();
    if lower == "inf" || lower == "infinity" || lower == "nan" {
        return true;
    }
    if let Some(hex) = lower.strip_prefix("0x") {
        return parses_as_hex_float(hex);
    }
    if !unsigned
        .bytes()
        .all(|byte| byte.is_ascii_digit() || matches!(byte, b'.' | b'e' | b'E' | b'+' | b'-'))
    {
        return false;
    }
    trimmed.parse::<f64>().is_ok_and(f64::is_finite)
}

/// Whether a quoted literal holds a string PHP never reads as a number.
pub fn is_non_numeric_literal(raw: &[u8]) -> bool {
    decode(raw).is_some_and(|(value, _)| !parses_as_float(&String::from_utf8_lossy(&value)))
}

/// Whether text after `0x` is a hexadecimal float, which requires a `p` exponent.
fn parses_as_hex_float(hex: &str) -> bool {
    let hex = hex.replace('_', "");
    let Some((mantissa, exponent)) = hex.split_once('p') else {
        return false;
    };
    let digits = mantissa.replacen('.', "", 1);
    let exponent = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
    !digits.is_empty()
        && digits.bytes().all(|byte| byte.is_ascii_hexdigit())
        && !exponent.is_empty()
        && exponent.bytes().all(|byte| byte.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes() {
        let cases: [(&[u8], Option<&[u8]>); 5] = [
            (br"'it\'s \\ \n'", Some(br"it's \ \n")),
            (br#""a\r\n\x41\101\q\\""#, Some(b"a\r\nAA\\q\\")),
            (br#""$name""#, None),
            (br#""\u{41}""#, None),
            (b"b'binary'", None),
        ];
        for (raw, expected) in cases {
            let value = decode(raw).map(|(value, _)| value);
            assert_eq!(value.as_deref(), expected, "decode({})", String::from_utf8_lossy(raw));
        }
    }

    #[test]
    fn encodes() {
        let cases: [(&[u8], u8, &[u8]); 4] = [
            (br"#[^0-9\.\-]#m", b'\'', br"'#[^0-9\.\-]#m'"),
            (br"it's \\ end\", b'\'', br"'it\'s \\\\ end\\'"),
            (b"#\r\n$\"\\#m", b'"', br##""#\r\n\$\"\\#m""##),
            (b"\x01\xc3\xa9\xc0", b'"', b"\"\\x1\xc3\xa9\\xc0\""),
        ];
        for (value, quote, expected) in cases {
            assert_eq!(
                encode(value, quote),
                expected,
                "encode({})",
                String::from_utf8_lossy(value)
            );
        }
    }

    #[test]
    fn decodes_allowing_dollar() {
        let decoded = decode_allowing_dollar(br#""return \$a.\$b;""#);
        assert_eq!(decoded, Some((b"return $a.$b;".to_vec(), b'"')));
    }
}
