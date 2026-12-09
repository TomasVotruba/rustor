//! Edits the parameter and return types of a function-like, documenting a
//! dropped type in its docblock.

use php_parser::ast::{Arena, Node, Parameter, StmtClassMethod, Vec};
use php_parser::token::Token;
use php_parser::visitor::nsresolver::attributes_resolved_name;
use php_parser::visitor::walk_mut::for_each_child_mut;

use crate::rule::internal::docblock::{
    add_tags, doc_comment, function_leading_token, function_leading_token_mut, method_leading_token,
    method_leading_token_mut, parse,
};
use crate::rule::internal::nodewalk::{leading_token, set_leading_trivia};
use crate::rule::internal::tokens;

use super::expression::{Parent, lead_with_space, substitute};
use super::typedoc::{add_doc_tag, has_param, has_return};
use super::uniontypedoc::{parameter_name, parse_type};

/// A function, method, closure or arrow function, with the slots a type
/// downgrade edits.
pub struct FunctionLike<'t, 'a> {
    pub node: &'t mut Node<'a>,
    /// The resolved name of the enclosing class-like, empty for an anonymous
    /// class or outside one.
    pub class_name: String,
    /// The docblock tags queued by document_param and document_return.
    tags: std::vec::Vec<String>,
}

impl<'t, 'a> FunctionLike<'t, 'a> {
    /// Wraps a function, method, closure or arrow function.
    pub fn new(node: &'t mut Node<'a>) -> Option<Self> {
        if !matches!(
            node,
            Node::StmtClassMethod(_) | Node::StmtFunction(_) | Node::ExprClosure(_) | Node::ExprArrowFunction(_)
        ) {
            return None;
        }
        Some(FunctionLike {
            node,
            class_name: String::new(),
            tags: std::vec::Vec::new(),
        })
    }

