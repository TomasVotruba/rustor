//! Turns a `preg_replace()` using the /e modifier, deprecated in PHP 5.5, into a
//! `preg_replace_callback()` whose closure returns the replacement code, its backreferences read
//! from `$matches`.
//!
//! Replacement code written as a single string literal is converted when every backreference
//! stands bare, fills a whole string literal or sits in a single-quoted one, and the code reads no
//! local variable. Code built any other way - a concatenation, an interpolated string, a variable
//! holding a string literal - is rendered to source the way Rector's InlineCodeParser does, and
//! the closure takes the variables it reads with `use`.

use std::collections::HashMap;

use php_parser::ast::{Arena, ExprBinaryConcat, ExprFunctionCall, Node, ScalarEncapsed, ScalarString};
use php_parser::version::Version;
use php_parser::{Config, parse};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nativetype::{LazyResolver, Resolver};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{
    self, indentation, inspect, inspect_mut, leading_token, set_leading_trivia,
};
use rustor_base::rule::internal::{funccall, phpstring, snippet, tokens};

/// The variables a closure reads without a `use`.
const VARIABLES_IN_CLOSURE: &[&str] = &[
    "$matches",
    "$this",
    "$GLOBALS",
    "$_SERVER",
    "$_GET",
    "$_POST",
    "$_FILES",
    "$_COOKIE",
    "$_SESSION",
    "$_REQUEST",
    "$_ENV",
];

const MODIFIER_LETTERS: &[u8] = b"imsxeADSUXJu";

/// Turns `preg_replace()` with /e into `preg_replace_callback()`.
#[derive(Default)]
pub struct PregReplaceEModifierToCallback {
    php_version: Option<Version>,
}

impl PregReplaceEModifierToCallback {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_version(php_version: Version) -> Self {
        PregReplaceEModifierToCallback {
            php_version: Some(php_version),
        }
    }
}

/// The edit dropping the e modifier from a pattern.
enum PatternEdit {
    /// The pattern is a string literal, rewritten whole.
    Whole(Vec<u8>),
    /// The last part of an interpolated pattern.
    EncapsedLast(Vec<u8>),
    /// The closing literal of a concatenated pattern.
    ConcatRight(Vec<u8>),
}

/// A conversion decided on the untouched tree, applied afterwards.
struct Conversion<'a> {
    pattern: PatternEdit,
    closure: Node<'a>,
}

impl Rule for PregReplaceEModifierToCallback {
    fn name(&self) -> &'static str {
        "preg-replace-e-modifier-to-callback"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["preg_replace"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(5, 5)))
        {
            return false;
        }
        let arena = context.arena;
        let mut conversions = HashMap::new();
        {
            let root: &Node<'a> = root;
            let resolver = LazyResolver::cached(root, context);
            self.walk(arena, root, "", &resolver, &mut conversions);
        }
        if conversions.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            if let Node::ExprFunctionCall(call) = node
                && let Some(conversion) = conversions.remove(&address(call))
            {
                apply_conversion(arena, call, conversion);
            }
            true
        });
        true
    }
}

fn address(call: &ExprFunctionCall<'_>) -> usize {
    call as *const ExprFunctionCall<'_> as usize
}

fn apply_conversion<'a>(arena: &'a Arena, call: &mut ExprFunctionCall<'a>, conversion: Conversion<'a>) {
    let Some(arguments) = call.args.as_mut() else {
        return;
    };
    if let Some(Node::Argument(argument)) = arguments.get_mut(0) {
        match (&conversion.pattern, argument.expr.as_mut()) {
            (PatternEdit::Whole(raw), Some(Node::ScalarString(literal))) => set_string(arena, literal, raw),
            (PatternEdit::EncapsedLast(raw), Some(Node::ScalarEncapsed(encapsed))) => {
                if let Some(Node::ScalarEncapsedStringPart(last)) =
                    encapsed.parts.as_mut().and_then(|parts| parts.last_mut())
                {
                    let raw = String::from_utf8_lossy(raw);
                    last.value = Some(arena.alloc_str(&raw).as_bytes());
                    if let Some(token) = last.encapsed_str_tkn {
                        last.encapsed_str_tkn = Some(tokens::with_value(arena, token, &raw));
                    }
                }
            }
            (PatternEdit::ConcatRight(raw), Some(Node::ExprBinaryConcat(concat))) => {
                if let Some(Node::ScalarString(literal)) = concat.right.as_mut() {
                    set_string(arena, literal, raw);
                }
            }
            _ => return,
        }
    }
    if let Some(Node::Argument(argument)) = arguments.get_mut(1) {
        argument.expr = Some(conversion.closure);
    }
    funccall::rename(arena, call, "preg_replace_callback");
}

