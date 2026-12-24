use std::collections::HashSet;

use php_parser::ast::{Node, StmtClass};

use crate::rule::internal::nodeutil::identifier_name;
use crate::rule::internal::nodewalk::inspect;

use super::call::call_name;
use super::extends_test_case;
use super::test_case_call::{CallSet, is_test_case_call, walk_scoped};

/// The `assert*()` calls whose arguments PHPUnit takes by value, so passing a
/// variable to one cannot change it. A method of that name declared in the
/// file may be a helper taking a reference, so its calls are left out.
pub fn by_value_assert_calls(root: &Node<'_>) -> CallSet {
    by_value_assert_calls_by(root, &|class| extends_test_case(class))
}

/// Like [`by_value_assert_calls`], is_test_case telling which classes are test cases.
pub(super) fn by_value_assert_calls_by(root: &Node<'_>, is_test_case: &dyn Fn(&StmtClass<'_>) -> bool) -> CallSet {
    let mut declared = HashSet::new();
    inspect(root, &mut |node| {
        if let Node::StmtClassMethod(method) = node
            && let Some(name) = identifier_name(method.name.as_ref())
        {
            declared.insert(name.to_lowercase());
        }
        true
    });
    let mut calls = CallSet::default();
    walk_scoped(root, false, is_test_case, &mut |node, in_test_case| {
        let is_call = matches!(node, Node::ExprMethodCall(_) | Node::ExprStaticCall(_));
        if !is_call || !is_test_case_call(node, in_test_case) {
            return;
        }
        let Some(name) = call_name(node).map(str::to_lowercase) else {
            return;
        };
        if name.starts_with("assert") && !declared.contains(&name) {
            calls.insert(node);
        }
    });
    calls
}

#[cfg(test)]
mod tests {
    use super::by_value_assert_calls;
    use crate::testing::with_root;

    #[test]
    fn leaves_out_declared_helpers() {
        let source = "<?php class FooTest extends TestCase {
    function test() { $this->assertSame(1, $a); $this->assertHelper($a); $this->other($a); }
    function assertHelper(&$value) {}
}";
        let count = with_root(source, |_, root| by_value_assert_calls(root).len());
        assert_eq!(count, 1);
    }
}
