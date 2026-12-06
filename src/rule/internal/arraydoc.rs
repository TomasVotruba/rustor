//! Writing the array type of a `@param`, `@return` or `@var` tag into a docblock, as Rector's
//! PhpDocTypeChanger does.

use std::collections::HashMap;

use php_parser::ast::{Arena, Node, Parameter, StmtClassMethod, StmtFunction};
use php_parser::token::{Token, TokenId};
use php_parser::visitor::nsresolver::resolved_name;

use super::docblock::{self, TagLine};
use super::methodreturn;
use super::nodeutil::{identifier_name, text};
use super::nodewalk::{inspect, inspect_mut};
use super::tokens;

fn find_tag(comment: &str, tag_name: &str, variable: &str) -> (Option<usize>, TagLine, usize) {
    let (mut index, mut found, mut count) = (None, TagLine::default(), 0);
    for (line_index, line) in comment.split('\n').enumerate() {
        let Some(tag) = docblock::parse_tag_line(line) else {
            continue;
        };
        if tag.name != tag_name {
            continue;
        }
        if tag_name == "@param" && tag.variable_name() != variable {
            continue;
        }
        index = Some(line_index);
        found = tag;
        count += 1;
    }
    (index, found, count)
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
    let (line_index, tag, count) = find_tag(comment, tag_name, variable);
    if count > 1 {
        return false;
    }
    if let Some(line_index) = line_index {
        if tag.r#type == type_text {
            return false;
        }
        let Some(line) = replace_tag_type(&lines[line_index], tag_name, &tag, type_text) else {
            return false;
        };
        lines[line_index] = line;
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
    let (_, tag, count) = find_tag(comment, tag_name, variable);
    if count > 1 || (count == 1 && tag.r#type.is_empty()) {
        return None;
    }
    Some(tag.r#type)
}

/// Whether a docblock type says more than a plain `array`, as Rector's UsefulArrayTagNodeAnalyzer judges it.
pub fn is_useful_type(type_text: &str) -> bool {
    !matches!(type_text, "" | "array" | "mixed" | "iterable" | "mixed[]")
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
    fn set_tag_type_skips_several_return_tags() {
        let before = "/**\n     * @return array\n     * @return mixed\n     */\n    ";
        let (written, _) = set_on_method(before, "@return", "", "int[]");
        assert!(!written);
    }
}
