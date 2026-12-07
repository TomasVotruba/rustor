//! Doctrine rules: typed collections, attribute mapping and upgrades to newer ORM, DBAL and bundle APIs.

pub mod add_annotation_to_repository;
pub mod add_dependent_fixture_interface;
pub mod add_get_reference_type;
pub mod aggregation_builder_execute_to_get_aggregation;
pub mod arbitrary_join_with_to_on;
pub mod array_dim_fetch_assign_to_add_collection_call;
pub mod array_map_on_collection_to_array;
pub mod array_merge_on_collection_to_array;
pub mod array_offset_set_to_set_collection_call;
pub mod assert_null_on_collection_to_assert_empty;
pub mod assert_same_count_on_collection_to_assert_count;
pub mod cast_expr_to_string;
pub mod change_composite_expression_add_multiple_with_with;
pub mod collection_docblock_generic_type;
pub mod collection_getter_native_type;
pub mod collection_param_type_setter_to_collection_property;
pub mod collection_setter_param_native_type;
pub mod column_default_string_to_default_expression;
pub mod column_type_instance_to_type_name;
pub mod column_type_to_types_constant;
pub mod complete_param_docblock_from_setter_to_collection;