fn set_string<'a>(arena: &'a Arena, literal: &mut ScalarString<'a>, raw: &[u8]) {
    let raw = String::from_utf8_lossy(raw);
    literal.value = Some(arena.alloc_str(&raw).as_bytes());
    if let Some(token) = literal.string_tkn {
        literal.string_tkn = Some(tokens::with_value(arena, token, &raw));
    }
}

impl PregReplaceEModifierToCallback {
    /// Converts the calls under node, tracking the indentation of the innermost
    /// statement each sits in, which the closure body is laid out from.
    fn walk<'t, 'a>(
        &self,
        arena: &'a Arena,
        node: &'t Node<'a>,
        indent: &str,
        resolver: &Resolver<'t, 'a>,
        conversions: &mut HashMap<usize, Conversion<'a>>,
    ) {
        inspect(node, &mut |child| {
            if !std::ptr::eq(child, node) && child.kind().starts_with("Stmt") {
                let mut child_indent = indentation(child);
                if child_indent.is_empty() {
                    child_indent = indent.to_string();
                }
                self.walk(arena, child, &child_indent, resolver, conversions);
                return false;
            }
            if let Node::ExprFunctionCall(call) = child
                && let Some(conversion) = self.convert(arena, call, indent, resolver)
            {
                conversions.insert(address(call), conversion);
            }
            true
        });
    }

    fn convert<'a>(
        &self,
        arena: &'a Arena,
        call: &ExprFunctionCall<'a>,
        indent: &str,
        resolver: &Resolver<'_, 'a>,
    ) -> Option<Conversion<'a>> {
        let part = funccall::single_name_part(call.function.as_ref())?;
        let arguments = call.args.as_deref()?;
        if !text(part.value).eq_ignore_ascii_case("preg_replace") || arguments.len() < 2 {
            return None;
        }
        let mut expressions = Vec::with_capacity(arguments.len());
        for argument in arguments {
            let Node::Argument(argument) = argument else {
                return None;
            };
            if argument.name.is_some() || argument.variadic_tkn.is_some() {
                return None;
            }
            expressions.push(argument.expr.as_ref()?);
        }
        let pattern = without_e_modifier(expressions[0])?;
        let replacement = expressions[1];
        let mut indent = indent.to_string();
        let argument_indent = indentation(replacement);
        if !argument_indent.is_empty() {
            indent = argument_indent;
        }

        let mut closure = match replacement {
            Node::ScalarString(literal) => {
                if literal.minus_tkn.is_some() {
                    return None;
                }
                let (code, _) = phpstring::decode(literal.value.unwrap_or_default())?;
                let code = translate_code(&code)?;
                let closure = self.parse_closure(arena, &code, &indent, &[])?;
                if !reads_only_known(&closure) {
                    return None;
                }
                closure
            }
            _ => {
                let code = stringify(resolver, replacement)?;
                let code = String::from_utf8(code).ok()?;
                let code = code.trim();
                let code = code.strip_suffix(';').unwrap_or(code).trim();
                if code.is_empty() {
                    return None;
                }
                let mut closure = self.parse_closure(arena, code, &indent, &closure_uses(replacement))?;
                if !replace_backreferences(arena, &mut closure) {
                    return None;
                }
                closure
            }
        };
        set_leading_trivia(
            arena,
            &mut closure,
            leading_token(replacement).and_then(|token| token.free_floating),
        );
        Some(Conversion { pattern, closure })
    }

    /// Parses `function ($matches) use (...) { return <code>; }` laid out at
    /// indent and spaced the way Rector prints it, accepting it only when the
    /// code is one expression.
    fn parse_closure<'a>(&self, arena: &'a Arena, code: &str, indent: &str, uses: &[String]) -> Option<Node<'a>> {
        let use_clause = if uses.is_empty() {
            String::new()
        } else {
            format!(" use ({})", uses.join(", "))
        };
        let source = format!("<?php function ($matches){use_clause} {{\n{indent}    return {code};\n{indent}}};");
        let source: &'a str = arena.alloc_str(&source);
        let config = Config {
            version: Some(self.php_version.unwrap_or(Version::new(8, 4))),
        };
        let result = parse(arena, source.as_bytes(), config).ok()?;
        let Some(Node::Root(root)) = result.root else {
            return None;
        };
        let mut statements = root.stmts.take()?;
        if statements.len() != 1 {
            return None;
        }
        let Some(Node::StmtExpression(expression)) = statements.pop() else {
            return None;
        };
        let mut closure = expression.expr.take()?;
        let Node::ExprClosure(function) = &mut closure else {
            return None;
        };
        match function.stmts.as_deref_mut() {
            Some([statement @ Node::StmtReturn(_)]) => snippet::space_operators(arena, statement),
            _ => return None,
        }
        Some(closure)
    }
}

