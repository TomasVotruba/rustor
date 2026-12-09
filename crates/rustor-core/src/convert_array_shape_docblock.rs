//! Rewrites a hand-drawn array sketch under a bare `@return array`, `@param array $x`
//! or `@var array` tag into a PHPStan array shape, inferring each field's type
//! from the example value.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::commentwalk::{self, Edit};

/// The indent added per nesting level of a rendered shape.
const INDENT_UNIT: &str = "    ";

/// Converts array-sketch docblocks into PHPStan array shapes.
pub struct ConvertArrayShapeDocblock;

impl Rule for ConvertArrayShapeDocblock {
    fn name(&self) -> &'static str {
        "convert-array-shape-docblock"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        commentwalk::edit(context.arena, root, &mut |comment| {
            let edit = rewrite_comment(comment);
            changed |= !matches!(edit, Edit::Keep);
            edit
        });
        changed
    }
}

/// Whether the scanner reads the comment as a `T_DOC_COMMENT`.
fn is_doc_comment(comment: &str) -> bool {
    comment.len() > 4 && comment.starts_with("/**")
}

/// Converts each array-sketch tag found in one doc comment.
fn rewrite_comment(comment: &str) -> Edit {
    if !is_doc_comment(comment) {
        return Edit::Keep;
    }

    let mut lines: Vec<String> = comment.split('\n').map(str::to_string).collect();
    let mut changed = false;

    let mut index = 0;
    while index < lines.len() {
        let Some((tag, name)) = match_array_tag(&lines[index]) else {
            index += 1;
            continue;
        };
        let Some((shape_text, end_line)) = collect_shape(&lines, index) else {
            index += 1;
            continue;
        };
        let Some(shape_type) = parse_shape(&shape_text) else {
            index += 1;
            continue;
        };

        let prefix = line_prefix(&lines[index]);
        let new_lines = assemble(&prefix, tag, &name, &shape_type);
        let new_count = new_lines.len();
        lines.splice(index..=end_line, new_lines);

        index += new_count;
        changed = true;
    }

    if changed {
        Edit::Rewrite(lines.join("\n"))
    } else {
        Edit::Keep
    }
}

/// The tag word and documented variable name of a line opening a bare
/// `@return array`, `@param array $x` or `@var array` tag.
fn match_array_tag(line: &str) -> Option<(&'static str, String)> {
    let fields: Vec<&str> = strip_line_scaffolding(line).split_whitespace().collect();
    if fields.len() < 2 || fields[1] != "array" {
        return None;
    }

    match fields[0] {
        "@return" if fields.len() == 2 => Some(("@return", String::new())),
        "@param" if fields.len() == 3 && fields[2].starts_with('$') => Some(("@param", fields[2].to_string())),
        "@var" if fields.len() == 2 => Some(("@var", String::new())),
        "@var" if fields.len() == 3 && fields[2].starts_with('$') => Some(("@var", fields[2].to_string())),
        _ => None,
    }
}

/// The sketch following the tag, which must begin on its own line with `[` and
/// runs until that bracket closes, ignoring brackets in string literals, with
/// the index of the line it closes on.
fn collect_shape(lines: &[String], tag_index: usize) -> Option<(String, usize)> {
    let mut builder: Vec<u8> = Vec::new();
    let mut depth = 0i32;
    let mut started = false;
    let mut in_quote = false;
    let mut quote_char = 0u8;
    let mut end_line = None;

    'outer: for (line_index, line) in lines.iter().enumerate().skip(tag_index + 1) {
        let text = strip_line_scaffolding(line).as_bytes();
        if !started {
            if text.is_empty() {
                continue;
            }
            if !text.starts_with(b"[") {
                return None;
            }
        }

        let mut char_index = 0;
        while char_index < text.len() {
            let character = text[char_index];
            builder.push(character);

            if in_quote {
                if character == b'\\' && char_index + 1 < text.len() {
                    builder.push(text[char_index + 1]);
                    char_index += 2;
                    continue;
                }
                if character == quote_char {
                    in_quote = false;
                }
                char_index += 1;
                continue;
            }

            match character {
                b'"' | b'\'' => {
                    in_quote = true;
                    quote_char = character;
                }
                b'[' => {
                    depth += 1;
                    started = true;
                }
                b']' => depth -= 1,
                _ => {}
            }

            if started && depth == 0 {
                end_line = Some(line_index);
                break 'outer;
            }
            char_index += 1;
        }
        builder.push(b' ');
    }

    if !started || depth != 0 {
        return None;
    }
    Some((String::from_utf8_lossy(&builder).into_owned(), end_line?))
}

