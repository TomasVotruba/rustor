//! Ports of the rector-phpunit rules.

pub mod add_instanceof_assert_for_nullable_argument;
pub mod assert_compare_on_countable_with_method_to_assert_count;
pub mod assert_empty_nullable_object_to_assert_instanceof;
pub mod assert_equals_float_to_equals_with_delta;
pub mod assert_false_strpos_to_contains;
pub mod assert_instance_of_comparison;
pub mod assert_not_operator;
pub mod assert_regexp;
pub mod assert_same_bool_null_to_specific_method;
pub mod assert_same_true_false_to_assert_true_false;
pub mod covers_annotation_to_attribute;
pub mod direct_instance_over_mock_arg;
pub mod exception_annotation_to_expect_exception;
pub mod explicit_php_error_api;
pub mod narrow_single_will_return_callback;
pub mod prefer_tests_with_snake_case;
pub mod specific_assert_internal_type;
pub mod use_specific_with_method;
