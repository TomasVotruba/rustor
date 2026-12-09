//! Renames configured class constant fetches, a port of Rector's
//! RenameClassConstFetchRector. A fetch is renamed only when its class is
//! proven the configured class or a subtype; RenameClassAndConstFetch moves it
//! to another class too. Declarations are left alone and constant names match
//! case-insensitively, as in Rector.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Arena, ExprClassConstFetch, Identifier, IntoNode, NameFullyQualified, NamePart, Node, Vec};
use php_parser::token::TokenId;
use serde_json::Value;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token, replace};
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::tokens::{self, Trivia};

const RENAME_CLASS_CONST_FETCH_CLASS: &str = "Rector\\Renaming\\ValueObject\\RenameClassConstFetch";
const RENAME_CLASS_AND_CONST_FETCH_CLASS: &str = "Rector\\Renaming\\ValueObject\\RenameClassAndConstFetch";

#[derive(Clone)]
struct ConstantRename {
    old_class: String,
    old_constant: String,
    /// Empty when the fetch keeps its class.
    new_class: String,
    new_constant: String,
}

/// Renames the configured class constant fetches.
#[derive(Default)]
pub struct RenameClassConstFetch {
    class_registry: Option<Arc<Registry>>,
    renames: std::vec::Vec<ConstantRename>,
}

impl RenameClassConstFetch {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        RenameClassConstFetch {
            class_registry: Some(class_registry),
            renames: std::vec::Vec::new(),
        }
    }

    /// Reads RenameClassConstFetch and RenameClassAndConstFetch objects.
    pub fn configure(&mut self, configuration: &str) -> Result<(), String> {
        let items: Option<std::vec::Vec<Value>> =
            serde_json::from_str(configuration.trim()).map_err(|error| error.to_string())?;
        let mut renames = std::vec::Vec::new();
        for item in items.unwrap_or_default() {
            let class = string_field(&item, "@class")?;
            let old_class = string_field(&item, "oldClass")?;
            let mut rename = ConstantRename {
                old_class: old_class.strip_prefix('\\').unwrap_or(old_class).to_string(),
                old_constant: string_field(&item, "oldConstant")?.to_string(),
                new_class: String::new(),
                new_constant: string_field(&item, "newConstant")?.to_string(),
            };
            match class {
                RENAME_CLASS_CONST_FETCH_CLASS => {}
                RENAME_CLASS_AND_CONST_FETCH_CLASS => {
                    let new_class = string_field(&item, "newClass")?;
                    rename.new_class = new_class.strip_prefix('\\').unwrap_or(new_class).to_string();
                    if rename.new_class.is_empty() {
                        return Err(format!("incomplete class constant rename {item}"));
                    }
                }
                _ => return Err(format!("unsupported configuration {class:?}")),
            }
            if rename.old_class.is_empty() || rename.old_constant.is_empty() || rename.new_constant.is_empty() {
                return Err(format!("incomplete class constant rename {item}"));
            }
            renames.push(rename);
        }
        self.renames = renames;
        Ok(())
    }
}

/// A string field of a JSON object, its key matched case-insensitively as Go's
/// decoder does; a missing field reads as empty.
fn string_field<'v>(item: &'v Value, name: &str) -> Result<&'v str, String> {
    let Some(object) = item.as_object() else {
        return Err("expected a list of class constant rename objects".to_string());
    };
    match object.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)) {
        None | Some((_, Value::Null)) => Ok(""),
        Some((_, Value::String(value))) => Ok(value),
        Some(_) => Err(format!("{name} is not a string")),
    }
}

fn address(fetch: &ExprClassConstFetch<'_>) -> usize {
    std::ptr::from_ref(fetch) as *const () as usize
}