/// The statement a closure parsed by `parse_closure` returns its code with.
fn closure_statement<'t, 'a>(closure: &'t mut Node<'a>) -> Option<&'t mut Node<'a>> {
    match closure {
        Node::ExprClosure(function) => function.stmts.as_mut().and_then(|stmts| stmts.first_mut()),
        _ => None,
    }
}

/// Whether the closure's code reads no variable the closure would not see.
fn reads_only_known(closure: &Node<'_>) -> bool {
    let Node::ExprClosure(function) = closure else {
        return false;
    };
    let Some(statement) = function.stmts.as_ref().and_then(|stmts| stmts.first()) else {
        return false;
    };
    let mut known = true;
    inspect(statement, &mut |node| {
        if let Node::ExprVariable(variable) = node {
            match variable.name.as_ref() {
                Some(Node::Identifier(identifier)) if VARIABLES_IN_CLOSURE.contains(&text(identifier.value)) => {}
                _ => known = false,
            }
        }
        known
    });
    known
}

/// The edit that drops the e modifier from a pattern - a string literal, an
/// interpolated string or a concatenation, each ending in a literal that
/// closes the pattern - or none when the pattern carries no e.
fn without_e_modifier(pattern: &Node<'_>) -> Option<PatternEdit> {
    match pattern {
        Node::ScalarString(literal) => {
            let (value, quote) = phpstring::decode(literal.value.unwrap_or_default())?;
            if literal.minus_tkn.is_some() || value.is_empty() {
                return None;
            }
            let stripped = strip_e(&value, closing_delimiter(value[0]), 1)?;
            Some(PatternEdit::Whole(phpstring::encode(&stripped, quote)))
        }
        Node::ScalarEncapsed(encapsed) => {
            let parts = encapsed.parts.as_deref()?;
            let Some(Node::ScalarEncapsedStringPart(first)) = parts.first() else {
                return None;
            };
            let first_value = first.value.unwrap_or_default();
            if first_value.is_empty() || first_value[0] == b'\\' {
                return None;
            }
            let Some(Node::ScalarEncapsedStringPart(last)) = parts.last() else {
                return None;
            };
            let stripped = strip_e(last.value.unwrap_or_default(), closing_delimiter(first_value[0]), 0)?;
            Some(PatternEdit::EncapsedLast(stripped))
        }
        Node::ExprBinaryConcat(concat) => {
            let Some(Node::ExprBinaryConcat(leftmost)) = concat.left.as_ref() else {
                return None;
            };
            let mut leftmost: &ExprBinaryConcat<'_> = leftmost;
            while let Some(Node::ExprBinaryConcat(inner)) = leftmost.left.as_ref() {
                leftmost = inner;
            }
            let Some(Node::ScalarString(opening)) = leftmost.left.as_ref() else {
                return None;
            };
            let (opening_value, _) = phpstring::decode(opening.value.unwrap_or_default())?;
            if opening_value.is_empty() {
                return None;
            }
            let Some(Node::ScalarString(closing)) = concat.right.as_ref() else {
                return None;
            };
            if closing.minus_tkn.is_some() {
                return None;
            }
            let (value, quote) = phpstring::decode(closing.value.unwrap_or_default())?;
            let stripped = strip_e(&value, closing_delimiter(opening_value[0]), 0)?;
            Some(PatternEdit::ConcatRight(phpstring::encode(&stripped, quote)))
        }
        _ => None,
    }
}

