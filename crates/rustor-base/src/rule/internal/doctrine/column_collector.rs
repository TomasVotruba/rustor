//! Records the Column type each mapped class property declares, project-wide.

use std::collections::HashMap;

use php_parser::ast::Node;
use php_parser::visitor::nsresolver::resolved_name;

use super::mapping::{COLUMN_CLASS, annotation_value, attribute, column_type, decoded, doc_annotation, named_argument};
use super::type_node::is_identifier_type;
use crate::rule::internal::docclass::{self, Imports};
use crate::rule::internal::nodeutil::identifier_name;
use crate::rule::internal::nodewalk::inspect;
use crate::rule::internal::propertyinit::variable_name;

/// Marks a recorded column type given as a class constant, `prefix +
/// Class::NAME`, resolved once every class is collected.
const CONSTANT_TYPE_PREFIX: &str = "::";

/// Records project-wide the Column type each class property maps, so a
/// to-many `indexBy` field can be typed from its target class.
#[derive(Default)]
pub struct ColumnCollector {
    /// Lowercased class to property to type.
    columns: HashMap<String, HashMap<String, String>>,
    /// Lowercased class to constant to string value.
    constants: HashMap<String, HashMap<String, String>>,
    /// Lowercased class to declaration count.
    seen: HashMap<String, usize>,
}

impl ColumnCollector {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records the mapped columns of every named class declared under root,
    /// names resolved.
    pub fn collect(&mut self, root: &Node<'_>) {
        // an `@ORM\Column` read without importing the alias still names Doctrine's
        let imports = docclass::collect(root).with_default_alias("ORM", "Doctrine\\ORM\\Mapping");
        inspect(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            let Some(name) = resolved_name(node) else {
                return true;
            };
            let key = name.strip_prefix('\\').unwrap_or(name).to_lowercase();
            *self.seen.entry(key.clone()).or_default() += 1;
            let mut columns = HashMap::new();
            let mut constants = HashMap::new();
            for statement in class.stmts.iter().flatten() {
                match statement {
                    Node::StmtClassConstList(list) => collect_string_constants(list.consts.as_deref(), &mut constants),
                    Node::StmtPropertyList(list) => {
                        let Some(column_type) = column_type(statement, &imports)
                            .or_else(|| constant_column_type(list.attr_groups.as_deref()))
                            .or_else(|| native_string_column_type(statement, &imports))
                        else {
                            continue;
                        };
                        for property in list.props.iter().flatten() {
                            if let Node::StmtProperty(property) = property
                                && let Some(name) = variable_name(property.var.as_ref())
                            {
                                columns.insert(name.to_string(), column_type.clone());
                            }
                        }
                    }
                    _ => {}
                }
            }
            self.columns.insert(key.clone(), columns);
            self.constants.insert(key, constants);
            true
        });
    }

    /// Folds in a collector of files that come after the ones collected here.
    pub fn merge(&mut self, other: ColumnCollector) {
        self.columns.extend(other.columns);
        self.constants.extend(other.constants);
        for (key, count) in other.seen {
            *self.seen.entry(key).or_default() += count;
        }
    }

    /// The Column type a class declared once maps the property to.
    pub fn column_type(&self, class_name: &str, property: &str) -> Option<String> {
        let key = class_name.strip_prefix('\\').unwrap_or(class_name).to_lowercase();
        if self.seen.get(&key) != Some(&1) {
            return None;
        }
        let column_type = self.columns.get(&key)?.get(property)?;
        let Some(reference) = column_type.strip_prefix(CONSTANT_TYPE_PREFIX) else {
            return Some(column_type.clone());
        };
        let (class_name, constant_name) = reference.split_once("::").unwrap_or((reference, ""));
        let class_key = class_name.to_lowercase();
        if self.seen.get(&class_key) != Some(&1) {
            return None;
        }
        self.constants.get(&class_key)?.get(constant_name).cloned()
    }
}

/// The `type: Class::NAME` of a `#[Column]` attribute, to resolve once the
/// class is collected.
fn constant_column_type(attr_groups: Option<&[Node<'_>]>) -> Option<String> {
    let argument = named_argument(attribute(attr_groups, &[COLUMN_CLASS]), "type")?;
    let Some(Node::ExprClassConstFetch(fetch)) = argument.expr.as_ref() else {
        return None;
    };
    let class_name = fetch.class.as_ref().and_then(resolved_name)?;
    let constant_name = identifier_name(fetch.r#const.as_ref())?;
    let class_name = class_name.strip_prefix('\\').unwrap_or(class_name);
    Some(format!("{CONSTANT_TYPE_PREFIX}{class_name}::{constant_name}"))
}

/// The `string` type Doctrine infers for a Column that names no type on a
/// native `string` property.
fn native_string_column_type(list_node: &Node<'_>, imports: &Imports) -> Option<String> {
    let Node::StmtPropertyList(list) = list_node else {
        return None;
    };
    let column_attribute = attribute(list.attr_groups.as_deref(), &[COLUMN_CLASS]);
    let annotation = doc_annotation(list_node, imports, &[COLUMN_CLASS]);
    if column_attribute.is_none() && annotation.is_none() {
        return None;
    }
    if named_argument(column_attribute, "type").is_some()
        || annotation.is_some_and(|annotation| annotation_value(&annotation, "type").is_some())
    {
        return None;
    }
    list.r#type
        .as_ref()
        .is_some_and(|type_node| is_identifier_type(type_node, "string"))
        .then(|| "string".to_string())
}

/// Records the class constants holding a string literal.
fn collect_string_constants(constant_nodes: Option<&[Node<'_>]>, constants: &mut HashMap<String, String>) {
    for constant in constant_nodes.unwrap_or_default() {
        let Node::StmtConstant(constant) = constant else {
            continue;
        };
        let Some(Node::ScalarString(literal)) = constant.expr.as_ref() else {
            continue;
        };
        let Some(name) = identifier_name(constant.name.as_ref()) else {
            continue;
        };
        if let Some(value) = decoded(literal.value) {
            constants.insert(name.to_string(), value);
        }
    }
}
