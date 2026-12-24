use std::collections::HashSet;

use php_parser::ast::{Node, StmtClass};
use php_parser::visitor::nsresolver::resolved_name;
use php_parser::visitor::walk::for_each_child;
use php_parser::visitor::walk_mut::for_each_child_mut;

use crate::rule::internal::localcallee::is_this;
use crate::rule::internal::nodeutil::text;
use crate::rule::internal::nodewalk::{inspect, inspect_mut};

use super::call::{call_arguments, call_name};
use super::{ASSERT_CLASS, TEST_CASE_CLASS, extends_test_case};

/// A set of method and static calls, known by the address of the call node,
/// which stays put while the tree is edited around it.
#[derive(Debug, Default)]
pub struct CallSet(HashSet<usize>);

impl CallSet {
    /// Whether the node is one of the calls.
    pub fn contains(&self, node: &Node<'_>) -> bool {
        call_key(node).is_some_and(|key| self.0.contains(&key))
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn insert(&mut self, node: &Node<'_>) {
        if let Some(key) = call_key(node) {
            self.0.insert(key);
        }
    }
}

fn call_key(node: &Node<'_>) -> Option<usize> {
    match node {
        Node::ExprMethodCall(call) => Some(&**call as *const _ as usize),
        Node::ExprStaticCall(call) => Some(&**call as *const _ as usize),
        _ => None,
    }
}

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
pub fn inspect_scoped<'a>(node: &mut Node<'a>, in_test_case: bool, visit: &mut dyn FnMut(&mut Node<'a>, bool) -> bool) {
    inspect_scoped_by(node, in_test_case, &|class| extends_test_case(class), visit);
}

/// Like [`inspect_scoped`], is_test_case telling which classes are test cases.
pub(super) fn inspect_scoped_by<'a>(
    node: &mut Node<'a>,
    in_test_case: bool,
    is_test_case: &dyn Fn(&StmtClass<'_>) -> bool,
    visit: &mut dyn FnMut(&mut Node<'a>, bool) -> bool,
) {
    if !visit(node, in_test_case) {
        return;
    }
    for_each_child_mut(node, &mut |child| {
        let child_in_test_case = match child {
            Node::StmtClass(class) => class.name.is_some() && is_test_case(class),
            Node::StmtTrait(_) | Node::StmtInterface(_) | Node::StmtEnum(_) => false,
            _ => in_test_case,
        };
        inspect_scoped_by(child, child_in_test_case, is_test_case, visit);
    });
}

/// Like [`inspect_scoped`], read-only and always descending.
pub(super) fn walk_scoped<'t, 'a>(
    node: &'t Node<'a>,
    in_test_case: bool,
    is_test_case: &dyn Fn(&StmtClass<'_>) -> bool,
    visit: &mut dyn FnMut(&'t Node<'a>, bool),
) {
    visit(node, in_test_case);
    for_each_child(node, &mut |child| {
        let child_in_test_case = match child {
            Node::StmtClass(class) => class.name.is_some() && is_test_case(class),
            Node::StmtTrait(_) | Node::StmtInterface(_) | Node::StmtEnum(_) => false,
            _ => in_test_case,
        };
        walk_scoped(child, child_in_test_case, is_test_case, visit);
    });
}

/// The [`is_test_case_call`] calls under root that name a method, a call
/// judged in test case context when its innermost class extends a test case.
pub fn test_case_calls(root: &Node<'_>) -> CallSet {
    test_case_calls_by(root, &|class| extends_test_case(class))
}

/// Like [`test_case_calls`], is_test_case telling which classes are test cases.
pub(super) fn test_case_calls_by(root: &Node<'_>, is_test_case: &dyn Fn(&StmtClass<'_>) -> bool) -> CallSet {
    let mut calls = CallSet::default();
    walk_scoped(root, false, is_test_case, &mut |node, in_test_case| {
        let is_call = matches!(node, Node::ExprMethodCall(_) | Node::ExprStaticCall(_));
        if is_call && is_test_case_call(node, in_test_case) && call_name(node).is_some() {
            calls.insert(node);
        }
    });
    calls
}

/// Calls visit for every class of the tree extending a test case.
pub fn each_test_case<'t, 'a>(root: &'t Node<'a>, visit: &mut dyn FnMut(&'t StmtClass<'a>)) {
    each_test_case_by(root, &|class| extends_test_case(class), visit);
}

/// Like [`each_test_case`], is_test_case telling which classes are test cases.
pub(super) fn each_test_case_by<'t, 'a>(
    root: &'t Node<'a>,
    is_test_case: &dyn Fn(&StmtClass<'_>) -> bool,
    visit: &mut dyn FnMut(&'t StmtClass<'a>),
) {
    inspect(root, &mut |node| {
        if let Node::StmtClass(class) = node
            && is_test_case(class)
        {
            visit(class);
        }
        true
    });
}

/// Like [`each_test_case`], handing over the `Node::StmtClass` to change.
pub fn each_test_case_mut<'a>(root: &mut Node<'a>, visit: &mut dyn FnMut(&mut Node<'a>)) {
    each_test_case_mut_by(root, &|class| extends_test_case(class), visit);
}

/// Like [`each_test_case_mut`], is_test_case telling which classes are test cases.
pub(super) fn each_test_case_mut_by<'a>(
    root: &mut Node<'a>,
    is_test_case: &dyn Fn(&StmtClass<'_>) -> bool,
    visit: &mut dyn FnMut(&mut Node<'a>),
) {
    inspect_mut(root, &mut |node| {
        if matches!(node, Node::StmtClass(class) if is_test_case(class)) {
            visit(node);
        }
        true
    });
}

/// Walks the statements of the class like [`inspect`], leaving nested
/// anonymous classes out, since `$this` there is another object.
pub fn inspect_body<'t, 'a>(class: &'t StmtClass<'a>, visit: &mut dyn FnMut(&'t Node<'a>) -> bool) {
    for statement in class.stmts.iter().flatten() {
        inspect(statement, &mut |node| {
            !matches!(node, Node::StmtClass(_)) && visit(node)
        });
    }
}

/// Like [`inspect_body`], with nodes the visit may change.
pub fn inspect_body_mut<'a>(class: &mut StmtClass<'a>, visit: &mut dyn FnMut(&mut Node<'a>) -> bool) {
    for statement in class.stmts.iter_mut().flatten() {
        inspect_mut(statement, &mut |node| {
            !matches!(node, Node::StmtClass(_)) && visit(node)
        });
    }
}

/// Whether the node calls a method of the test case itself - `$this->name()`,
/// or `self::`, `static::` or `parent::name()` - under one of the names,
/// matched without regard to case.
pub fn is_own_call(node: &Node<'_>, names: &[&str]) -> bool {
    let own = match node {
        Node::ExprMethodCall(call) => is_this(call.var.as_ref()),
        Node::ExprStaticCall(call) => is_self_reference(call.class.as_ref()),
        _ => false,
    };
    own && call_arguments(node, names).is_some()
}

/// Walks the body of every class that extends a PHPUnit test case, handing
/// each node to visit like [`inspect_mut`].
pub fn inspect_test_classes<'a>(root: &mut Node<'a>, visit: &mut dyn FnMut(&mut Node<'a>) -> bool) {
    inspect_test_classes_by(root, &|class| extends_test_case(class), visit);
}

/// Like [`inspect_test_classes`], is_test_case telling which classes are test cases.
pub(super) fn inspect_test_classes_by<'a>(
    root: &mut Node<'a>,
    is_test_case: &dyn Fn(&StmtClass<'_>) -> bool,
    visit: &mut dyn FnMut(&mut Node<'a>) -> bool,
) {
    inspect_mut(root, &mut |node| {
        let Node::StmtClass(class) = node else {
            return true;
        };
        if is_test_case(class) {
            for statement in class.stmts.iter_mut().flatten() {
                inspect_mut(statement, visit);
            }
        }
        false
    });
}

/// `self`, `static` or `parent` as a static call's class. `static` parses as
/// an identifier, `self` and `parent` as a name.
pub(super) fn is_self_reference(class: Option<&Node<'_>>) -> bool {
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

#[cfg(test)]
mod tests {
    use php_parser::ast::Node;

    use super::{is_test_case_call, test_case_calls};
    use crate::rule::internal::nodewalk::inspect;
    use crate::rule::internal::phpunit::call_name;
    use crate::testing::with_root;

    #[test]
    fn collects_test_case_calls() {
        let cases: [(&str, &[&str]); 5] = [
            (
                "<?php class FooTest extends TestCase { function test() { $this->assertTrue(true); self::assertSame(1, 1); static::fail(); } }",
                &["assertTrue", "assertSame", "fail"],
            ),
            (
                "<?php class FooTest extends TestCase { function test() { $other->assertTrue(true); Other::assertTrue(true); } }",
                &[],
            ),
            (
                "<?php class FooTest extends TestCase { function test() { new class { function run() { $this->assertTrue(true); } }; } }",
                &[],
            ),
            ("<?php class Foo { function test() { $this->assertTrue(true); } }", &[]),
            (
                r"<?php use PHPUnit\Framework\Assert; Assert::assertTrue(true);",
                &["assertTrue"],
            ),
        ];
        for (source, expected) in cases {
            let names = with_root(source, |_, root| {
                let calls = test_case_calls(root);
                let mut names = Vec::new();
                inspect(root, &mut |node| {
                    if calls.contains(node) {
                        names.push(call_name(node).unwrap_or_default().to_string());
                    }
                    true
                });
                assert_eq!(calls.len(), names.len());
                names
            });
            assert_eq!(names, expected, "{source}");
        }
    }

    #[test]
    fn judges_test_case_calls() {
        let cases = [
            ("$this->assertTrue(true);", true, true),
            ("$this->assertTrue(true);", false, false),
            ("self::assertTrue(true);", true, true),
            ("static::assertTrue(true);", false, false),
            ("Assert::assertTrue(true);", false, true),
            (r"\PHPUnit\Framework\TestCase::assertTrue(true);", false, true),
            ("Other::assertTrue(true);", true, false),
            ("$other->assertTrue(true);", true, false),
        ];
        for (call, in_test_case, expected) in cases {
            let source = format!(r"<?php use PHPUnit\Framework\Assert; {call}");
            let judged = with_root(&source, |_, root| {
                let mut judged = None;
                inspect(root, &mut |node| {
                    if judged.is_none() && matches!(node, Node::ExprMethodCall(_) | Node::ExprStaticCall(_)) {
                        judged = Some(is_test_case_call(node, in_test_case));
                    }
                    judged.is_none()
                });
                judged
            });
            assert_eq!(judged, Some(expected), "{call}");
        }
    }
}
