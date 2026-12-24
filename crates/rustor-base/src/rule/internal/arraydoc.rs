//! Writing the array type of a `@param`, `@return` or `@var` tag into a docblock, as Rector's
//! PhpDocTypeChanger does.

use std::collections::HashMap;

use php_parser::ast::{
    Arena, ExprArray, Node, Parameter, ScalarString, StmtClass, StmtClassMethod, StmtFunction, StmtPropertyList,
};
use php_parser::token::{Token, TokenId};
use php_parser::visitor::nsresolver::resolved_name;

use super::docblock::{self, TagLine};
use super::methodreturn;
use super::nodeutil::{identifier_name, text};
use super::nodewalk::{inspect, inspect_mut};
use super::tokens;

fn find_tag(comment: &str, tag_name: &str, variable: &str) -> (Option<usize>, TagLine, usize, bool) {
    let (mut index, mut found, mut count, mut multiline) = (None, TagLine::default(), 0, false);
    let lines: Vec<&str> = comment.split('\n').collect();
    for line_index in 0..lines.len() {
        let Some(mut tag) = docblock::parse_tag_line(lines[line_index]) else {
            continue;
        };
        let mut span = 1;
        if bracket_depth(&tag.r#type) > 0 {
            let joined;
            (joined, span) = join_open_brackets(&lines, line_index);
            let Some(joined_tag) = docblock::parse_tag_line(&joined) else {
                continue;
            };
            tag = joined_tag;
        }
        if tag.name != tag_name {
            continue;
        }
        if tag_name == "@param" && tag.variable_name() != variable {
            continue;
        }
        index = Some(line_index);
        found = tag;
        count += 1;
        multiline = span > 1;
    }
    (index, found, count, multiline)
}

/// The line with its continuation lines while brackets stay open, as in a multi-line `array{...}` shape,
/// and how many lines it spans.
fn join_open_brackets(lines: &[&str], start: usize) -> (String, usize) {
    let mut joined = lines[start].to_string();
    let mut depth = bracket_depth(&joined);
    let mut end = start + 1;
    while depth > 0 && end < lines.len() && !lines[end].trim().starts_with("*/") {
        let text = lines[end].trim();
        let text = text.strip_prefix('*').unwrap_or(text).trim();
        depth += bracket_depth(text);
        joined.push(' ');
        joined.push_str(text);
        end += 1;
    }
    (joined, end - start)
}

fn bracket_depth(text: &str) -> i32 {
    text.chars().fold(0, |depth, character| match character {
        '<' | '{' | '(' | '[' => depth + 1,
        '>' | '}' | ')' | ']' => depth - 1,
        _ => depth,
    })
}

/// Writes the type into the matching tag of the carrier's docblock, replacing the type of the tag there
/// or appending a new tag; a missing docblock is created. Reports false when nothing changes: the tag
/// repeats, already holds the type, or the docblock's layout gives no safe place for it.
pub fn set_tag_type<'a>(
    arena: &'a Arena,
    carrier: Option<&mut &'a Token<'a>>,
    tag_name: &str,
    variable: &str,
    type_text: &str,
) -> bool {
    let Some(carrier) = carrier else {
        return false;
    };
    let mut new_tag = format!("{tag_name} {type_text}");
    if tag_name == "@param" {
        new_tag.push(' ');
        new_tag.push_str(variable);
    }

    let Some((doc_index, comment)) = docblock::doc_comment(Some(carrier)) else {
        return create_docblock(arena, carrier, &new_tag);
    };
    let free_floating = carrier.free_floating.unwrap_or_default();

    let mut lines: Vec<String> = comment.split('\n').map(str::to_string).collect();
    let (line_index, tag, count, multiline) = find_tag(comment, tag_name, variable);
    if count > 1 || multiline {
        return false;
    }
    if let Some(line_index) = line_index {
        if tag.r#type == type_text {
            return false;
        }
        if replace_aligned_type(&mut lines, line_index, tag_name, &tag.r#type, type_text).is_none() {
            let Some(line) = replace_tag_type(&lines[line_index], tag_name, &tag, type_text) else {
                return false;
            };
            lines[line_index] = line;
        }
        write_comment(arena, carrier, doc_index, &lines.join("\n"));
        return true;
    }

    if lines.len() == 1 {
        let indent = indent_before(free_floating, doc_index)
            .or_else(|| indent_before(free_floating, free_floating.len()))
            .unwrap_or_default();
        let trimmed = comment.trim();
        let trimmed = trimmed.strip_prefix("/**").unwrap_or(trimmed);
        let content = trimmed.strip_suffix("*/").unwrap_or(trimmed).trim();
        let mut new_lines = vec!["/**".to_string()];
        if !content.is_empty() {
            new_lines.push(format!("{indent} * {content}"));
        }
        new_lines.push(format!("{indent} * {new_tag}"));
        new_lines.push(format!("{indent} */"));
        write_comment(arena, carrier, doc_index, &new_lines.join("\n"));
        return true;
    }

    let Some(closer) = lines.pop() else {
        return false;
    };
    if closer.trim() != "*/" {
        return false;
    }
    let prefix = closer.find("*/").map_or("", |index| &closer[..index]);
    lines.push(format!("{prefix}* {new_tag}"));
    lines.push(closer.clone());
    write_comment(arena, carrier, doc_index, &lines.join("\n"));
    true
}

fn write_comment<'a>(arena: &'a Arena, carrier: &mut &'a Token<'a>, doc_index: usize, value: &str) {
    let mut trivia = carrier.free_floating.unwrap_or_default().to_vec();
    trivia[doc_index] = *tokens::with_value(arena, &trivia[doc_index], value);
    *carrier = tokens::with_trivia(arena, carrier, Some(arena.alloc_slice_copy(&trivia)));
}

