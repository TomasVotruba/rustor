//! Finds the properties of a class-like and reads what its methods write to them.

use std::collections::HashSet;

use php_parser::ast::{Arena, IntoNode, Node, StmtClass, StmtPropertyList};

use super::type_node::is_name;
use super::{ARRAY_COLLECTION_CLASS, COLLECTION_CLASS};
use crate::rule::internal::doctrine::doc_type::var_tag_type;
use crate::rule::internal::nodeutil::identifier_name;
use crate::rule::internal::nodewalk::{inspect, leading_token};
use crate::rule::internal::propertyinit::{this_property_name, variable_name};

/// A property statement or promoted parameter of a class-like.
pub struct DeclaredProperty<'t, 'a> {
    /// The property name without `$`.
    pub name: String,
    /// The property statement, none for a promoted parameter.
    pub list: Option<(&'t Node<'a>, &'t StmtPropertyList<'a>)>,
    pub r#type: Option<&'t Node<'a>>,
    /// The type its `@var` tag documents, empty when none.
    pub doc_type: String,
}

/// The property a class or trait declares under name, without its `$`, as a property statement or a promoted
/// constructor parameter.
pub fn find_property<'t, 'a>(class_like: Option<&'t Node<'a>>, name: &str) -> Option<DeclaredProperty<'t, 'a>> {
    let statements = match class_like? {
        Node::StmtClass(class) => class.stmts.as_deref(),
        Node::StmtTrait(declaration) => declaration.stmts.as_deref(),
        _ => return None,
    };
    for statement in statements.unwrap_or_default() {
        match statement {
            Node::StmtPropertyList(list) => {
                let declares = list.props.iter().flatten().any(|property| {
                    matches!(property, Node::StmtProperty(property) if variable_name(property.var.as_ref()) == Some(name))
                });
                if declares {
                    return Some(DeclaredProperty {
                        name: name.to_string(),
                        list: Some((statement, list)),
                        r#type: list.r#type.as_ref(),
                        doc_type: var_tag_type(leading_token(statement)),
                    });
                }
            }
            Node::StmtClassMethod(method) => {
                if !identifier_name(method.name.as_ref())
                    .is_some_and(|method| method.eq_ignore_ascii_case("__construct"))
                {
                    continue;
                }
                for parameter in method.params.iter().flatten() {
                    if let Node::Parameter(parameter) = parameter
                        && parameter
                            .modifiers
                            .as_ref()
                            .is_some_and(|modifiers| !modifiers.is_empty())
                        && variable_name(parameter.var.as_ref()) == Some(name)
                    {
                        return Some(DeclaredProperty {
                            name: name.to_string(),
                            list: None,
                            r#type: parameter.r#type.as_ref(),
                            doc_type: String::new(),
                        });
                    }
                }
            }
            _ => {}
        }
    }
    None
}

