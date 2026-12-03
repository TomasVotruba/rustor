//! Ports of the rector-phpunit rules.

pub mod assert_equals_float_to_equals_with_delta;
pub mod assert_false_strpos_to_contains;
pub mod assert_instance_of_comparison;
pub mod assert_not_operator;
pub mod assert_regexp;
pub mod assert_same_bool_null_to_specific_method;
pub mod assert_same_true_false_to_assert_true_false;
pub mod explicit_mock_expects_call;
pub mod explicit_php_error_api;
pub mod expression_create_mock_to_create_stub;
pub mod mock_object_var_to_stub;
pub mod property_create_mock_to_create_stub;
pub mod remove_never_used_mock_property;
pub mod specific_assert_internal_type;
pub mod use_specific_with_method;
