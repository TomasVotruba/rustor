//! Resolves a class name written in a docblock or a string, where the
//! namespace resolver never looks, against the file's namespace and `use`
//! imports, and judges whether such a class is known to exist.

use std::collections::{HashMap, HashSet};

use php_parser::ast::Node;
use php_parser::visitor::classresolver::Registry;

use super::nodeutil::text;
use crate::classsignature::Collector;

/// What the project-wide class hierarchy answers.
pub trait ClassHierarchy {
    /// Whether the name was declared exactly once.
    fn is_unique(&self, class_fqn: &str) -> bool;

    /// Whether the class surely is, extends or implements the ancestor.
    fn is_subtype_of(&self, class_fqn: &str, ancestor_fqn: &str) -> bool;

    /// The signatures of the project, when known.
    fn signatures(&self) -> Option<&Collector>;
}

/// PHP core classes and interfaces a property is typed with often enough to
/// matter, lowercased.
const BUILTIN_CLASSES: &[&str] = &[
    "datetime",
    "datetimeimmutable",
    "datetimeinterface",
    "datetimezone",
    "dateinterval",
    "dateperiod",
    "stdclass",
    "closure",
    "generator",
    "traversable",
    "iterator",
    "iteratoraggregate",
    "arrayiterator",
    "arrayobject",
    "arrayaccess",
    "countable",
    "jsonserializable",
    "stringable",
    "splobjectstorage",
    "splfileinfo",
    "throwable",
    "exception",
    "error",
];

/// A file's namespace and class `use` aliases.
#[derive(Debug, Default, Clone)]
pub struct Imports {
    namespace: String,
    /// Lowercased alias to fully qualified name.
    aliases: HashMap<String, String>,
    /// Lowercased fully qualified names imported with `use`.
    imported: HashSet<String>,
    ambiguous: bool,
    /// The aliases spelled with `as`, lowercased.
    explicit_aliases: HashSet<String>,
}

/// Reads the namespace and class imports of the file under root. A file
/// declaring more than one namespace is marked ambiguous.
pub fn collect(root: &Node<'_>) -> Imports {
    let mut imports = Imports::default();
    let Node::Root(root) = root else {
        imports.ambiguous = true;
        return imports;
    };

    let mut namespaces = 0;
    for stmt in root.stmts.as_deref().unwrap_or_default() {
        match stmt {
            Node::StmtNamespace(namespace) => {
                namespaces += 1;
                if let Some(name) = &namespace.name {
                    imports.namespace = join_parts(name_parts(Some(name)));
                }
                imports.scan(namespace.stmts.as_deref().unwrap_or_default());
            }
            Node::StmtUseList(_) | Node::StmtGroupUseList(_) => imports.scan(std::slice::from_ref(stmt)),
            _ => {}
        }
    }
    imports.ambiguous = namespaces > 1;
    imports
}

impl Imports {
    fn scan(&mut self, stmts: &[Node<'_>]) {
        for stmt in stmts {
            match stmt {
                Node::StmtUseList(list) if list.r#type.is_none() => {
                    self.add_uses(list.uses.as_deref().unwrap_or_default(), &[]);
                }
                Node::StmtGroupUseList(list) if list.r#type.is_none() => {
                    self.add_uses(
                        list.uses.as_deref().unwrap_or_default(),
                        name_parts(list.prefix.as_ref()),
                    );
                }
                _ => {}
            }
        }
    }

    fn add_uses<'a>(&mut self, uses: &[Node<'a>], prefix: &[Node<'a>]) {
        for entry in uses {
            let Node::StmtUse(entry) = entry else {
                continue;
            };
            if entry.r#type.is_some() {
                continue;
            }
            let parts = name_parts(entry.r#use.as_ref());
            let Some(last) = parts.last() else {
                continue;
            };
            let fully_qualified = join_parts(prefix.iter().chain(parts));
            let alias = match &entry.alias {
                Some(Node::Identifier(identifier)) => {
                    self.explicit_aliases.insert(text(identifier.value).to_lowercase());
                    text(identifier.value).to_string()
                }
                _ => join_parts([last]),
            };
            self.imported.insert(fully_qualified.to_lowercase());
            self.aliases.insert(alias.to_lowercase(), fully_qualified);
        }
    }

    /// The fully qualified name, without a leading separator, a class name
    /// spelled in a docblock refers to. None for anything but a plain class
    /// name, and for a file whose namespace is ambiguous.
    pub fn resolve(&self, name: &str) -> Option<String> {
        if self.ambiguous || !is_class_name(name) {
            return None;
        }
        if let Some(rest) = name.strip_prefix('\\') {
            return Some(rest.to_string());
        }

        let (first, rest) = match name.split_once('\\') {
            Some((first, rest)) => (first, Some(rest)),
            None => (name, None),
        };
        if let Some(fully_qualified) = self.aliases.get(&first.to_lowercase()) {
            return Some(match rest {
                Some(rest) => format!("{fully_qualified}\\{rest}"),
                None => fully_qualified.clone(),
            });
        }
        if self.namespace.is_empty() {
            return Some(name.to_string());
        }
        Some(format!("{}\\{name}", self.namespace))
    }

    /// Whether a docblock name starts with an alias the file spells with `as`.
    pub fn is_explicit_alias(&self, name: &str) -> bool {
        let first = name.split('\\').next().unwrap_or(name);
        !name.starts_with('\\') && self.explicit_aliases.contains(&first.to_lowercase())
    }

    /// Whether a fully qualified class name is known to exist: a PHP core
    /// class, a class declared once in the scanned files, or one the file
    /// imports with `use`.
    pub fn known(&self, fully_qualified: &str, class_registry: Option<&Registry<'_, '_>>) -> bool {
        let lowered = fully_qualified.to_lowercase();
        if BUILTIN_CLASSES.contains(&lowered.as_str()) || self.imported.contains(&lowered) {
            return true;
        }
        class_registry.is_some_and(|registry| registry.is_unique(fully_qualified))
    }
}

