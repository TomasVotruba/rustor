use php_parser::ast::Node;
use php_parser::visitor::nsresolver::resolved_name;
use php_parser::visitor::walk_mut::for_each_child_mut;

use crate::rule::internal::localcallee::is_this;
use crate::rule::internal::nodeutil::text;
use crate::rule::internal::nodewalk::inspect_mut;

use super::{ASSERT_CLASS, TEST_CASE_CLASS, extends_test_case};

/// Whether a method or static call reaches the test case or PHPUnit's Assert:
/// `$this->...()` or `self::`/`static::`/`parent::` inside a test case
/// (in_test_case), or a static call on `Assert` or `TestCase` anywhere.
pub fn is_test_case_call(call: &Node<'_>, in_test_case: bool) -> bool {
    match call {
        Node::ExprMethodCall(typed) => in_test_case && is_this(typed.var.as_ref()),
        Node::ExprStaticCall(typed) => {
            if is_self_reference(typed.class.as_ref()) {
                return in_test_case;
            }
            is_assert_class(typed.class.as_ref())
        }
        _ => false,
    }
}

/// Calls visit for every node under node, root first, telling whether the
/// node sits in a test case, judged by [`extends_test_case`]; a class nested
/// inside one starts afresh. Children are walked only when visit returns true.
pub fn inspect_scoped<'a>(
    node: &mut Node<'a>,
    in_test_case: bool,
    visit: &mut dyn FnMut(&mut Node<'a>, bool) -> bool,
) {
    if !visit(node, in_test_case) {
        return;
    }
    for_each_child_mut(node, &mut |child| {
        let child_in_test_case = match child {
            Node::StmtClass(class) => class.name.is_some() && extends_test_case(class),
            Node::StmtTrait(_) | Node::StmtInterface(_) | Node::StmtEnum(_) => false,
            _ => in_test_case,
        };
        inspect_scoped(child, child_in_test_case, visit);
    });
}

/// Walks the body of every class that extends a PHPUnit test case, handing
/// each node to visit like [`inspect_mut`].
pub fn inspect_test_classes<'a>(root: &mut Node<'a>, visit: &mut dyn FnMut(&mut Node<'a>) -> bool) {
    inspect_mut(root, &mut |node| {
        let Node::StmtClass(class) = node else {
            return true;
        };
        if extends_test_case(class) {
            for statement in class.stmts.iter_mut().flatten() {
                inspect_mut(statement, visit);
            }
        }
        false
    });
}

/// `self`, `static` or `parent` as a static call's class. `static` parses as
/// an identifier, `self` and `parent` as a name.
fn is_self_reference(class: Option<&Node<'_>>) -> bool {
    let keyword = match class {
        Some(Node::Identifier(name)) => text(name.value),
        Some(Node::Name(name)) => match name.parts.as_deref().unwrap_or_default() {
            [Node::NamePart(part)] => text(part.value),
            _ => return false,
        },
        _ => return false,
    };
    ["self", "static", "parent"]
        .iter()
        .any(|reference| keyword.eq_ignore_ascii_case(reference))
}

/// A class name resolving to PHPUnit's Assert or TestCase.
fn is_assert_class(class: Option<&Node<'_>>) -> bool {
    let Some(resolved) = class.and_then(resolved_name) else {
        return false;
    };
    let resolved = resolved.strip_prefix('\\').unwrap_or(resolved);
    resolved.eq_ignore_ascii_case(ASSERT_CLASS) || resolved.eq_ignore_ascii_case(TEST_CASE_CLASS)
}