/// Whether every write of the property in the class stores a new ArrayCollection or a parameter typed Collection
/// or ArrayCollection.
pub fn writes_only_collections(class: &StmtClass<'_>, name: &str) -> bool {
    let mut safe = true;
    for statement in class.stmts.iter().flatten() {
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        let mut collection_parameters = HashSet::new();
        for parameter in method.params.iter().flatten() {
            if let Node::Parameter(parameter) = parameter
                && parameter.default_value.is_none()
                && (is_name(parameter.r#type.as_ref(), COLLECTION_CLASS)
                    || is_name(parameter.r#type.as_ref(), ARRAY_COLLECTION_CLASS))
            {
                collection_parameters.insert(variable_name(parameter.var.as_ref()).unwrap_or_default());
            }
        }
        let Some(body) = method.stmt.as_ref() else {
            continue;
        };
        inspect(body, &mut |node| {
            match node {
                Node::ExprAssign(assign) => {
                    if this_property_name(assign.var.as_ref()) == Some(name)
                        && !assign.expr.as_ref().is_some_and(is_new_collection)
                        && !variable_name(assign.expr.as_ref())
                            .is_some_and(|variable| collection_parameters.contains(variable))
                    {
                        safe = false;
                    }
                }
                Node::ExprAssignReference(_) | Node::ExprAssignCoalesce(_) => {
                    inspect(node, &mut |inner| {
                        if this_property_name(Some(inner)) == Some(name) {
                            safe = false;
                        }
                        safe
                    });
                }
                _ => {}
            }
            safe
        });
    }
    safe
}

/// Whether a native Collection type fits the one property a list declares: it
/// is private, so only its class writes it, and the class never writes it an
/// array or null.
pub fn can_type_as_collection(class: &php_parser::ast::StmtClass<'_>, list: &StmtPropertyList<'_>) -> bool {
    use crate::rule::internal::funccall::is_constant;
    use crate::rule::internal::nodewalk::inspect;
    use crate::rule::internal::propertyinit::{has_modifier, this_property_name};

    let [Node::StmtProperty(property)] = list.props.as_deref().unwrap_or_default() else {
        return false;
    };
    let modifiers = list.modifiers.as_deref();
    if !has_modifier(modifiers, "private") || has_modifier(modifiers, "static") {
        return false;
    }
    let property_name = variable_name(property.var.as_ref());
    let is_own = |expr: Option<&Node<'_>>| property_name.is_some() && this_property_name(expr) == property_name;
    let mut safe = true;
    for statement in class.stmts.iter().flatten() {
        inspect(statement, &mut |node| {
            match node {
                Node::ExprAssign(assign) => {
                    let array_or_null = match &assign.expr {
                        Some(Node::ExprArray(_)) => true,
                        Some(expr) => is_constant(expr, "null"),
                        None => false,
                    };
                    if is_own(assign.var.as_ref()) && array_or_null {
                        safe = false;
                    }
                }
                Node::ExprArrayDimFetch(fetch) if is_own(fetch.var.as_ref()) && fetch.dim.is_none() => safe = false,
                Node::ExprAssignReference(assign) if is_own(assign.var.as_ref()) => safe = false,
                _ => {}
            }
            safe
        });
    }
    safe
}

/// Drops the default value of the one property a list declares.
pub fn remove_default(list: &mut StmtPropertyList<'_>) {
    if let Some(Node::StmtProperty(property)) = list.props.as_deref_mut().and_then(<[_]>::first_mut) {
        property.equal_tkn = None;
        property.expr = None;
    }
}

/// Types the property list as `\Doctrine\Common\Collections\Collection`, taking
/// over the spacing of the type it replaces.
pub fn set_collection_type<'a>(arena: &'a php_parser::ast::Arena, list: &mut StmtPropertyList<'a>) {
    use crate::rule::internal::nodeutil::fully_qualified_name;
    use crate::rule::internal::nodewalk::set_leading_trivia;
    use crate::rule::internal::tokens;

    if let Some(old_type) = &list.r#type {
        let trivia = leading_token(old_type).and_then(|token| token.free_floating);
        list.r#type = Some(fully_qualified_name(arena, super::COLLECTION_CLASS, trivia));
        return;
    }
    let Some(property) = list.props.as_deref_mut().and_then(<[_]>::first_mut) else {
        return;
    };
    let trivia = leading_token(property).and_then(|token| token.free_floating);
    set_leading_trivia(arena, property, tokens::whitespace(arena, " "));
    list.r#type = Some(fully_qualified_name(arena, super::COLLECTION_CLASS, trivia));
}

fn is_new_collection(expr: &Node<'_>) -> bool {
    matches!(expr, Node::ExprNew(new) if is_name(new.class.as_ref(), ARRAY_COLLECTION_CLASS))
}

/// One untyped property a mapping rule may add a native type to.
pub struct TypeableProperty<'t, 'a> {
    /// The property list statement.
    pub list_node: &'t Node<'a>,
    pub property: &'t php_parser::ast::StmtProperty<'a>,
}

impl TypeableProperty<'_, '_> {
    /// Whether the property defaults to null.
    pub fn has_null_default(&self) -> bool {
        self.property
            .expr
            .as_ref()
            .is_some_and(|expr| crate::rule::internal::funccall::is_constant(expr, "null"))
    }
}

/// The class's properties a native type can be added to without breaking the hierarchy: a lone untyped,
/// non-static property, private or in a concrete class nothing extends, that no ancestor or used trait declares
/// as well.
pub fn typeable_properties<'t, 'a>(
    class: &'t StmtClass<'a>,
    registry: &crate::classresolver::Registry,
) -> std::vec::Vec<TypeableProperty<'t, 'a>> {
    use crate::rule::internal::propertyinit::has_modifier;
    let class_name = php_parser::visitor::nsresolver::attributes_resolved_name(&class.attributes);
    let mut parent_name = String::new();
    if let Some(extends) = class.extends.as_ref() {
        let Some(resolved) = php_parser::visitor::nsresolver::resolved_name(extends) else {
            return std::vec::Vec::new();
        };
        parent_name = resolved.strip_prefix('\\').unwrap_or(resolved).to_string();
    }
    if let Some(class_name) = class_name
        && (registry.uses_unresolved_trait(class_name)
            || (!parent_name.is_empty() && registry.uses_unresolved_trait(&parent_name)))
    {
        return std::vec::Vec::new();
    }
    let unextended = crate::rule::internal::propertyinit::is_unextended_concrete(class, Some(registry));
    let mut properties = std::vec::Vec::new();
    for statement in class.stmts.iter().flatten() {
        let Node::StmtPropertyList(list) = statement else {
            continue;
        };
        let Some([Node::StmtProperty(property)]) = list.props.as_deref() else {
            continue;
        };
        if list.r#type.is_some() || list.hooks.is_some() {
            continue;
        }
        let modifiers = list.modifiers.as_deref();
        if has_modifier(modifiers, "static")
            || has_modifier(modifiers, "readonly")
            || (!unextended && !has_modifier(modifiers, "private"))
        {
            continue;
        }
        let Some(name) = variable_name(property.var.as_ref()).filter(|name| !name.is_empty()) else {
            continue;
        };
        if class_name.is_some_and(|class_name| registry.trait_declares_property(class_name, name)) {
            continue;
        }
        if !parent_name.is_empty() {
            let (found, resolvable) = registry.inherits_visible_property(&parent_name, name);
            if found || !resolvable || registry.trait_declares_property(&parent_name, name) {
                continue;
            }
        }
        properties.push(TypeableProperty {
            list_node: statement,
            property,
        });
    }
    properties
}