/// Whether the text is `\\?[A-Za-z_][A-Za-z0-9_]*(\\[A-Za-z_][A-Za-z0-9_]*)*`.
pub fn is_class_name(name: &str) -> bool {
    let name = name.strip_prefix('\\').unwrap_or(name);
    name.split('\\').all(|segment| {
        let mut characters = segment.chars();
        characters
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
            && characters.all(|character| character.is_ascii_alphanumeric() || character == '_')
    })
}

fn name_parts<'t, 'a>(name: Option<&'t Node<'a>>) -> &'t [Node<'a>] {
    match name {
        Some(Node::Name(name)) => name.parts.as_deref().unwrap_or_default(),
        Some(Node::NameRelative(name)) => name.parts.as_deref().unwrap_or_default(),
        Some(Node::NameFullyQualified(name)) => name.parts.as_deref().unwrap_or_default(),
        _ => &[],
    }
}

fn join_parts<'t, 'a: 't>(parts: impl IntoIterator<Item = &'t Node<'a>>) -> String {
    parts
        .into_iter()
        .filter_map(|part| match part {
            Node::NamePart(part) => Some(text(part.value)),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\\")
}

/// The type keywords a type declaration spells without a class, lowercased.
const NON_CLASS_TYPES: &[&str] = &[
    "int", "float", "string", "bool", "array", "object", "iterable", "callable", "void", "null", "false", "true",
    "mixed", "never", "self", "static", "parent",
];

impl Imports {
    /// Rewrites every class name in a type declaration text to its fully
    /// qualified `\Vendor\Name` form, the way Rector prints a type it adds.
    /// Keywords stay as they are; when a name cannot be resolved the text is
    /// returned unchanged.
    pub fn qualify_type(&self, type_text: &str) -> String {
        let mut qualified = String::new();
        let mut start = None;
        let flush = |qualified: &mut String, start: &mut Option<usize>, end: usize| -> bool {
            let Some(from) = start.take() else {
                return true;
            };
            let name = &type_text[from..end];
            if NON_CLASS_TYPES.contains(&name.to_lowercase().as_str()) {
                qualified.push_str(name);
                return true;
            }
            match self.resolve(name) {
                Some(fully_qualified) => {
                    qualified.push('\\');
                    qualified.push_str(&fully_qualified);
                    true
                }
                None => false,
            }
        };
        for (index, character) in type_text.char_indices() {
            if matches!(character, '?' | '|' | '&' | '(' | ')' | ' ') {
                if !flush(&mut qualified, &mut start, index) {
                    return type_text.to_string();
                }
                qualified.push(character);
            } else if start.is_none() {
                start = Some(index);
            }
        }
        if !flush(&mut qualified, &mut start, type_text.len()) {
            return type_text.to_string();
        }
        qualified
    }

    /// Rewrites every class name in a docblock type - a member, a generic
    /// argument - to its fully qualified `\\Vendor\\Name` form, the way Rector
    /// reprints a tag it changes. Keywords (`int`, `class-string`) stay. A type
    /// with a shape, a constant or a name that cannot be resolved is returned
    /// unchanged.
    pub fn qualify_doc_type(&self, type_text: &str) -> String {
        if type_text.contains(['{', ':', '$', '\'', '"']) {
            return type_text.to_string();
        }
        let bytes = type_text.as_bytes();
        let mut qualified = String::new();
        let mut index = 0;
        while index < bytes.len() {
            let Some(end) = doc_name_end(bytes, index) else {
                let next = index + type_text[index..].chars().next().map_or(1, char::len_utf8);
                qualified.push_str(&type_text[index..next]);
                index = next;
                continue;
            };
            let name = &type_text[index..end];
            let lowered = name.to_lowercase();
            if name.contains('-')
                || NON_CLASS_TYPES.contains(&lowered.as_str())
                || DOC_KEYWORDS.contains(&lowered.as_str())
            {
                qualified.push_str(name);
            } else {
                let Some(fully_qualified) = self.resolve(name) else {
                    return type_text.to_string();
                };
                qualified.push('\\');
                qualified.push_str(&fully_qualified);
            }
            index = end;
        }
        qualified
    }
}

impl Imports {
    /// Like [`Imports::known`], against the project-wide class hierarchy.
    pub fn known_in(&self, fully_qualified: &str, class_registry: Option<&impl ClassHierarchy>) -> bool {
        self.known(fully_qualified, None) || class_registry.is_some_and(|registry| registry.is_unique(fully_qualified))
    }

    /// Whether a docblock name starts with an alias the file imports.
    pub fn is_alias(&self, name: &str) -> bool {
        let first = name.split('\\').next().unwrap_or(name);
        !name.starts_with('\\') && self.aliases.contains_key(&first.to_lowercase())
    }

    /// The imports with alias standing for fully_qualified, unless the file
    /// already imports the alias.
    pub fn with_default_alias(mut self, alias: &str, fully_qualified: &str) -> Self {
        self.aliases
            .entry(alias.to_lowercase())
            .or_insert_with(|| fully_qualified.to_string());
        self
    }
}

/// The docblock-only type keywords, lowercased.
const DOC_KEYWORDS: &[&str] = &[
    "integer", "boolean", "double", "resource", "scalar", "numeric", "list", "number",
];

/// The end of `\\?[A-Za-z_][A-Za-z0-9_]*(\\[A-Za-z_][A-Za-z0-9_]*)*[A-Za-z0-9_-]*`
/// matched at start, none when nothing matches there.
fn doc_name_end(bytes: &[u8], start: usize) -> Option<usize> {
    let is_start = |byte: u8| byte.is_ascii_alphabetic() || byte == b'_';
    let is_word = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    let mut index = start;
    if bytes.get(index) == Some(&b'\\') {
        index += 1;
    }
    if !bytes.get(index).is_some_and(|byte| is_start(*byte)) {
        return None;
    }
    index += 1;
    loop {
        while bytes.get(index).is_some_and(|byte| is_word(*byte)) {
            index += 1;
        }
        if bytes.get(index) == Some(&b'\\') && bytes.get(index + 1).is_some_and(|byte| is_start(*byte)) {
            index += 2;
            continue;
        }
        break;
    }
    while bytes.get(index).is_some_and(|byte| is_word(*byte) || *byte == b'-') {
        index += 1;
    }
    Some(index)
}

#[cfg(test)]
mod tests {
    use super::*;
    use php_parser::ast::Arena;
    use php_parser::version::Version;
    use php_parser::{Config, parse};

    #[test]
    fn resolve_and_known() {
        let source = r"<?php
namespace App\Tests;

use App\Mailer;
use App\Entity as Model;
use Vendor\{Logger, Cache\Pool};

final class Local {}
";
        let arena = Arena::new();
        let config = Config {
            version: Some(Version::new(8, 1)),
        };
        let mut root = parse(&arena, source.as_bytes(), config)
            .expect("version")
            .root
            .expect("root");
        let imports = collect(&root);
        let mut class_registry = Registry::new();
        class_registry.collect(&arena, &mut root);

        let cases = [
            ("Mailer", r"App\Mailer", true),
            (r"Model\User", r"App\Entity\User", false),
            ("Pool", r"Vendor\Cache\Pool", true),
            ("Logger", r"Vendor\Logger", true),
            ("Local", r"App\Tests\Local", true),
            ("Missing", r"App\Tests\Missing", false),
            (r"\DateTimeInterface", "DateTimeInterface", true),
        ];
        for (name, resolved, known) in cases {
            let actual = imports.resolve(name);
            assert_eq!(actual.as_deref(), Some(resolved), "{name}");
            assert_eq!(imports.known(resolved, Some(&class_registry)), known, "{name}");
        }

        for name in ["Foo<int>", "?Foo", "Foo|null", "string[]"] {
            assert_eq!(imports.resolve(name), None, "{name}");
        }
    }
}