/// Puts the new type in place of the tag's old one, keeping the rest of the line. A typeless
/// `@param $name` gains the type ahead of its variable, a bare tag after its name.
fn replace_tag_type(line: &str, tag_name: &str, tag: &TagLine, type_text: &str) -> Option<String> {
    let tag_end = line.find(tag_name)? + tag_name.len();
    let (head, rest) = line.split_at(tag_end);
    if !tag.r#type.is_empty() {
        let type_index = rest.find(tag.r#type.as_str())?;
        let after = &rest[type_index + tag.r#type.len()..];
        return Some(format!("{head}{}{type_text}{after}", &rest[..type_index]));
    }
    if !tag.variable.is_empty() {
        let variable_index = rest.find(tag.variable.as_str())?;
        return Some(format!(
            "{head}{}{type_text} {}",
            &rest[..variable_index],
            &rest[variable_index..]
        ));
    }
    if !rest.trim().is_empty() {
        return None;
    }
    Some(format!("{head} {type_text}"))
}

/// Replaces the type of a typed tag followed by text, keeping that text in its column: the padding after the
/// old type takes up a longer type, else the column moves right, together with the same tags aligned to it
/// and their continuation lines. None when the line has no such layout.
fn replace_aligned_type(
    lines: &mut [String],
    line_index: usize,
    tag_name: &str,
    old_type: &str,
    type_text: &str,
) -> Option<()> {
    let line = &lines[line_index];
    let (type_start, column) = type_and_text_columns(line, tag_name, old_type)?;
    let type_end = type_start + type_text.len();
    let new_column = column.max(type_end + 1);
    lines[line_index] = format!(
        "{}{type_text}{}{}",
        &line[..type_start],
        " ".repeat(new_column - type_end),
        &line[column..]
    );
    let shift = new_column - column;
    if shift == 0 {
        return Some(());
    }

    let padding = " ".repeat(shift);
    let mut continues = false;
    for (index, line) in lines.iter_mut().enumerate() {
        if index == line_index {
            continues = true;
            continue;
        }
        if let Some(tag) = docblock::parse_tag_line(line) {
            continues = tag.name == tag_name
                && type_and_text_columns(line, tag_name, &tag.r#type).is_some_and(|(_, text)| text == column);
            if continues {
                line.insert_str(column, &padding);
            }
            continue;
        }
        match continuation_start(line) {
            Some(start) if continues => {
                if start >= column {
                    line.insert_str(start, &padding);
                }
            }
            _ => continues = false,
        }
    }
    Some(())
}

/// Where the type of a tag line starts, and where the text after its spaces does.
fn type_and_text_columns(line: &str, tag_name: &str, type_text: &str) -> Option<(usize, usize)> {
    if type_text.is_empty() {
        return None;
    }
    let tag_end = line.find(tag_name)? + tag_name.len();
    let type_start = tag_end + line[tag_end..].find(type_text)?;
    let type_end = type_start + type_text.len();
    let after = &line[type_end..];
    let text = after.trim_start_matches(' ');
    if text.is_empty() || text.starts_with(['\t', '*']) || text.len() == after.len() {
        return None;
    }
    Some((type_start, line.len() - text.len()))
}

/// Where the text of a docblock line that is not a tag starts; None for a blank line or the closer.
fn continuation_start(line: &str) -> Option<usize> {
    let star = line.len() - line.trim_start().len();
    let rest = line[star..].strip_prefix('*')?;
    if rest.starts_with('/') {
        return None;
    }
    let text = rest.trim_start_matches(' ');
    if text.is_empty() || text.starts_with(['\t', '@']) || text.trim_end().ends_with("*/") {
        return None;
    }
    Some(line.len() - text.len())
}

/// Puts a one-tag docblock ahead of the carrier, on its own line at the carrier's indentation.
fn create_docblock<'a>(arena: &'a Arena, carrier: &mut &'a Token<'a>, new_tag: &str) -> bool {
    let free_floating = carrier.free_floating.unwrap_or_default();
    if !starts_line(free_floating) {
        return false;
    }
    let indent = match free_floating.last() {
        Some(last) if last.id == TokenId::T_WHITESPACE => {
            let whitespace = text(last.value);
            whitespace.rsplit_once('\n').map_or(whitespace, |(_, indent)| indent)
        }
        _ => "",
    };
    let mut trivia = free_floating.to_vec();
    let comment = format!("/**\n{indent} * {new_tag}\n{indent} */");
    trivia.push(*tokens::token(arena, TokenId::T_DOC_COMMENT, &comment));
    trivia.push(*tokens::token(arena, TokenId::T_WHITESPACE, &format!("\n{indent}")));
    *carrier = tokens::with_trivia(arena, carrier, Some(arena.alloc_slice_copy(&trivia)));
    true
}

/// Whether the carrier opens its line - after a newline or a line comment - or follows nothing but the
/// open tag and whitespace, so a new docblock fits right ahead of it.
fn starts_line(free_floating: &[Token<'_>]) -> bool {
    let Some(last) = free_floating.last() else {
        return false;
    };
    let only_open_tag = free_floating
        .iter()
        .all(|each| matches!(each.id, TokenId::T_WHITESPACE | TokenId::T_OPEN_TAG));
    if only_open_tag {
        return true;
    }
    if last.id != TokenId::T_WHITESPACE {
        return false;
    }
    if text(last.value).contains('\n') {
        return true;
    }
    free_floating.len() >= 2 && {
        let previous = &free_floating[free_floating.len() - 2];
        previous.id == TokenId::T_COMMENT && text(previous.value).ends_with('\n')
    }
}

/// The indentation of the line the token at index starts, read from the whitespace right before it.
fn indent_before<'a>(free_floating: &[Token<'a>], index: usize) -> Option<&'a str> {
    let previous = free_floating.get(index.checked_sub(1)?)?;
    if previous.id != TokenId::T_WHITESPACE {
        return None;
    }
    let whitespace = text(previous.value);
    whitespace.rsplit_once('\n').map(|(_, indent)| indent)
}

/// A method or a named function: `class` and `method` are none for a function, `body` is none for an
/// abstract or interface method.
pub struct Function<'t, 'a> {
    pub class: Option<&'t Node<'a>>,
    pub method: Option<&'t StmtClassMethod<'a>>,
    pub params: &'t [Node<'a>],
    pub return_type: Option<&'t Node<'a>>,
    pub body: Option<&'t [Node<'a>]>,
    pub carrier: Option<&'a Token<'a>>,
    key: usize,
}

/// Calls visit for every method and named function under root.
pub fn each<'t, 'a>(root: &'t Node<'a>, visit: &mut dyn FnMut(&Function<'t, 'a>)) {
    inspect(root, &mut |node| {
        match node {
            Node::StmtFunction(function) => visit(&Function {
                class: None,
                method: None,
                params: function.params.as_deref().unwrap_or_default(),
                return_type: function.return_type.as_ref(),
                body: Some(function.stmts.as_deref().unwrap_or_default()),
                carrier: docblock::function_leading_token(function),
                key: std::ptr::from_ref::<StmtFunction<'a>>(function) as usize,
            }),
            Node::StmtClass(class) => each_method(node, class.stmts.as_deref(), visit),
            Node::StmtTrait(class) => each_method(node, class.stmts.as_deref(), visit),
            Node::StmtInterface(class) => each_method(node, class.stmts.as_deref(), visit),
            Node::StmtEnum(class) => each_method(node, class.stmts.as_deref(), visit),
            _ => {}
        }
        true
    });
}

fn each_method<'t, 'a>(
    class: &'t Node<'a>,
    statements: Option<&'t [Node<'a>]>,
    visit: &mut dyn FnMut(&Function<'t, 'a>),
) {
    for statement in statements.unwrap_or_default() {
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        let body = match &method.stmt {
            Some(Node::StmtStmtList(list)) => Some(list.stmts.as_deref().unwrap_or_default()),
            _ => None,
        };
        visit(&Function {
            class: Some(class),
            method: Some(method),
            params: method.params.as_deref().unwrap_or_default(),
            return_type: method.return_type.as_ref(),
            body,
            carrier: docblock::method_leading_token(method),
            key: std::ptr::from_ref::<StmtClassMethod<'a>>(method) as usize,
        });
    }
}

/// A tag to write with [`set_tag_type`] into the docblock of a function [`each`] visited.
pub struct TagWrite {
    pub tag_name: &'static str,
    pub variable: String,
    pub type_text: String,
}

/// Collects the tag writes per function, to apply with [`write_tags`] once the walk is done.
#[derive(Default)]
pub struct TagWrites(HashMap<usize, std::vec::Vec<TagWrite>>);

impl TagWrites {
    pub fn add(&mut self, function: &Function<'_, '_>, tag_name: &'static str, variable: &str, type_text: String) {
        self.0.entry(function.key).or_default().push(TagWrite {
            tag_name,
            variable: variable.to_string(),
            type_text,
        });
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Writes the collected tags into the docblocks of the functions they were collected for, in order.
pub fn write_tags<'a>(arena: &'a Arena, root: &mut Node<'a>, writes: &TagWrites) {
    if writes.is_empty() {
        return;
    }
    inspect_mut(root, &mut |node| {
        let (key, carrier) = match node {
            Node::StmtFunction(function) => (
                std::ptr::from_ref::<StmtFunction<'a>>(function) as usize,
                docblock::function_leading_token_mut(function),
            ),
            Node::StmtClassMethod(method) => (
                std::ptr::from_ref::<StmtClassMethod<'a>>(method) as usize,
                docblock::method_leading_token_mut(method),
            ),
            _ => return true,
        };
        let (Some(tags), Some(carrier)) = (writes.0.get(&key), carrier) else {
            return true;
        };
        for tag in tags {
            set_tag_type(arena, Some(&mut *carrier), tag.tag_name, &tag.variable, &tag.type_text);
        }
        true
    });
}

impl<'t, 'a> Function<'t, 'a> {
    /// Whether the function declares no return type or `array`.
    pub fn allows_array_return(&self) -> bool {
        self.return_type.is_none_or(is_array_type)
    }