/// The ` * ` scaffolding of a docblock line, or its leading whitespace when the
/// line carries no star.
fn line_prefix(line: &str) -> String {
    let whitespace_end = line.len() - line.trim_start_matches(is_regex_space).len();
    let rest = &line[whitespace_end..];
    if let Some(after_star) = rest.strip_prefix('*') {
        let mut end = whitespace_end + 1;
        if after_star.starts_with([' ', '\t']) {
            end += 1;
        }
        return line[..end].to_string();
    }
    line[..whitespace_end].to_string()
}

/// Whether a character matches Go's regexp `\s`.
fn is_regex_space(character: char) -> bool {
    matches!(character, '\t' | '\n' | '\x0c' | '\r' | ' ')
}

/// Wraps the rendered shape back into docblock lines, the variable name on the
/// last one, every line keeping the prefix.
fn assemble(prefix: &str, tag: &str, name: &str, shape_type: &PhpType) -> Vec<String> {
    let type_lines = render_type(shape_type);
    let suffix = if name.is_empty() {
        String::new()
    } else {
        format!(" {name}")
    };

    let content: Vec<String> = if type_lines.len() == 1 {
        vec![format!("{tag} {}{suffix}", type_lines[0])]
    } else {
        let last = type_lines.len() - 1;
        let mut content = vec![format!("{tag} {}", type_lines[0])];
        content.extend(type_lines[1..last].iter().cloned());
        content.push(format!("{}{suffix}", type_lines[last]));
        content
    };

    content.into_iter().map(|line| format!("{prefix}{line}")).collect()
}

/// A parsed sketch: a scalar type name, a keyed shape, or an int-keyed list.
enum PhpType {
    Scalar(&'static str),
    Shape(Vec<(String, PhpType)>),
    List(Box<PhpType>),
}

/// Prints a type as one or more lines, a nested shape or list one level deeper.
fn render_type(shape_type: &PhpType) -> Vec<String> {
    match shape_type {
        PhpType::List(element) => {
            let element = render_type(element);
            if element.len() == 1 {
                return vec![format!("array<int, {}>", element[0])];
            }
            let last = element.len() - 1;
            let mut out = vec![format!("array<int, {}", element[0])];
            out.extend(element[1..last].iter().cloned());
            out.push(format!("{}>", element[last]));
            out
        }
        PhpType::Shape(fields) => {
            let mut out = vec!["array{".to_string()];
            for (field_index, (key, value)) in fields.iter().enumerate() {
                let value = render_type(value);
                let comma = if field_index == fields.len() - 1 { "" } else { "," };
                if value.len() == 1 {
                    out.push(format!("{INDENT_UNIT}{key}: {}{comma}", value[0]));
                    continue;
                }
                let last = value.len() - 1;
                out.push(format!("{INDENT_UNIT}{key}: {}", value[0]));
                for line in &value[1..last] {
                    out.push(format!("{INDENT_UNIT}{line}"));
                }
                out.push(format!("{INDENT_UNIT}{}{comma}", value[last]));
            }
            out.push("}".to_string());
            out
        }
        PhpType::Scalar(scalar) => vec![scalar.to_string()],
    }
}

/// The sketch parsed, or none when it does not lex or parse or is no array.
fn parse_shape(text: &str) -> Option<PhpType> {
    let tokens = lex_shape(text)?;
    let mut parser = ShapeParser { tokens, pos: 0 };
    let shape_type = parser.parse_value()?;
    matches!(shape_type, PhpType::Shape(_) | PhpType::List(_)).then_some(shape_type)
}

#[derive(Clone, Copy, PartialEq)]
enum TokenKind {
    Open,
    Close,
    Comma,
    Colon,
    Arrow,
    Ellipsis,
    Str,
    Num,
    Ident,
}

/// One lexeme of a sketch.
struct ShapeToken {
    kind: TokenKind,
    text: String,
}

/// The sketch split into tokens, or none on a character it cannot classify or
/// an unterminated string.
fn lex_shape(input: &str) -> Option<Vec<ShapeToken>> {
    let mut tokens = Vec::new();
    let runes: Vec<char> = input.chars().collect();
    let mut index = 0;
    let token = |kind| ShapeToken {
        kind,
        text: String::new(),
    };

    while index < runes.len() {
        let character = runes[index];
        match character {
            ' ' | '\t' | '\n' | '\r' => index += 1,
            '[' | ']' | ',' | ':' => {
                tokens.push(token(match character {
                    '[' => TokenKind::Open,
                    ']' => TokenKind::Close,
                    ',' => TokenKind::Comma,
                    _ => TokenKind::Colon,
                }));
                index += 1;
            }
            '=' => {
                if runes.get(index + 1) != Some(&'>') {
                    return None;
                }
                tokens.push(token(TokenKind::Arrow));
                index += 2;
            }
            '.' => {
                if index + 2 >= runes.len() || runes[index + 1] != '.' || runes[index + 2] != '.' {
                    return None;
                }
                tokens.push(token(TokenKind::Ellipsis));
                index += 3;
            }
            '"' | '\'' => {
                let mut cursor = index + 1;
                let mut text = String::new();
                while cursor < runes.len() && runes[cursor] != character {
                    if runes[cursor] == '\\' && cursor + 1 < runes.len() {
                        text.push(runes[cursor + 1]);
                        cursor += 2;
                        continue;
                    }
                    text.push(runes[cursor]);
                    cursor += 1;
                }
                if cursor >= runes.len() {
                    return None;
                }
                tokens.push(ShapeToken {
                    kind: TokenKind::Str,
                    text,
                });
                index = cursor + 1;
            }
            '-' | '0'..='9' => {
                let mut cursor = index;
                if character == '-' {
                    cursor += 1;
                }
                while cursor < runes.len() && is_number_part(runes[cursor]) {
                    cursor += 1;
                }
                tokens.push(ShapeToken {
                    kind: TokenKind::Num,
                    text: runes[index..cursor].iter().collect(),
                });
                index = cursor;
            }
            _ if is_identifier_start(character) => {
                let mut cursor = index;
                while cursor < runes.len() && is_identifier_part(runes[cursor]) {
                    cursor += 1;
                }
                tokens.push(ShapeToken {
                    kind: TokenKind::Ident,
                    text: runes[index..cursor].iter().collect(),
                });
                index = cursor;
            }
            _ => return None,
        }
    }

    Some(tokens)
}

fn is_number_part(character: char) -> bool {
    character.is_ascii_digit() || matches!(character, '.' | 'e' | 'E' | '+' | '-')
}

fn is_identifier_start(character: char) -> bool {
    character == '_' || character.is_ascii_alphabetic()
}

fn is_identifier_part(character: char) -> bool {
    is_identifier_start(character) || character.is_ascii_digit()
}

/// A recursive-descent parser over the lexed sketch.
struct ShapeParser {
    tokens: Vec<ShapeToken>,
    pos: usize,
}

/// One element of a parsed array: an ellipsis marker, or a value under an
/// optional key.
struct ShapeEntry {
    ellipsis: bool,
    named_key: bool,
    key: String,
    value: Option<PhpType>,
}

impl ShapeParser {
    fn peek_kind(&self) -> Option<TokenKind> {
        self.tokens.get(self.pos).map(|token| token.kind)
    }

