//! Types an untyped property carrying a JMS Serializer `#[Type(...)]`
//! attribute as `?T = null`, T read from the attribute. The callers differ
//! only in how they map the attribute value to T. Requires PHP 8.0+.
//!
//! Beyond Rector it leaves alone a class using a trait, a non-private property
//! of a non-final class and a property an ancestor declares, or whose
//! ancestors are not all scanned.

use php_parser::ast::{Arena, ExprConstFetch, IntoNode, Name, Node, StmtPropertyList, Vec};
use php_parser::token::Token;
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;

use crate::classresolver::Registry;
use crate::rule::internal::docclass::{self, Imports};
use crate::rule::internal::methodreturn::file_registry;
use crate::rule::internal::nodeutil::{identifier_name, name_part};
use crate::rule::internal::nodewalk::inspect_mut;
use crate::rule::internal::phpstring;
use crate::rule::internal::propertyinit::has_modifier;
use crate::rule::internal::setupvartype::add_property_type;
use crate::rule::internal::tokens;

const JMS_TYPE_ATTRIBUTE: &str = "jms\\serializer\\annotation\\type";

/// Attributes mapping a property to a relation, so the JMS type describes the
/// collection's items rather than the property itself.
const COLLECTION_ATTRIBUTES: [&str; 8] = [
    "doctrine\\orm\\mapping\\onetomany",
    "doctrine\\orm\\mapping\\manytomany",
    "doctrine\\orm\\mapping\\manytoone",
    "doctrine\\orm\\mapping\\onetoone",
    "doctrine\\odm\\mongodb\\mapping\\annotations\\embedmany",
    "doctrine\\odm\\mongodb\\mapping\\annotations\\embedone",
    "doctrine\\odm\\mongodb\\mapping\\annotations\\referencemany",
    "doctrine\\odm\\mongodb\\mapping\\annotations\\referenceone",
];

/// One property the JMS type is about to be applied to.
pub struct Property<'p, 'a> {
    /// The attribute's type: a string literal's value, or the fully qualified
    /// class name of a `Foo::class` constant.
    pub type_value: String,
    pub arena: &'a Arena,
    /// The property list statement.
    pub statement: &'p mut Node<'a>,
    pub imports: &'p Imports,
    pub registry: &'p Registry,
}

/// Maps a property's JMS type to a native type, or none to leave it alone.
pub type Resolve<'r> = dyn for<'p, 'a> Fn(Property<'p, 'a>) -> Option<String> + 'r;

/// Types every eligible property under root whose JMS type resolve maps to a
/// native type, reporting whether it typed any.
pub fn apply<'a>(
    arena: &'a Arena,
    root: &mut Node<'a>,
    php_version: Option<Version>,
    class_registry: Option<&Registry>,
    resolve: &Resolve<'_>,
) -> bool {
    if php_version.is_some_and(|version| version.less(&Version::new(8, 0))) {
        return false;
    }
    let file_wide;
    let class_registry = match class_registry {
        Some(class_registry) => class_registry,
        None => {
            file_wide = file_registry(root);
            &file_wide
        }
    };
    let imports = docclass::collect(root);

    let mut changed = false;
    inspect_mut(root, &mut |node| {
        if let Node::StmtClass(class) = node {
            let statements = class.stmts.as_deref().unwrap_or_default();
            if statements
                .iter()
                .any(|statement| matches!(statement, Node::StmtTraitUse(_)))
            {
                return true;
            }
            let parent_fqn = match &class.extends {
                Some(extends) => match resolved_name(extends) {
                    Some(resolved) => resolved.trim_start_matches('\\').to_string(),
                    None => return true,
                },
                None => String::new(),
            };
            let is_final = has_modifier(class.modifiers.as_deref(), "final");

            for statement in class.stmts.iter_mut().flatten() {
                let Node::StmtPropertyList(list) = statement else {
                    continue;
                };
                let Some(name) = untyped_property(list) else {
                    continue;
                };
                if !is_final && !has_modifier(list.modifiers.as_deref(), "private") {
                    continue;
                }
                if !parent_fqn.is_empty() {
                    let (found, resolvable) = class_registry.inherits_visible_property(&parent_fqn, name);
                    if found || !resolvable {
                        continue;
                    }
                }
                let Some(type_value) = jms_type_value(list) else {
                    continue;
                };
                let Some(type_name) = resolve(Property {
                    type_value,
                    arena,
                    statement,
                    imports: &imports,
                    registry: class_registry,
                }) else {
                    continue;
                };
                if let Node::StmtPropertyList(list) = statement {
                    add_nullable_type(arena, list, &type_name);
                    changed = true;
                }
            }
        }
        true
    });
    changed
}

