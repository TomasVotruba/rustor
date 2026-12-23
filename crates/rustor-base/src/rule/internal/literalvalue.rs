//! Compares constant PHP literals the way Rector's `===` does, and builds the
//! literal Rector prints for such a value.

use php_parser::ast::{Arena, Node};
use php_parser::version::Version;
use php_parser::visitor::dumper::go_quote;
use php_parser::{Config, parse};

use super::funccall::single_name_part;
use super::nodeutil::{identifier_name, text};
use super::phpstring;

/// A PHP value: key compares two values strictly, code is the literal
/// Rector's BuilderHelpers::normalizeValue prints for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Value {
    pub key: String,
    pub code: Vec<u8>,
    string: Option<Vec<u8>>,
}

impl Value {
    /// A string value.
    pub fn string(value: &[u8]) -> Self {
        Value {
            key: format!("s:{}", go_quote(value)),
            code: phpstring::encode(value, b'\''),
            string: Some(value.to_vec()),
        }
    }

    /// The bytes of a string value.
    pub fn as_string(&self) -> Option<&[u8]> {
        self.string.as_deref()
    }

    fn plain(key: String, code: String) -> Self {
        Value {
            key,
            code: code.into_bytes(),
            string: None,
        }
    }
}

/// Reads a constant literal: a string without interpolation, a number, true,
/// false, null, or an array of them.
pub fn from_expr(expr: &Node<'_>) -> Option<Value> {
    match expr {
        Node::ScalarString(literal) => {
            if literal.minus_tkn.is_some() {
                return None;
            }
            let (value, _) = phpstring::decode(literal.value.unwrap_or_default())?;
            Some(Value::string(&value))
        }
        Node::ScalarLnumber(number) => parse_int(&digits(number.value), false).map(int_value),
        Node::ScalarDnumber(number) => float_value(digits(number.value).parse().ok()?),
        Node::ExprUnaryMinus(minus) => match minus.expr.as_ref()? {
            Node::ScalarLnumber(number) => parse_int(&digits(number.value), true).map(int_value),
            Node::ScalarDnumber(number) => float_value(-digits(number.value).parse::<f64>().ok()?),
            _ => None,
        },
        Node::ExprConstFetch(fetch) => {
            let part = single_name_part(fetch.r#const.as_ref())?;
            match text(part.value).to_ascii_lowercase().as_str() {
                "null" => Some(Value::plain("n".into(), "null".into())),
                "true" => Some(bool_value(true)),
                "false" => Some(bool_value(false)),
                _ => None,
            }
        }
        Node::ExprArray(array) => {
            let mut builder = ArrayBuilder::default();
            for item in array.items.as_deref().unwrap_or_default() {
                let Node::ExprArrayItem(item) = item else {
                    return None;
                };
                if item.ellipsis_tkn.is_some() || item.ampersand_tkn.is_some() {
                    return None;
                }
                let item_value = from_expr(item.val.as_ref()?)?;
                let key = match &item.key {
                    Some(key) => {
                        let written = from_expr(key)?;
                        if written.key.starts_with("i:") {
                            Some(written)
                        } else {
                            Some(array_key(written.as_string()?))
                        }
                    }
                    None => None,
                };
                builder.add(key, item_value);
            }
            Some(builder.value())
        }
        _ => None,
    }
}

/// Builds the literal of a value, parsed fresh so it carries its tokens.
pub fn expr<'a>(arena: &'a Arena, value: &Value) -> Option<Node<'a>> {
    let mut source = b"<?php ".to_vec();
    source.extend_from_slice(&value.code);
    source.push(b';');
    let source = arena.alloc_slice_copy(&source);
    let parsed = parse(
        arena,
        source,
        Config {
            version: Some(Version::new(8, 4)),
        },
    )
    .ok()?;
    if !parsed.errors.is_empty() {
        return None;
    }
    let Some(Node::Root(root)) = parsed.root else {
        return None;
    };
    let mut statements = root.stmts.take()?;
    if statements.len() != 1 {
        return None;
    }
    match statements.pop()? {
        Node::StmtExpression(statement) => statement.expr.take(),
        _ => None,
    }
}

