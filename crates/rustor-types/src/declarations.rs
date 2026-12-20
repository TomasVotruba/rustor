//! The class-likes one file declares, and whether one is a subtype of another.

use std::collections::{HashMap, HashSet};

use php_parser::ast::Node;
use php_parser::visitor::nsresolver::resolved_name;

use crate::docclass::ClassHierarchy;
use crate::nodewalk::inspect;
use crate::scope::{class_like_name, normalize};

/// PHP's own classes, lowercased, with the classes and interfaces they directly
/// extend or implement.
fn builtin_supertypes(name: &str) -> &'static [&'static str] {
    match name {
        "reflectionfunctionabstract" => &["reflector"],
        "reflectionfunction" | "reflectionmethod" => &["reflectionfunctionabstract"],
        "reflectionclass" => &["reflector"],
        "reflectionobject" | "reflectionenum" => &["reflectionclass"],
        "reflectionclassconstant" => &["reflector"],
        "reflectionenumunitcase" => &["reflectionclassconstant"],
        "reflectionenumbackedcase" => &["reflectionenumunitcase"],
        "reflectionproperty" | "reflectionparameter" => &["reflector"],
        "reflector" => &["stringable"],
        _ => &[],
    }
}

/// What the current file says about one class-like.
struct Declaration {
    supertypes: Vec<String>,
    traits: Vec<String>,
}

/// The class-likes of one file, by lowercased name.
#[derive(Default)]
pub struct Declarations(HashMap<String, Declaration>);

impl Declarations {
    pub fn of(root: &Node<'_>) -> Self {
        let mut declarations = HashMap::new();
        inspect(root, &mut |node| {
            let (supertypes, statements): (Vec<&Node<'_>>, _) = match node {
                Node::StmtClass(class) => (
                    class.extends.iter().chain(class.implements.iter().flatten()).collect(),
                    &class.stmts,
                ),
                Node::StmtInterface(interface) => (interface.extends.iter().flatten().collect(), &None),
                Node::StmtEnum(declaration) => (declaration.implements.iter().flatten().collect(), &declaration.stmts),
                Node::StmtTrait(declaration) => (Vec::new(), &declaration.stmts),
                _ => return true,
            };
            let traits = statements
                .iter()
                .flatten()
                .filter_map(|statement| match statement {
                    Node::StmtTraitUse(trait_use) => Some(names(trait_use.traits.iter().flatten())),
                    _ => None,
                })
                .flatten()
                .collect();
            declarations.insert(
                class_like_name(node).to_lowercase(),
                Declaration {
                    supertypes: names(supertypes.into_iter()),
                    traits,
                },
            );
            true
        });
        Declarations(declarations)
    }

    /// Whether name is target, extends or implements it, or uses it as a trait, as far as the file and the project
    /// prove. False means "not proven".
    pub fn is_subtype(&self, name: &str, target: &str, hierarchy: Option<&dyn ClassHierarchy>) -> bool {
        self.is_subtype_seen(name, normalize(target), hierarchy, &mut HashSet::new())
    }

    fn is_subtype_seen(
        &self,
        name: &str,
        target: &str,
        hierarchy: Option<&dyn ClassHierarchy>,
        seen: &mut HashSet<String>,
    ) -> bool {
        if name.eq_ignore_ascii_case(target) {
            return true;
        }
        let key = name.to_lowercase();
        if !seen.insert(key.clone()) {
            return false;
        }
        if let Some(found) = self.0.get(&key) {
            if found
                .traits
                .iter()
                .any(|trait_name| trait_name.eq_ignore_ascii_case(target))
            {
                return true;
            }
            if found
                .supertypes
                .iter()
                .any(|supertype| self.is_subtype_seen(supertype, target, hierarchy, seen))
            {
                return true;
            }
        }
        if builtin_supertypes(normalize(&key))
            .iter()
            .any(|supertype| self.is_subtype_seen(supertype, target, hierarchy, seen))
        {
            return true;
        }
        hierarchy.is_some_and(|hierarchy| hierarchy.is_subtype_of(name, target))
    }
}

fn names<'t, 'a: 't>(nodes: impl Iterator<Item = &'t Node<'a>>) -> Vec<String> {
    nodes
        .filter_map(resolved_name)
        .map(|name| normalize(name).to_string())
        .collect()
}