/// The first argument of the property's JMS Type attribute. A property also
/// mapped as a relation is skipped.
fn jms_type_value(list: &StmtPropertyList<'_>) -> Option<String> {
    let mut type_attribute = None;
    for group in list.attr_groups.iter().flatten() {
        let Node::AttributeGroup(group) = group else {
            continue;
        };
        for attribute in group.attrs.iter().flatten() {
            let Node::Attribute(attribute) = attribute else {
                continue;
            };
            let attribute_name = attribute
                .name
                .as_ref()
                .and_then(resolved_name)
                .unwrap_or_default()
                .trim_start_matches('\\')
                .to_lowercase();
            if COLLECTION_ATTRIBUTES.contains(&attribute_name.as_str()) {
                return None;
            }
            if attribute_name == JMS_TYPE_ATTRIBUTE && type_attribute.is_none() {
                type_attribute = Some(attribute);
            }
        }
    }
    let Some(Node::Argument(argument)) = type_attribute?.args.as_deref()?.first() else {
        return None;
    };

    let type_value = match argument.expr.as_ref()? {
        Node::ScalarString(value) => {
            let (decoded, _) = phpstring::decode(value.value.unwrap_or_default())?;
            String::from_utf8(decoded).ok()?
        }
        Node::ExprClassConstFetch(value) => {
            if !identifier_name(value.r#const.as_ref())?.eq_ignore_ascii_case("class") {
                return None;
            }
            let resolved = resolved_name(value.class.as_ref()?)?;
            if matches!(resolved.to_lowercase().as_str(), "self" | "static" | "parent") {
                return None;
            }
            resolved.trim_start_matches('\\').to_string()
        }
        _ => return None,
    };

    // a DateTime with a format is still a DateTime
    if is_formatted_date_time(&type_value) {
        return Some("DateTime".to_string());
    }
    Some(type_value)
}

/// Whether the text holds `DateTime<...>`.
fn is_formatted_date_time(type_value: &str) -> bool {
    type_value
        .find("DateTime<")
        .is_some_and(|start| type_value[start + "DateTime<".len()..].contains('>'))
}

/// The name, without `$`, of the single non-static, untyped property without a
/// default that a list declares.
fn untyped_property<'a>(list: &StmtPropertyList<'a>) -> Option<&'a str> {
    if list.r#type.is_some() || list.hooks.is_some() {
        return None;
    }
    if has_modifier(list.modifiers.as_deref(), "static") || has_modifier(list.modifiers.as_deref(), "readonly") {
        return None;
    }
    let [Node::StmtProperty(property)] = list.props.as_deref()? else {
        return None;
    };
    if property.expr.is_some() {
        return None;
    }
    let Some(Node::ExprVariable(variable)) = &property.var else {
        return None;
    };
    identifier_name(variable.name.as_ref())?.strip_prefix('$')
}

/// Declares `?type_name` on the property list and defaults it to null.
fn add_nullable_type<'a>(arena: &'a Arena, list: &mut StmtPropertyList<'a>, type_name: &str) {
    add_property_type(arena, list, &format!("?{type_name}"));
    if let Some(Node::StmtProperty(property)) = list.props.as_mut().and_then(|props| props.first_mut()) {
        let (equal, null) = null_default(arena);
        property.equal_tkn = Some(equal);
        property.expr = Some(null);
    }
}

/// The ` = null` default of a property: the `=` token and the constant.
pub fn null_default<'a>(arena: &'a Arena) -> (&'a Token<'a>, Node<'a>) {
    let space = || tokens::whitespace(arena, " ");
    let equal = tokens::with_trivia(arena, tokens::char_token(arena, b'='), space());
    let mut parts = Vec::new_in(arena);
    parts.push(name_part(arena, "null", space()));
    let null = ExprConstFetch {
        r#const: Some(
            Name {
                parts: Some(parts),
                ..Default::default()
            }
            .node(arena),
        ),
        ..Default::default()
    }
    .node(arena);
    (equal, null)
}

#[cfg(test)]
mod tests {
    use super::is_formatted_date_time;

    #[test]
    fn detects_a_formatted_date_time() {
        assert!(is_formatted_date_time("DateTime<'Y-m-d'>"));
        assert!(!is_formatted_date_time("DateTime"));
        assert!(!is_formatted_date_time("DateTime<"));
    }
}
