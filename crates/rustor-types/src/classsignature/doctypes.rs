//! Docblock types of methods and properties, and the methods of traits.

use std::borrow::Cow;
use std::collections::HashMap;

use php_parser::ast::{Node, StmtClassMethod, StmtFunction, StmtPropertyList, StmtTrait};
use php_parser::token::{Token, TokenId};

use super::{Class, Collector, Method, TemplatedReturn, method, normalize};
use crate::docclass::Imports;
use crate::flow;
use crate::nodeutil::{has_modifier_in, identifier_name, text};

/// Lowercased docblock type keywords, kept as they are.
const DOC_KEYWORDS: &[&str] = &[
    "null", "mixed", "array", "iterable", "callable", "object", "bool", "boolean", "int", "integer", "float", "double",
    "string", "void", "false", "true", "self", "static", "never", "resource",
];

/// Records the `@return` type of a method's docblock, the item class of a `@return Item[]`, and whether it names a
/// template of the method or of its class-like, documented by `class_doc`.
pub(super) fn record_doc_return(method: &mut Method, node: &StmtClassMethod<'_>, imports: &Imports, class_doc: &str) {
    let carrier = first_carrier(node.attr_groups.as_deref(), node.modifiers.as_deref()).or(node.function_tkn);
    let doc = last_doc_comment(carrier);
    if method.return_type.source.is_empty() || method.return_type.text.eq_ignore_ascii_case("array") {
        let returned = ["@phpstan-return", "@psalm-return", "@return"]
            .iter()
            .find_map(|tag| raw_tag_type(doc, tag));
        let is_template = |name: &str| {
            declares_template(doc, name) || declares_template(class_doc, name) || declares_alias(class_doc, name)
        };
        method.doc_return_array_items = returned
            .and_then(|type_text| array_items(type_text, imports, &is_template))
            .unwrap_or_default();
        if !method.doc_return_array_items.is_empty() {
            method.doc_return_array_keys = returned.and_then(array_keys).unwrap_or_default();
            method.doc_return_non_empty = returned.is_some_and(|type_text| type_text.trim().starts_with("non-empty-"));
        }
    }
    let returned = tag_type_text(doc, "@return");
    method.documents_side_effects =
        returned.is_some_and(|returned| returned.eq_ignore_ascii_case("void")) || doc.contains("@phpstan-impure");
    let Some(type_text) = returned else {
        return;
    };
    if method.doc_return_array_items.is_empty() {
        method.doc_return_templated = templated_return(node, doc, class_doc, imports);
    }
    method.doc_return_type = resolve_doc_type(type_text, imports).unwrap_or_default();
    method.doc_return_item_type = item_doc_type(type_text, imports).unwrap_or_default();
    method.returns_template = type_text
        .trim_start_matches('?')
        .split('|')
        .any(|member| declares_template(doc, member) || declares_template(class_doc, member));
}