    /// The expression of the function's single return, when that return carries one and is the only way out
    /// of the body.
    pub fn only_return_expr(&self) -> Option<&'t Node<'a>> {
        let body = self.body?;
        if body.iter().any(methodreturn::contains_yield) {
            return None;
        }
        let returns: std::vec::Vec<_> = body.iter().flat_map(methodreturn::collect_returns).collect();
        let [only] = returns.as_slice() else {
            return None;
        };
        let expr = only.expr.as_ref()?;
        body.last().is_some_and(methodreturn::always_returns).then_some(expr)
    }

    /// The parameter named with its `$`.
    pub fn parameter(&self, name: &str) -> Option<&'t Parameter<'a>> {
        self.params.iter().find_map(|param| match param {
            Node::Parameter(parameter) if variable_name(parameter.var.as_ref()) == name => Some(&**parameter),
            _ => None,
        })
    }

    /// Whether the body may rebind the variable, named with its `$`; see [`methodreturn::is_written`].
    pub fn is_written(&self, name: &str) -> bool {
        self.body
            .unwrap_or_default()
            .iter()
            .any(|statement| methodreturn::is_written(statement, name))
    }

    /// The docblock type of a value as Rector prints it once constants are generalized: `string` for a string
    /// literal, `\Foo` for `new Foo` or a parameter typed `Foo` the body never rebinds. Anything else - an
    /// array, a call, a nullable or union parameter - is unresolved.
    pub fn value_type(&self, expr: &Node<'_>) -> Option<String> {
        match expr {
            Node::ExprNew(node) => return class_name(node.class.as_ref()?),
            Node::ExprVariable(_) => {
                let name = variable_name(Some(expr));
                let parameter = self.parameter(name)?;
                let parameter_type = parameter.r#type.as_ref()?;
                if parameter.default_value.is_some()
                    || parameter.ampersand_tkn.is_some()
                    || parameter.variadic_tkn.is_some()
                {
                    return None;
                }
                if self.body.is_none() || self.is_written(name) {
                    return None;
                }
                if let Some(type_name) = keyword(parameter_type)
                    && is_reserved_name(type_name)
                {
                    return scalar_type(type_name);
                }
                return class_name(parameter_type);
            }
            _ => {}
        }
        scalar_type(methodreturn::expression_type(expr)?)
    }
}

/// Whether a declared type is plain `array`.
pub fn is_array_type(type_node: &Node<'_>) -> bool {
    keyword(type_node).is_some_and(|name| name.eq_ignore_ascii_case("array"))
}

/// The name of an identifier or a single-part unqualified name, the two shapes a built-in type keyword parses
/// to.
fn keyword<'a>(node: &Node<'a>) -> Option<&'a str> {
    if let Some(name) = identifier_name(Some(node)) {
        return Some(name);
    }
    let Node::Name(name) = node else {
        return None;
    };
    match name.parts.as_deref() {
        Some([Node::NamePart(part)]) => Some(text(part.value)),
        _ => None,
    }
}

/// A plain variable's name with its `$`, or "" for anything else.
pub fn variable_name<'a>(node: Option<&Node<'a>>) -> &'a str {
    match node {
        Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()).unwrap_or_default(),
        _ => "",
    }
}

/// Like [`inspect`] over a body, staying out of nested closures, functions and classes, which run in a scope
/// of their own.
pub fn scoped_inspect<'t, 'a>(body: &'t [Node<'a>], visit: &mut dyn FnMut(&'t Node<'a>) -> bool) {
    for statement in body {
        inspect(statement, &mut |node| {
            if matches!(
                node,
                Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_)
            ) {
                return false;
            }
            visit(node)
        });
    }
}

/// Resolves a class reference to `\Fully\Qualified\Name`; the relative names `self`, `static` and `parent`,
/// a built-in type and anything dynamic stay unresolved.
pub fn class_name(node: &Node<'_>) -> Option<String> {
    match node {
        Node::Name(_) => {
            if keyword(node).is_some_and(is_reserved_name) {
                return None;
            }
        }
        Node::NameFullyQualified(_) => {}
        _ => return None,
    }
    let resolved = resolved_name(node).unwrap_or_default();
    let resolved = resolved.strip_prefix('\\').unwrap_or(resolved);
    (!resolved.is_empty()).then(|| format!("\\{resolved}"))
}

fn is_reserved_name(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "self"
            | "static"
            | "parent"
            | "array"
            | "callable"
            | "iterable"
            | "object"
            | "mixed"
            | "int"
            | "float"
            | "string"
            | "bool"
            | "void"
            | "null"
            | "never"
            | "false"
            | "true"
    )
}

fn scalar_type(type_name: &str) -> Option<String> {
    let lowered = type_name.to_ascii_lowercase();
    matches!(lowered.as_str(), "int" | "string" | "float" | "bool").then_some(lowered)
}

/// The type of the only matching tag of the docblock on the carrier: a `@var` or `@return`, or a `@param` of
/// the variable. "" when there is no such tag, none when the docblock is out of reach, or the tag repeats or
/// names no type.
pub fn tag_type(carrier: Option<&Token<'_>>, tag_name: &str, variable: &str) -> Option<String> {
    let carrier = carrier?;
    let Some((_, comment)) = docblock::doc_comment(Some(carrier)) else {
        return Some(String::new());
    };
    let (_, tag, count, _) = find_tag(comment, tag_name, variable);
    if count > 1 || (count == 1 && tag.r#type.is_empty()) {
        return None;
    }
    Some(tag.r#type)
}

/// Whether a docblock type says more than a plain `array`, as Rector's UsefulArrayTagNodeAnalyzer judges it.
pub fn is_useful_type(type_text: &str) -> bool {
    !matches!(type_text, "" | "array" | "mixed" | "iterable" | "mixed[]")
}

/// Which shape a [`Type`] has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Mixed,
    /// The item type of an empty array.
    Never,
    /// A builtin named by `name`: string, int, float, bool, null, true or false.
    Scalar,
    /// An instance of the class `name`, fully qualified without a leading separator.
    Object,
    /// The class-string of the class `name`.
    ClassString,
    /// Maps `key` (none for mixed) to `item` (none for mixed).
    Array,
    /// A `list<item>` read from a docblock.
    List,
    Union,
}

/// The static type of an array or of what it holds.
#[derive(Debug, Clone, PartialEq)]
pub struct Type {
    pub kind: Kind,
    pub name: String,
    pub key: Option<Box<Type>>,
    pub item: Option<Box<Type>>,
    pub members: Vec<Type>,
}

impl Type {
    fn of_kind(kind: Kind) -> Type {
        Type {
            kind,
            name: String::new(),
            key: None,
            item: None,
            members: Vec::new(),
        }
    }

    fn scalar(name: &str) -> Type {
        Type {
            name: name.to_string(),
            ..Type::of_kind(Kind::Scalar)
        }
    }

    fn array_of(key: Option<Type>, item: Option<Type>) -> Type {
        Type {
            key: key.map(Box::new),
            item: item.map(Box::new),
            ..Type::of_kind(Kind::Array)
        }
    }

