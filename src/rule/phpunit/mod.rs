//! Ports of the rector-phpunit rules.

pub mod add_keys_exists_assert_for_key_use;
pub mod any_matcher_to_new_any_invoked_count;
pub mod assert_equals_float_to_equals_with_delta;
pub mod assert_false_strpos_to_contains;
pub mod assert_instance_of_comparison;
pub mod assert_not_operator;
pub mod assert_regexp;
pub mod assert_same_bool_null_to_specific_method;
pub mod assert_same_true_false_to_assert_true_false;
pub mod assert_that_to_direct_assert;
pub mod change_mock_object_return_union_to_intersection;
pub mod explicit_php_error_api;
pub mod get_mock_builder_to_create_mock;
pub mod remove_data_provider_test_prefix;
pub mod remove_set_methods_method_call;
pub mod specific_assert_internal_type;
pub mod use_specific_with_method;
pub mod with_callback_identical_to_standalone_asserts;
