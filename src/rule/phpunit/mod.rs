//! Ports of the rector-phpunit rules.

pub mod add_see_test_annotation;
pub mod assert_comparison_to_specific_method;
pub mod assert_equals_float_to_equals_with_delta;
pub mod assert_false_strpos_to_contains;
pub mod assert_instance_of_comparison;
pub mod assert_isset_to_specific_method;
pub mod assert_not_operator;
pub mod assert_regexp;
pub mod assert_same_bool_null_to_specific_method;
pub mod assert_same_true_false_to_assert_true_false;
pub mod callback_single_assert_to_simpler;
pub mod construct_class_method_to_set_up_test_case;
pub mod explicit_php_error_api;
pub mod inline_stub_property_to_create_stub_method_call;
pub mod narrow_identical_with_consecutive;
pub mod specific_assert_internal_type;
pub mod ticket_annotation_to_attribute;
pub mod use_specific_with_method;