    /// Reads a `list<T>` as the array of T under an int key it is.
    pub fn as_array(&self) -> Type {
        if self.kind == Kind::List {
            return Type::array_of(Some(Type::scalar("int")), self.item.as_deref().cloned());
        }
        self.clone()
    }
}

fn is_mixed_type(typ: Option<&Type>) -> bool {
    typ.is_none_or(|typ| typ.kind == Kind::Mixed)
}

/// PHPStan's type-only description, which orders union members.
fn describe(typ: &Type) -> String {
    match typ.kind {
        Kind::Scalar | Kind::Object => typ.name.clone(),
        Kind::ClassString => format!("class-string<{}>", typ.name),
        Kind::Array => "array".to_string(),
        Kind::List => "list".to_string(),
        Kind::Never => "never".to_string(),
        _ => "mixed".to_string(),
    }
}

/// Joins types as PHPStan's TypeCombinator does for the shapes modelled here:
/// duplicates collapse, mixed swallows everything, true and false make bool,
/// string swallows a class-string, and arrays merge into one array of the
/// joined keys and items.
pub fn union(types: Vec<Type>) -> Type {
    let mut flat = Vec::new();
    for typ in types {
        if typ.kind == Kind::Union {
            flat.extend(typ.members);
        } else {
            flat.push(typ);
        }
    }

    let mut arrays = Vec::new();
    let mut members: Vec<Type> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let (mut has_string, mut has_true, mut has_false) = (false, false, false);
    for typ in flat {
        match typ.kind {
            Kind::Mixed => return Type::of_kind(Kind::Mixed),
            Kind::Never => continue,
            Kind::Array | Kind::List => {
                arrays.push(typ);
                continue;
            }
            _ => {}
        }
        if !seen.insert(describe(&typ)) {
            continue;
        }
        if typ.kind == Kind::Scalar {
            has_string |= typ.name == "string";
            has_true |= typ.name == "true";
            has_false |= typ.name == "false";
        }
        members.push(typ);
    }

    let is_constant_boolean = |typ: &Type| typ.kind == Kind::Scalar && (typ.name == "true" || typ.name == "false");
    members.retain(|typ| {
        !(has_string && typ.kind == Kind::ClassString) && !(has_true && has_false && is_constant_boolean(typ))
    });
    if has_true && has_false && !seen.contains("bool") {
        members.push(Type::scalar("bool"));
    }
    if seen.contains("bool") {
        members.retain(|typ| !is_constant_boolean(typ));
    }

    if let Some(merged) = merge_arrays(arrays) {
        members.push(merged);
    }

    match members.len() {
        0 => Type::of_kind(Kind::Never),
        1 => members.remove(0),
        _ => Type {
            members,
            ..Type::of_kind(Kind::Union)
        },
    }
}

/// Joins arrays into one; a lone list stays a list.
fn merge_arrays(mut arrays: Vec<Type>) -> Option<Type> {
    match arrays.len() {
        0 => return None,
        1 => return arrays.pop(),
        _ => {}
    }
    let mut keys = Vec::new();
    let mut items = Vec::new();
    let mut mixed_key = false;
    for array in arrays {
        items.push(array.item.map_or_else(|| Type::of_kind(Kind::Mixed), |item| *item));
        let key = if array.kind == Kind::List {
            Some(Type::scalar("int"))
        } else {
            array.key.map(|key| *key)
        };
        if is_mixed_type(key.as_ref()) {
            mixed_key = true;
        }
        keys.extend(key);
    }
    let key = (!mixed_key).then(|| union(keys));
    Some(Type::array_of(key, Some(union(items))))
}

/// Splits a docblock type into its tokens: names, `[]`, punctuation and any
/// other single character, whitespace dropped.
fn doc_tokens(text: &str) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut tokens = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if let Some(end) = doc_name_end(bytes, index) {
            tokens.push(&text[index..end]);
            index = end;
            continue;
        }
        if bytes[index..].starts_with(b"[]") {
            tokens.push("[]");
            index += 2;
            continue;
        }
        if bytes[index].is_ascii_whitespace() {
            index += 1;
            continue;
        }
        let width = text[index..].chars().next().map_or(1, char::len_utf8);
        tokens.push(&text[index..index + width]);
        index += width;
    }
    tokens
}

fn is_name_start(byte: u8) -> bool {
    byte.is_ascii_alphabetic() || byte == b'_'
}

fn is_name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// The end of a `\?Name(\Name)*` starting at index.
fn doc_name_end(bytes: &[u8], index: usize) -> Option<usize> {
    let mut position = index;
    if bytes.get(position) == Some(&b'\\') {
        position += 1;
    }
    if !bytes.get(position).copied().is_some_and(is_name_start) {
        return None;
    }
    loop {
        while bytes.get(position).copied().is_some_and(is_name_byte) {
            position += 1;
        }
        if bytes.get(position) == Some(&b'\\') && bytes.get(position + 1).copied().is_some_and(is_name_start) {
            position += 1;
            continue;
        }
        return Some(position);
    }
}

fn is_doc_name(token: &str) -> bool {
    !token.is_empty() && doc_name_end(token.as_bytes(), 0) == Some(token.len())
}

/// Reads a docblock type made of builtins, classes, `T[]`, `array<V>`,
/// `array<K, V>`, `list<V>` and unions of those, resolving class names against
/// the file's imports. Anything else - shapes, nullable `?T`, pseudo types like
/// `non-empty-array` - gives none.
pub fn parse_doc(text: &str, imports: Option<&super::docclass::Imports>) -> Option<Type> {
    let mut parser = DocParser {
        tokens: doc_tokens(text),
        position: 0,
        imports,
    };
    let typ = parser.union()?;
    (parser.position == parser.tokens.len()).then_some(typ)
}

struct DocParser<'s, 'i> {
    tokens: Vec<&'s str>,
    position: usize,
    imports: Option<&'i super::docclass::Imports>,
}

impl DocParser<'_, '_> {
    fn peek(&self) -> &str {
        self.tokens.get(self.position).copied().unwrap_or_default()
    }

    fn union(&mut self) -> Option<Type> {
        let mut members = vec![self.member()?];
        while self.peek() == "|" {
            self.position += 1;
            members.push(self.member()?);
        }
        if members.len() == 1 {
            return members.pop();
        }
        Some(union(members))
    }

    fn member(&mut self) -> Option<Type> {
        let mut typ = self.atom()?;
        while self.peek() == "[]" {
            self.position += 1;
            typ = Type::array_of(None, Some(typ));
        }
        Some(typ)
    }

    fn atom(&mut self) -> Option<Type> {
        let name = self.peek().to_string();
        if !is_doc_name(&name) {
            return None;
        }
        self.position += 1;

        if self.peek() == "<" {
            self.position += 1;
            let mut arguments = vec![self.union()?];
            while self.peek() == "," {
                self.position += 1;
                arguments.push(self.union()?);
            }
            if self.peek() != ">" {
                return None;
            }
            self.position += 1;
            let mut arguments = arguments.into_iter();
            return match (name.as_str(), arguments.len()) {
                ("array", 1) => Some(Type::array_of(None, arguments.next())),
                ("array", 2) => {
                    let key = arguments.next();
                    Some(Type::array_of(key, arguments.next()))
                }
                ("list", 1) => Some(Type {
                    item: arguments.next().map(Box::new),
                    ..Type::of_kind(Kind::List)
                }),
                _ => None,
            };
        }

        match name.as_str() {
            "string" | "int" | "float" | "bool" | "null" | "true" | "false" => return Some(Type::scalar(&name)),
            "mixed" => return Some(Type::of_kind(Kind::Mixed)),
            "array" => return Some(Type::array_of(None, None)),
            _ => {}
        }
        // a lowercase word is a pseudo type, not a class
        if name.to_lowercase() == name && !name.contains('\\') {
            return None;
        }
        if ["self", "static", "parent"]
            .iter()
            .any(|keyword| name.eq_ignore_ascii_case(keyword))
        {
            return None;
        }
        let class_name = self.imports?.resolve(&name)?;
        Some(Type {
            name: class_name,
            ..Type::of_kind(Kind::Object)
        })
    }
}

