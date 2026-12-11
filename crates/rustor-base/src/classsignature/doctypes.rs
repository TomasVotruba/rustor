//! Docblock types of methods and properties, and the methods of traits.

use std::collections::HashMap;

use php_parser::ast::{Node, StmtClassMethod, StmtFunction, StmtPropertyList, StmtTrait};
use php_parser::token::{Token, TokenId};

use super::{Collector, Method, method, normalize};
use crate::rule::internal::docclass::Imports;
use crate::rule::internal::nodeutil::{identifier_name, text};

/// Lowercased docblock type keywords, kept as they are.
const DOC_KEYWORDS: &[&str] = &[
    "null", "mixed", "array", "iterable", "callable", "object", "bool", "boolean", "int", "integer", "float", "double",
    "string", "void", "false", "true", "self", "static", "never", "resource",
];

/// Records the `@return` type of a method's docblock, and the item class of a `@return Item[]`.
pub(super) fn record_doc_return(method: &mut Method, node: &StmtClassMethod<'_>, imports: &Imports) {
    let carrier = first_carrier(node.attr_groups.as_deref(), node.modifiers.as_deref()).or(node.function_tkn);
    let Some(type_text) = tag_type_text(last_doc_comment(carrier), "@return") else {
        return;
    };
    method.doc_return_type = resolve_doc_type(type_text, imports).unwrap_or_default();
    method.doc_return_item_type = item_doc_type(type_text, imports).unwrap_or_default();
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

/// Records the `@var` type of each property of the list declared without a native type.
pub(super) fn record_property_doc_types(
    doc_types: &mut HashMap<String, String>,
    list: &StmtPropertyList<'_>,
    imports: &Imports,
) {
    if list.hooks.is_some() || list.r#type.is_some() {
        return;
    }
    let is_static = list
        .modifiers
        .iter()
        .flatten()
        .any(|modifier| identifier_name(Some(modifier)).is_some_and(|name| name.eq_ignore_ascii_case("static")));
    let prefix = if is_static { "::" } else { "" };
    let carrier = first_carrier(list.attr_groups.as_deref(), list.modifiers.as_deref());
    let doc_type = tag_doc_type(last_doc_comment(carrier), "@var", imports);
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

/// The methods a trait declares, and the traits it uses, None when a use adapts their methods.
type TraitDeclaration<'c> = (&'c HashMap<String, Method>, Option<&'c [String]>);

impl Collector {
    /// Records the methods a trait declares.
    pub(super) fn record_trait_methods(&mut self, trait_key: String, node: &StmtTrait<'_>, imports: &Imports) {
        if let Some(existing) = self.trait_methods.get_mut(&trait_key) {
            *existing = None;
            return;
        }
        let mut methods = HashMap::new();
        let mut uses = Some(Vec::new());
        for statement in node.stmts.iter().flatten() {
            if let Node::StmtClassMethod(member) = statement
                && let Some(mut declared) = method(member)
            {
                record_doc_return(&mut declared, member, imports);
                methods.insert(declared.name.to_lowercase(), declared);
            }
            if let Node::StmtTraitUse(trait_use) = statement {
                if trait_use.adaptations.as_ref().is_some_and(|list| !list.is_empty()) {
                    uses = None;
                } else if let Some(uses) = uses.as_mut() {
                    uses.extend(super::resolved_list(trait_use.traits.as_deref()));
                }
            }
        }
        self.trait_uses.insert(trait_key.clone(), uses);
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

    /// The methods a trait declares and the traits it uses, collected or else autoloaded; the uses are None when one
    /// adapts their methods. None for a trait unknown or declared twice.
    fn trait_declaration(&self, key: &str) -> Option<TraitDeclaration<'_>> {
        if let Some(methods) = self.trait_methods.get(key) {
            let uses = self.trait_uses.get(key).and_then(|uses| uses.as_deref());
            return Some((methods.as_ref()?, uses));
        }
        let (methods, uses) = self.vendor.as_ref()?.trait_declaration(key)?;
        Some((methods, uses.as_deref()))
    }

    /// The method the trait brings in: its own, else the one exactly one of the traits it uses brings in. Err when
    /// a trait on the way is unknown, declared twice or adapts the methods it uses.
    fn trait_brings(&self, key: &str, method_key: &str, depth: usize) -> Result<Option<&Method>, ()> {
        if depth > 8 {
            return Err(());
        }
        let (methods, uses) = self.trait_declaration(key).ok_or(())?;
        if let Some(declared) = methods.get(method_key) {
            return Ok(Some(declared));
        }
        self.traits_bring(uses.ok_or(())?, method_key, depth + 1)
    }

    fn traits_bring(&self, traits: &[String], method_key: &str, depth: usize) -> Result<Option<&Method>, ()> {
        let mut found = None;
        for trait_name in traits {
            if let Some(declared) = self.trait_brings(trait_name, method_key, depth)? {
                // two traits bringing the method in conflict, PHP needs an adaptation to pick one
                if found.is_some() {
                    return Err(());
                }
                found = Some(declared);
            }
        }
        Ok(found)
    }

    /// The method a call on an instance of the class reaches, as [`Collector::declared_method`] finds it, also
    /// through the traits the class and its parents use: a class's own method comes first, then the one its traits
    /// bring in, then its parent's. The flag tells whether the class itself or its own traits declare it. None
    /// when a class or trait on the way is unknown or declared twice, or a trait use adapts methods.
    pub fn method_through_traits(&self, class_fqn: &str, method_name: &str) -> Option<(&Method, bool)> {
        let method_key = method_name.to_lowercase();
        let mut seen = std::collections::HashSet::new();
        let mut name = normalize(class_fqn);
        let mut own = true;
        while !name.is_empty() {
            if !seen.insert(name.clone()) {
                return None;
            }
            let current = self.class(&name)?;
            if current.ambiguous {
                return None;
            }
            if let Some(declared) = current.methods.get(&method_key) {
                return Some((declared, own));
            }
            if current.is_interface {
                return None;
            }
            if current.uses_traits {
                if current.trait_adaptations {
                    return None;
                }
                if let Some(declared) = self.traits_bring(&current.traits, &method_key, 0).ok()? {
                    return Some((declared, own));
                }
            }
            name.clone_from(&current.parent);
            own = false;
        }
        None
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
