//! Ports of the rector-phpunit rules.

pub mod add_instanceof_assert_for_nullable_instance;
pub mod add_param_type_from_depends;
pub mod allow_mock_objects_for_data_provider;
pub mod assert_equals_float_to_equals_with_delta;
pub mod assert_equals_parameter_to_specific_methods_type;
pub mod assert_false_strpos_to_contains;
pub mod assert_func_call_to_phpunit_assert;
pub mod assert_instance_of_comparison;
pub mod assert_is_type_method_call;
pub mod assert_not_operator;
pub mod assert_regexp;
pub mod assert_same_bool_null_to_specific_method;
pub mod assert_same_true_false_to_assert_true_false;
pub mod bare_create_mock_assign_to_direct_use;
pub mod data_provider_array_items_newlined;
pub mod explicit_php_error_api;
pub mod get_mock_to_create_mock;
pub mod merge_with_callable_and_will_return;
pub mod narrow_unused_set_up_defined_property;
pub mod replace_test_annotation_with_prefixed_function;
pub mod scenario_to_test_annotation;
pub mod simpler_with_is_instance_of;
pub mod single_with_consecutive_to_with;
pub mod specific_assert_internal_type;
pub mod use_specific_with_method;
pub mod will_return_callback_fallback_to_return_false;