    /// One value: a nested array, or a scalar typed after its example literal.
    fn parse_value(&mut self) -> Option<PhpType> {
        let current = self.tokens.get(self.pos)?;
        let scalar = match current.kind {
            TokenKind::Open => return self.parse_array(),
            TokenKind::Str => "string",
            TokenKind::Num => number_type(&current.text),
            TokenKind::Ident => match current.text.to_lowercase().as_str() {
                "true" | "false" => "bool",
                "null" => "null",
                _ => "string",
            },
            _ => return None,
        };
        self.pos += 1;
        Some(PhpType::Scalar(scalar))
    }

    /// A `[ ... ]` sketch classified into a shape or a list.
    fn parse_array(&mut self) -> Option<PhpType> {
        if self.peek_kind() != Some(TokenKind::Open) {
            return None;
        }
        self.pos += 1;

        let mut entries = Vec::new();
        loop {
            let current = self.tokens.get(self.pos)?;
            match current.kind {
                TokenKind::Close => {
                    self.pos += 1;
                    break;
                }
                TokenKind::Comma => {
                    self.pos += 1;
                    continue;
                }
                TokenKind::Ellipsis => {
                    self.pos += 1;
                    entries.push(ShapeEntry {
                        ellipsis: true,
                        named_key: false,
                        key: String::new(),
                        value: None,
                    });
                    continue;
                }
                _ => {}
            }

            let mut named_key = false;
            let mut key = String::new();
            if matches!(current.kind, TokenKind::Ident | TokenKind::Str | TokenKind::Num) {
                match self.tokens.get(self.pos + 1).map(|token| token.kind) {
                    Some(TokenKind::Colon) => {
                        named_key = true;
                        key = current.text.clone();
                        self.pos += 2;
                    }
                    Some(TokenKind::Arrow) => {
                        named_key = !(current.kind == TokenKind::Num && is_integer_text(&current.text));
                        key = current.text.clone();
                        self.pos += 2;
                    }
                    _ => {}
                }
            }

            let value = self.parse_value()?;
            entries.push(ShapeEntry {
                ellipsis: false,
                named_key,
                key,
                value: Some(value),
            });
        }

        Some(classify(entries))
    }
}

/// An all-named level becomes a keyed shape, any other an `array<int, ...>` list
/// of the first element's type. Ellipsis markers do not count.
fn classify(entries: Vec<ShapeEntry>) -> PhpType {
    let real: Vec<ShapeEntry> = entries.into_iter().filter(|entry| !entry.ellipsis).collect();
    if real.is_empty() {
        return PhpType::Scalar("array");
    }

    if real.iter().all(|entry| entry.named_key) {
        let fields = real
            .into_iter()
            .filter_map(|entry| Some((normalize_key(&entry.key), entry.value?)))
            .collect();
        return PhpType::Shape(fields);
    }

    match real.into_iter().next().and_then(|entry| entry.value) {
        Some(element) => PhpType::List(Box::new(element)),
        None => PhpType::Scalar("array"),
    }
}

/// An identifier key stays bare, any other is single-quoted.
fn normalize_key(key: &str) -> String {
    let mut characters = key.chars();
    let is_identifier = characters.next().is_some_and(is_identifier_start) && characters.all(is_identifier_part);
    if is_identifier {
        key.to_string()
    } else {
        format!("'{key}'")
    }
}

/// A decimal point or exponent makes a float, otherwise an int.
fn number_type(text: &str) -> &'static str {
    if is_integer_text(text) { "int" } else { "float" }
}