impl Type {
    /// Whether the type is a single array.
    pub fn is_array(&self) -> bool {
        self.kind == Kind::Array
    }

    /// Drops an array of mixed under a mixed key, alone or in a union, as Rector's CallTypesResolver drops it
    /// from the argument types; none when nothing else remains.
    pub fn without_bare_array(&self) -> Option<Type> {
        let is_bare = |member: &Type| {
            member.kind == Kind::Array && member.is_bare_mixed() && is_mixed_type(member.key.as_deref())
        };
        if self.kind != Kind::Union {
            return (!is_bare(self)).then(|| self.clone());
        }
        let members: Vec<Type> = self.members.iter().filter(|member| !is_bare(member)).cloned().collect();
        (!members.is_empty()).then(|| union(members))
    }

    /// Whether an array holds arrays.
    pub fn has_nested_array(&self) -> bool {
        matches!(self.kind, Kind::Array | Kind::List) && self.item.as_deref().is_some_and(contains_array)
    }

    /// Drops the null member of a union.
    pub fn without_null(&self) -> Type {
        if self.kind != Kind::Union {
            return self.clone();
        }
        union(
            self.members
                .iter()
                .filter(|member| !(member.kind == Kind::Scalar && member.name == "null"))
                .cloned()
                .collect(),
        )
    }

    /// Whether the type says nothing an `array` does not: mixed, an empty array, or an array of mixed under an
    /// int or mixed key.
    pub fn is_bare_mixed(&self) -> bool {
        if self.kind == Kind::Mixed {
            return true;
        }
        if self.kind != Kind::Array {
            return false;
        }
        if self.item.as_ref().is_some_and(|item| item.kind == Kind::Never) {
            return true;
        }
        if !is_mixed_type(self.item.as_deref()) {
            return false;
        }
        self.key
            .as_deref()
            .is_none_or(|key| key.kind == Kind::Mixed || (key.kind == Kind::Scalar && key.name == "int"))
    }
}

fn contains_array(typ: &Type) -> bool {
    match typ.kind {
        Kind::Array | Kind::List => true,
        Kind::Union => typ.members.iter().any(contains_array),
        _ => false,
    }
}

/// An array of the item type under a mixed key, as a bare append fills it.
pub fn array_of(item: Type) -> Type {
    Type::array_of(None, Some(item))
}

/// A printed docblock type.
#[derive(Clone)]
enum DocNode {
    Identifier(String),
    Generic(String, Vec<DocNode>),
    Array(Box<DocNode>),
    Union(Vec<DocNode>),
}

impl std::fmt::Display for DocNode {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DocNode::Identifier(name) => formatter.write_str(name),
            DocNode::Generic(name, children) => {
                let parts: Vec<String> = children.iter().map(ToString::to_string).collect();
                write!(formatter, "{name}<{}>", parts.join(", "))
            }
            DocNode::Array(inner) => match **inner {
                DocNode::Union(_) => write!(formatter, "({inner})[]"),
                _ => write!(formatter, "{inner}[]"),
            },
            DocNode::Union(children) => {
                let parts: Vec<String> = children.iter().map(ToString::to_string).collect();
                formatter.write_str(&parts.join("|"))
            }
        }
    }
}

/// Renders the type as Rector writes it into a docblock; none when the type carries nothing worth writing.
pub fn print(typ: &Type) -> Option<String> {
    if typ.is_bare_mixed() {
        return None;
    }
    let mut node = style(&to_doc_node(Some(typ)));
    if let DocNode::Identifier(name) = &node {
        if name != "mixed" {
            return None;
        }
        node = DocNode::Array(Box::new(node));
    }
    Some(node.to_string())
}

fn to_doc_node(typ: Option<&Type>) -> DocNode {
    let Some(typ) = typ else {
        return DocNode::Identifier("mixed".to_string());
    };
    match typ.kind {
        Kind::Scalar => DocNode::Identifier(typ.name.clone()),
        Kind::Object => DocNode::Identifier(format!("\\{}", typ.name)),
        Kind::ClassString => DocNode::Generic(
            "class-string".to_string(),
            vec![DocNode::Identifier(format!("\\{}", typ.name))],
        ),
        Kind::List => DocNode::Generic(
            "list".to_string(),
            vec![to_doc_node(never_as_mixed(typ.item.as_deref()))],
        ),
        Kind::Array => {
            let item = never_as_mixed(typ.item.as_deref());
            if is_mixed_type(typ.key.as_deref()) {
                if is_mixed_type(item) {
                    return DocNode::Identifier("array".to_string());
                }
                return DocNode::Generic("array".to_string(), vec![to_doc_node(item)]);
            }
            DocNode::Generic(
                "array".to_string(),
                vec![to_doc_node(typ.key.as_deref()), to_doc_node(item)],
            )
        }
        Kind::Union => DocNode::Union(
            sort_members(&typ.members)
                .into_iter()
                .map(|member| to_doc_node(Some(member)))
                .collect(),
        ),
        _ => DocNode::Identifier("mixed".to_string()),
    }
}

fn never_as_mixed(typ: Option<&Type>) -> Option<&Type> {
    typ.filter(|typ| typ.kind != Kind::Never)
}

/// Rector's StaticTypeMapper::styleTypeNode(): `array` reads `mixed[]` and `array<T>` or `array<int, T>` reads
/// `T[]`, `array<A|B>` reads `A[]|B[]`, unless that would lose the int key of nested arrays.
fn style(node: &DocNode) -> DocNode {
    match node {
        DocNode::Union(children) => {
            let mut styled = Vec::new();
            let mut seen = std::collections::HashSet::new();
            for child in children {
                let singles = match style(child) {
                    DocNode::Union(members) => members,
                    single => vec![single],
                };
                for single in singles {
                    if seen.insert(single.to_string()) {
                        styled.push(single);
                    }
                }
            }
            DocNode::Union(styled)
        }
        DocNode::Identifier(name) if name == "array" => {
            DocNode::Array(Box::new(DocNode::Identifier("mixed".to_string())))
        }
        DocNode::Generic(name, children) => {
            let children: Vec<DocNode> = children.iter().map(style).collect();
            if name == "array"
                && is_array_of_items_only(&children)
                && let Some(item) = children.last()
            {
                // an array of a union reads as a union of arrays, `A[]|B[]`
                return match item {
                    DocNode::Union(members) => DocNode::Union(
                        members
                            .iter()
                            .map(|member| DocNode::Array(Box::new(member.clone())))
                            .collect(),
                    ),
                    _ => DocNode::Array(Box::new(item.clone())),
                };
            }
            DocNode::Generic(name.clone(), children)
        }
        _ => node.clone(),
    }
}

fn is_array_of_items_only(children: &[DocNode]) -> bool {
    if children.len() == 2 && children[0].to_string() != "int" {
        return false;
    }
    let Some(item) = children.last() else {
        return false;
    };
    let items = match item {
        DocNode::Union(members) => members.as_slice(),
        _ => std::slice::from_ref(item),
    };
    for single in items {
        if matches!(single, DocNode::Generic(..)) && items.len() > 1 {
            return false;
        }
        if children.len() == 2 && matches!(single, DocNode::Array(_) | DocNode::Generic(..)) {
            return false;
        }
    }
    true
}

