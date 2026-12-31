//! Recognizes PHPUnit test cases and the calls made on them.

use php_parser::ast::{Node, StmtClass};

use super::nodeutil::text;

mod argument;
mod array;
mod assert_call;
mod assert_methods;
mod assign_count;
mod by_value;
mod call;
mod codeception;
mod data_provider;
mod data_provider_collector;
mod doc_attribute;
mod droppable;
mod expects;
mod mock_object;
mod mock_usage;
mod mocked_method;
mod redundant_assert;
mod rename;
mod test_case_call;
mod test_classes;
mod test_method;

pub use argument::{argument, argument_mut, constant_name};
pub use array::{array_items, array_items_mut};
pub use assert_call::{AssertCall, assert_call_of, class_constant, inspect_assert_calls, movable};
pub use assert_methods::is_static_assert_method;
pub use assign_count::{assign_count, variable_name};
pub use by_value::by_value_assert_calls;
pub use call::{
    CallParts, call_arguments, call_name, call_of, call_positional_arguments, join_call_to_chain, new_call_like,
    new_static_assert_call, new_this_call, rename_call, reprint_arguments, rewrite_call, rewrite_call_in_place,
    wrap_arguments,
};
pub use codeception::{
    CODECEPTION_ATTRIBUTES_NAMESPACE, CODECEPTION_DATA_PROVIDER, is_codeception_test, runs_codeception,
};
pub use data_provider::{data_provider_methods, data_provider_names, method_data_provider_names};
pub use data_provider_collector::DataProviderCollector;
pub use doc_attribute::{
    ATTRIBUTES_NAMESPACE, DocTags, append_attributes, append_unique_attributes, attribute, attribute_texts,
    attribute_value, first_word, has_short_named_attribute, one_line_value, parse_attributes, quoted_string,
};
pub use droppable::droppable_mock_arguments;
pub use expects::{
    ALLOW_MOCK_OBJECTS_WITHOUT_EXPECTATIONS_ATTRIBUTE, add_class_attribute, inspect_local_scope,
    inspect_local_scope_mut, is_mock_object_type, mentions_mock_object, method_statements, method_statements_mut,
};
pub use mock_object::is_mock_object;
pub use mock_usage::{MockUsage, class_has_expects_call, create_mock_call, find_property, type_requires_mock};
pub use mocked_method::mocked_method;
pub use redundant_assert::AddedAsserts;
pub use rename::TestMethodRenamer;
pub use test_case_call::{
    CallSet, each_test_case, each_test_case_mut, inspect_body, inspect_body_mut, inspect_scoped, inspect_test_classes,
    is_own_call, is_test_case_call, test_case_calls,
};
pub use test_classes::TestClasses;
pub use test_method::{each_test_method, each_test_method_mut, is_test_method};

const TEST_CASE_CLASS: &str = "PHPUnit\\Framework\\TestCase";
const ASSERT_CLASS: &str = "PHPUnit\\Framework\\Assert";
const TEST_ATTRIBUTE: &str = "PHPUnit\\Framework\\Attributes\\Test";

/// What `createMock()` returns.
pub const MOCK_OBJECT_CLASS: &str = "PHPUnit\\Framework\\MockObject\\MockObject";
/// What `createStub()` returns.
pub const STUB_CLASS: &str = "PHPUnit\\Framework\\MockObject\\Stub";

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

#[cfg(test)]
mod tests {
    use php_parser::ast::Node;

    use super::extends_test_case;
    use crate::testing::with_root;

    #[test]
    fn extends_test_case_by_short_name() {
        let cases = [
            (r"<?php class FooTest extends \PHPUnit\Framework\TestCase {}", true),
            (
                r"<?php use PHPUnit\Framework\TestCase; class FooTest extends TestCase {}",
                true,
            ),
            (r"<?php class FooTest extends KernelTestCase {}", true),
            (r"<?php class Foo extends Bar {}", false),
            (r"<?php class Foo {}", false),
        ];
        for (source, expected) in cases {
            with_root(source, |_, root| {
                let Node::Root(file) = root else { panic!("root") };
                let class = file.stmts.iter().flatten().find_map(|statement| match statement {
                    Node::StmtClass(class) => Some(class),
                    _ => None,
                });
                assert_eq!(extends_test_case(class.expect("class")), expected, "{source}");
            });
        }
    }
}