/// Drops the e from the modifiers after the last closing delimiter. The text
/// after it must be modifier letters only, one of them e. A delimiter before
/// minimum_index is the opening one, not the closing.
fn strip_e(value: &[u8], delimiter: u8, minimum_index: usize) -> Option<Vec<u8>> {
    let last = value.iter().rposition(|&byte| byte == delimiter)?;
    if last < minimum_index || (last > 0 && value[last - 1] == b'\\') {
        return None;
    }
    let modifiers = &value[last + 1..];
    if !modifiers.iter().all(|letter| MODIFIER_LETTERS.contains(letter)) || !modifiers.contains(&b'e') {
        return None;
    }
    let mut stripped = value[..=last].to_vec();
    stripped.extend(modifiers.iter().filter(|&&letter| letter != b'e'));
    Some(stripped)
}

fn closing_delimiter(opening: u8) -> u8 {
    match opening {
        b'(' => b')',
        b'{' => b'}',
        b'[' => b']',
        b'<' => b'>',
        _ => opening,
    }
}

/// Rewrites /e replacement code so it reads `$matches` instead: a bare `\1`,
/// `$1` or `${1}` becomes `$matches[1]`, `0x$1` becomes `hexdec($matches[1])`,
/// and a string literal holding nothing but a backreference becomes
/// `$matches[1]` too. A backreference inside a longer string literal, a
/// comment, a heredoc or a closing tag is beyond it.
fn translate_code(code: &[u8]) -> Option<String> {
    if contains(code, b"$matches") {
        return None;
    }
    let mut translated: Vec<u8> = Vec::with_capacity(code.len());
    let mut index = 0;
    while index < code.len() {
        let character = code[index];
        let rest = &code[index..];
        if character == b'\'' || character == b'"' {
            let end = closing_quote(code, index)?;
            let body = &code[index + 1..end];
            match backreference_at(body, 0) {
                Some((number, length)) if length == body.len() => {
                    translated.extend_from_slice(format!("$matches[{number}]").as_bytes());
                }
                _ if contains_backreference(body) => {
                    if character != b'\'' {
                        return None;
                    }
                    let mut concat = split_at_backreferences(body)?;
                    if !stands_alone(&code[..index], &code[end + 1..]) {
                        concat = [b"(".as_slice(), &concat, b")"].concat();
                    }
                    translated.extend_from_slice(&concat);
                }
                _ => translated.extend_from_slice(&code[index..=end]),
            }
            index = end + 1;
        } else if rest.starts_with(b"0x") {
            if let Some((number, length)) = backreference_at(code, index + 2) {
                translated.extend_from_slice(format!("hexdec($matches[{number}])").as_bytes());
                index += 2 + length;
                continue;
            }
            translated.push(character);
            index += 1;
        } else if character == b'\\' || character == b'$' {
            if let Some((number, length)) = backreference_at(code, index) {
                translated.extend_from_slice(format!("$matches[{number}]").as_bytes());
                index += length;
                continue;
            }
            translated.push(character);
            index += 1;
        } else if character == b'#'
            || rest.starts_with(b"//")
            || rest.starts_with(b"/*")
            || rest.starts_with(b"<<<")
            || rest.starts_with(b"?>")
        {
            return None;
        } else {
            translated.push(character);
            index += 1;
        }
    }
    let translated = String::from_utf8(translated).ok()?;
    let result = translated.trim();
    let result = result.strip_suffix(';').unwrap_or(result).trim();
    (!result.is_empty()).then(|| result.to_string())
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|window| window == needle)
}

