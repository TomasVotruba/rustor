//! Knows the return types PHP 8 native functions declare.

use php_parser::ast::Node;

use super::callarg::{is_first_class_callable, string_value};
use super::funccall::{is_constant, single_name_part};
use super::nodeutil::{identifier_name, text};

mod bools;
mod constants;
mod method_items;
mod methods;
mod parameters;
mod php80;
mod pure;
mod returns;
mod signatures;

/// Built-ins taking an array by reference at the first argument and leaving it an array.
pub const ARRAY_KEEPING_FUNCTIONS: [&str; 20] = [
    "array_multisort",
    "array_pop",
    "array_push",
    "array_shift",
    "array_splice",
    "array_unshift",
    "array_walk",
    "array_walk_recursive",
    "arsort",
    "asort",
    "krsort",
    "ksort",
    "natcasesort",
    "natsort",
    "rsort",
    "shuffle",
    "sort",
    "uasort",
    "uksort",
    "usort",
];

/// The single non-bool return type a known native function's PHP 8.0+
/// signature declares, by lowercased name.
fn return_type_of(name: &str) -> Option<&'static str> {
    let type_name = match name {
        "array_push"
        | "array_unshift"
        | "count"
        | "crc32"
        | "func_num_args"
        | "intdiv"
        | "intval"
        | "iterator_count"
        | "levenshtein"
        | "mb_strlen"
        | "memory_get_peak_usage"
        | "memory_get_usage"
        | "mt_getrandmax"
        | "mt_rand"
        | "ord"
        | "rand"
        | "random_int"
        | "similar_text"
        | "sizeof"
        | "spl_object_id"
        | "strcasecmp"
        | "strcmp"
        | "strlen"
        | "strnatcasecmp"
        | "strnatcmp"
        | "strncasecmp"
        | "strncmp"
        | "substr_count"
        | "time" => "int",
        "acos" | "asin" | "atan" | "atan2" | "ceil" | "cos" | "cosh" | "deg2rad" | "exp" | "expm1" | "fdiv"
        | "floatval" | "floor" | "fmod" | "hypot" | "lcg_value" | "log" | "log10" | "log1p" | "pi" | "rad2deg"
        | "round" | "sin" | "sinh" | "sqrt" | "tan" | "tanh" => "float",
        "addcslashes"
        | "addslashes"
        | "base64_encode"
        | "basename"
        | "bin2hex"
        | "chr"
        | "chunk_split"
        | "date"
        | "decbin"
        | "dechex"
        | "decoct"
        | "dirname"
        | "get_called_class"
        | "get_debug_type"
        | "gettype"
        | "gmdate"
        | "hash"
        | "html_entity_decode"
        | "htmlentities"
        | "htmlspecialchars"
        | "htmlspecialchars_decode"
        | "http_build_query"
        | "implode"
        | "join"
        | "lcfirst"
        | "ltrim"
        | "mb_strimwidth"
        | "mb_substr"
        | "md5"
        | "nl2br"
        | "number_format"
        | "preg_quote"
        | "quotemeta"
        | "rawurldecode"
        | "rawurlencode"
        | "rtrim"
        | "serialize"
        | "sha1"
        | "spl_object_hash"
        | "sprintf"
        | "str_pad"
        | "str_repeat"
        | "str_rot13"
        | "str_shuffle"
        | "strip_tags"
        | "stripcslashes"
        | "stripslashes"
        | "strrev"
        | "strtolower"
        | "strtoupper"
        | "strval"
        | "substr"
        | "sys_get_temp_dir"
        | "trim"
        | "ucfirst"
        | "ucwords"
        | "uniqid"
        | "urldecode"
        | "urlencode"
        | "vsprintf"
        | "wordwrap" => "string",
        "array_change_key_case"
        | "array_chunk"
        | "array_column"
        | "array_combine"
        | "array_count_values"
        | "array_diff"
        | "array_diff_assoc"
        | "array_diff_key"
        | "array_fill"
        | "array_fill_keys"
        | "array_filter"
        | "array_flip"
        | "array_intersect"
        | "array_intersect_assoc"
        | "array_intersect_key"
        | "array_keys"
        | "array_map"
        | "array_merge"
        | "array_merge_recursive"
        | "array_pad"
        | "array_replace"
        | "array_replace_recursive"
        | "array_reverse"
        | "array_slice"
        | "array_splice"
        | "array_unique"
        | "array_values"
        | "compact"
        | "explode"
        | "func_get_args"
        | "get_class_methods"
        | "get_object_vars"
        | "iterator_to_array"
        | "range"
        | "str_getcsv"
        | "str_split" => "array",
        _ => return None,
    };
    Some(type_name)
}

