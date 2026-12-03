//! Ports of the rector-phpunit rules.

pub mod annotation_with_value_to_attribute;
pub mod assert_class_to_this_assert;
pub mod assert_equals_float_to_equals_with_delta;
pub mod assert_false_strpos_to_contains;
pub mod assert_instance_of_comparison;
pub mod assert_not_operator;
pub mod assert_regexp;
pub mod assert_same_bool_null_to_specific_method;
pub mod assert_same_true_false_to_assert_true_false;
pub mod data_provider_annotation_to_attribute;
pub mod declare_strict_types_tests;
pub mod explicit_php_error_api;
pub mod remove_override_final_construct_test_case;
pub mod single_mock_property_type;
pub mod specific_assert_contains;
pub mod specific_assert_internal_type;
pub mod use_specific_with_method;
pub mod with_consecutive;