    /// The class method, when this is one.
    pub fn method(&self) -> Option<&StmtClassMethod<'a>> {
        match &*self.node {
            Node::StmtClassMethod(method) => Some(method),
            _ => None,
        }
    }

    /// Like [`FunctionLike::method`], to change.
    pub fn method_mut(&mut self) -> Option<&mut StmtClassMethod<'a>> {
        match &mut *self.node {
            Node::StmtClassMethod(method) => Some(method),
            _ => None,
        }
    }

    /// The parameters.
    pub fn params(&self) -> &[Node<'a>] {
        let params = match &*self.node {
            Node::StmtClassMethod(typed) => &typed.params,
            Node::StmtFunction(typed) => &typed.params,
            Node::ExprClosure(typed) => &typed.params,
            Node::ExprArrowFunction(typed) => &typed.params,
            _ => return &[],
        };
        params.as_deref().unwrap_or_default()
    }

    /// The parameter list, to change.
    pub fn params_mut(&mut self) -> Option<&mut Vec<'a, Node<'a>>> {
        let params = match &mut *self.node {
            Node::StmtClassMethod(typed) => &mut typed.params,
            Node::StmtFunction(typed) => &mut typed.params,
            Node::ExprClosure(typed) => &mut typed.params,
            Node::ExprArrowFunction(typed) => &mut typed.params,
            _ => return None,
        };
        params.as_mut()
    }

    /// The parameter at the index, to change.
    pub fn param_mut(&mut self, index: usize) -> Option<&mut Parameter<'a>> {
        match self.params_mut()?.get_mut(index)? {
            Node::Parameter(parameter) => Some(parameter),
            _ => None,
        }
    }

    /// The return type.
    pub fn return_type(&self) -> Option<&Node<'a>> {
        match &*self.node {
            Node::StmtClassMethod(typed) => typed.return_type.as_ref(),
            Node::StmtFunction(typed) => typed.return_type.as_ref(),
            Node::ExprClosure(typed) => typed.return_type.as_ref(),
            Node::ExprArrowFunction(typed) => typed.return_type.as_ref(),
            _ => None,
        }
    }

    /// The return type and its colon, to change.
    pub fn return_type_slots(&mut self) -> Option<(&mut Option<Node<'a>>, &mut Option<&'a Token<'a>>)> {
        Some(match &mut *self.node {
            Node::StmtClassMethod(typed) => (&mut typed.return_type, &mut typed.colon_tkn),
            Node::StmtFunction(typed) => (&mut typed.return_type, &mut typed.colon_tkn),
            Node::ExprClosure(typed) => (&mut typed.return_type, &mut typed.colon_tkn),
            Node::ExprArrowFunction(typed) => (&mut typed.return_type, &mut typed.colon_tkn),
            _ => return None,
        })
    }

    /// The token holding the docblock; none for a closure or an arrow
    /// function, which Rector does not document.
    pub fn carrier(&self) -> Option<&'a Token<'a>> {
        match &*self.node {
            Node::StmtClassMethod(method) => method_leading_token(method),
            Node::StmtFunction(function) => function_leading_token(function),
            _ => None,
        }
    }

    /// Like [`FunctionLike::carrier`], as a slot to replace the token in.
    pub fn carrier_mut(&mut self) -> Option<&mut &'a Token<'a>> {
        match &mut *self.node {
            Node::StmtClassMethod(method) => method_leading_token_mut(method),
            Node::StmtFunction(function) => function_leading_token_mut(function),
            _ => None,
        }
    }

    /// Drops the return type together with its colon.
    pub fn remove_return_type(&mut self) {
        if let Some((return_type, colon)) = self.return_type_slots() {
            *return_type = None;
            *colon = None;
        }
    }

    /// Drops the return type, documenting it in a `@return` tag unless the
    /// docblock already has one. False, leaving the function alone, when the
    /// tag cannot be written.
    pub fn move_return_type_to_doc(&mut self, arena: &'a Arena, doc_type: &str) -> bool {
        if self.carrier().is_some()
            && !add_doc_tag(arena, self.carrier_mut(), &format!("@return {doc_type}"), has_return)
        {
            return false;
        }
        self.remove_return_type();
        true
    }

    /// Drops the type of the parameter at the index, documenting it in a
    /// `@param` tag unless the docblock already has one for it.
    pub fn move_param_type_to_doc(&mut self, arena: &'a Arena, index: usize, doc_type: &str) -> bool {
        let Some(parameter) = self.param_mut(index) else {
            return false;
        };
        let name = parameter_name(parameter);
        if !matches!(parameter.var, Some(Node::ExprVariable(_))) || name.is_empty() {
            return false;
        }
        let name = if name.starts_with('$') {
            name
        } else {
            format!("${name}")
        };
        if self.carrier().is_some()
            && !add_doc_tag(
                arena,
                self.carrier_mut(),
                &format!("@param {doc_type} {name}"),
                has_param(&name),
            )
        {
            return false;
        }
        if let Some(parameter) = self.param_mut(index) {
            remove_param_type(arena, parameter);
        }
        true
    }

    /// Replaces the return type with the type written as code.
    pub fn set_return_type(&mut self, arena: &'a Arena, code: &str) -> bool {
        let Some(mut type_node) = parse_type(arena, code) else {
            return false;
        };
        let Some((return_type, colon)) = self.return_type_slots() else {
            return false;
        };
        match return_type {
            None => {
                lead_with_space(arena, &mut type_node);
                *colon = Some(tokens::char_token(arena, b':'));
                *return_type = Some(type_node);
            }
            Some(old) => *return_type = Some(substitute(arena, type_node, old, Parent::NONE)),
        }
        true
    }

    /// Queues a `@param` tag for the parameter at the index, unless the
    /// docblock tags the parameter already.
    pub fn document_param(&mut self, index: usize, type_text: &str) {
        let Some(Node::Parameter(param)) = self.params().get(index) else {
            return;
        };
        let name = parameter_name(param);
        if self.carrier().is_none() || name.is_empty() {
            return;
        }
        if let Some((_, comment)) = doc_comment(self.carrier())
            && parse(comment)
                .params
                .iter()
                .any(|tag| tag.name.strip_prefix('$').unwrap_or(&tag.name) == name.strip_prefix('$').unwrap_or(&name))
        {
            return;
        }
        let mut prefix = String::new();
        if param.ampersand_tkn.is_some() {
            prefix.push('&');
        }
        if param.variadic_tkn.is_some() {
            prefix.push_str("...");
        }
        self.tags.push(format!("@param {type_text} {prefix}{name}"));
    }

    /// Queues a `@return` tag, unless the docblock has one already.
    pub fn document_return(&mut self, type_text: &str) {
        if self.carrier().is_none() {
            return;
        }
        if let Some((_, comment)) = doc_comment(self.carrier())
            && parse(comment).return_tag.is_some()
        {
            return;
        }
        self.tags.push(format!("@return {type_text}"));
    }

    /// Writes the queued tags into the docblock.
    pub fn write_tags(&mut self, arena: &'a Arena) {
        let tags = std::mem::take(&mut self.tags);
        if !tags.is_empty() {
            add_tags(arena, self.carrier_mut(), &tags);
        }
    }
}