/// Turns the body of a single-quoted literal holding backreferences into a
/// concatenation: `'<b>\1</b>'` reads `'<b>' . $matches[1] . '</b>'`. A
/// backreference right after a backslash is declined, as the backslash may
/// escape it.
fn split_at_backreferences(body: &[u8]) -> Option<Vec<u8>> {
    let mut parts: Vec<Vec<u8>> = Vec::new();
    let mut start = 0;
    let mut index = 0;
    while index < body.len() {
        let Some((number, length)) = backreference_at(body, index) else {
            index += 1;
            continue;
        };
        let piece = &body[start..index];
        if piece.ends_with(b"\\") {
            return None;
        }
        if !piece.is_empty() {
            parts.push([b"'".as_slice(), piece, b"'"].concat());
        }
        parts.push(format!("$matches[{number}]").into_bytes());
        index += length;
        start = index;
    }
    let piece = &body[start..];
    if !piece.is_empty() {
        parts.push([b"'".as_slice(), piece, b"'"].concat());
    }
    Some(parts.join(b" . ".as_slice()))
}

/// Whether a concatenation written between before and after reads as one
/// operand without parentheses: an argument, a concatenation operand or a
/// whole expression.
fn stands_alone(before: &[u8], after: &[u8]) -> bool {
    let (before, after) = (before.trim_ascii(), after.trim_ascii());
    before.last().is_none_or(|last| b"(,.".contains(last)) && after.first().is_none_or(|first| b"),.;".contains(first))
}

/// The quote closing the string literal opened at start.
fn closing_quote(code: &[u8], start: usize) -> Option<usize> {
    let quote = code[start];
    let mut index = start + 1;
    while index < code.len() {
        if code[index] == b'\\' {
            index += 2;
            continue;
        }
        if code[index] == quote {
            return Some(index);
        }
        index += 1;
    }
    None
}

/// Reads a `\N`, `$N` or `${N}` backreference at index, giving its number and
/// length.
fn backreference_at(text: &[u8], index: usize) -> Option<(String, usize)> {
    if index >= text.len() || (text[index] != b'\\' && text[index] != b'$') {
        return None;
    }
    let mut start = index + 1;
    let braced = text[index] == b'$' && text.get(start) == Some(&b'{');
    if braced {
        start += 1;
    }
    let mut end = start;
    while end < text.len() && end < start + 2 && text[end].is_ascii_digit() {
        end += 1;
    }
    if end == start {
        return None;
    }
    let digits = String::from_utf8_lossy(&text[start..end]);
    let number = digits.trim_start_matches('0');
    let number = if number.is_empty() { "0" } else { number }.to_string();
    if braced {
        if text.get(end) != Some(&b'}') {
            return None;
        }
        end += 1;
    }
    Some((number, end - index))
}

fn contains_backreference(text: &[u8]) -> bool {
    (0..text.len()).any(|index| backreference_at(text, index).is_some())
}

/// The PHP source replacement code given as an expression other than a plain
/// string literal evaluates to, as Rector's `InlineCodeParser::stringify()`
/// renders it.
fn stringify(resolver: &Resolver<'_, '_>, expr: &Node<'_>) -> Option<Vec<u8>> {
    match expr {
        Node::ScalarString(literal) => {
            let (value, _) = phpstring::decode_allowing_dollar(literal.value.unwrap_or_default())?;
            Some(stringify_string(&value))
        }
        Node::ScalarEncapsed(encapsed) => encapsed_value(resolver, encapsed, expr),
        Node::ExprBinaryConcat(concat) => {
            let (left_expr, right_expr) = (concat.left.as_ref()?, concat.right.as_ref()?);
            let left = stringify(resolver, left_expr)?;
            let mut right = stringify(resolver, right_expr)?;
            let right_is_string = matches!(right_expr, Node::ScalarString(_));
            if matches!(left_expr, Node::ExprBinaryConcat(_)) && right_is_string && right.starts_with(b"$") {
                right.insert(0, b'.');
            }
            if right_is_string && right.starts_with(b"($") {
                right.push(b'.');
            }
            Some(unwrap_quoted(&[left, right].concat(), b"'$", b"'"))
        }
        _ => Some(snippet::print(expr).into_bytes()),
    }
}