/// The number text without its `_` separators.
fn digits(value: Option<&[u8]>) -> String {
    text(value).replace('_', "")
}

/// Reads an integer like Go's `strconv.ParseInt(text, 0, 64)`: a `0x`, `0b`,
/// `0o` or bare `0` prefix picks the base.
fn parse_int(text: &str, negative: bool) -> Option<i64> {
    let lower = text.to_ascii_lowercase();
    let (radix, digits) = if let Some(rest) = lower.strip_prefix("0x") {
        (16, rest)
    } else if let Some(rest) = lower.strip_prefix("0b") {
        (2, rest)
    } else if let Some(rest) = lower.strip_prefix("0o") {
        (8, rest)
    } else if lower.len() > 1 && lower.starts_with('0') {
        (8, &lower[1..])
    } else {
        (10, lower.as_str())
    };
    if digits.is_empty() || !digits.chars().all(|digit| digit.is_digit(radix)) {
        return None;
    }
    let magnitude = i128::from(u64::from_str_radix(digits, radix).ok()?);
    i64::try_from(if negative { -magnitude } else { magnitude }).ok()
}

fn bool_value(value: bool) -> Value {
    if value {
        Value::plain("b:1".into(), "true".into())
    } else {
        Value::plain("b:0".into(), "false".into())
    }
}

fn int_value(value: i64) -> Value {
    Value::plain(format!("i:{value}"), value.to_string())
}

/// Keeps to plain decimals; an exponent or infinity prints otherwise in PHP.
fn float_value(value: f64) -> Option<Value> {
    if !value.is_finite() {
        return None;
    }
    let mut text = value.to_string();
    if text.len() > 20 {
        return None;
    }
    if !text.contains('.') {
        text.push_str(".0");
    }
    Some(Value::plain(format!("d:{text}"), text))
}

/// Casts a string key the way PHP does: a canonical decimal integer becomes
/// an integer key.
fn array_key(key: &[u8]) -> Value {
    if let Ok(key_text) = std::str::from_utf8(key)
        && let Ok(integer) = key_text.parse::<i64>()
        && integer.to_string() == key_text
    {
        return int_value(integer);
    }
    Value::string(key)
}

/// Appends items the way PHP numbers them, and prints the keys normalizeValue
/// prints: none while they run 0, 1, 2, ..., every one after.
#[derive(Default)]
struct ArrayBuilder {
    keys: Vec<String>,
    codes: Vec<Vec<u8>>,
    next_index: i64,
    list_so_far: bool,
    started: bool,
}

impl ArrayBuilder {
    fn add(&mut self, key: Option<Value>, item: Value) {
        if !self.started {
            self.started = true;
            self.list_so_far = true;
        }
        let expected_key = int_value(self.next_index);
        let key = key.unwrap_or_else(|| expected_key.clone());
        if let Some(integer) = key.key.strip_prefix("i:").and_then(|text| text.parse::<i64>().ok())
            && integer >= self.next_index
        {
            self.next_index = integer.wrapping_add(1);
        }

        self.list_so_far = self.list_so_far && key.key == expected_key.key;
        self.keys.push(format!("{}=>{}", key.key, item.key));
        if self.list_so_far {
            self.codes.push(item.code);
        } else {
            let mut code = key.code;
            code.extend_from_slice(b" => ");
            code.extend_from_slice(&item.code);
            self.codes.push(code);
        }
    }

    fn value(self) -> Value {
        let mut code = b"[".to_vec();
        code.extend_from_slice(&self.codes.join(&b", "[..]));
        code.push(b']');
        Value {
            key: format!("a[{}]", self.keys.join(";")),
            code,
            string: None,
        }
    }
}

