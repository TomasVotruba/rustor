//! Ports of the rector-phpunit rules.

pub mod add_prophecy_trait;
pub mod assert_equals_float_to_equals_with_delta;
pub mod assert_equals_to_same;
pub mod assert_false_strpos_to_contains;
pub mod assert_instance_of_comparison;
pub mod assert_not_operator;
pub mod assert_regexp;
pub mod assert_same_bool_null_to_specific_method;
pub mod assert_same_true_false_to_assert_true_false;
pub mod delegate_exception_arguments;
pub mod explicit_php_error_api;
pub mod no_setup_with_parent_call_override;
pub mod property_exists_without_assert;
pub mod specific_assert_internal_type;
pub mod string_cast_assert_string_contains_string;
pub mod test_with_to_data_provider;
pub mod use_specific_will_method;
pub mod use_specific_with_method;
