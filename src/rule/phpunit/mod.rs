//! Ports of the rector-phpunit rules.

pub mod add_does_not_perform_assertion_to_non_asserting_test;
pub mod add_return_type_to_depended;
pub mod assert_array_casted_object_to_assert_same;
pub mod assert_equals_float_to_equals_with_delta;
pub mod assert_false_strpos_to_contains;
pub mod assert_instance_of_comparison;
pub mod assert_not_operator;
pub mod assert_regexp;
pub mod assert_same_bool_null_to_specific_method;
pub mod assert_same_true_false_to_assert_true_false;
pub mod explicit_php_error_api;
pub mod parent_test_class_constructor;
pub mod prefer_phpunit_self_call;
pub mod remove_empty_test_method;
pub mod simplify_foreach_instance_of;
pub mod specific_assert_internal_type;
pub mod test_with_annotation_to_attribute;
pub mod use_specific_with_method;