impl Rule for RenameClassConstFetch {
    fn name(&self) -> &'static str {
        "rename-class-const-fetch"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self.renames.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut matched: HashMap<usize, &ConstantRename> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Node::ExprClassConstFetch(fetch) = node else {
                    return;
                };
                let Some(name) = identifier_name(fetch.r#const.as_ref()) else {
                    return;
                };
                let Some(types) = fetch
                    .class
                    .as_ref()
                    .and_then(|class| resolver.class_types(class, scope))
                else {
                    return;
                };
                // Rector matches the name case-insensitively
                if let Some(rename) = self.renames.iter().find(|rename| {
                    name.eq_ignore_ascii_case(&rename.old_constant) && resolver.all_subtypes(&types, &rename.old_class)
                }) {
                    matched.insert(address(fetch), rename);
                }
            });
        }
        if matched.is_empty() {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::ExprClassConstFetch(fetch) = node
                && let Some(rename) = matched.get(&address(fetch))
                && rename.new_class.is_empty()
                && let Some(Node::Identifier(identifier)) = fetch.r#const.as_mut()
            {
                if let Some(token) = identifier.identifier_tkn {
                    identifier.identifier_tkn = Some(tokens::with_value(arena, token, &rename.new_constant));
                }
                identifier.value = Some(arena.alloc_str(&rename.new_constant).as_bytes());
                changed = true;
            }
            true
        });
        replace(root, &mut |node| {
            let Node::ExprClassConstFetch(fetch) = node else {
                return None;
            };
            let rename = matched
                .get(&address(fetch))
                .filter(|rename| !rename.new_class.is_empty())?;
            let trivia = leading_token(node).and_then(|token| token.free_floating);
            changed = true;
            Some(class_and_const_fetch(arena, rename, trivia))
        });
        changed
    }
}

/// Builds `\NewClass::NEW_CONSTANT`, carrying over the trivia in front of the
/// replaced fetch.
fn class_and_const_fetch<'a>(arena: &'a Arena, rename: &ConstantRename, trivia: Trivia<'a>) -> Node<'a> {
    let mut parts = Vec::new_in(arena);
    for segment in rename.new_class.split('\\') {
        let token = tokens::token(arena, TokenId::T_STRING, segment);
        parts.push(
            NamePart {
                string_tkn: Some(token),
                value: token.value,
                ..Default::default()
            }
            .node(arena),
        );
    }
    let separator = tokens::token(arena, TokenId::T_NS_SEPARATOR, "\\");
    let constant = tokens::token(arena, TokenId::T_STRING, &rename.new_constant);
    ExprClassConstFetch {
        class: Some(
            NameFullyQualified {
                ns_separator_tkn: Some(tokens::with_trivia(arena, separator, trivia)),
                parts: Some(parts),
                ..Default::default()
            }
            .node(arena),
        ),
        double_colon_tkn: Some(tokens::token(arena, TokenId::T_PAAMAYIM_NEKUDOTAYIM, "::")),
        r#const: Some(
            Identifier {
                identifier_tkn: Some(constant),
                value: constant.value,
                ..Default::default()
            }
            .node(arena),
        ),
        ..Default::default()
    }
    .node(arena)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::RenameClassConstFetch;
    use rustor_base::classresolver::Registry;
    use rustor_base::testing::{assert_rule, with_root};

    /// Stands in for the Source directory of Rector's fixtures, declared in
    /// another file and known through the registry.
    const SOURCES: &str = "<?php