/// Quotes the backreferences of a string literal's value.
fn stringify_string(value: &[u8]) -> Vec<u8> {
    if !value.iter().any(|&byte| byte == b'\'' || byte == b'"')
        && let Some(replaced) = replace_hex_backreferences(value)
    {
        return replaced;
    }
    let mut result = Vec::with_capacity(value.len() + 8);
    let mut last = 0;
    if !has_unquoted_backslash_backreference(value) {
        let mut index = 0;
        while index < value.len() {
            if value[index] != b'$' || !value.get(index + 1).is_some_and(u8::is_ascii_digit) {
                index += 1;
                continue;
            }
            let start = index;
            index += 1;
            while index < value.len() && value[index].is_ascii_digit() {
                index += 1;
            }
            if start > 0 && value[start - 1] == b'"' {
                continue;
            }
            result.extend_from_slice(&value[last..start]);
            result.push(b'"');
            result.extend_from_slice(&value[start..index]);
            result.push(b'"');
            last = index;
        }
        result.extend_from_slice(&value[last..]);
        return result;
    }
    let mut index = 0;
    while index < value.len() {
        let Some(length) = unquoted_backslash_backreference(value, index) else {
            index += 1;
            continue;
        };
        result.extend_from_slice(&value[last..index]);
        result.push(b'"');
        result.extend_from_slice(&value[index..index + length]);
        result.push(b'"');
        index += length;
        last = index;
    }
    result.extend_from_slice(&value[last..]);
    result
}

/// Replaces each `0x$N` with `hexdec($matches[N])`, or none when there is no
/// such backreference.
fn replace_hex_backreferences(value: &[u8]) -> Option<Vec<u8>> {
    let mut result = Vec::with_capacity(value.len());
    let mut found = false;
    let mut index = 0;
    while index < value.len() {
        if value[index..].starts_with(b"0x$") && value.get(index + 3).is_some_and(u8::is_ascii_digit) {
            let start = index + 3;
            let mut end = start;
            while end < value.len() && value[end].is_ascii_digit() {
                end += 1;
            }
            result.extend_from_slice(b"hexdec($matches[");
            result.extend_from_slice(&value[start..end]);
            result.extend_from_slice(b"])");
            index = end;
            found = true;
            continue;
        }
        result.push(value[index]);
        index += 1;
    }
    found.then_some(result)
}

fn has_unquoted_backslash_backreference(value: &[u8]) -> bool {
    (0..value.len()).any(|index| unquoted_backslash_backreference(value, index).is_some())
}

/// Matches `(?<!")\\\d+(?!")` at index, with the backtracking the regex engine
/// does, giving the match length.
fn unquoted_backslash_backreference(value: &[u8], index: usize) -> Option<usize> {
    if value[index] != b'\\' || (index > 0 && value[index - 1] == b'"') {
        return None;
    }
    let mut end = index + 1;
    while end < value.len() && value[end].is_ascii_digit() {
        end += 1;
    }
    while end > index + 1 {
        if end >= value.len() || value[end] != b'"' {
            return Some(end - index);
        }
        end -= 1;
    }
    None
}

/// Joins the values of an interpolated string's parts, a variable read as the
/// constant string it holds.
fn encapsed_value(resolver: &Resolver<'_, '_>, encapsed: &ScalarEncapsed<'_>, node: &Node<'_>) -> Option<Vec<u8>> {
    let mut value = Vec::new();
    let mut require_print = false;
    for part in encapsed.parts.iter().flatten() {
        let mut part_value = Vec::new();
        match part {
            Node::ScalarEncapsedStringPart(piece) => {
                let quoted = [b"\"", piece.value.unwrap_or_default(), b"\""].concat();
                part_value = phpstring::decode_allowing_dollar(&quoted)?.0;
            }
            Node::ExprVariable(_) => {
                if let Some(Node::ScalarString(literal)) = resolver.value(part) {
                    part_value = phpstring::decode_allowing_dollar(literal.value.unwrap_or_default())?.0;
                }
            }
            _ => {}
        }
        if part_value.ends_with(b"'") {
            require_print = true;
            break;
        }
        value.extend_from_slice(&part_value);
    }

    if require_print {
        value = snippet::print(node).into_bytes();
    }
    let trimmed = trim_quotes(&value);
    let mut unslashed = Vec::with_capacity(trimmed.len());
    let mut index = 0;
    while index < trimmed.len() {
        if trimmed[index..].starts_with(b"\\$") {
            unslashed.push(b'$');
            index += 2;
            continue;
        }
        unslashed.push(trimmed[index]);
        index += 1;
    }
    Some(unwrap_quoted(&unslashed, b"'{$", b"}'"))
}