/// Orders union members as PHPStan's UnionTypeHelper: null last, constant booleans before it, the rest by their
/// description, ignoring case.
fn sort_members(members: &[Type]) -> Vec<&Type> {
    let rank = |typ: &Type| match (typ.kind, typ.name.as_str()) {
        (Kind::Scalar, "null") => 2,
        (Kind::Scalar, "true" | "false") => 1,
        _ => 0,
    };
    let mut sorted: Vec<&Type> = members.iter().collect();
    sorted.sort_by(|left, right| {
        let (left_description, right_description) = (describe(left), describe(right));
        rank(left)
            .cmp(&rank(right))
            .then_with(|| left_description.to_lowercase().cmp(&right_description.to_lowercase()))
            .then_with(|| left_description.cmp(&right_description))
    });
    sorted
}

/// Types constant expressions: scalar literals, `Foo::class`, `new Foo` and array literals of those.
#[derive(Default)]
pub struct Literals<'i> {
    pub imports: Option<&'i super::docclass::Imports>,
    /// Leaves the value of an array holding one constant as that constant (`[true]` reads `true[]`), as Rector's
    /// property-default rule prints it.
    pub keep_sole_constant: bool,
}

struct Entry<'t, 'a> {
    key: Type,
    value: &'t Node<'a>,
}

