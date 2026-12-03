//! Recognizes PHPUnit test cases and the calls made on them.

use php_parser::ast::{Node, StmtClass};

use super::nodeutil::text;

mod assert_call;
mod call;
mod test_case_call;

pub use assert_call::{AssertCall, class_constant, inspect_assert_calls, movable};
pub use call::{CallParts, call_arguments, call_name, call_of, call_positional_arguments, rename_call};
pub use test_case_call::{inspect_scoped, inspect_test_classes, is_test_case_call};

const TEST_CASE_CLASS: &str = "PHPUnit\\Framework\\TestCase";
const ASSERT_CLASS: &str = "PHPUnit\\Framework\\Assert";

/// Whether the class extends a PHPUnit test case, judged by the parent's short
/// name ending in `TestCase` (`TestCase`, `KernelTestCase`, a project's
/// `AbstractTestCase`).
pub fn extends_test_case(class: &StmtClass<'_>) -> bool {
    let parts = match &class.extends {
        Some(Node::Name(name)) => name.parts.as_deref(),
        Some(Node::NameFullyQualified(name)) => name.parts.as_deref(),
        _ => return false,
    };
    match parts.unwrap_or_default().last() {
        Some(Node::NamePart(part)) => text(part.value).ends_with("TestCase"),
        _ => false,
    }
}
