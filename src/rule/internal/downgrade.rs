//! Helpers shared by the rules that rewrite newer PHP into code that runs on
//! an older version.

mod argument;
mod arrayloop;
mod binaryoperation;
mod boolproperty;
mod closure;
mod expression;
mod r#final;
mod functionexists;
mod functiontype;
mod jsonconst;
mod mixedarraydoctype;
mod modifier;
mod objectclass;
mod propertytype;
mod readonlyclass;
mod reflection;
mod resourcereturn;
mod returntypewillchange;
mod scope;
mod slot;
mod snippet;
mod statement;
mod template;
mod topexpressions;
mod trailingcomma;
mod trycontext;
mod typedeclaration;
mod typedoc;
mod uniontypedoc;
mod vardoc;
mod writtenorderdoctype;

pub use argument::{argument, argument_position, global_call, global_call_mut};
pub use arrayloop::{ArrayLoop, rewrite_array_loops};
pub use binaryoperation::is_binary_operation;
pub use boolproperty::bool_properties;
pub use closure::use_variables;
pub use expression::{
    Parent, lead_with_space, replace_expression, replace_with_parent, source, substitute, whitespace,
};
pub use r#final::{add_final_tag, remove_final_modifier};
pub use functionexists::function_exists_guarded;
pub use functiontype::{FunctionLike, each_function_like, remove_param_type, set_param_type};
pub use jsonconst::{clean_flags, defined_guarded, has_constant, is_constant, remove_constants};
pub use mixedarraydoctype::{is_native_type_keyword, mixed_array_doc_type};
pub use modifier::remove_modifier;
pub use objectclass::exact_class;
pub use propertytype::{each_class_property, move_property_type_to_doc};
pub use readonlyclass::downgrade_readonly_class;
pub use reflection::is_instance;
pub use resourcereturn::resource_return_to_object;
pub use returntypewillchange::needs_return_type_will_change;
pub use scope::{counted_name, is_function_like, safe_scope, scopes, variable, variable_names};
pub use slot::{each_slot, line_indentation, uses_variable};
pub use snippet::{reindented_source, statements_replacing};
pub use statement::{place_before, statements_after, take_close_tag};
pub use template::{expression, statements};
pub use topexpressions::{top_expressions, top_expressions_mut};
pub use trailingcomma::remove_trailing_comma;
pub use trycontext::in_try_block;
pub use typedeclaration::move_type_to_doc;
pub use typedoc::{add_doc_tag, has_param, has_return, has_var, sorted_doc_type};
pub use uniontypedoc::{add_return_type_will_change, nullable_of, parse_type, union_doc};
pub use vardoc::document_var;
pub use writtenorderdoctype::written_order_doc_type;

/// A stable identity of a node, the address of the struct it points to.
pub use super::inarraychain::node_id;