namespace Source;
class LocalFormEvents {}
final class DifferentClass { public const NEW_CONSTANT = ''; }
";

    const CONFIGURATION: &str = r#"[
	{"@class": "Rector\\Renaming\\ValueObject\\RenameClassConstFetch", "oldClass": "Source\\LocalFormEvents", "oldConstant": "PRE_BIND", "newConstant": "PRE_SUBMIT"},
	{"@class": "Rector\\Renaming\\ValueObject\\RenameClassConstFetch", "oldClass": "Source\\LocalFormEvents", "oldConstant": "BIND", "newConstant": "SUBMIT"},
	{"@class": "Rector\\Renaming\\ValueObject\\RenameClassConstFetch", "oldClass": "Source\\LocalFormEvents", "oldConstant": "POST_BIND", "newConstant": "POST_SUBMIT"},
	{"@class": "Rector\\Renaming\\ValueObject\\RenameClassAndConstFetch", "oldClass": "Source\\LocalFormEvents", "oldConstant": "OLD_CONSTANT", "newClass": "Source\\DifferentClass", "newConstant": "NEW_CONSTANT"}
]"#;

    fn rule(configuration: &str) -> RenameClassConstFetch {
        let mut registry = Registry::new();
        with_root(SOURCES, |_, root| registry.collect(root));
        let mut rule = RenameClassConstFetch::with_registry(Arc::new(registry));
        if !configuration.is_empty() {
            rule.configure(configuration).expect("configure");
        }
        rule
    }

    #[test]
    fn applies() {
        let cases = [
            // renames a constant and moves another to a different class
            (
                "<?php namespace Fixture; use Source\\LocalFormEvents; class SomeClass { public function subscribe() { return [\n    LocalFormEvents::PRE_BIND,\n    LocalFormEvents::OLD_CONSTANT,\n]; } }",
                "<?php namespace Fixture; use Source\\LocalFormEvents; class SomeClass { public function subscribe() { return [\n    LocalFormEvents::PRE_SUBMIT,\n    \\Source\\DifferentClass::NEW_CONSTANT,\n]; } }",
            ),
            // renames a fetch through self, static and a subclass
            (
                r"<?php namespace Fixture; use Source\LocalFormEvents; class ChildEvents extends LocalFormEvents { public function run() { return [self::BIND, static::BIND, parent::BIND, ChildEvents::POST_BIND]; } }",
                r"<?php namespace Fixture; use Source\LocalFormEvents; class ChildEvents extends LocalFormEvents { public function run() { return [self::SUBMIT, static::SUBMIT, parent::SUBMIT, ChildEvents::POST_SUBMIT]; } }",
            ),
            // renames a fetch on a typed object
            (
                r"<?php namespace Fixture; use Source\LocalFormEvents; function run(LocalFormEvents $events) { return $events::BIND; }",
                r"<?php namespace Fixture; use Source\LocalFormEvents; function run(LocalFormEvents $events) { return $events::SUBMIT; }",
            ),
            // renames a constant written in another case, as Rector does
            (
                r"<?php namespace Fixture; use Source\LocalFormEvents; return LocalFormEvents::PRE_Bind;",
                r"<?php namespace Fixture; use Source\LocalFormEvents; return LocalFormEvents::PRE_SUBMIT;",
            ),
            // skips another class
            (
                r"<?php namespace Fixture; return OtherEvents::PRE_BIND;",
                r"<?php namespace Fixture; return OtherEvents::PRE_BIND;",
            ),
            // skips a fetch on an unknown object
            (
                r"<?php namespace Fixture; function run($events) { return $events::BIND; }",
                r"<?php namespace Fixture; function run($events) { return $events::BIND; }",
            ),
            // leaves the constant declaration
            (
                r"<?php namespace Source; class LocalFormEvents { public const BIND = 'bind'; }",
                r"<?php namespace Source; class LocalFormEvents { public const BIND = 'bind'; }",
            ),
        ];
        for (source, expected) in cases {
            assert_rule(&rule(CONFIGURATION), source, expected);
        }
    }

    #[test]
    fn applies_without_configuration() {
        let source = r"<?php namespace Fixture; use Source\LocalFormEvents; return LocalFormEvents::PRE_BIND;";
        assert_rule(&rule(""), source, source);
    }

    #[test]
    fn configure_rejects_unknown_value_object() {
        let result = RenameClassConstFetch::new().configure(
            r#"[{"@class": "Rector\\Renaming\\ValueObject\\Unknown", "oldClass": "A", "oldConstant": "a", "newConstant": "b"}]"#,
        );
        assert!(result.is_err());
    }
}
