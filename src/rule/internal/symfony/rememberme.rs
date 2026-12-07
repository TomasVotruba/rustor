//! Matches constructors still on the RememberMeDetails signature of Symfony before 7.4.

use php_parser::ast::{ExprStaticCall, Node, StmtClassMethod};

use super::argument::plain_arguments;
use super::autowirednarrow::variable_name;
use super::name::is_identifier;
use crate::rule::internal::nodeutil::name_text;
use crate::rule::internal::nodewalk::inspect;

/// The Symfony class whose constructor lost its leading `$userFqcn` parameter in Symfony 7.4.
pub const REMEMBER_ME_DETAILS_CLASS: &str = "Symfony\\Component\\Security\\Http\\RememberMe\\RememberMeDetails";

/// Matches a constructor still on the old RememberMeDetails signature: more than three parameters, the first a plain
/// one used only as the first argument of a top-level `parent::__construct()` call with more than three positional
/// arguments. It returns that call.
pub fn user_fqcn_parent_construct_call<'t, 'a>(constructor: &'t StmtClassMethod<'a>) -> Option<&'t ExprStaticCall<'a>> {
    let parameters = constructor.params.as_deref().unwrap_or_default();
    if parameters.len() <= 3 {
        return None;
    }
    let Node::Parameter(first) = &parameters[0] else {
        return None;
    };
    if first.modifiers.as_ref().is_some_and(|modifiers| !modifiers.is_empty())
        || first.variadic_tkn.is_some()
        || first.ampersand_tkn.is_some()
    {
        return None;
    }
    let parameter_name = variable_name(first.var.as_ref())?;
    let body @ Node::StmtStmtList(list) = constructor.stmt.as_ref()? else {
        return None;
    };
    let call = parent_construct_call(list.stmts.as_deref().unwrap_or_default())?;
    let arguments = call.args.as_deref().unwrap_or_default();
    if arguments.len() <= 3 || !plain_arguments(arguments) {
        return None;
    }
    let Node::Argument(first_argument) = &arguments[0] else {
        return None;
    };
    if variable_name(first_argument.expr.as_ref()) != Some(parameter_name) {
        return None;
    }
    // the parameter must only be passed on to the parent constructor
    let mut uses = 0;
    inspect(body, &mut |node| {
        if variable_name(Some(node)) == Some(parameter_name) {
            uses += 1;
        }
        true
    });
    (uses == 1).then_some(call)
}

/// The first `parent::__construct(...);` statement's call.
pub fn parent_construct_call<'t, 'a>(statements: &'t [Node<'a>]) -> Option<&'t ExprStaticCall<'a>> {
    statements.iter().find_map(|statement| match statement {
        Node::StmtExpression(expression) => match expression.expr.as_ref()? {
            Node::ExprStaticCall(call) if is_parent_construct(call) => Some(&**call),
            _ => None,
        },
        _ => None,
    })
}

/// Like [`parent_construct_call`], with a call the caller may change.
pub fn parent_construct_call_mut<'t, 'a>(statements: &'t mut [Node<'a>]) -> Option<&'t mut ExprStaticCall<'a>> {
    statements.iter_mut().find_map(|statement| match statement {
        Node::StmtExpression(expression) => match expression.expr.as_mut()? {
            Node::ExprStaticCall(call) if is_parent_construct(call) => Some(&mut **call),
            _ => None,
        },
        _ => None,
    })
}

fn is_parent_construct(call: &ExprStaticCall<'_>) -> bool {
    matches!(&call.class, Some(class @ Node::Name(_)) if name_text(class).eq_ignore_ascii_case("parent"))
        && is_identifier(call.call.as_ref(), "__construct")
}