/// The array a method's `@return` documents in terms of its own `@template` tags, alone or in a
/// `($name is null ? A : B)` conditional; none where it names no template of the method, or one of the class.
fn templated_return(
    node: &StmtClassMethod<'_>,
    doc: &str,
    class_doc: &str,
    imports: &Imports,
) -> Option<TemplatedReturn> {
    let tags: Vec<_> = doc.split('\n').filter_map(crate::docblock::parse_tag_line).collect();
    let templates: Vec<(&str, &str)> = tags
        .iter()
        .filter(|tag| {
            let name = tag.name.trim_start_matches("@phpstan-").trim_start_matches("@psalm-");
            matches!(name.trim_start_matches('@'), "template" | "template-covariant")
        })
        .filter_map(|tag| {
            let (name, rest) = tag.description.split_once(' ').unwrap_or((&tag.description, ""));
            let bound = rest.trim_start().strip_prefix("of ").map_or("", str::trim);
            (!name.is_empty()).then_some((name, cut_doc_type(bound).0))
        })
        .collect();
    if templates.is_empty() {
        return None;
    }
    let returned = ["@phpstan-return", "@psalm-return", "@return"]
        .iter()
        .find_map(|tag| raw_tag_type(doc, tag))?;
    let names_template = std::cell::Cell::new(false);
    let names_class_template = std::cell::Cell::new(false);
    let resolve = |name: &str| {
        if templates.iter().any(|(template, _)| *template == name) {
            names_template.set(true);
            return name.to_string();
        }
        if declares_template(class_doc, name) {
            names_class_template.set(true);
        }
        match name.strip_prefix('\\') {
            Some(rest) => rest.to_string(),
            None => imports.resolve(name).unwrap_or_else(|| name.to_string()),
        }
    };
    let read =
        |type_text: &str| flow::Type::parse_doc(type_text.trim(), &resolve).map(|known| known.members().join("|"));
    let position = |variable: &str| {
        node.params.iter().flatten().position(|parameter| {
            matches!(parameter, Node::Parameter(parameter)
                if parameter.variadic_tkn.is_none()
                    && matches!(&parameter.var, Some(Node::ExprVariable(variable_node))
                        if identifier_name(variable_node.name.as_ref()) == Some(variable)))
        })
    };
    let (returned, when_null) = match returned.strip_prefix('(').and_then(|inner| inner.strip_suffix(')')) {
        Some(conditional) => {
            let (variable, rest) = conditional.split_once(' ')?;
            let (is_null, rest) = match rest.trim_start().strip_prefix("is null ?") {
                Some(rest) => (true, rest),
                None => (false, rest.trim_start().strip_prefix("is not null ?")?),
            };
            let [when_true, when_false] = split_top_level(rest, ':')[..] else {
                return None;
            };
            let (when_null, otherwise) = if is_null {
                (when_true, when_false)
            } else {
                (when_false, when_true)
            };
            (read(otherwise)?, Some((position(variable)?, read(when_null)?)))
        }
        None => (read(returned)?, None),
    };
    if !names_template.get() || names_class_template.get() {
        return None;
    }
    let parsed = crate::docblock::parse(doc);
    let callbacks = templates
        .iter()
        .filter_map(|(name, _)| {
            tags.iter().filter(|tag| tag.name.ends_with("param")).find_map(|tag| {
                // `callable(int): T $callback` or without the space
                let (callable, rest) = tag.r#type.rsplit_once(':')?;
                let (returned, variable) = match rest {
                    "" => tag.description.split_once(' ')?,
                    returned => (returned, tag.variable.as_str()),
                };
                let variable = variable.split_whitespace().next()?;
                let taken = callable.trim_end().strip_suffix(')')?;
                let (base, taken) = taken.split_once('(')?;
                let is_callable = matches!(
                    base.trim_start_matches('\\').to_lowercase().as_str(),
                    "closure" | "callable"
                );
                if !is_callable || returned.trim() != *name {
                    return None;
                }
                let taken = split_top_level(taken, ',')
                    .into_iter()
                    .map(|known| match known.trim() {
                        relative @ ("static" | "self" | "$this") => relative.to_string(),
                        known => read(known).unwrap_or_default(),
                    })
                    .collect();
                Some((
                    name.to_string(),
                    position(variable.trim_start_matches(['&', '.']))?,
                    taken,
                ))
            })
        })
        .collect();
    let templates = templates
        .iter()
        .map(|(name, bound)| {
            let class_string = format!("class-string<{name}>");
            let parameter = parsed
                .params
                .iter()
                .find(|parameter| {
                    split_top_level(&parameter.r#type, '|')
                        .iter()
                        .any(|member| member.trim() == class_string)
                })
                .and_then(|parameter| position(parameter.name.trim_start_matches(['&', '.'])));
            let bound = if bound.is_empty() {
                String::new()
            } else {
                read(bound).unwrap_or_default()
            };
            (name.to_string(), parameter, bound)
        })
        .collect();
    Some(TemplatedReturn {
        returned,
        when_null,
        templates,
        callbacks,
    })
}

/// Whether a class docblock declares or imports a type alias of the name, `@phpstan-type Name ...` or alike.
fn declares_alias(doc: &str, name: &str) -> bool {
    doc.split('\n').filter_map(crate::docblock::parse_tag_line).any(|tag| {
        let declared = [
            tag.r#type.as_str(),
            tag.description.split([' ', '=']).next().unwrap_or_default(),
        ];
        matches!(
            tag.name.as_str(),
            "@phpstan-type" | "@psalm-type" | "@phpstan-import-type" | "@psalm-import-type"
        ) && declared.contains(&name)
    })
}

/// Whether a docblock declares a `@template` of the name, in any variant.
fn declares_template(doc: &str, name: &str) -> bool {
    doc.split('\n').filter_map(crate::docblock::parse_tag_line).any(|tag| {
        let tag_name = tag.name.trim_start_matches("@phpstan-").trim_start_matches("@psalm-");
        matches!(
            tag_name.trim_start_matches('@'),
            "template" | "template-covariant" | "template-contravariant"
        ) && tag.description.split_whitespace().next() == Some(name)
    })
}

/// The class of the items of `Item[]`, alone or with null.
fn item_doc_type(type_text: &str, imports: &Imports) -> Option<String> {
    let mut items = type_text
        .split('|')
        .filter(|member| !member.eq_ignore_ascii_case("null"));
    let item = items.next()?.strip_suffix("[]")?;
    if items.next().is_some() || DOC_KEYWORDS.contains(&item.to_lowercase().as_str()) {
        return None;
    }
    let resolved = resolve_doc_type(item, imports)?;
    (!resolved.contains('|')).then_some(resolved)
}

/// The native type of the items of `T[]`, `array<T>`, `array<K, T>` or `list<T>`, none for any other type or an item
/// no native type spells.
fn array_items(type_text: &str, imports: &Imports, is_template: &dyn Fn(&str) -> bool) -> Option<String> {
    let [array] = split_top_level(type_text, '|')[..] else {
        return None;
    };
    let item = match array.strip_suffix("[]") {
        Some(item) => item
            .strip_prefix('(')
            .and_then(|item| item.strip_suffix(')'))
            .unwrap_or(item),
        None => {
            let (base, arguments) = array.strip_suffix('>')?.split_once('<')?;
            let arguments = split_top_level(arguments, ',');
            match (base, arguments.len()) {
                ("array" | "non-empty-array", 1 | 2) | ("list" | "non-empty-list", 1) => arguments.last()?.trim(),
                _ => return None,
            }
        }
    };
    let mut members: Vec<String> = Vec::new();
    let mut nullable = false;
    for member in split_top_level(item, '|') {
        let member = member.trim();
        let required = member.strip_prefix('?').unwrap_or(member);
        nullable |= required != member;
        if required.eq_ignore_ascii_case("null") {
            nullable = true;
            continue;
        }
        let native = native_item(required, imports, is_template)?;
        if !members.contains(&native) {
            members.push(native);
        }
    }
    match members.as_slice() {
        [] => None,
        [only] if nullable => Some(format!("?{only}")),
        _ => {
            members.extend(nullable.then(|| "null".to_string()));
            Some(members.join("|"))
        }
    }
}

/// The native type of the keys of a documented `array<K, V>` or list, None for any key.
fn array_keys(type_text: &str) -> Option<String> {
    let [array] = split_top_level(type_text, '|')[..] else {
        return None;
    };
    let (base, arguments) = array.strip_suffix('>')?.split_once('<')?;
    let arguments = split_top_level(arguments, ',');
    let key = match (base, arguments.as_slice()) {
        ("list", [_]) => return Some("int".to_string()),
        ("array", [key, _]) => key.trim(),
        _ => return None,
    };
    let mut members: Vec<&str> = Vec::new();
    for member in split_top_level(key, '|') {
        let native = match member
            .trim()
            .split('<')
            .next()
            .unwrap_or_default()
            .to_lowercase()
            .as_str()
        {
            "string" | "class-string" | "non-empty-string" | "numeric-string" | "literal-string" => "string",
            "int" | "integer" | "positive-int" | "non-negative-int" | "negative-int" | "non-positive-int" => "int",
            _ => return None,
        };
        if !members.contains(&native) {
            members.push(native);
        }
    }
    (members.len() == 1).then(|| members[0].to_string())
}

/// The native type of one member of a docblock union.
fn native_item(member: &str, imports: &Imports, is_template: &dyn Fn(&str) -> bool) -> Option<String> {
    if member.ends_with("[]") {
        return Some("array".to_string());
    }
    let base = member.split(['<', '{']).next().unwrap_or(member);
    let native = match base.to_lowercase().as_str() {
        "string" | "class-string" | "non-empty-string" | "numeric-string" | "literal-string" => "string",
        "int" | "integer" | "positive-int" | "non-negative-int" => "int",
        "float" | "double" => "float",
        "bool" | "boolean" => "bool",
        "array" | "list" | "non-empty-array" | "non-empty-list" => "array",
        keyword if DOC_KEYWORDS.contains(&keyword) || keyword == "parent" => return None,
        _ if !is_doc_class_name(base) || is_template(base) => return None,
        // a lowercase word is a pseudo type, not a class
        lowered if lowered == base && !base.contains('\\') => return None,
        _ => return Some(format!("\\{}", imports.resolve(base)?)),
    };
    Some(native.to_string())
}

/// Splits a docblock type by a separator outside of any bracket.
fn split_top_level(type_text: &str, separator: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0;
    let mut start = 0;
    for (index, character) in type_text.char_indices() {
        match character {
            '<' | '(' | '{' | '[' => depth += 1,
            '>' | ')' | '}' | ']' => depth -= 1,
            _ if character == separator && depth == 0 => {
                parts.push(&type_text[start..index]);
                start = index + separator.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(&type_text[start..]);
    parts
}

/// The return type a function's docblock gives, as written, from its `@phpstan-return`, `@psalm-return` or
/// `@return` tag in that order; empty when absent.
pub(super) fn function_raw_doc_return_type(node: &StmtFunction<'_>) -> String {
    let carrier = first_carrier(node.attr_groups.as_deref(), None).or(node.function_tkn);
    let doc = last_doc_comment(carrier);
    ["@phpstan-return", "@psalm-return", "@return"]
        .iter()
        .find_map(|tag| raw_tag_type(doc, tag))
        .unwrap_or_default()
        .to_string()
}

/// The type of the first tag of the name as written, generics and shapes kept.
fn raw_tag_type<'d>(doc: &'d str, tag: &str) -> Option<&'d str> {
    let mut rest = doc;
    loop {
        let index = rest.find(tag)?;
        rest = &rest[index + tag.len()..];
        if rest.starts_with([' ', '\t']) {
            let (type_text, _) = cut_doc_type(rest.trim_start_matches([' ', '\t']));
            return (!type_text.is_empty()).then_some(type_text);
        }
    }
}

/// Records the `@var` type of each property of the list declared without a native type; a `self::*` type takes the
/// values of the constants, which are None when the class may inherit some.
pub(super) fn record_property_doc_types(
    doc_types: &mut HashMap<String, String>,
    list: &StmtPropertyList<'_>,
    imports: &Imports,
    constants: Option<&[(String, Option<String>)]>,
) {
    if list.hooks.is_some() || list.r#type.is_some() {
        return;
    }
    let is_static = has_modifier_in(list.modifiers.as_deref(), "static");
    let prefix = if is_static { "::" } else { "" };
    let carrier = first_carrier(list.attr_groups.as_deref(), list.modifiers.as_deref());
    let doc = last_doc_comment(carrier);
    let wildcard = doc
        .split_once("@var ")
        .and_then(|(_, rest)| rest.split_whitespace().next())
        .and_then(|type_text| constant_wildcard(type_text.trim_end_matches("*/"), constants?));
    let doc_type = wildcard.unwrap_or_else(|| tag_doc_type(doc, "@var", imports));
    if doc_type.is_empty() {
        return;
    }
    for property in list.props.iter().flatten() {
        if let Node::StmtProperty(property) = property
            && let Some(Node::ExprVariable(variable)) = property.var.as_ref()
            && let Some(name) = identifier_name(variable.name.as_ref())
        {
            doc_types.insert(
                format!("{prefix}{}", name.strip_prefix('$').unwrap_or(name)),
                doc_type.clone(),
            );
        }
    }
}

/// The values of the constants `self::*` or `self::PREFIX_*` takes, as PHPStan describes them: `'add'|'edit'`. None
/// for another type, or when a constant it takes holds no literal.
fn constant_wildcard(type_text: &str, constants: &[(String, Option<String>)]) -> Option<String> {
    let prefix = type_text.strip_prefix("self::")?.strip_suffix('*')?;
    let mut values: Vec<&str> = Vec::new();
    for (_, value) in constants.iter().filter(|(name, _)| name.starts_with(prefix)) {
        let value = value.as_deref()?;
        if !values.contains(&value) {
            values.push(value);
        }
    }
    (!values.is_empty()).then(|| values.join("|"))
}

/// Records the `@var` type of each property of the list without hooks as the flow pass reads it, generics kept, class
/// names fully qualified; a static one under `::name`.
pub(super) fn record_property_var_types(
    declared: &mut Class,
    list: &StmtPropertyList<'_>,
    imports: &Imports,
    class_doc: &str,
) {
    if list.hooks.is_some() {
        return;
    }
    // a static property goes by `::name`, as its declared type does
    let prefix = if has_modifier_in(list.modifiers.as_deref(), "static") {
        "::"
    } else {
        ""
    };
    let doc = last_doc_comment(first_carrier(list.attr_groups.as_deref(), list.modifiers.as_deref()));
    let Some(type_text) = ["@phpstan-var", "@psalm-var", "@var"]
        .iter()
        .find_map(|tag| tag_type_text(doc, tag))
    else {
        return;
    };
    let resolve = |name: &str| match name.strip_prefix('\\') {
        Some(rest) => rest.to_string(),
        None => imports.resolve(name).unwrap_or_else(|| name.to_string()),
    };
    let templates = template_bounds(class_doc);
    let bound = bound_templates(type_text, &templates);
    // a subclass reads the templates by what its `@extends` gives them
    let generic = (bound.as_deref() != Some(type_text)).then(|| {
        let keep = |name: &str| {
            if templates.iter().any(|(template, _)| template == name) {
                name.to_string()
            } else {
                resolve(name)
            }
        };
        flow::Type::parse_doc(type_text, &keep).map(|generic| generic.members().join("|"))
    });
    // PHPStan reads a readonly property by what the constructor assigns it, Rector a non-empty array as mixed items
    let is_readonly = declared.is_readonly || has_modifier_in(list.modifiers.as_deref(), "readonly");
    let documented = bound
        .and_then(|type_text| flow::Type::parse_doc(&type_text, &resolve))
        .map(|documented| {
            if is_readonly {
                documented.maybe_empty()
            } else {
                documented
            }
        })
        .map(|documented| documented.members().join("|"));
    for property in list.props.iter().flatten() {
        if let Node::StmtProperty(property) = property
            && let Some(Node::ExprVariable(variable)) = property.var.as_ref()
            && let Some(name) = identifier_name(variable.name.as_ref())
        {
            let name = format!("{prefix}{}", name.strip_prefix('$').unwrap_or(name));
            if let Some(Some(generic)) = &generic {
                declared.property_var_generics.insert(name.clone(), generic.clone());
            }
            if let Some(documented) = &documented {
                declared.property_var_types.insert(name, documented.clone());
            }
        }
    }
}

/// The `@template` names a class-like's docblock declares, in order, each with its bound as the flow pass reads it:
/// `mixed` without one, none for one it cannot read.
pub(super) fn template_types(class_doc: &str, imports: &Imports) -> Vec<(String, Option<String>)> {
    let resolve = |name: &str| match name.strip_prefix('\\') {
        Some(rest) => rest.to_string(),
        None => imports.resolve(name).unwrap_or_else(|| name.to_string()),
    };
    template_bounds(class_doc)
        .into_iter()
        .map(|(name, bound)| {
            let bound = bound
                .filter(|bound| bound != "mixed")
                .map_or(Some("mixed".to_string()), |bound| {
                    flow::Type::parse_doc(&bound, &resolve).map(|known| known.members().join("|"))
                });
            (name, bound)
        })
        .collect()
}

/// The types a class's `@extends` tag gives the templates of its parent, as the flow pass reads them, its own
/// templates kept as `\Name`; empty without a tag naming the parent.
pub(super) fn extends_arguments(class_doc: &str, parent: &str, imports: &Imports) -> Vec<Option<String>> {
    let templates = template_bounds(class_doc);
    let keep = |name: &str| {
        if templates.iter().any(|(template, _)| template == name) {
            return name.to_string();
        }
        match name.strip_prefix('\\') {
            Some(rest) => rest.to_string(),
            None => imports.resolve(name).unwrap_or_else(|| name.to_string()),
        }
    };
    let Some(extends) = ["@phpstan-extends", "@psalm-extends", "@template-extends", "@extends"]
        .iter()
        .find_map(|tag| tag_type_text(class_doc, tag))
    else {
        return Vec::new();
    };
    let Some((base, arguments)) = extends.strip_suffix('>').and_then(|extends| extends.split_once('<')) else {
        return Vec::new();
    };
    if parent.is_empty() || normalize(&keep(base)) != parent {
        return Vec::new();
    }
    split_top_level(arguments, ',')
        .into_iter()
        .map(|argument| {
            let argument = argument.trim();
            if argument == "mixed" {
                return Some("mixed".to_string());
            }
            flow::Type::parse_doc(argument, &keep).map(|known| known.members().join("|"))
        })
        .collect()
}

/// Records the type of each property the constructor promotes without hooks, by a `@var` above it or else the `@param`
/// of the constructor, as the flow pass reads it, generics kept, class names fully qualified.
pub(super) fn record_promoted_var_types(
    var_types: &mut HashMap<String, String>,
    constructor: &StmtClassMethod<'_>,
    imports: &Imports,
    class_doc: &str,
) {
    let carrier = first_carrier(constructor.attr_groups.as_deref(), constructor.modifiers.as_deref())
        .or(constructor.function_tkn);
    let doc = last_doc_comment(carrier);
    let resolve = |name: &str| match name.strip_prefix('\\') {
        Some(rest) => rest.to_string(),
        None => imports.resolve(name).unwrap_or_else(|| name.to_string()),
    };
    let templates = template_bounds(class_doc);
    for parameter in constructor.params.iter().flatten() {
        let Node::Parameter(parameter) = parameter else {
            continue;
        };
        if parameter
            .modifiers
            .as_ref()
            .is_none_or(|modifiers| modifiers.is_empty())
            || parameter.hooks.is_some()
        {
            continue;
        }
        let Some(Node::ExprVariable(variable)) = parameter.var.as_ref() else {
            continue;
        };
        let Some(name) = identifier_name(variable.name.as_ref()) else {
            continue;
        };
        let own_doc = last_doc_comment(first_carrier(
            parameter.attr_groups.as_deref(),
            parameter.modifiers.as_deref(),
        ));
        let own = ["@phpstan-var", "@psalm-var", "@var"]
            .iter()
            .find_map(|tag| tag_type_text(own_doc, tag))
            .and_then(|type_text| bound_templates(type_text, &templates))
            .and_then(|type_text| flow::Type::parse_doc(&type_text, &resolve));
        let tags: Vec<_> = doc.split('\n').filter_map(crate::docblock::parse_tag_line).collect();
        let documented = ["@phpstan-param", "@psalm-param", "@param"]
            .iter()
            .find_map(|tag_name| {
                tags.iter()
                    .find(|tag| tag.name == *tag_name && tag.variable == name)
                    // PHPStan reads no non-empty array a constructor documents for a promoted property
                    .filter(|tag| !tag.r#type.contains("non-empty-"))
                    .and_then(|tag| bound_templates(&tag.r#type, &templates))
                    .and_then(|type_text| flow::Type::parse_doc(&type_text, &resolve))
            });
        if let Some(documented) = own.or(documented) {
            var_types.insert(
                name.strip_prefix('$').unwrap_or(name).to_string(),
                documented.members().join("|"),
            );
        }
    }
}

/// The `@template` names a class-like's docblock declares, each with the bound PHPStan reads it as inside the
/// class-like: `mixed` without one.
pub(super) fn template_bounds(class_doc: &str) -> Vec<(String, Option<String>)> {
    class_doc
        .split('\n')
        .filter_map(crate::docblock::parse_tag_line)
        .filter_map(|tag| {
            let tag_name = tag.name.trim_start_matches("@phpstan-").trim_start_matches("@psalm-");
            if !matches!(
                tag_name.trim_start_matches('@'),
                "template" | "template-covariant" | "template-contravariant"
            ) {
                return None;
            }
            let (name, rest) = tag
                .description
                .split_once(char::is_whitespace)
                .unwrap_or((&tag.description, ""));
            let rest = rest.trim_start();
            let bound = rest
                .strip_prefix("of ")
                .or_else(|| rest.strip_prefix("as "))
                .and_then(|bound| split_top_level(bound.trim_start(), ' ').first().copied())
                .unwrap_or("mixed");
            Some((name.to_string(), Some(bound.to_string())))
        })
        .collect()
}

/// A type with each template it names written as the type given; None for a template without one, or where a union
/// would not read as one, as in `?T` or `T[]`.
pub(super) fn bound_templates(type_text: &str, templates: &[(String, Option<String>)]) -> Option<String> {
    let is_word = |character: char| character.is_alphanumeric() || "_\\-".contains(character) || !character.is_ascii();
    let mut bound = String::new();
    let mut rest = type_text;
    let mut previous = None;
    while let Some(character) = rest.chars().next() {
        if !is_word(character) {
            bound.push(character);
            previous = Some(character);
            rest = &rest[character.len_utf8()..];
            continue;
        }
        let end = rest.find(|character: char| !is_word(character)).unwrap_or(rest.len());
        let (word, after) = rest.split_at(end);
        match templates.iter().find(|(name, _)| name == word) {
            Some((_, template_bound)) => {
                let template_bound = template_bound.as_deref()?;
                let is_union = split_top_level(template_bound, '|').len() > 1;
                if is_union && (previous == Some('?') || after.trim_start().starts_with(['[', '&'])) {
                    return None;
                }
                bound.push_str(template_bound);
            }
            None => bound.push_str(word),
        }
        previous = word.chars().last();
        rest = after;
    }
    Some(bound)
}

/// The token a member's docblock hangs off: its first attribute group, else its first modifier.
fn first_carrier<'a>(attr_groups: Option<&[Node<'a>]>, modifiers: Option<&[Node<'a>]>) -> Option<&'a Token<'a>> {
    if let Some(Node::AttributeGroup(group)) = attr_groups.and_then(<[Node<'a>]>::first) {
        return group.open_attribute_tkn;
    }
    match modifiers.and_then(<[Node<'a>]>::first) {
        Some(Node::Identifier(modifier)) => modifier.identifier_tkn,
        _ => None,
    }
}

fn last_doc_comment<'a>(carrier: Option<&Token<'a>>) -> &'a str {
    let trivia = carrier.and_then(|carrier| carrier.free_floating).unwrap_or_default();
    trivia
        .iter()
        .rev()
        .find(|each| each.id == TokenId::T_DOC_COMMENT)
        .map_or("", |each| text(each.value))
}

/// The type of the first tag of the name, as [`resolve_doc_type`] renders it, or "" when the tag is absent or its
/// type unreadable.
fn tag_doc_type(doc: &str, tag: &str, imports: &Imports) -> String {
    tag_type_text(doc, tag)
        .and_then(|type_text| resolve_doc_type(type_text, imports))
        .unwrap_or_default()
}

/// The type of the first tag of the name as written, none when the tag is absent.
fn tag_type_text<'d>(doc: &'d str, tag: &str) -> Option<&'d str> {
    let mut rest = doc;
    loop {
        let index = rest.find(tag)?;
        rest = &rest[index + tag.len()..];
        if !rest.is_empty() && !rest.starts_with([' ', '\t']) {
            // a longer tag such as `@return-type`
            continue;
        }
        let (type_text, _) = cut_doc_type(rest.trim_start_matches([' ', '\t']));
        return Some(type_text);
    }
}

/// Splits a docblock type, generics and shapes included, from the text after it.
fn cut_doc_type(text: &str) -> (&str, &str) {
    let mut depth = 0;
    for (index, character) in text.char_indices() {
        match character {
            '<' | '(' | '{' | '[' => depth += 1,
            '>' | ')' | '}' | ']' => depth -= 1,
            ' ' | '\t' | '\n' | '\r' | '*' if depth <= 0 => return (&text[..index], &text[index..]),
            _ => {}
        }
    }
    (text, "")
}

/// Renders a docblock type with its union members fully qualified and generics dropped.
fn resolve_doc_type(type_text: &str, imports: &Imports) -> Option<String> {
    let mut members = Vec::new();
    let mut depth = 0;
    let mut start = 0;
    for (index, character) in type_text.char_indices().chain([(type_text.len(), '|')]) {
        match character {
            '<' | '(' | '{' | '[' => depth += 1,
            '>' | ')' | '}' | ']' => depth -= 1,
            '|' if depth == 0 => {
                members.push(&type_text[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    let mut resolved = Vec::with_capacity(members.len());
    for member in members {
        let mut member = member;
        if let Some(nullable) = member.strip_prefix('?') {
            resolved.push("null".to_string());
            member = nullable;
        }
        if let Some((base, _)) = member.split_once('<') {
            member = base;
        }
        if member.ends_with("[]") || !is_doc_class_name(member) {
            return None;
        }
        let lowered = member.to_lowercase();
        if DOC_KEYWORDS.contains(&lowered.as_str()) {
            resolved.push(lowered);
            continue;
        }
        resolved.push(imports.resolve(member)?);
    }
    Some(resolved.join("|"))
}

/// Whether the text is `\\?[A-Za-z_\x80-\xff][A-Za-z0-9_\x80-\xff]*(\\...)*`.
fn is_doc_class_name(name: &str) -> bool {
    let name = name.strip_prefix('\\').unwrap_or(name);
    !name.is_empty()
        && name.split('\\').all(|part| {
            let mut bytes = part.bytes();
            bytes
                .next()
                .is_some_and(|first| first == b'_' || first.is_ascii_alphabetic() || first >= 0x80)
                && bytes.all(|byte| byte == b'_' || byte.is_ascii_alphanumeric() || byte >= 0x80)
        })
}

impl Collector {
    /// Records the methods a trait declares.
    pub(super) fn record_trait_methods(&mut self, trait_key: String, node: &StmtTrait<'_>, imports: &Imports) {
        if let Some(existing) = self.trait_methods.get_mut(&trait_key) {
            *existing = None;
            return;
        }
        let trait_doc =
            crate::docblock::doc_comment(crate::docblock::trait_leading_token(node)).map_or("", |(_, comment)| comment);
        let mut methods = HashMap::new();
        for statement in node.stmts.iter().flatten() {
            if let Node::StmtClassMethod(member) = statement
                && let Some(mut declared) = method(member)
            {
                record_doc_return(&mut declared, member, imports, trait_doc);
                methods.insert(declared.name.to_lowercase(), declared);
            }
        }
        self.trait_methods.insert(trait_key, Some(methods));
    }

    /// The method a `$this->name()` call inside the class reaches through a trait the class uses: the class declares
    /// no such method itself and exactly one of its traits, each declared once, does.
    pub fn trait_method(&self, class_fqn: &str, method_name: &str) -> Option<&Method> {
        let current = self.class(&normalize(class_fqn))?;
        if current.ambiguous || current.is_interface || !current.uses_traits {
            return None;
        }
        let method_key = method_name.to_lowercase();
        if current.methods.contains_key(&method_key) {
            return None;
        }
        let mut found = None;
        for trait_name in &current.traits {
            let methods = self.trait_methods.get(trait_name)?.as_ref()?;
            if let Some(declared) = methods.get(&method_key) {
                if found.is_some() {
                    return None;
                }
                found = Some(declared);
            }
        }
        found
    }

    /// The `@var` type of a non-static property declared without a native type, found as
    /// [`Collector::property_type`] finds it.
    pub fn property_doc_type(&self, class_fqn: &str, property_name: &str) -> Option<&str> {
        let mut seen = std::collections::HashSet::new();
        let mut name = normalize(class_fqn);
        while !name.is_empty() && seen.insert(name.clone()) {
            let current = self.class(&name)?;
            if current.ambiguous || current.is_interface {
                return None;
            }
            if current.properties.contains_key(property_name) {
                return current.property_doc_types.get(property_name).map(String::as_str);
            }
            if current.uses_traits {
                return None;
            }
            name = current.parent.clone();
        }
        None
    }

    /// The `@var` type of a property of a class or its parents, a static one named `::name`, generics kept, found as
    /// [`Collector::read_property_type`] finds the declared one; none for a trait property. The templates of a parent
    /// read as the `@extends` tag of the class gives them.
    pub fn read_property_var_type(&self, class_fqn: &str, property_name: &str) -> Option<Cow<'_, str>> {
        let mut seen = std::collections::HashSet::new();
        let mut name = normalize(class_fqn);
        // the type each template of the current class stands for, its bound unless a subclass gives one
        let mut arguments: Option<Vec<(String, Option<String>)>> = None;
        while !name.is_empty() && seen.insert(name.clone()) {
            let current = self.class(&name)?;
            if current.ambiguous || current.is_interface {
                return None;
            }
            if current.properties.contains_key(property_name) || current.hooked_properties.contains_key(property_name) {
                let is_inherited = seen.len() > 1;
                if is_inherited && current.private_properties.contains(property_name) {
                    return None;
                }
                if let (Some(arguments), Some(generic)) = (&arguments, current.property_var_generics.get(property_name))
                {
                    return bound_templates(generic, arguments).map(Cow::Owned);
                }
                return current
                    .property_var_types
                    .get(property_name)
                    .map(|known| Cow::Borrowed(known.as_str()));
            }
            let own = arguments.take().unwrap_or_else(|| {
                current
                    .templates
                    .iter()
                    .map(|(template, bound)| (format!("\\{template}"), bound.clone()))
                    .collect()
            });
            name = current.parent.clone();
            let Some(parent) = self.class(&name) else {
                continue;
            };
            if !parent.templates.is_empty() && current.extends_arguments.len() == parent.templates.len() {
                arguments = Some(
                    parent
                        .templates
                        .iter()
                        .zip(&current.extends_arguments)
                        .map(|((template, _), argument)| {
                            let argument = argument.as_deref().and_then(|argument| bound_templates(argument, &own));
                            (format!("\\{template}"), argument)
                        })
                        .collect(),
                );
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::Collector;
    use crate::testing::with_root;

    fn collect(source: &str) -> Collector {
        with_root(source, |_, root| {
            let mut collector = Collector::new();
            collector.collect(root);
            collector
        })
    }

    #[test]
    fn promoted_property_var_type() {
        let collector = collect(
            "<?php
namespace App;
use Vendor\\Pool;
final class Pools
{
    /**
     * @param Pool[] $pools
     * @param non-empty-array<string> $names
     * @param string[] $plain
     */
    public function __construct(private array $pools, private array $names, array $plain) {}
}",
        );
        assert_eq!(
            collector.read_property_var_type("App\\Pools", "pools").as_deref(),
            Some("array<\\Vendor\\Pool>")
        );
        assert_eq!(
            collector.read_property_var_type("App\\Pools", "names").as_deref(),
            None,
            "PHPStan reads no non-empty array"
        );
        assert_eq!(
            collector.read_property_var_type("App\\Pools", "plain").as_deref(),
            None,
            "not promoted"
        );
    }

    #[test]
    fn doc_return_type() {
        let collector = collect(
            "<?php
namespace App;
use Vendor\\Http\\Response;
class Client
{
    /**
     * @return Response|null the response
     */
    public function getResponse() {}

    /** @return-type Response */
    public function other() {}
}",
        );
        let method = collector.method("App\\Client", "getResponse").expect("getResponse");
        assert_eq!(method.doc_return_type, "Vendor\\Http\\Response|null");
        let other = collector.method("App\\Client", "other").expect("other");
        assert_eq!(other.doc_return_type, "", "no doc return type from a longer tag");
    }

    #[test]
    fn doc_return_array_items() {
        let cases = [
            ("array", "class-string[]", "string"),
            ("array", "list<string>", "string"),
            ("array", "array<string, Item|null>", "?\\Vendor\\Item"),
            ("array", "(int|string)[]", "int|string"),
            ("array", "list<array{name: string, tags: list<string>}>", "array"),
            ("array", "int|string[]", ""),
            ("array", "string[]|null", ""),
            ("array", "T[]", ""),
            ("array", "mixed[]", ""),
            ("array", "list<Type::*|string>", ""),
            ("iterable", "string[]", ""),
        ];
        for (native, documented, expected) in cases {
            let collector = collect(&format!(
                "<?php
namespace App;
use Vendor\\Item;
class Repository
{{
    /**
     * @template T
     * @return {documented}
     */
    public function all(): {native} {{}}
}}"
            ));
            let method = collector.method("App\\Repository", "all").expect("all");
            assert_eq!(method.doc_return_array_items, expected, "{documented}");
        }
    }

    #[test]
    fn doc_return_array_keys() {
        let cases = [
            ("array<string, int>", "string"),
            ("array<class-string, Item>", "string"),
            ("array<int<0, max>, string>", "int"),
            ("list<string>", "int"),
            ("array<int|string, string>", ""),
            ("array<string>", ""),
            ("string[]", ""),
            ("non-empty-array<string, int>", ""),
        ];
        for (documented, expected) in cases {
            let collector = collect(&format!(
                "<?php
namespace App;
use Vendor\\Item;
class Repository
{{
    /**
     * @return {documented}
     */
    public function all(): array {{}}
}}"
            ));
            let method = collector.method("App\\Repository", "all").expect("all");
            assert_eq!(method.doc_return_array_keys, expected, "{documented}");
        }
    }

    #[test]
    fn trait_method() {
        let collector = collect(
            "<?php
namespace App;
trait ViewTrait { protected function handleView() {} public function own() {} }
trait OtherTrait { protected function handleView() {} }
class Controller { use ViewTrait; public function own() {} }
class Twice { use ViewTrait, OtherTrait; }
class Plain {}",
        );
        assert!(collector.trait_method("App\\Controller", "HANDLEVIEW").is_some());
        assert!(collector.trait_method("App\\Controller", "own").is_none());
        assert!(collector.trait_method("App\\Twice", "handleView").is_none());
        assert!(collector.trait_method("App\\Plain", "handleView").is_none());
    }

    #[test]
    fn property_doc_type() {
        let collector = collect(
            "<?php
namespace App;
use Vendor\\Client;
class Base
{
    /** @var Client */
    protected $client;

    /** @var Client */
    protected ?Client $typed = null;
}
class Child extends Base {}",
        );
        assert_eq!(
            collector.property_doc_type("App\\Child", "client"),
            Some("Vendor\\Client")
        );
        assert_eq!(collector.property_doc_type("App\\Child", "typed"), None);
    }
}
