//! Records every enum declared across the project, by fully qualified name,
//! with the scalar type its case values share.

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};

use php_parser::ast::{Node, StmtEnum};
use php_parser::visitor::nsresolver::resolved_name;

use super::nodeutil::{identifier_name, text};
use super::nodewalk::inspect;

#[derive(Clone, Default)]
struct EnumDeclaration {
    name: String,
    scalar_type: String,
    cases: HashSet<String>,
    ambiguous: bool,
}

/// The enums of the scanned files, keyed by lowercased fully qualified name.
#[derive(Default)]
pub struct EnumCollector {
    enums: HashMap<String, EnumDeclaration>,
}

impl EnumCollector {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records the enums one file declares; names must be resolved.
    pub fn collect(&mut self, root: &Node<'_>) {
        inspect(root, &mut |node| {
            let Node::StmtEnum(declaration) = node else {
                return true;
            };
            let name = resolved_name(node).unwrap_or_default();
            let name = name.strip_prefix('\\').unwrap_or(name);
            if name.is_empty() {
                return false;
            }
            let declared = match self.enums.entry(name.to_lowercase()) {
                Entry::Occupied(mut declared) => {
                    declared.insert(EnumDeclaration {
                        ambiguous: true,
                        ..Default::default()
                    });
                    return false;
                }
                Entry::Vacant(slot) => slot,
            };
            declared.insert(EnumDeclaration {
                name: name.to_string(),
                scalar_type: enum_scalar_type(declaration),
                cases: enum_cases(declaration),
                ambiguous: false,
            });
            false
        });
    }

    /// Folds in a collector of other files, an enum both declare turning ambiguous.
    pub fn merge(&mut self, other: EnumCollector) {
        for (name, declared) in other.enums {
            match self.enums.entry(name) {
                Entry::Occupied(mut existing) => {
                    existing.insert(EnumDeclaration {
                        ambiguous: true,
                        ..Default::default()
                    });
                }
                Entry::Vacant(slot) => {
                    slot.insert(declared);
                }
            }
        }
    }

    /// The scalar type a known enum's cases share: "string", "int", or "" when
    /// it has no case or its cases differ or are not plain literals. None for a
    /// class that is no known enum.
    pub fn scalar_type(&self, class_name: &str) -> Option<&str> {
        let declared = self
            .enums
            .get(&class_name.strip_prefix('\\').unwrap_or(class_name).to_lowercase())?;
        (!declared.ambiguous).then_some(declared.scalar_type.as_str())
    }

    /// The name of a known enum, spelled as declared.
    pub fn declared_name(&self, class_name: &str) -> Option<&str> {
        let declared = self
            .enums
            .get(&class_name.strip_prefix('\\').unwrap_or(class_name).to_lowercase())?;
        (!declared.ambiguous).then_some(declared.name.as_str())
    }

    /// Whether the class is a known enum declaring the case.
    pub fn has_case(&self, class_name: &str, case_name: &str) -> bool {
        self.enums
            .get(&class_name.strip_prefix('\\').unwrap_or(class_name).to_lowercase())
            .is_some_and(|declared| !declared.ambiguous && declared.cases.contains(case_name))
    }
}

fn enum_cases(declaration: &StmtEnum<'_>) -> HashSet<String> {
    declaration
        .stmts
        .iter()
        .flatten()
        .filter_map(|statement| match statement {
            Node::StmtEnumCase(enum_case) => identifier_name(enum_case.name.as_ref()).map(str::to_string),
            _ => None,
        })
        .collect()
}

/// The scalar type an enum's cases share: its backing type, else the type of
/// every case value, a case without one counting as a string.
fn enum_scalar_type(declaration: &StmtEnum<'_>) -> String {
    if let Some(Node::Identifier(backing)) = declaration.r#type.as_ref() {
        return text(backing.value).to_lowercase();
    }
    let mut scalar_type = "";
    for statement in declaration.stmts.iter().flatten() {
        let Node::StmtEnumCase(enum_case) = statement else {
            continue;
        };
        let case_type = match enum_case.expr.as_ref() {
            None | Some(Node::ScalarString(_)) => "string",
            Some(Node::ScalarLnumber(_)) => "int",
            Some(Node::ScalarDnumber(_)) => "float",
            Some(_) => return String::new(),
        };
        if !scalar_type.is_empty() && scalar_type != case_type {
            return String::new();
        }
        scalar_type = case_type;
    }
    scalar_type.to_string()
}
