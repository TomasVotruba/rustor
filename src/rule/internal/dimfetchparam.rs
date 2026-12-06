//! The array analysis of the rules typing a parameter from the keys of the
//! array literal it is an offset into.

use php_parser::ast::Node;

use super::nodeutil::identifier_name;
use super::nodewalk::inspect;
use super::phpstring;

/// The values plainly assigned to the named variable, and whether the body
/// writes it any other way: through its offsets or properties, by reference,
/// with a compound assignment, an increment, an unset, a foreach or a list
/// destructuring.
pub fn writes<'t, 'a>(body: &'t Node<'a>, name: &str) -> (Vec<Option<&'t Node<'a>>>, bool) {
    let mut values = Vec::new();
    let mut other_write = false;
    inspect(body, &mut |node| {
        if let Node::ExprAssign(assign) = node
            && is_variable(assign.var.as_ref(), name)
        {
            values.push(assign.expr.as_ref());
            return true;
        }
        if write_targets(node).into_iter().any(|target| roots_at(target, name)) {
            other_write = true;
        }
        true
    });
    (values, other_write)
}

fn write_targets<'t, 'a>(node: &'t Node<'a>) -> Vec<Option<&'t Node<'a>>> {
    match node {
        Node::ExprAssign(typed) => vec![typed.var.as_ref()],
        Node::ExprAssignReference(typed) => vec![typed.var.as_ref(), typed.expr.as_ref()],
        Node::ExprAssignBitwiseAnd(typed) => vec![typed.var.as_ref()],
        Node::ExprAssignBitwiseOr(typed) => vec![typed.var.as_ref()],
        Node::ExprAssignBitwiseXor(typed) => vec![typed.var.as_ref()],
        Node::ExprAssignCoalesce(typed) => vec![typed.var.as_ref()],
        Node::ExprAssignConcat(typed) => vec![typed.var.as_ref()],
        Node::ExprAssignDiv(typed) => vec![typed.var.as_ref()],
        Node::ExprAssignMinus(typed) => vec![typed.var.as_ref()],
        Node::ExprAssignMod(typed) => vec![typed.var.as_ref()],
        Node::ExprAssignMul(typed) => vec![typed.var.as_ref()],
        Node::ExprAssignPlus(typed) => vec![typed.var.as_ref()],
        Node::ExprAssignPow(typed) => vec![typed.var.as_ref()],
        Node::ExprAssignShiftLeft(typed) => vec![typed.var.as_ref()],
        Node::ExprAssignShiftRight(typed) => vec![typed.var.as_ref()],
        Node::ExprPreInc(typed) => vec![typed.var.as_ref()],
        Node::ExprPreDec(typed) => vec![typed.var.as_ref()],
        Node::ExprPostInc(typed) => vec![typed.var.as_ref()],
        Node::ExprPostDec(typed) => vec![typed.var.as_ref()],
        Node::StmtUnset(typed) => typed.vars.iter().flatten().map(Some).collect(),
        Node::StmtForeach(typed) => vec![typed.key.as_ref(), typed.var.as_ref()],
        // a by-reference item binds a reference to its value
        Node::ExprArrayItem(typed) if typed.ampersand_tkn.is_some() => vec![typed.val.as_ref()],
        _ => Vec::new(),
    }
}

/// Whether target is the named variable, an offset or property of it, or a
/// list destructuring into one of those.
fn roots_at(target: Option<&Node<'_>>, name: &str) -> bool {
    match target {
        Some(Node::ExprVariable(_)) => is_variable(target, name),
        Some(Node::ExprArrayDimFetch(typed)) => roots_at(typed.var.as_ref(), name),
        Some(Node::ExprPropertyFetch(typed)) => roots_at(typed.var.as_ref(), name),
        Some(Node::ExprNullsafePropertyFetch(typed)) => roots_at(typed.var.as_ref(), name),
        Some(Node::ExprList(typed)) => items_root_at(typed.items.as_deref().unwrap_or_default(), name),
        Some(Node::ExprArray(typed)) => items_root_at(typed.items.as_deref().unwrap_or_default(), name),
        _ => false,
    }
}

fn items_root_at(items: &[Node<'_>], name: &str) -> bool {
    items
        .iter()
        .any(|item| matches!(item, Node::ExprArrayItem(item) if roots_at(item.val.as_ref(), name)))
}

/// Classifies an array key the way PHP stores it: `int` for an integer or a
/// canonical decimal string, `string` for any other non-empty string.
pub fn key_kind(key: Option<&Node<'_>>) -> Option<&'static str> {
    match key {
        None | Some(Node::ScalarLnumber(_)) => Some("int"),
        Some(Node::ScalarString(string)) => {
            let (value, _) = phpstring::decode(string.value.unwrap_or_default())?;
            if value.is_empty() {
                return None;
            }
            Some(if is_canonical_integer(&value) { "int" } else { "string" })
        }
        _ => None,
    }
}

fn is_canonical_integer(value: &[u8]) -> bool {
    let digits = value.strip_prefix(b"-").unwrap_or(value);
    if digits.is_empty() || digits.len() > 18 || (digits[0] == b'0' && (digits.len() > 1 || value != b"0")) {
        return false;
    }
    digits.iter().all(u8::is_ascii_digit)
}

fn is_variable(node: Option<&Node<'_>>, name: &str) -> bool {
    matches!(node, Some(Node::ExprVariable(variable)) if identifier_name(variable.name.as_ref()) == Some(name))
}