/// Declares type_text on the one property a list declares, moving the variable's leading space ahead of the new
/// type, and defaults a property without a default to null when null_default is set.
pub fn add_property_type<'a>(arena: &'a Arena, list: &mut StmtPropertyList<'a>, type_text: &str, null_default: bool) {
    let Some(Node::StmtProperty(property)) = list.props.as_mut().and_then(|props| props.first_mut()) else {
        return;
    };
    let Some(Node::ExprVariable(variable)) = property.var.as_mut() else {
        return;
    };
    let Some(Node::Identifier(identifier)) = variable.name.as_mut() else {
        return;
    };
    let Some(identifier_token) = identifier.identifier_tkn else {
        return;
    };
    let type_token = crate::rule::internal::tokens::with_trivia(
        arena,
        crate::rule::internal::tokens::token(arena, php_parser::token::TokenId::T_STRING, type_text),
        identifier_token.free_floating,
    );
    identifier.identifier_tkn = Some(crate::rule::internal::tokens::with_trivia(
        arena,
        identifier_token,
        crate::rule::internal::tokens::whitespace(arena, " "),
    ));
    list.r#type = Some(
        php_parser::ast::Identifier {
            identifier_tkn: Some(type_token),
            value: type_token.value,
            ..Default::default()
        }
        .node(arena),
    );
    if !null_default || property.expr.is_some() {
        return;
    }
    let Some(mut null) = crate::rule::internal::snippet::parse_expression(arena, "null") else {
        return;
    };
    crate::rule::internal::nodewalk::set_leading_trivia(
        arena,
        &mut null,
        crate::rule::internal::tokens::whitespace(arena, " "),
    );
    property.equal_tkn = Some(crate::rule::internal::tokens::with_trivia(
        arena,
        crate::rule::internal::tokens::char_token(arena, b'='),
        crate::rule::internal::tokens::whitespace(arena, " "),
    ));
    property.expr = Some(null);
}
