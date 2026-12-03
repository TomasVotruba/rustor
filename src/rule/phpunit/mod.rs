//! Ports of the rector-phpunit rules.

pub mod allow_mock_objects_where_parent_class;
pub mod assert_contains_only_method_call;
pub mod assert_equals_float_to_equals_with_delta;
pub mod assert_false_strpos_to_contains;
pub mod assert_instance_of_comparison;
pub mod assert_not_operator;
pub mod assert_regexp;
pub mod assert_same_bool_null_to_specific_method;
pub mod assert_same_true_false_to_assert_true_false;
pub mod assert_true_false_to_specific_method;
pub mod explicit_php_error_api;
pub mod flip_assert;
pub mod prefer_tests_with_camel_case;
pub mod requires_annotation_to_attribute;
pub mod scalar_argument_to_expected_param_type;
pub mod specific_assert_internal_type;
pub mod static_data_provider_class_method;
pub mod use_specific_with_method;