fn trim_quotes(value: &[u8]) -> &[u8] {
    let start = value.iter().position(|&byte| byte != b'"').unwrap_or(value.len());
    let end = value
        .iter()
        .rposition(|&byte| byte != b'"')
        .map_or(start, |end| end + 1);
    &value[start..end.max(start)]
}

/// Replaces each `open` .. `close` span on one line with what sits between,
/// the `$` ending open kept, taking the shortest span from the left.
fn unwrap_quoted(code: &[u8], open: &[u8], close: &[u8]) -> Vec<u8> {
    let mut result = Vec::with_capacity(code.len());
    let mut index = 0;
    while index < code.len() {
        if code[index..].starts_with(open) {
            let inner_start = index + open.len() - 1;
            let after = &code[inner_start + 1..];
            let line_end = after.iter().position(|&byte| byte == b'\n').unwrap_or(after.len());
            if let Some(end) = after[..line_end]
                .windows(close.len())
                .position(|window| window == close)
            {
                result.extend_from_slice(&code[inner_start..inner_start + 1 + end]);
                index = inner_start + 1 + end + close.len();
                continue;
            }
        }
        result.push(code[index]);
        index += 1;
    }
    result
}

/// Turns each string literal of the closure's code holding a backreference
/// into a concatenation reading `$matches`, as Rector does once the quotes
/// stringify added are gone.
fn replace_backreferences<'a>(arena: &'a Arena, closure: &mut Node<'a>) -> bool {
    let Some(code) = closure_statement(closure) else {
        return false;
    };
    let mut replaced = true;
    nodewalk::replace(code, &mut |node| {
        let Node::ScalarString(literal) = node else {
            return None;
        };
        let (value, _) = phpstring::decode_allowing_dollar(literal.value.unwrap_or_default())?;
        if !has_dim_fetch_backreference(&value) {
            return None;
        }
        let mut parts: Vec<Vec<u8>> = Vec::new();
        let mut last = 0;
        let mut index = 0;
        while index < value.len() {
            let Some((end, digits)) = quoted_backreference_at(&value, index) else {
                index += 1;
                continue;
            };
            if index > last {
                parts.push(phpstring::encode(&value[last..index], b'\''));
            }
            let number = String::from_utf8_lossy(digits).parse::<i64>().unwrap_or(i64::MAX);
            parts.push(format!("$matches[{number}]").into_bytes());
            last = end;
            index = end;
        }
        if last < value.len() {
            parts.push(phpstring::encode(&value[last..], b'\''));
        }
        let source = String::from_utf8_lossy(&parts.join(b" . ".as_slice())).into_owned();
        let Some(expression) = snippet::parse_expression(arena, &source) else {
            replaced = false;
            return None;
        };
        Some(snippet::replacement(arena, expression, node))
    });
    replaced
}

fn is_backreference_marker(byte: u8) -> bool {
    byte == b'$' || byte == b'\\' || byte == 0
}

/// Whether the value holds `(\$|\\|\x00)(\d+)`.
fn has_dim_fetch_backreference(value: &[u8]) -> bool {
    value
        .windows(2)
        .any(|pair| is_backreference_marker(pair[0]) && pair[1].is_ascii_digit())
}

/// Matches `"?(?:\$|\\|\x00)(\d+)"?` at index, giving the match end and the
/// digits.
fn quoted_backreference_at(value: &[u8], index: usize) -> Option<(usize, &[u8])> {
    let marker_at = |at: usize| {
        value.get(at).is_some_and(|&byte| is_backreference_marker(byte))
            && value.get(at + 1).is_some_and(u8::is_ascii_digit)
    };
    let marker = if value[index] == b'"' && marker_at(index + 1) {
        index + 1
    } else if marker_at(index) {
        index
    } else {
        return None;
    };
    let start = marker + 1;
    let mut end = start;
    while end < value.len() && value[end].is_ascii_digit() {
        end += 1;
    }
    let digits = &value[start..end];
    if value.get(end) == Some(&b'"') {
        end += 1;
    }
    Some((end, digits))
}

