//! Downgrade rules: rewrite newer PHP syntax and functions into code that runs on an older PHP version.

pub mod add_return_type_will_change_attribute;
pub mod arrow_function_to_anonymous_function;
pub mod class_on_object_to_get_class;
pub mod contravariant_argument_type;
pub mod covariant_return_type;
pub mod dom_node_child_nodes_foreach;
pub mod downgrade_abstract_private_method_in_trait;
pub mod downgrade_arbitrary_expressions_support;
pub mod downgrade_array_all;
pub mod downgrade_array_any;
pub mod downgrade_array_filter_nullable_callback;
pub mod downgrade_array_find;
pub mod downgrade_array_find_key;
pub mod downgrade_array_first_last;
pub mod downgrade_array_is_list;
pub mod downgrade_array_key_first_last;
pub mod downgrade_array_merge_call_without_arguments;
pub mod downgrade_array_spread;
pub mod downgrade_arrow_function_never_return_type;
pub mod downgrade_attribute_to_annotation;
pub mod downgrade_clamp;
pub mod downgrade_deprecated_attribute;
pub mod downgrade_dynamic_class_const_fetch;
pub mod downgrade_exit_named_argument;
