//! The parameters of the builtin functions typed `callable`, and the arguments bound to them.

use php_parser::ast::{ExprFunctionCall, Node};

use super::funccall::single_name_part;
use super::nodeutil::text;

/// Each builtin with the positions of its parameters typed `callable`, as
/// PHP 8.4 reflection gives them.
const CALLBACK_POSITIONS: [(&str, &[usize]); 31] = [
    ("array_all", &[1]),
    ("array_any", &[1]),
    ("array_filter", &[1]),
    ("array_find", &[1]),
    ("array_find_key", &[1]),
    ("array_map", &[0]),
    ("array_reduce", &[1]),
    ("array_walk", &[1]),
    ("array_walk_recursive", &[1]),
    ("call_user_func", &[0]),
    ("call_user_func_array", &[0]),
    ("forward_static_call", &[0]),
    ("forward_static_call_array", &[0]),
    ("header_register_callback", &[0]),
    ("iterator_apply", &[1]),
    ("libxml_set_external_entity_loader", &[0]),
    ("mb_ereg_replace_callback", &[1]),
    ("preg_replace_callback", &[1]),
    ("readline_callback_handler_install", &[1]),
    ("readline_completion_function", &[0]),
    ("register_shutdown_function", &[0]),
    ("register_tick_function", &[0]),
    ("session_set_save_handler", &[2, 3, 4, 5, 6, 7, 8]),
    ("set_error_handler", &[0]),
    ("set_exception_handler", &[0]),
    ("spl_autoload_register", &[0]),
    ("spl_autoload_unregister", &[0]),
    ("uasort", &[1]),
    ("uksort", &[1]),
    ("unregister_tick_function", &[0]),
    ("usort", &[1]),
];

/// The indexes of the arguments bound to the `callable` parameters of the builtin a call names.
pub fn callback_arguments(call: &ExprFunctionCall<'_>) -> Vec<usize> {
    let Some(part) = single_name_part(call.function.as_ref()) else {
        return Vec::new();
    };
    let function = text(part.value).to_lowercase();
    let arguments = call.args.as_deref().unwrap_or_default();
    CALLBACK_POSITIONS
        .iter()
        .find(|(name, _)| *name == function)
        .map_or(&[][..], |(_, positions)| *positions)
        .iter()
        .filter_map(|&position| callback_argument(arguments, position))
        .collect()
}

/// The position of the argument bound to the callback parameter: the
/// positional one at its position, or one named `callback`. A spread argument
/// before it hides which parameter it binds to.
fn callback_argument(arguments: &[Node<'_>], position: usize) -> Option<usize> {
    for (index, argument) in arguments.iter().enumerate() {
        let Node::Argument(argument) = argument else {
            return None;
        };
        if argument.variadic_tkn.is_some() || argument.ampersand_tkn.is_some() {
            return None;
        }
        if let Some(name) = &argument.name {
            if matches!(name, Node::Identifier(identifier) if text(identifier.value).eq_ignore_ascii_case("callback")) {
                return Some(index);
            }
            continue;
        }
        if index == position {
            return Some(index);
        }
    }
    None
}
