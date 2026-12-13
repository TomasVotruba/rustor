//! The analysis and node building shared by the rules ported from rector-symfony.

mod addimplements;
mod ancestor;
mod annotation;
mod argument;
mod argumentvalue;
mod array;
mod autowirednarrow;
mod boolconstant;
mod calltype;
mod command;
mod configclosure;
mod constexpr;
mod constructorinjection;
mod controller;
mod datamapper;
mod defaultscall;
mod eventdispatcher;
mod fluentcall;
mod form;
mod gettertoproperty;
mod implements;
mod injectionrule;
mod instance;
mod listappend;
mod logoutsubscriber;
mod magicflags;
mod messenger;
mod name;
mod newinstance;
mod objecttype;
mod optionitem;
mod parse;
mod receiver;
mod rememberme;
mod route;
mod security;
mod servicefunction;
mod snippet;
mod source;
mod statements;
mod statuscode;
mod subscriber;

pub use addimplements::add_implements;
pub use ancestor::declared_by_ancestor;
pub use annotation::{
    SENSIO_METHOD_CLASS, SENSIO_ROUTE_CLASS, SYMFONY_ROUTE_CLASS, append_lines, is_annotation_of, print_annotation,
    without_key,
};
pub use argument::{append_argument, plain_arguments};
pub use argumentvalue::{
    class_constant, class_constant_class, constant, positional_argument, positional_argument_mut, replace_expr,
    string_or_class_value,
};
pub use array::{append_item, array_items, find_item, move_item_under, new_array_item, new_short_array, remove_item};
pub use autowirednarrow::{NarrowedType, narrow_autowired_parameters};
pub use boolconstant::bool_constant;
pub use calltype::{is_instance_of_through_calls, object_types};
pub use command::{AS_COMMAND_ATTRIBUTE, COMMAND_CLASS, is_command};
pub use configclosure::ConfigClosure;
pub use constexpr::is_constant_expression;
pub use constructorinjection::{
    ContainerLookups, Dependency, Injection, container_get_argument, container_gets, replace_container_gets,
    service_property_name, this_property_fetch,
};
pub use controller::{in_controller, is_controller, is_framework_controller};
pub use datamapper::new_property_path_data_mapper;
pub use defaultscall::add_defaults_call;
pub use eventdispatcher::{CONTRACTS_EVENT_DISPATCHER, is_event_dispatcher};
pub use fluentcall::{is_receiver_instance_of, remove_fluent_calls};
pub use form::{
    array_item_key, class_reference, form_type_class, is_collection_type, is_form_add_call, options_array,
    options_array_mut, rename_key, single_quoted_string,
};
pub use gettertoproperty::{PropertyByGetterByClass, getters_to_properties};
pub use implements::{implements_directly, remove_implements};
pub use injectionrule::{class_type_dependency, each_class, each_class_mut, inject_container_gets};
pub use instance::{PARAMETER_BAG_CLASS, REQUEST_CLASS, RESPONSE_CLASS, is_instance_of, is_parameter_bag, is_subtype};
pub use listappend::append_to_list;
pub use logoutsubscriber::{get_subscribed_events_method, implement_event_subscriber, member_indent, on_logout_method};
pub use magicflags::magic_flags;
pub use messenger::{
    AS_MESSAGE_HANDLER_ATTRIBUTE, MESSAGE_HANDLER_INTERFACE, MESSAGE_SUBSCRIBER_INTERFACE, add_as_message_handler,
};
pub use name::{is_class_name, is_identifier};
pub use newinstance::new_from_static_call;
pub use objecttype::{is_instance_of_across_assignments, local_assigned_values};
pub use optionitem::{append_option, lacks_option};
pub use parse::parse_statement;
pub use receiver::rename;
pub use rememberme::{
    REMEMBER_ME_DETAILS_CLASS, parent_construct_call, parent_construct_call_mut, user_fqcn_parent_construct_call,
};
pub use route::{Route, has_attribution, method_annotation_route, method_route};
pub use security::{IS_GRANTED_ATTRIBUTE, SECURITY_ATTRIBUTE, access_right, is_granted, security_expression};
pub use servicefunction::{REF_FUNCTION, SERVICE_FUNCTION, function_names, service_reference};
pub use snippet::{is_name, parse_parameter, set_leading, space};
pub use source::print_node;
pub use statements::{append_statement, statements, statements_mut};
pub use statuscode::status_code_constant;
pub use subscriber::EVENT_SUBSCRIBER_INTERFACE;