/// Calls visit for every function-like under root, outer before inner, with
/// the resolved name of its enclosing class-like.
pub fn each_function_like<'a>(root: &mut Node<'a>, visit: &mut dyn for<'t> FnMut(&mut FunctionLike<'t, 'a>)) {
    walk(root, "", visit);
}

fn walk<'a>(node: &mut Node<'a>, class_name: &str, visit: &mut dyn for<'t> FnMut(&mut FunctionLike<'t, 'a>)) {
    let own_name = match &*node {
        Node::StmtClass(class) => Some(if class.name.is_some() {
            attributes_resolved_name(&class.attributes).unwrap_or_default()
        } else {
            ""
        }),
        Node::StmtInterface(typed) => Some(attributes_resolved_name(&typed.attributes).unwrap_or_default()),
        Node::StmtTrait(typed) => Some(attributes_resolved_name(&typed.attributes).unwrap_or_default()),
        Node::StmtEnum(typed) => Some(attributes_resolved_name(&typed.attributes).unwrap_or_default()),
        _ => None,
    };
    let class_name = own_name.map_or_else(|| class_name.to_string(), str::to_string);
    if let Some(mut function_like) = FunctionLike::new(node) {
        function_like.class_name.clone_from(&class_name);
        visit(&mut function_like);
    }
    for_each_child_mut(node, &mut |child| walk(child, &class_name, visit));
}

/// Drops a parameter's type, its leading trivia moving onto the token that now
/// opens the parameter.
pub fn remove_param_type<'a>(arena: &'a Arena, parameter: &mut Parameter<'a>) {
    let type_leading = parameter.r#type.as_ref().and_then(leading_token);
    parameter.r#type = None;
    let Some(type_leading) = type_leading else {
        return;
    };
    let has_modifiers = parameter
        .modifiers
        .as_ref()
        .is_some_and(|modifiers| !modifiers.is_empty());
    let has_attributes = parameter.attr_groups.as_ref().is_some_and(|groups| !groups.is_empty());
    if has_modifiers || has_attributes {
        return;
    }
    if let Some(ampersand) = parameter.ampersand_tkn {
        parameter.ampersand_tkn = Some(tokens::with_trivia(arena, ampersand, type_leading.free_floating));
    } else if let Some(variadic) = parameter.variadic_tkn {
        parameter.variadic_tkn = Some(tokens::with_trivia(arena, variadic, type_leading.free_floating));
    } else if let Some(var) = parameter.var.as_mut()
        && leading_token(var).is_some()
    {
        set_leading_trivia(arena, var, type_leading.free_floating);
    }
}

/// Replaces a parameter's type with the type written as code.
pub fn set_param_type<'a>(arena: &'a Arena, param: &mut Parameter<'a>, code: &str) -> bool {
    let Some(mut type_node) = parse_type(arena, code) else {
        return false;
    };
    param.r#type = Some(match param.r#type.as_mut() {
        Some(old) => substitute(arena, type_node, old, Parent::NONE),
        None => {
            set_leading_trivia(arena, &mut type_node, None);
            type_node
        }
    });
    true
}
