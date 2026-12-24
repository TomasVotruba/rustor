//! Visits the methods of class-likes, matches class names written in docblocks and types parameters.

use php_parser::ast::{Arena, Node, StmtClassMethod};

use super::COLLECTION_CLASS;
use crate::rule::internal::docclass::Imports;
use crate::rule::internal::nodeutil::fully_qualified_name;
use crate::rule::internal::nodewalk::{inspect, inspect_mut, leading_token, set_leading_trivia};
use crate::rule::internal::tokens;

/// Calls visit for every method of every class-like under root, with the class-like declaring it.
pub fn each_method<'t, 'a>(root: &'t Node<'a>, visit: &mut dyn FnMut(&'t Node<'a>, &'t StmtClassMethod<'a>)) {
    inspect(root, &mut |node| {
        let statements = match node {
            Node::StmtClass(typed) => typed.stmts.as_deref(),
            Node::StmtInterface(typed) => typed.stmts.as_deref(),
            Node::StmtTrait(typed) => typed.stmts.as_deref(),
            Node::StmtEnum(typed) => typed.stmts.as_deref(),
            _ => return true,
        };
        for statement in statements.unwrap_or_default() {
            if let Node::StmtClassMethod(method) = statement {
                visit(node, method);
            }
        }
        true
    });
}

/// Like [`each_method`], handing each method out to change.
pub fn each_method_mut<'a>(root: &mut Node<'a>, visit: &mut dyn FnMut(&mut StmtClassMethod<'a>)) {
    inspect_mut(root, &mut |node| {
        let statements = match node {
            Node::StmtClass(typed) => typed.stmts.as_deref_mut(),
            Node::StmtInterface(typed) => typed.stmts.as_deref_mut(),
            Node::StmtTrait(typed) => typed.stmts.as_deref_mut(),
            Node::StmtEnum(typed) => typed.stmts.as_deref_mut(),
            _ => return true,
        };
        for statement in statements.unwrap_or_default() {
            if let Node::StmtClassMethod(method) = statement {
                visit(method);
            }
        }
        true
    });
}

/// Whether a class name written in a docblock refers to class_name, against the file's imports.
pub fn is_doc_class(name: &str, class_name: &str, imports: &Imports) -> bool {
    imports
        .resolve(name)
        .is_some_and(|resolved| resolved.eq_ignore_ascii_case(class_name))
}

/// Whether a docblock name is Doctrine's Collection.
pub fn is_doc_collection(name: &str, imports: &Imports) -> bool {
    is_doc_class_spelled(name, COLLECTION_CLASS, imports)
}

/// Whether a docblock name spells class_name, by its short name or in full as Rector matches it, and resolves to it.
pub fn is_doc_class_spelled(name: &str, class_name: &str, imports: &Imports) -> bool {
    let short = name.strip_prefix('\\').unwrap_or(name);
    if short.eq_ignore_ascii_case(class_name) {
        return true;
    }
    let short_class = class_name.rsplit('\\').next().unwrap_or(class_name);
    short == short_class && is_doc_class(name, class_name, imports)
}

/// Puts a type on an untyped parameter node, taking over the parameter's leading trivia and leaving one space before
/// what follows. After an attribute or a modifier, as on a promoted property, the type follows it by one space.
pub fn set_parameter_type<'a>(arena: &'a Arena, parameter: &mut Node<'a>, class_name: &str) {
    let follows = matches!(&*parameter, Node::Parameter(parameter)
        if parameter.attr_groups.as_ref().is_some_and(|groups| !groups.is_empty())
            || parameter.modifiers.as_ref().is_some_and(|modifiers| !modifiers.is_empty()));
    let leading = if follows {
        tokens::whitespace(arena, " ")
    } else {
        let leading = leading_token(parameter).map(|token| token.free_floating);
        if leading.is_some() {
            set_leading_trivia(arena, parameter, tokens::whitespace(arena, " "));
        }
        leading.flatten()
    };
    let type_node = fully_qualified_name(arena, class_name, leading);
    if let Node::Parameter(parameter) = parameter {
        parameter.r#type = Some(type_node);
    }
}