/// Reads a configured JSON value: null, a bool, a string, a number, or a list or
/// object of them. Object keys come in the order serde_json keeps them.
pub fn from_json(raw: &serde_json::Value) -> Result<Value, String> {
    match raw {
        serde_json::Value::Null => Ok(Value::plain("n".into(), "null".into())),
        serde_json::Value::Bool(value) => Ok(bool_value(*value)),
        serde_json::Value::String(value) => Ok(Value::string(value.as_bytes())),
        serde_json::Value::Number(number) => {
            if let Some(integer) = number.as_i64() {
                return Ok(int_value(integer));
            }
            number
                .as_f64()
                .and_then(float_value)
                .ok_or_else(|| format!("unsupported value {number}"))
        }
        serde_json::Value::Array(items) => {
            let mut array = ArrayBuilder::default();
            for item in items {
                array.add(None, from_json(item)?);
            }
            Ok(array.value())
        }
        serde_json::Value::Object(items) => {
            let mut array = ArrayBuilder::default();
            for (key, item) in items {
                array.add(Some(array_key(key.as_bytes())), from_json(item)?);
            }
            Ok(array.value())
        }
    }
}

/// Whether an expression is a string PHP never reads as a number: a literal
/// that does not parse as one, or a class name.
pub fn is_non_numeric_string(expr: &Node<'_>) -> bool {
    match expr {
        Node::ExprBrackets(brackets) => brackets.expr.as_ref().is_some_and(is_non_numeric_string),
        Node::ExprClassConstFetch(fetch) => {
            identifier_name(fetch.r#const.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("class"))
        }
        // it returns one of a few words
        Node::ExprFunctionCall(call) => single_name_part(call.function.as_ref())
            .is_some_and(|part| text(part.value).eq_ignore_ascii_case("gettype")),
        Node::ScalarString(literal) => {
            let Some((value, _)) = phpstring::decode(literal.value.unwrap_or_default()) else {
                return false;
            };
            !phpstring::parses_as_float(&String::from_utf8_lossy(&value))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_expr<'a>(arena: &'a Arena, literal: &str) -> Node<'a> {
        let source = arena.alloc_str(&format!("<?php {literal};"));
        let parsed = parse(
            arena,
            source.as_bytes(),
            Config {
                version: Some(Version::new(8, 1)),
            },
        )
        .expect("version");
        let Some(Node::Root(root)) = parsed.root else {
            panic!("no root");
        };
        let Some(Node::StmtExpression(statement)) = root.stmts.as_mut().and_then(|stmts| stmts.pop()) else {
            panic!("no expression statement");
        };
        statement.expr.take().expect("expression")
    }

    #[test]
    fn reads_literals_as_rector_compares_and_prints_them() {
        let arena = Arena::new();
        // literal, code it prints, key it compares by
        let cases = [
            ("NULL", "null", "n"),
            ("FALSE", "false", "b:0"),
            ("0x37", "55", "i:55"),
            ("55.0", "55.0", "d:55.0"),
            ("5.5", "5.5", "d:5.5"),
            ("-1", "-1", "i:-1"),
            (r#""it's""#, r"'it\'s'", r#"s:"it's""#),
            ("1", "1", "i:1"),
            ("array()", "[]", "a[]"),
            ("[0 => 1, '1' => 'a']", "[1, 'a']", r#"a[i:0=>i:1;i:1=>s:"a"]"#),
            (
                "['a' => 2, 'b' => 1]",
                "['a' => 2, 'b' => 1]",
                r#"a[s:"a"=>i:2;s:"b"=>i:1]"#,
            ),
        ];
        for (literal, code, key) in cases {
            let value = from_expr(&parse_expr(&arena, literal)).expect(literal);
            assert_eq!(String::from_utf8_lossy(&value.code), code, "code of {literal}");
            assert_eq!(value.key, key, "key of {literal}");
        }
    }

    #[test]
    fn rejects_non_constants() {
        let arena = Arena::new();
        for literal in ["$value", r#""a $b""#, "PHP_EOL", "[...$items]", "foo()"] {
            assert!(
                from_expr(&parse_expr(&arena, literal)).is_none(),
                "expected {literal} to be rejected"
            );
        }
    }

    #[test]
    fn builds_the_literal() {
        let arena = Arena::new();
        let value = from_expr(&parse_expr(&arena, "['0' => 'a', 'key' => [true, null]]")).expect("literal");
        assert_eq!(String::from_utf8_lossy(&value.code), "['a', 'key' => [true, null]]");
        let built = expr(&arena, &value).expect("built literal");
        assert_eq!(from_expr(&built).map(|written| written.key), Some(value.key));
    }
}
