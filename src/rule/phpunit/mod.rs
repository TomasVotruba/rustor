//! Ports of the rector-phpunit rules.

pub mod add_intersection_param_to_mock_object_param;
pub mod assert_equals_float_to_equals_with_delta;
pub mod assert_false_strpos_to_contains;
pub mod assert_instance_of_comparison;
pub mod assert_not_operator;
pub mod assert_regexp;
pub mod assert_same_bool_null_to_specific_method;
pub mod assert_same_true_false_to_assert_true_false;
pub mod depends_annotation_to_attribute;
pub mod explicit_php_error_api;
pub mod match_assert_same_expected_type;
pub mod named_argument_for_data_provider;
pub mod prefer_phpunit_this_call;
pub mod public_data_provider_class_method;
pub mod remove_expect_any_from_mock;
pub mod specific_assert_contains_without_identity;
pub mod specific_assert_internal_type;
pub mod use_specific_with_method;