impl Literals<'_> {
    /// Types an expression as PHPStan generalizes it, an array literal as a nested one - a list keyed by int.
    pub fn value(&self, expr: &Node<'_>) -> Option<Type> {
        if let Node::ExprArray(array) = expr {
            return self.constant_array(array, false, true);
        }
        self.scalar(expr, false)
    }

    /// Types an array literal standing on its own, as PHPStan generalizes it: a list of two or more items then
    /// has a mixed key.
    pub fn array(&self, array: &ExprArray<'_>) -> Option<Type> {
        self.constant_array(array, true, true)
    }

    /// Mirrors Rector's TypeNormalizer::generalizeConstantTypes() on a constant array. root_key picks a mixed
    /// key for an implicit list; sole_root says whether a lone array value is generalized afresh.
    fn constant_array(&self, array: &ExprArray<'_>, root_key: bool, sole_root: bool) -> Option<Type> {
        if array_items(array).is_empty() {
            return Some(Type::array_of(None, Some(Type::of_kind(Kind::Never))));
        }
        let (entries, implicit_list) = self.entries(array)?;
        let key = match (implicit_list, root_key) {
            (true, true) => None,
            (true, false) => Some(Type::scalar("int")),
            _ => Some(union(entries.iter().map(|entry| entry.key.clone()).collect())),
        };

        let mut distinct: Vec<&Node<'_>> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for entry in &entries {
            if seen.insert(self.canonical(entry.value)?) {
                distinct.push(entry.value);
            }
        }

        if let [value] = distinct.as_slice() {
            if let Node::ExprArray(nested) = value {
                let item = if sole_root {
                    self.constant_array(nested, true, false)?
                } else {
                    self.constant_array(nested, false, true)?
                };
                return Some(Type::array_of(key, Some(item)));
            }
            let item = self.scalar(value, sole_root && self.keep_sole_constant)?;
            return Some(Type::array_of(key, Some(item)));
        }
        let item = self.value_union(&distinct)?;
        Some(Type::array_of(key, Some(item)))
    }

    /// Types several distinct values; arrays whose printing depends on PHPStan merging them, mixed with other
    /// values or empty, are declined.
    fn value_union(&self, values: &[&Node<'_>]) -> Option<Type> {
        let mut array_count = 0;
        for value in values {
            let Node::ExprArray(nested) = value else {
                continue;
            };
            array_count += 1;
            if array_items(nested).is_empty() {
                return None;
            }
            let (_, implicit_list) = self.entries(nested)?;
            if implicit_list && holds_array(nested) {
                return None;
            }
        }
        if array_count > 0 && array_count != values.len() {
            return None;
        }
        let mut members = Vec::with_capacity(values.len());
        for value in values {
            members.push(self.value(value)?);
        }
        Some(union(members))
    }

    /// Reads the keys of an array literal, reporting whether they run 0, 1, 2... over at least two items, the
    /// list PHPStan treats as implicitly numbered.
    fn entries<'t, 'a>(&self, array: &'t ExprArray<'a>) -> Option<(Vec<Entry<'t, 'a>>, bool)> {
        let items = array_items(array);
        let mut entries = Vec::with_capacity(items.len());
        let mut next_index: i64 = 0;
        let mut implicit_list = items.len() >= 2;
        let mut seen_keys = std::collections::HashSet::new();
        for (position, item) in items.iter().enumerate() {
            let Node::ExprArrayItem(array_item) = item else {
                return None;
            };
            let value = array_item.val.as_ref()?;
            if array_item.ellipsis_tkn.is_some() || array_item.ampersand_tkn.is_some() {
                return None;
            }
            let (key_text, key_type) = match &array_item.key {
                None => {
                    let key = (next_index.to_string(), Type::scalar("int"));
                    next_index += 1;
                    key
                }
                Some(key) => {
                    let (key_text, key_type) = literal_key(key)?;
                    if key_type.name == "int" {
                        let value: i64 = key_text.parse().unwrap_or_default();
                        next_index = next_index.max(value + 1);
                    }
                    (key_text, key_type)
                }
            };
            if key_text != position.to_string() {
                implicit_list = false;
            }
            if !seen_keys.insert(key_text) {
                return None;
            }
            entries.push(Entry { key: key_type, value });
        }
        Some((entries, implicit_list))
    }

    /// Spells a constant value so equal constants compare equal.
    fn canonical(&self, expr: &Node<'_>) -> Option<String> {
        match expr {
            Node::ScalarString(node) => Some(format!("s:{}", string_content(node)?)),
            Node::ScalarLnumber(_) | Node::ScalarDnumber(_) | Node::ExprUnaryMinus(_) => {
                Some(format!("n:{}", literal_text(expr).to_lowercase()))
            }
            Node::ExprConstFetch(node) => Some(format!("c:{}", constant_name(node.r#const.as_ref())?)),
            Node::ExprClassConstFetch(node) => {
                Some(format!("k:{}", literal_class_name(node.class.as_ref())?.to_lowercase()))
            }
            Node::ExprNew(node) => Some(format!("o:{}", literal_class_name(node.class.as_ref())?.to_lowercase())),
            Node::ExprArray(node) => {
                let (entries, _) = self.entries(node)?;
                let items = array_items(node);
                let mut parts = Vec::with_capacity(entries.len());
                for (index, entry) in entries.iter().enumerate() {
                    let value = self.canonical(entry.value)?;
                    let key = match &items[index] {
                        Node::ExprArrayItem(item) => item.key.as_ref().and_then(literal_key).map(|(text, _)| text),
                        _ => None,
                    };
                    parts.push(format!("{}=>{value}", key.unwrap_or_default()));
                }
                Some(format!("a:[{}]", parts.join(",")))
            }
            _ => None,
        }
    }

    /// Types a non-array value. keep_constant leaves a boolean or null as its constant; a float constant,
    /// whose printing Rector does not normalize, is declined then.
    fn scalar(&self, expr: &Node<'_>, keep_constant: bool) -> Option<Type> {
        match expr {
            Node::ScalarString(node) => {
                string_content(node)?;
                Some(Type::scalar("string"))
            }
            Node::ScalarLnumber(_) => Some(Type::scalar("int")),
            Node::ScalarDnumber(_) => (!keep_constant).then(|| Type::scalar("float")),
            Node::ExprUnaryMinus(node) => match node.expr.as_ref()? {
                Node::ScalarLnumber(_) => Some(Type::scalar("int")),
                Node::ScalarDnumber(_) => (!keep_constant).then(|| Type::scalar("float")),
                _ => None,
            },
            Node::ExprConstFetch(node) => {
                let name = constant_name(node.r#const.as_ref())?;
                if name == "null" || keep_constant {
                    return Some(Type::scalar(name));
                }
                Some(Type::scalar("bool"))
            }
            Node::ExprClassConstFetch(node) => {
                let constant = identifier_name(node.r#const.as_ref())?;
                if !constant.eq_ignore_ascii_case("class") {
                    return None;
                }
                let class_name = literal_class_name(node.class.as_ref())?;
                if self.imports.is_some_and(|imports| imports.known(&class_name, None)) {
                    return Some(Type {
                        name: class_name,
                        ..Type::of_kind(Kind::ClassString)
                    });
                }
                Some(Type::scalar("string"))
            }
            Node::ExprNew(node) => Some(Type {
                name: literal_class_name(node.class.as_ref())?,
                ..Type::of_kind(Kind::Object)
            }),
            _ => None,
        }
    }
}

/// The items of an array literal without the empty one a trailing comma leaves.
fn array_items<'t, 'a>(array: &'t ExprArray<'a>) -> &'t [Node<'a>] {
    let items = array.items.as_deref().unwrap_or_default();
    if let Some((Node::ExprArrayItem(last), rest)) = items.split_last()
        && last.val.is_none()
        && last.key.is_none()
    {
        return rest;
    }
    items
}

fn holds_array(array: &ExprArray<'_>) -> bool {
    array_items(array)
        .iter()
        .any(|item| matches!(item, Node::ExprArrayItem(item) if matches!(item.val, Some(Node::ExprArray(_)))))
}

/// Reads a string or int literal key; a decimal string key is an int key in PHP.
fn literal_key(key: &Node<'_>) -> Option<(String, Type)> {
    match key {
        Node::ScalarString(node) => {
            let content = string_content(node)?;
            if is_integer_key(content) {
                return Some((content.to_string(), Type::scalar("int")));
            }
            Some((format!("s:{content}"), Type::scalar("string")))
        }
        Node::ScalarLnumber(node) => {
            let value = parse_int_literal(&text(node.value).replace('_', ""))?;
            Some((value.to_string(), Type::scalar("int")))
        }
        _ => None,
    }
}

/// Whether the text is `0|-?[1-9][0-9]*`.
fn is_integer_key(content: &str) -> bool {
    if content == "0" {
        return true;
    }
    let digits = content.strip_prefix('-').unwrap_or(content);
    digits.starts_with(|digit: char| ('1'..='9').contains(&digit)) && digits.bytes().all(|byte| byte.is_ascii_digit())
}

/// Parses an int literal as Go's strconv.ParseInt with base 0: `0x`, `0o`, `0b` and a leading `0` pick the base.
fn parse_int_literal(literal: &str) -> Option<i64> {
    let lowered = literal.to_ascii_lowercase();
    let (digits, radix) = if let Some(rest) = lowered.strip_prefix("0x") {
        (rest, 16)
    } else if let Some(rest) = lowered.strip_prefix("0o") {
        (rest, 8)
    } else if let Some(rest) = lowered.strip_prefix("0b") {
        (rest, 2)
    } else if lowered.len() > 1 && lowered.starts_with('0') {
        (&lowered[1..], 8)
    } else {
        (lowered.as_str(), 10)
    };
    if digits.is_empty() || digits.starts_with(['+', '-']) {
        return None;
    }
    i64::from_str_radix(digits, radix).ok()
}

/// The text between the quotes of a string literal free of escapes.
fn string_content<'a>(node: &ScalarString<'a>) -> Option<&'a str> {
    let raw = text(node.value);
    let bytes = raw.as_bytes();
    if bytes.len() < 2 || (bytes[0] != b'\'' && bytes[0] != b'"') || bytes[bytes.len() - 1] != bytes[0] {
        return None;
    }
    let content = &raw[1..raw.len() - 1];
    (!content.contains(['\\', '$'])).then_some(content)
}

fn literal_text(expr: &Node<'_>) -> String {
    match expr {
        Node::ScalarLnumber(node) => text(node.value).to_string(),
        Node::ScalarDnumber(node) => text(node.value).to_string(),
        Node::ExprUnaryMinus(node) => format!("-{}", node.expr.as_ref().map(literal_text).unwrap_or_default()),
        _ => String::new(),
    }
}

/// Reads `true`, `false` or `null`, lowercased.
fn constant_name(node: Option<&Node<'_>>) -> Option<&'static str> {
    match plain_function_name(node?)?.to_ascii_lowercase().as_str() {
        "true" => Some("true"),
        "false" => Some("false"),
        "null" => Some("null"),
        _ => None,
    }
}

/// Resolves a named class reference without a leading separator; `self`, `static` and dynamic classes stay
/// unresolved.
fn literal_class_name(node: Option<&Node<'_>>) -> Option<String> {
    let node = node?;
    match node {
        Node::Name(name) => {
            if let Some([Node::NamePart(part)]) = name.parts.as_deref()
                && matches!(
                    text(part.value).to_ascii_lowercase().as_str(),
                    "self" | "static" | "parent"
                )
            {
                return None;
            }
        }
        Node::NameFullyQualified(_) => {}
        _ => return None,
    }
    let resolved = resolved_name(node).unwrap_or_default();
    let resolved = resolved.strip_prefix('\\').unwrap_or(resolved);
    (!resolved.is_empty()).then(|| resolved.to_string())
}

/// Reads a single-part function or constant name.
fn plain_function_name<'a>(node: &Node<'a>) -> Option<&'a str> {
    let parts = match node {
        Node::Name(name) => name.parts.as_deref(),
        Node::NameFullyQualified(name) => name.parts.as_deref(),
        _ => None,
    };
    match parts? {
        [Node::NamePart(part)] => Some(text(part.value)),
        _ => None,
    }
}

/// Functions that take an array by value, so passing a property to them leaves it as it was.
const READING_FUNCTIONS: &[&str] = &[
    "count",
    "sizeof",
    "in_array",
    "implode",
    "join",
    "array_keys",
    "array_values",
    "array_key_exists",
    "array_merge",
    "array_map",
    "array_filter",
    "array_search",
    "array_slice",
    "array_unique",
    "array_key_first",
    "array_key_last",
    "array_column",
    "array_combine",
    "array_diff",
    "array_intersect",
    "array_flip",
    "array_reverse",
    "array_sum",
    "is_array",
    "json_encode",
    "sprintf",
    "max",
    "min",
];

/// Whether `$this->name` is passed to a call that may take it by reference and change it: any call but a
/// function known to read its arguments by value.
pub fn handed_to_call(class: &StmtClass<'_>, name: &str) -> bool {
    let mut handed = false;
    for statement in class.stmts.iter().flatten() {
        inspect(statement, &mut |node| {
            if handed {
                return false;
            }
            let arguments = match node {
                Node::ExprFunctionCall(call) => {
                    if call
                        .function
                        .as_ref()
                        .and_then(plain_function_name)
                        .is_some_and(|function| READING_FUNCTIONS.contains(&function.to_ascii_lowercase().as_str()))
                    {
                        return true;
                    }
                    call.args.as_deref()
                }
                Node::ExprMethodCall(call) => call.args.as_deref(),
                Node::ExprNullsafeMethodCall(call) => call.args.as_deref(),
                Node::ExprStaticCall(call) => call.args.as_deref(),
                Node::ExprNew(call) => call.args.as_deref(),
                _ => return true,
            };
            for argument in arguments.unwrap_or_default() {
                if let Node::Argument(argument) = argument
                    && refers_to_property(argument.expr.as_ref(), name)
                {
                    handed = true;
                }
            }
            true
        });
    }
    handed
}

fn refers_to_property(mut expr: Option<&Node<'_>>, name: &str) -> bool {
    while let Some(Node::ExprArrayDimFetch(dim_fetch)) = expr {
        expr = dim_fetch.var.as_ref();
    }
    this_property_name(expr) == Some(name)
}

/// The name of a `$this->name` fetch.
pub fn this_property_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::ExprPropertyFetch(fetch)) = node else {
        return None;
    };
    if variable_name(fetch.var.as_ref()) != "$this" {
        return None;
    }
    identifier_name(fetch.prop.as_ref())
}