/// The variables the replacement expression reads, in order and once each,
/// which the closure takes with `use`.
fn closure_uses(replacement: &Node<'_>) -> Vec<String> {
    if matches!(replacement, Node::ExprVariable(_)) {
        return Vec::new();
    }
    let mut names: Vec<String> = Vec::new();
    inspect(replacement, &mut |node| {
        if let Node::ExprVariable(_) = node {
            let name = snippet::print(node);
            if !names.contains(&name) {
                names.push(name);
            }
        }
        true
    });
    names
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&PregReplaceEModifierToCallback::new(), source, expected);
    }

    #[test]
    fn turns_bare_and_quoted_backreferences_into_matches() {
        check(
            "<?php\nfunction run($text) {\n    return preg_replace('/(\\\\d+)-(\\\\w)/e', 'str_repeat(\"$2\", \\\\1)', $text);\n}\n",
            "<?php\nfunction run($text) {\n    return preg_replace_callback('/(\\d+)-(\\w)/', function ($matches) {\n        return str_repeat($matches[2], $matches[1]);\n    }, $text);\n}\n",
        );
    }

    #[test]
    fn reads_a_hex_backreference_with_hexdec() {
        check(
            "<?php\n$value = preg_replace('/%u(\\w{4})/ei', 'chr(0x$1)', $text);\n",
            "<?php\n$value = preg_replace_callback('/%u(\\w{4})/i', function ($matches) {\n    return chr(hexdec($matches[1]));\n}, $text);\n",
        );
    }

    #[test]
    fn drops_the_e_from_an_interpolated_pattern() {
        check(
            "<?php\n$value = preg_replace(\"/$pattern/e\", 'strtoupper(\"$0\")', $text);\n",
            "<?php\n$value = preg_replace_callback(\"/$pattern/\", function ($matches) {\n    return strtoupper($matches[0]);\n}, $text);\n",
        );
    }

    #[test]
    fn skips_a_backreference_inside_a_longer_string() {
        check(
            "<?php\n$value = preg_replace('/a/e', 'strtoupper(\"$0_x\")', $text);\n",
            "<?php\n$value = preg_replace('/a/e', 'strtoupper(\"$0_x\")', $text);\n",
        );
    }

    #[test]
    fn splits_a_single_quoted_string_around_a_backreference() {
        check(
            "<?php\n$value = preg_replace('#a#e', \"strtoupper('<b>\\\"\\\\0\\\"</b>') == '\\\\1x'\", $text);\n",
            "<?php\n$value = preg_replace_callback('#a#', function ($matches) {\n    return strtoupper('<b>\"' . $matches[0] . '\"</b>') == ($matches[1] . 'x');\n}, $text);\n",
        );
    }

    #[test]
    fn skips_code_reading_a_local_variable() {
        check(
            "<?php\n$value = preg_replace('/a/e', '$prefix . \"$0\"', $text);\n",
            "<?php\n$value = preg_replace('/a/e', '$prefix . \"$0\"', $text);\n",
        );
    }

    #[test]
    fn renders_concatenated_code_taking_its_variables_with_use() {
        check(
            "<?php\nfunction run($test, $text) {\n    return preg_replace('#([a-z]*)#e', \"'\".$test.\"' . strtoupper('\\\\1')\", $text);\n}\n",
            "<?php\nfunction run($test, $text) {\n    return preg_replace_callback('#([a-z]*)#', function ($matches) use ($test) {\n        return $test . strtoupper($matches[1]);\n    }, $text);\n}\n",
        );
    }

    #[test]
    fn renders_code_a_variable_holds() {
        check(
            "<?php\nfunction run($text) {\n    $code = 'clean(\"$0\")';\n    return preg_replace('{a}e', \"$code\", $text);\n}\n",
            "<?php\nfunction run($text) {\n    $code = 'clean(\"$0\")';\n    return preg_replace_callback('{a}', function ($matches) use ($code) {\n        return clean($matches[0]);\n    }, $text);\n}\n",
        );
    }

    #[test]
    fn skips_a_pattern_without_the_e_modifier() {
        check(
            "<?php\n$value = preg_replace('/e/i', 'x', $text);\n",
            "<?php\n$value = preg_replace('/e/i', 'x', $text);\n",
        );
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php\npreg_replace('/a/e', '\"b\"', $text);\n";
        assert_rule(
            &PregReplaceEModifierToCallback::with_version(Version::new(5, 4)),
            source,
            source,
        );
    }
}