/// The return type a known native function declares in its PHP 8.0+
/// signature, by name, case ignored.
pub fn named_return_type(name: &str) -> Option<&'static str> {
    return_type_of(&name.to_ascii_lowercase())
}

/// The return type a call to a known native function declares in its PHP 8.0+
/// signature.
pub fn return_type(expr: &Node<'_>) -> Option<&'static str> {
    let Node::ExprFunctionCall(call) = expr else {
        return None;
    };
    // a namespaced name is some other function
    let part = single_name_part(call.function.as_ref())?;
    let name = text(part.value).to_ascii_lowercase();
    if name == "version_compare" {
        return version_compare_type(call.args.as_deref().unwrap_or_default());
    }
    if name == "pathinfo" {
        return pathinfo_type(call.args.as_deref().unwrap_or_default());
    }
    if name == "str_word_count" {
        return str_word_count_type(call.args.as_deref().unwrap_or_default());
    }
    let type_name = return_type_of(&name)?;
    // `strlen(...)` is a first-class callable, yielding a Closure rather than a call result
    if is_first_class_callable(call.args.as_deref().unwrap_or_default()) {
        return None;
    }
    Some(type_name)
}

/// Types `version_compare()` as PHPStan does: `int` with two arguments, `bool`
/// with a third one naming a valid operator.
fn version_compare_type(args: &[Node<'_>]) -> Option<&'static str> {
    match positional(args)?[..] {
        [_, _] => Some("int"),
        [_, _, operator] => {
            let operator = string_value(operator)?;
            [
                "<", "lt", "<=", "le", ">", "gt", ">=", "ge", "==", "eq", "!=", "<>", "ne",
            ]
            .iter()
            .any(|valid| valid.as_bytes() == operator.as_slice())
            .then_some("bool")
        }
        _ => None,
    }
}

/// Types `pathinfo()` as PHPStan does: `string` with a flag naming one path
/// part, the union otherwise.
fn pathinfo_type(args: &[Node<'_>]) -> Option<&'static str> {
    let [_, flag] = positional(args)?[..] else {
        return None;
    };
    [
        "PATHINFO_DIRNAME",
        "PATHINFO_BASENAME",
        "PATHINFO_EXTENSION",
        "PATHINFO_FILENAME",
    ]
    .iter()
    .any(|name| is_constant(flag, name))
    .then_some("string")
}

/// Types `var_export()`, `print_r()` and `highlight_string()` by their `$return` flag, as PHPStan's stubs do:
/// `string` when it is `true`, what printing gives when it is another literal or left out, both otherwise.
pub fn printing_type(expr: &Node<'_>) -> Option<&'static str> {
    let Node::ExprFunctionCall(call) = expr else {
        return None;
    };
    let name = text(single_name_part(call.function.as_ref())?.value).to_ascii_lowercase();
    let printed = match name.as_str() {
        "var_export" => "null",
        "print_r" | "highlight_string" => "true",
        _ => return None,
    };
    let mut flag = None;
    for (position, argument) in call.args.iter().flatten().enumerate() {
        let Node::Argument(argument) = argument else {
            return None;
        };
        if argument.variadic_tkn.is_some() || argument.placeholder_tkn.is_some() {
            return None;
        }
        let named = argument.name.as_ref().map(|name| identifier_name(Some(name)));
        if named.map_or(position == 1, |name| name == Some("return")) {
            flag = Some(argument.expr.as_ref()?);
        }
    }
    let Some(flag) = flag else {
        return Some(printed);
    };
    if is_constant(flag, "true") {
        return Some("string");
    }
    let literal = is_constant(flag, "false")
        || is_constant(flag, "null")
        || matches!(
            flag,
            Node::ScalarLnumber(_) | Node::ScalarDnumber(_) | Node::ScalarString(_)
        );
    Some(match (literal, printed) {
        (true, _) => printed,
        (false, "null") => "?string",
        (false, _) => "string|true",
    })
}

/// The positional arguments, None when one is named, unpacked or a placeholder.
fn positional<'t, 'a>(args: &'t [Node<'a>]) -> Option<Vec<&'t Node<'a>>> {
    args.iter()
        .map(|argument| match argument {
            Node::Argument(argument)
                if argument.name.is_none() && argument.variadic_tkn.is_none() && argument.placeholder_tkn.is_none() =>
            {
                argument.expr.as_ref()
            }
            _ => None,
        })
        .collect()
}

/// Types a strict `base64_decode()` of a string that is not a literal, whose validity PHPStan would check, as
/// `string|false`. PHPStan types a call that is not strict as `string`, a local holding it by the native
/// `string|false`, so that one is left out.
fn base64_decode_type(args: &[Node<'_>]) -> Option<&'static str> {
    match positional(args)?[..] {
        [subject, strict] if is_constant(strict, "true") && string_value(subject).is_none() => Some("string|false"),
        _ => None,
    }
}

/// Whether the flags of a `json_encode()` call, second or named, are `JSON_THROW_ON_ERROR` or a `|` of it, so it
/// gives no false, as PHPStan reads it.
fn throws_on_json_error(args: &[Node<'_>]) -> bool {
    fn contains(flags: &Node<'_>) -> bool {
        match flags {
            Node::ExprBinaryBitwiseOr(or) => {
                or.left.as_ref().is_some_and(contains) || or.right.as_ref().is_some_and(contains)
            }
            _ => is_constant(flags, "JSON_THROW_ON_ERROR"),
        }
    }
    let flags = args.iter().enumerate().find_map(|(position, argument)| match argument {
        Node::Argument(argument) if argument.variadic_tkn.is_none() && argument.placeholder_tkn.is_none() => {
            let named = argument.name.as_ref().map(|name| identifier_name(Some(name)));
            (named.map_or(position == 1, |name| name == Some("flags"))).then_some(argument.expr.as_ref()?)
        }
        _ => None,
    });
    flags.is_some_and(contains)
}

/// Whether the node calls `json_encode()` throwing on error, which PHPStan types as `string` once returned on its own,
/// but by its native `string|false` in a local, a ternary or a union.
pub fn is_json_encode_throwing(expr: &Node<'_>) -> bool {
    let Node::ExprFunctionCall(call) = expr else {
        return false;
    };
    single_name_part(call.function.as_ref()).is_some_and(|part| text(part.value).eq_ignore_ascii_case("json_encode"))
        && throws_on_json_error(call.args.as_deref().unwrap_or_default())
}

/// Types `str_word_count()` as PHPStan does: `int` for the word count, by default or with the format 0.
fn str_word_count_type(args: &[Node<'_>]) -> Option<&'static str> {
    let is_zero = |format: &Node<'_>| matches!(format, Node::ScalarLnumber(int) if text(int.value) == "0");
    match positional(args)?[..] {
        [_] => Some("int"),
        [_, format] | [_, format, _] if is_zero(format) => Some("int"),
        _ => None,
    }
}

/// Native functions, lowercased, whose PHP 8 return type holds both string and array.
const STRING_OR_ARRAY_FUNCTIONS: &[&str] = &[
    "mb_convert_encoding",
    "parse_url",
    "preg_replace",
    "preg_replace_callback",
    "preg_replace_callback_array",
    "str_ireplace",
    "str_replace",
    "substr_replace",
];

/// Whether the node calls a native function PHPStan reads natively as a string or an array, whatever its arguments:
/// joined to a string, it is no string.
pub fn returns_string_or_array(expr: &Node<'_>) -> bool {
    let Node::ExprFunctionCall(call) = expr else {
        return false;
    };
    single_name_part(call.function.as_ref()).is_some_and(|part| {
        let name = text(part.value).to_ascii_lowercase();
        STRING_OR_ARRAY_FUNCTIONS.contains(&name.as_str()) || (name == "pathinfo" && return_type(expr).is_none())
    })
}

/// Whether the node calls `preg_split()`, whose items PHPStan reads natively as a string or the pair of
/// `PREG_SPLIT_OFFSET_CAPTURE`, whatever the flags.
pub fn returns_split_list(expr: &Node<'_>) -> bool {
    matches!(expr, Node::ExprFunctionCall(call)
        if single_name_part(call.function.as_ref()).is_some_and(|part| text(part.value).eq_ignore_ascii_case("preg_split")))
}

/// Whether the node calls a native function returning a list of strings, whose every item is a string:
/// `explode()`, `str_split()` and `mb_str_split()`.
pub fn returns_string_list(expr: &Node<'_>) -> bool {
    let Node::ExprFunctionCall(call) = expr else {
        return false;
    };
    let Some(part) = single_name_part(call.function.as_ref()) else {
        return false;
    };
    ["explode", "str_split", "mb_str_split"]
        .iter()
        .any(|name| text(part.value).eq_ignore_ascii_case(name))
        && positional(call.args.as_deref().unwrap_or_default()).is_some_and(|args| !args.is_empty())
}

/// The union a known native function's PHP 8.0+ signature declares, members
/// in the order Rector prints them, by lowercased name.
fn union_return_type_of(name: &str) -> Option<&'static str> {
    let type_name = match name {
        "abs" => "float|int",
        "apcu_dec" | "apcu_inc" => "false|int",
        "file_get_contents" | "json_encode" | "ob_get_clean" | "ob_get_contents" | "realpath" | "zstd_compress" => {
            "string|false"
        }
        "pathinfo" => "array|string",
        "preg_split" => "array|false",
        "strpos" | "strrpos" => "int|false",
        "time_nanosleep" => "array|bool",
        _ => return None,
    };
    Some(type_name)
}

/// Like [`return_type`], for the functions declaring a union instead.
pub fn union_return_type(expr: &Node<'_>) -> Option<&'static str> {
    let Node::ExprFunctionCall(call) = expr else {
        return None;
    };
    let part = single_name_part(call.function.as_ref())?;
    let name = text(part.value).to_ascii_lowercase();
    if name == "base64_decode" {
        return base64_decode_type(call.args.as_deref().unwrap_or_default());
    }
    let type_name = union_return_type_of(&name)?;
    // `strpos(...)` is a first-class callable and `strpos(?)` a partial application
    let closure = call.args.iter().flatten().any(|argument| {
        matches!(argument, Node::Argument(argument)
            if argument.placeholder_tkn.is_some() || (argument.variadic_tkn.is_some() && argument.expr.is_none()))
    });
    (!closure).then_some(type_name)
}

/// The type of a call giving back what it replaces in, whatever the subject is. PHPStan reads it so once the call is
/// assigned or part of another expression; returned on its own, the call is typed by its subject.
pub fn replacing_return_type(expr: &Node<'_>) -> Option<&'static str> {
    let Node::ExprFunctionCall(call) = expr else {
        return None;
    };
    let name = text(single_name_part(call.function.as_ref())?.value).to_ascii_lowercase();
    let type_name = match name.as_str() {
        "str_ireplace" | "str_replace" | "substr_replace" => "string|array",
        "preg_filter" | "preg_replace" | "preg_replace_callback" | "preg_replace_callback_array" => "string|array|null",
        "mb_convert_encoding" => "string|array|false",
        "strtr" => "string",
        _ => return None,
    };
    (!is_first_class_callable(call.args.as_deref().unwrap_or_default())).then_some(type_name)
}

/// Whether a native function of the name always returns bool.
pub fn returns_bool(name: &str) -> bool {
    bools::BOOL_FUNCTIONS
        .binary_search(&name.to_lowercase().as_str())
        .is_ok()
}

/// Whether expr calls a native function that always returns bool.
pub fn is_bool_call(expr: &Node<'_>) -> bool {
    let Node::ExprFunctionCall(call) = expr else {
        return false;
    };
    // a namespaced name is some other function
    let Some(part) = single_name_part(call.function.as_ref()) else {
        return false;
    };
    if bools::BOOL_FUNCTIONS
        .binary_search(&text(part.value).to_lowercase().as_str())
        .is_err()
    {
        return false;
    }
    // `in_array(...)` is a first-class callable, yielding a Closure rather than a call result
    !call.args.iter().flatten().any(|argument| {
        matches!(argument, Node::Argument(argument) if argument.variadic_tkn.is_some() && argument.expr.is_none())
    })
}

/// Like [`return_type`] and [`union_return_type`], for every other native function whose type does not depend on its
/// arguments; may be nullable, as `?string`, or `mixed`.
pub fn call_return_type(expr: &Node<'_>) -> Option<&'static str> {
    let Node::ExprFunctionCall(call) = expr else {
        return None;
    };
    let name = text(single_name_part(call.function.as_ref())?.value).to_ascii_lowercase();
    let index = returns::CALL_RETURNS
        .binary_search_by(|(known, _)| (*known).cmp(name.as_str()))
        .ok()?;
    // `strtr(...)` is a first-class callable and `strtr(?)` a partial application
    let closure = call.args.iter().flatten().any(|argument| {
        matches!(argument, Node::Argument(argument)
            if argument.placeholder_tkn.is_some() || (argument.variadic_tkn.is_some() && argument.expr.is_none()))
    });
    (!closure).then_some(returns::CALL_RETURNS[index].1)
}

/// The return types native classes' PHP 8.0+ methods declare, by lowercased
/// fully qualified class name and lowercased method name. An override may only
/// narrow its return type, so the declared one holds for any object of the class.
fn method_return_type_of(class_name: &str, method_name: &str) -> Option<&'static str> {
    match class_name {
        "datetimeinterface" | "datetime" | "datetimeimmutable" => match method_name {
            "format" => Some("string"),
            "getoffset" | "gettimestamp" => Some("int"),
            _ => None,
        },
        "reflectionfunction" | "reflectionmethod" => match method_name {
            "getnumberofparameters" | "getnumberofrequiredparameters" => Some("int"),
            _ => None,
        },
        "simplexmlelement" => match method_name {
            "getname" => Some("string"),
            _ => None,
        },
        "splfileinfo" => match method_name {
            "getbasename" | "getextension" | "getfilename" | "getpath" | "getpathname" => Some("string"),
            "isdir" | "isexecutable" | "isfile" | "islink" | "isreadable" | "iswritable" => Some("bool"),
            _ => None,
        },
        _ => None,
    }
}

/// The type a native class's method declares.
pub fn method_return_type(class_name: &str, method_name: &str) -> Option<&'static str> {
    let class_name = class_name.strip_prefix('\\').unwrap_or(class_name).to_lowercase();
    let method_name = method_name.to_lowercase();
    method_return_type_of(&class_name, &method_name).or_else(|| {
        let index = methods::METHOD_RETURNS
            .binary_search_by(|(class, method, _)| (*class, *method).cmp(&(class_name.as_str(), method_name.as_str())))
            .ok()?;
        Some(methods::METHOD_RETURNS[index].2)
    })
}

/// The array a native function returns as PHPStan's function map documents it beyond the native `array`, items read
/// by their native type: debug_backtrace() gives a list of frames, stream_get_meta_data() a shape of string keys.
pub fn documented_return_type(name: &str) -> Option<&'static str> {
    let name = name.trim_start_matches('\\');
    if name.eq_ignore_ascii_case("debug_backtrace") {
        Some("list<array>")
    } else if name.eq_ignore_ascii_case("stream_get_meta_data") {
        Some("array<string, mixed>")
    } else {
        None
    }
}

/// The declared type of the items of the array a native class's method returns, as Rector reads them.
pub fn method_array_items(class_name: &str, method_name: &str) -> Option<&'static str> {
    let class_name = class_name.strip_prefix('\\').unwrap_or(class_name).to_lowercase();
    let method_name = method_name.to_lowercase();
    let index = method_items::METHOD_ITEMS
        .binary_search_by(|(class, method, _)| (*class, *method).cmp(&(class_name.as_str(), method_name.as_str())))
        .ok()?;
    Some(method_items::METHOD_ITEMS[index].2)
}

/// The item class of the array a native class's method returns when it does
/// not fail; it returns false or null on failure besides the array, as
/// PHPStan's function map types `SimpleXMLElement::xpath()`.
pub fn method_array_item_type(class_name: &str, method_name: &str) -> Option<&'static str> {
    let class_name = class_name.strip_prefix('\\').unwrap_or(class_name).to_lowercase();
    (class_name == "simplexmlelement" && method_name.eq_ignore_ascii_case("xpath")).then_some("SimpleXMLElement")
}

/// What reco knows of a native function's parameters.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Function {
    /// Set when a parameter is passed by reference.
    pub takes_by_reference: bool,
    /// Set when a parameter is a plain callable, which PHPStan reads as one
    /// taking any number of arguments.
    pub takes_variadic_callable: bool,
}

/// Whether PHP 8.0 changed the return type of the native function of a name, case ignored, e.g. `substr()`
/// that returned false before.
pub fn return_changed_in_php80(name: &str) -> bool {
    let name = name.strip_prefix('\\').unwrap_or(name).to_lowercase();
    php80::PHP80_CHANGED_RETURNS
        .binary_search_by(|known| known.as_bytes().cmp(name.as_bytes()))
        .is_ok()
}

/// Whether the node is a call to a native function whose return type PHP 8.0 changed.
pub fn call_return_changed_in_php80(expr: &Node<'_>) -> bool {
    let Node::ExprFunctionCall(call) = expr else {
        return false;
    };
    single_name_part(call.function.as_ref()).is_some_and(|part| return_changed_in_php80(text(part.value)))
}

/// Whether PHPStan knows the native function of a name, case ignored, to have no side effects.
pub fn has_no_side_effects(name: &str) -> bool {
    let name = name.strip_prefix('\\').unwrap_or(name).to_lowercase();
    pure::PURE_FUNCTIONS.binary_search(&name.as_str()).is_ok()
}

/// The native function of a name, matched case-insensitively with any leading
/// backslash dropped.
pub fn lookup(name: &str) -> Option<Function> {
    let name = name.strip_prefix('\\').unwrap_or(name).to_lowercase();
    let index = signatures::FUNCTION_SIGNATURES
        .binary_search_by(|(known, _)| known.as_bytes().cmp(name.as_bytes()))
        .ok()?;
    let flags = signatures::FUNCTION_SIGNATURES[index].1;
    Some(Function {
        takes_by_reference: flags & 1 != 0,
        takes_variadic_callable: flags & 2 != 0,
    })
}

/// One parameter of a native function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Parameter {
    pub name: &'static str,
    pub by_reference: bool,
    pub variadic: bool,
}

/// The parameters of the native function of a name, matched like [`lookup`].
pub fn parameters(name: &str) -> Option<std::vec::Vec<Parameter>> {
    let name = name.strip_prefix('\\').unwrap_or(name).to_lowercase();
    let index = parameters::FUNCTION_PARAMETERS
        .binary_search_by(|(known, _)| known.as_bytes().cmp(name.as_bytes()))
        .ok()?;
    let found = parameters::FUNCTION_PARAMETERS[index].1.iter().map(|encoded| {
        let (by_reference, rest) = match encoded.strip_prefix('&') {
            Some(rest) => (true, rest),
            None => (false, *encoded),
        };
        let (variadic, name) = match rest.strip_prefix("...") {
            Some(name) => (true, name),
            None => (false, rest),
        };
        Parameter {
            name,
            by_reference,
            variadic,
        }
    });
    Some(found.collect())
}

/// The type of a constant of PHP or a bundled extension, as Rector reads it. An unqualified name in a namespace falls
/// back to the global constant.
pub fn constant_type(name: &str) -> Option<&'static str> {
    let name = name.trim_start_matches('\\');
    let lookup = |name: &str| {
        constants::CONSTANT_TYPES
            .binary_search_by(|(known, _)| known.as_bytes().cmp(name.as_bytes()))
            .ok()
            .map(|index| constants::CONSTANT_TYPES[index].1)
    };
    lookup(name).or_else(|| lookup(name.rsplit('\\').next()?))
}

#[cfg(test)]
mod tests {
    #[test]
    fn bool_functions_are_sorted() {
        assert!(super::bools::BOOL_FUNCTIONS.windows(2).all(|pair| pair[0] < pair[1]));
    }

    use super::{
        Function, Parameter, call_return_type, constant_type, is_json_encode_throwing, lookup, parameters, return_type,
        returns_string_list, union_return_type,
    };
    use crate::testing::with_expression;

    #[test]
    fn lists_native_parameters() {
        let preg_match = parameters("\\PREG_MATCH").expect("known function");
        assert_eq!(preg_match.len(), 5);
        assert_eq!(
            preg_match[2],
            Parameter {
                name: "matches",
                by_reference: true,
                variadic: false
            }
        );
        assert!(parameters("sprintf").is_some_and(|sprintf| sprintf[1].variadic));
        assert_eq!(parameters("unknown_function"), None);
    }

    #[test]
    fn knows_functions_declared_only_in_phpstan_stubs() {
        let preg_replace = parameters("preg_replace").expect("known function");
        assert_eq!(preg_replace.len(), 5);
        assert!(preg_replace[4].by_reference);
        assert!(!preg_replace[2].by_reference);
        assert_eq!(
            lookup("preg_filter"),
            Some(Function {
                takes_by_reference: true,
                takes_variadic_callable: false
            })
        );
        assert!(lookup("unlink").is_some());
    }

    #[test]
    fn maps_native_calls() {
        for (expression, expected) in [
            ("strlen($a)", Some("int")),
            ("\\STRLEN($a)", Some("int")),
            ("round($a)", Some("float")),
            ("sprintf('%s', $a)", Some("string")),
            ("array_map($f, $a)", Some("array")),
            ("strlen(...)", None),
            ("version_compare($a, $b)", Some("int")),
            ("version_compare($a, $b, '>=')", Some("bool")),
            ("version_compare($a, $b, $operator)", None),
            ("version_compare($a, $b, 'after')", None),
            ("version_compare(...$versions)", None),
            ("version_compare(...)", None),
            ("Foo\\strlen($a)", None),
            ("in_array($a, $b)", None),
            ("strpos($a, $b)", None),
            ("pathinfo($p, PATHINFO_FILENAME)", Some("string")),
            ("\\PATHINFO($p, \\PATHINFO_EXTENSION)", Some("string")),
            ("pathinfo($p)", None),
            ("pathinfo($p, PATHINFO_ALL)", None),
            ("pathinfo($p, $flags)", None),
            ("pathinfo(path: $p, flags: PATHINFO_DIRNAME)", None),
            ("$f($a)", None),
            ("$a->strlen($b)", None),
            ("str_word_count($s)", Some("int")),
            ("str_word_count($s, 0, 'ab')", Some("int")),
            ("str_word_count($s, 1)", None),
            ("str_word_count($s, $format)", None),
            ("str_word_count(...)", None),
            ("base64_decode($s)", None),
        ] {
            assert_eq!(with_expression(expression, return_type), expected, "{expression}");
        }
    }

    #[test]
    fn types_a_strict_base64_decode_by_its_argument() {
        for (expression, expected) in [
            ("base64_decode($s, true)", Some("string|false")),
            ("\\BASE64_DECODE($s, \\true)", Some("string|false")),
            ("base64_decode('YQ==', true)", None),
            ("base64_decode($s, false)", None),
            ("base64_decode($s, $strict)", None),
            ("base64_decode($s)", None),
            ("base64_decode(string: $s, strict: true)", None),
        ] {
            assert_eq!(with_expression(expression, union_return_type), expected, "{expression}");
        }
    }

    #[test]
    fn tells_a_json_encode_throwing_on_error() {
        for (expression, expected) in [
            ("json_encode($a)", false),
            ("json_encode($a, JSON_PRETTY_PRINT)", false),
            ("json_encode($a, JSON_THROW_ON_ERROR)", true),
            ("json_encode($a, JSON_PRETTY_PRINT | \\JSON_THROW_ON_ERROR)", true),
            (
                "json_encode($a, flags: JSON_UNESCAPED_SLASHES | JSON_THROW_ON_ERROR)",
                true,
            ),
            ("json_encode($a, $flags)", false),
            ("json_decode($a, true, 512, JSON_THROW_ON_ERROR)", false),
        ] {
            assert_eq!(
                with_expression(expression, is_json_encode_throwing),
                expected,
                "{expression}"
            );
        }
    }

    #[test]
    fn knows_the_functions_of_the_php_8_stubs() {
        for (expression, expected) in [
            ("mb_convert_case($s, MB_CASE_TITLE)", Some("string")),
            ("mb_str_pad($s, 10)", Some("string")),
            ("finfo_file($finfo, $path)", Some("string|false")),
            ("date_create($time)", Some(r"\DateTime|false")),
        ] {
            assert_eq!(with_expression(expression, call_return_type), expected, "{expression}");
        }
        // of an extension the generating PHP lacks, from PHPStan's function map
        assert_eq!(
            with_expression("\\lzf_compress($data)", call_return_type),
            Some("string")
        );
        assert!(lookup("mb_convert_case").is_some());
        assert!(parameters("html_entity_decode").is_some());
        // language constructs to the parser
        assert_eq!(lookup("exit"), None);
        assert_eq!(lookup("die"), None);
    }

    #[test]
    fn tells_the_calls_returning_a_list_of_strings() {
        for (expression, expected) in [
            ("explode(',', $s)", true),
            ("\\EXPLODE(',', $s, 2)", true),
            ("str_split($s)", true),
            ("mb_str_split($s)", true),
            ("explode(...)", false),
            ("preg_split('/,/', $s)", false),
            ("App\\explode(',', $s)", false),
        ] {
            assert_eq!(
                with_expression(expression, returns_string_list),
                expected,
                "{expression}"
            );
        }
    }

    #[test]
    fn looks_up_native_functions() {
        assert_eq!(lookup("strlen"), Some(Function::default()));
        assert_eq!(lookup(r"\STRLEN"), Some(Function::default()));
        assert_eq!(
            lookup("reset"),
            Some(Function {
                takes_by_reference: true,
                ..Function::default()
            })
        );
        assert_eq!(
            lookup("call_user_func"),
            Some(Function {
                takes_variadic_callable: true,
                ..Function::default()
            })
        );
        assert_eq!(lookup("unknown_function"), None);
    }

    #[test]
    fn reads_a_constant_type_from_the_generated_table() {
        assert_eq!(constant_type("PHP_EOL"), Some("string"));
        assert_eq!(constant_type("\\PHP_INT_MAX"), Some("int"));
        assert_eq!(constant_type(r"App\M_PI"), Some("float"));
        assert_eq!(constant_type(r"Dom\HIERARCHY_REQUEST_ERR"), Some("int"));
        assert_eq!(constant_type("php_eol"), None);
        assert_eq!(constant_type("SOME_UNKNOWN_CONSTANT"), None);
    }

    #[test]
    fn reads_a_built_in_method_return_type_from_the_generated_table() {
        assert_eq!(
            Some("string|false"),
            super::method_return_type("\\NumberFormatter", "format")
        );
        assert_eq!(Some("array"), super::method_return_type("arrayobject", "GETARRAYCOPY"));
        assert_eq!(None, super::method_return_type("ArrayObject", "missing"));
    }
}