/// A non-static property list declaring one `array` property whose `@var` tag says nothing more than that.
pub struct Property<'t, 'a> {
    pub list: &'t StmtPropertyList<'a>,
    /// The property name without the `$`.
    pub name: &'a str,
    pub default: Option<&'t Node<'a>>,
}

impl Property<'_, '_> {
    /// Whether the property is private.
    pub fn is_private(&self) -> bool {
        has_list_modifier(self.list, "private")
    }
}

fn has_list_modifier(list: &StmtPropertyList<'_>, name: &str) -> bool {
    list.modifiers
        .iter()
        .flatten()
        .any(|modifier| identifier_name(Some(modifier)).is_some_and(|modifier| modifier.eq_ignore_ascii_case(name)))
}

/// The class's array properties that lack a useful `@var` tag; a property out of reach of its docblock is left
/// out.
pub fn untyped_array_properties<'t, 'a>(class: &'t StmtClass<'a>) -> Vec<Property<'t, 'a>> {
    let mut properties = Vec::new();
    for statement in class.stmts.iter().flatten() {
        let Node::StmtPropertyList(list) = statement else {
            continue;
        };
        let Some([Node::StmtProperty(property)]) = list.props.as_deref() else {
            continue;
        };
        if list.hooks.is_some() || !list.r#type.as_ref().is_some_and(is_array_type) || has_list_modifier(list, "static")
        {
            continue;
        }
        let name = variable_name(property.var.as_ref());
        let name = name.strip_prefix('$').unwrap_or(name);
        if name.is_empty() {
            continue;
        }
        let Some(existing) = tag_type(docblock::property_leading_token(list), "@var", "") else {
            continue;
        };
        if is_useful_type(&existing) {
            continue;
        }
        properties.push(Property {
            list,
            name,
            default: property.expr.as_ref(),
        });
    }
    properties
}

/// Collects the `@var` types to write into properties [`untyped_array_properties`] found, to apply with
/// [`write_var_tags`] once the walk is done.
#[derive(Default)]
pub struct VarWrites(HashMap<usize, String>);

impl VarWrites {
    /// Records the type for the property's `@var` tag, unless it prints as nothing worth writing.
    pub fn set_var_type(&mut self, property: &Property<'_, '_>, typ: &Type) {
        if let Some(type_text) = print(typ) {
            self.0.insert(std::ptr::from_ref(property.list) as usize, type_text);
        }
    }
}

/// Writes the collected `@var` types into the docblocks of their properties.
pub fn write_var_tags<'a>(arena: &'a Arena, root: &mut Node<'a>, writes: &VarWrites) {
    if writes.0.is_empty() {
        return;
    }
    inspect_mut(root, &mut |node| {
        if let Node::StmtPropertyList(list) = node
            && let Some(type_text) = writes
                .0
                .get(&(std::ptr::from_ref::<StmtPropertyList<'a>>(list) as usize))
        {
            set_tag_type(arena, docblock::property_leading_token_mut(list), "@var", "", type_text);
        }
        true
    });
}

#[cfg(test)]
mod tests {
    use php_parser::ast::Node;

    use super::*;
    use crate::testing::{print, with_root};

    fn source(before: &str) -> String {
        format!("<?php\nclass SomeClass\n{{\n    {before}public function run()\n    {{\n    }}\n}}")
    }

    /// Runs set_tag_type on the method of the source, returning whether it wrote and the printed tree.
    fn set_on_method(before: &str, tag_name: &str, variable: &str, type_text: &str) -> (bool, String) {
        with_root(&source(before), |arena, root| {
            let Node::Root(file) = root else {
                panic!("root node");
            };
            let Some([Node::StmtClass(class), ..]) = file.stmts.as_deref_mut() else {
                panic!("class");
            };
            let Some([Node::StmtClassMethod(method), ..]) = class.stmts.as_deref_mut() else {
                panic!("method");
            };
            let carrier = docblock::method_leading_token_mut(method);
            let written = set_tag_type(arena, carrier, tag_name, variable, type_text);
            (written, print(root))
        })
    }

    #[test]
    fn set_tag_type_return() {
        let cases = [
            ("creates a docblock", "", "/**\n     * @return int[]\n     */\n    "),
            (
                "creates a docblock after a line comment",
                "// note\n    ",
                "// note\n    /**\n     * @return int[]\n     */\n    ",
            ),
            (
                "appends to a docblock",
                "/**\n     * Text\n     */\n    ",
                "/**\n     * Text\n     * @return int[]\n     */\n    ",
            ),
            (
                "expands a single-line docblock",
                "/** Text */\n    ",
                "/**\n     * Text\n     * @return int[]\n     */\n    ",
            ),
            (
                "replaces the type and keeps the description",
                "/**\n     * @return array the items\n     */\n    ",
                "/**\n     * @return int[] the items\n     */\n    ",
            ),
            (
                "types a bare tag",
                "/**\n     * @return\n     */\n    ",
                "/**\n     * @return int[]\n     */\n    ",
            ),
        ];
        for (name, before, expected) in cases {
            let (written, actual) = set_on_method(before, "@return", "", "int[]");
            assert!(written, "{name}: expected the tag to be written");
            assert_eq!(actual, source(expected), "{name}");
        }
    }

    #[test]
    fn set_tag_type_param() {
        let (written, actual) = set_on_method("", "@param", "$items", "string[]");
        assert!(written);
        assert_eq!(actual, source("/**\n     * @param string[] $items\n     */\n    "));
    }

    #[test]
    fn set_tag_type_types_typeless_param() {
        let before = "/**\n     * @param $items the items\n     */\n    ";
        let (written, actual) = set_on_method(before, "@param", "$items", "string[]");
        assert!(written);
        assert_eq!(
            actual,
            source("/**\n     * @param string[] $items the items\n     */\n    ")
        );
    }

    #[test]
    fn set_tag_type_keeps_aligned_columns() {
        let cases = [
            (
                "moves the column of aligned tags and continuation lines",
                "/**\n     * @param string $name  The name\n     * @param array  $items The items,\n     *                      one per line\n     * @param int $count\n     */\n    ",
                "/**\n     * @param string   $name  The name\n     * @param string[] $items The items,\n     *                        one per line\n     * @param int $count\n     */\n    ",
            ),
            (
                "fills the padding",
                "/**\n     * @param array      $items The items\n     * @param Collection $other\n     */\n    ",
                "/**\n     * @param string[]   $items The items\n     * @param Collection $other\n     */\n    ",
            ),
        ];
        for (name, before, expected) in cases {
            let (written, actual) = set_on_method(before, "@param", "$items", "string[]");
            assert!(written, "{name}: expected the tag to be written");
            assert_eq!(actual, source(expected), "{name}");
        }
    }

    #[test]
    fn set_tag_type_skips_several_return_tags() {
        let before = "/**\n     * @return array\n     * @return mixed\n     */\n    ";
        let (written, _) = set_on_method(before, "@return", "", "int[]");
        assert!(!written);
    }
}
