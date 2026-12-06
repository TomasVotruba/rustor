//! Resolves a class name written in a docblock or a string, where the
//! namespace resolver never looks, against the file's namespace and `use`
//! imports, and judges whether such a class is known to exist.

use std::collections::{HashMap, HashSet};

use php_parser::ast::Node;
use php_parser::visitor::classresolver::Registry;

use super::nodeutil::text;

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
                Some(Node::Identifier(identifier)) => text(identifier.value).to_string(),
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
fn is_class_name(name: &str) -> bool {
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

impl Imports {
    /// [`Imports::known`] against the project-wide class registry.
    pub fn known_in_project(
        &self,
        fully_qualified: &str,
        class_registry: Option<&crate::classresolver::Registry>,
    ) -> bool {
        let lowered = fully_qualified.to_lowercase();
        if BUILTIN_CLASSES.contains(&lowered.as_str()) || self.imported.contains(&lowered) {
            return true;
        }
        class_registry.is_some_and(|registry| registry.is_unique(fully_qualified))
    }

    /// Rewrites every class name in a type declaration text - a plain,
    /// nullable, union or intersection type - to its fully qualified
    /// `\Vendor\Name` form; keywords stay. When a name cannot be resolved the
    /// text is returned unchanged.
    pub fn qualify_type(&self, type_text: &str) -> String {
        let mut qualified = String::new();
        let mut start = None;
        let flush = |qualified: &mut String, start: &mut Option<usize>, end: usize| -> bool {
            let Some(name_start) = start.take() else {
                return true;
            };
            let name = &type_text[name_start..end];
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
}

/// Type keywords that name no class, lowercased.
const NON_CLASS_TYPES: [&str; 17] = [
    "int", "float", "string", "bool", "array", "object", "iterable", "callable", "void", "null", "false", "true",
    "mixed", "never", "self", "static", "parent",
];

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