fn is_integer_text(text: &str) -> bool {
    !text.contains(['.', 'e', 'E'])
}

/// One docblock line reduced to its text, without `/**`, `/*`, `*/` and the
/// leading `*`.
fn strip_line_scaffolding(line: &str) -> &str {
    let mut trimmed = line.trim();
    trimmed = trimmed.strip_prefix("/**").unwrap_or(trimmed);
    trimmed = trimmed.strip_prefix("/*").unwrap_or(trimmed);
    trimmed = trimmed.strip_suffix("*/").unwrap_or(trimmed);
    trimmed = trimmed.strip_prefix('*').unwrap_or(trimmed);
    trimmed.trim()
}

#[cfg(test)]
mod tests {
    use super::ConvertArrayShapeDocblock;
    use rustor_base::testing::assert_rule;

    #[test]
    fn outer_int_keyed_sketch_of_an_inner_named_shape() {
        assert_rule(
            &ConvertArrayShapeDocblock,
            r#"<?php
class Splitter
{
    /**
     * @return array
     *     [
     *         9991 => [
     *             amount: "500.00",
     *             account_id: 9629,
     *             split_ratio: 0.96153846153846,
     *             keep_zero_amount: false
     *         ],
     *         [...]
     *     ]
     */
    public function split()
    {
    }
}
"#,
            r#"<?php
class Splitter
{
    /**
     * @return array<int, array{
     *     amount: string,
     *     account_id: int,
     *     split_ratio: float,
     *     keep_zero_amount: bool
     * }>
     */
    public function split()
    {
    }
}
"#,
        );
    }

    #[test]
    fn flat_named_shape() {
        assert_rule(
            &ConvertArrayShapeDocblock,
            r#"<?php
class Payload
{
    /**
     * @return array
     *     [
     *         name: "Bob",
     *         age: 30
     *     ]
     */
    public function build()
    {
    }
}
"#,
            r#"<?php
class Payload
{
    /**
     * @return array{
     *     name: string,
     *     age: int
     * }
     */
    public function build()
    {
    }
}
"#,
        );
    }

    #[test]
    fn param_tag_keeps_its_variable_name_on_the_closing_line() {
        assert_rule(
            &ConvertArrayShapeDocblock,
            r#"<?php
class Handler
{
    /**
     * @param array $config
     *     [
     *         debug: true,
     *         level: 5
     *     ]
     */
    public function run($config)
    {
    }
}
"#,
            r#"<?php
class Handler
{
    /**
     * @param array{
     *     debug: bool,
     *     level: int
     * } $config
     */
    public function run($config)
    {
    }
}
"#,
        );
    }

    #[test]
    fn already_typed_shape_is_left_untouched() {
        let source = r#"<?php
class Kept
{
    /**
     * @return array{name: string, age: int}
     */
    public function build()
    {
    }
}
"#;
        assert_rule(&ConvertArrayShapeDocblock, source, source);
    }

    #[test]
    fn bare_array_tag_with_prose_description_is_left_untouched() {
        let source = r#"<?php
class Kept
{
    /**
     * @return array list of names
     */
    public function build()
    {
    }
}
"#;
        assert_rule(&ConvertArrayShapeDocblock, source, source);
    }
}
