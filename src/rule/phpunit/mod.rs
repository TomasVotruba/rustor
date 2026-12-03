//! Ports of the rector-phpunit rules.

pub mod add_intersection_var_to_mock_object_property;
pub mod assert_equals_float_to_equals_with_delta;
pub mod assert_false_strpos_to_contains;
pub mod assert_instance_of_comparison;
pub mod assert_not_operator;
pub mod assert_regexp;
pub mod assert_same_bool_null_to_specific_method;
pub mod assert_same_true_false_to_assert_true_false;
pub mod create_stub_over_create_mock_arg;
pub mod decorate_will_return_map_with_expects_mock;
pub mod explicit_php_error_api;
pub mod remove_standalone_create_mock;
pub mod specific_assert_internal_type;
pub mod type_will_return_callable_arrow_function;
pub mod use_specific_with_method;
pub mod void_method_with_callback_to_will_return_callback;
