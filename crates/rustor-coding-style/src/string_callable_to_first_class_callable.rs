//! Replaces a function name passed as a string callback to a builtin,
//! `array_map('trim', $items)`, with the first-class callable PHP 8.1 added,
//! `array_map(trim(...), $items)`, at each parameter of the builtin typed
//! `callable`. Inside a namespace the name is written fully qualified when the
//! namespace declares or imports a function of the same name. A `'Foo::bar'`
//! string names a static method and becomes `\Foo::bar(...)`.

use std::collections::HashSet;

use php_parser::ast::{
    Arena, Argument, ExprFunctionCall, ExprStaticCall, IntoNode, Name, NamePart, Node, ScalarString, Vec as ArenaVec,
};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, identifier, text};
use rustor_base::rule::internal::tokens::{self, Trivia};
use rustor_base::rule::internal::{funccall, nodewalk};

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

/// Functions acting on the scope of their caller, which neither form of
/// callback has.
const SCOPE_READING_FUNCTIONS: [&str; 8] = [
    "compact",
    "extract",
    "get_defined_vars",
    "func_get_args",
    "func_get_arg",
    "func_num_args",
    "assert",
    "parse_str",
];

/// Turns a string callback naming a function into a first-class callable.
#[derive(Default)]
pub struct StringCallableToFirstClassCallable {
    php_version: Option<Version>,
}

impl StringCallableToFirstClassCallable {
    pub fn with_version(php_version: Option<Version>) -> Self {
        StringCallableToFirstClassCallable { php_version }
    }
}

/// How a bare function name resolves where a callback sits.
struct Scope {
    namespaced: bool,
    /// The lowercased names a bare call would resolve to a namespaced or
    /// imported function rather than the global one
    shadowed: HashSet<String>,
}

impl Rule for StringCallableToFirstClassCallable {
    fn name(&self) -> &'static str {
        "string-callable-to-first-class-callable"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 1)))
        {
            return false;
        }
        let Node::Root(root) = root else {
            return false;
        };
        let Some(statements) = root.stmts.as_mut() else {
            return false;
        };
        let arena = context.arena;
        let mut changed = false;
        for (indices, scope) in regions(statements) {
            for index in indices {
                if let Some(statement) = statements.get_mut(index) {
                    nodewalk::inspect_mut(statement, &mut |child| {
                        if let Node::ExprFunctionCall(call) = child {
                            changed |= convert_callback(arena, call, &scope);
                        }
                        true
                    });
                }
            }
        }
        changed
    }
}

/// Splits the top-level statements into the runs sharing one namespace scope.
fn regions(statements: &[Node<'_>]) -> Vec<(Vec<usize>, Scope)> {
    let mut regions = Vec::new();
    let mut region = Vec::new();
    let mut namespaced = false;
    for (index, statement) in statements.iter().enumerate() {
        if let Node::StmtNamespace(namespace) = statement {
            regions.push((std::mem::take(&mut region), namespaced));
            namespaced = namespace.name.is_some();
            if namespace.stmts.is_some() {
                regions.push((vec![index], namespaced));
                namespaced = false;
            }
            continue;
        }
        region.push(index);
    }
    regions.push((region, namespaced));
    regions
        .into_iter()
        .map(|(indices, namespaced)| {
            let mut shadowed = HashSet::new();
            if namespaced {
                for &index in &indices {
                    collect_shadowed(&statements[index], &mut shadowed);
                }
            }
            (indices, Scope { namespaced, shadowed })
        })
        .collect()
}

/// Records the functions a namespace declares and the ones its `use function`
/// statements import, by the name a bare call would use.
fn collect_shadowed(node: &Node<'_>, shadowed: &mut HashSet<String>) {
    nodewalk::inspect(node, &mut |child| {
        match child {
            Node::StmtFunction(statement) => {
                if let Some(Node::Identifier(name)) = &statement.name {
                    shadowed.insert(text(name.value).to_lowercase());
                }
            }
            Node::StmtUseList(statement) => {
                for use_node in statement.uses.iter().flatten() {
                    record_function_import(use_node, is_function_type(statement.r#type.as_ref()), shadowed);
                }
            }
            Node::StmtGroupUseList(statement) => {
                for use_node in statement.uses.iter().flatten() {
                    record_function_import(use_node, is_function_type(statement.r#type.as_ref()), shadowed);
                }
            }
            _ => {}
        }
        true
    });
}

fn record_function_import(node: &Node<'_>, function_list: bool, shadowed: &mut HashSet<String>) {
    let Node::StmtUse(use_node) = node else {
        return;
    };
    if !function_list && !is_function_type(use_node.r#type.as_ref()) {
        return;
    }
    if let Some(Node::Identifier(alias)) = &use_node.alias {
        shadowed.insert(text(alias.value).to_lowercase());
        return;
    }
    if let Some(Node::Name(name)) = &use_node.r#use
        && let Some(Node::NamePart(last)) = name.parts.as_deref().unwrap_or_default().last()
    {
        shadowed.insert(text(last.value).to_lowercase());
    }
}

fn is_function_type(node: Option<&Node<'_>>) -> bool {
    matches!(node, Some(Node::Identifier(identifier)) if text(identifier.value).eq_ignore_ascii_case("function"))
}

fn convert_callback<'a>(arena: &'a Arena, call: &mut ExprFunctionCall<'a>, scope: &Scope) -> bool {
    let Some(part) = funccall::single_name_part(call.function.as_ref()) else {
        return false;
    };
    let function = text(part.value).to_lowercase();
    let Some(&(_, positions)) = CALLBACK_POSITIONS.iter().find(|(name, _)| *name == function) else {
        return false;
    };
    let mut changed = false;
    for &position in positions {
        if let Some(index) = callback_argument(call.args.as_deref().unwrap_or_default(), position) {
            changed |= convert_argument(arena, call, index, scope);
        }
    }
    changed
}

/// Turns the string at an argument index into a first-class callable.
fn convert_argument<'a>(arena: &'a Arena, call: &mut ExprFunctionCall<'a>, index: usize, scope: &Scope) -> bool {
    let Some(Node::Argument(argument)) = call.args.as_mut().and_then(|args| args.get_mut(index)) else {
        return false;
    };
    let Some(literal_node @ Node::ScalarString(literal)) = &argument.expr else {
        return false;
    };
    let Some(name) = callable_name(literal) else {
        return false;
    };
    // a comment on the string would be lost
    if nodewalk::token_comments(literal.string_tkn) != nodewalk::comment_text(literal_node) {
        return false;
    }
    let leading = literal.string_tkn.and_then(|token| token.free_floating);
    argument.expr = Some(match name.split_once("::") {
        Some((class_name, method_name)) => {
            static_first_class_callable(arena, class_name, method_name, scope.namespaced, leading)
        }
        None => {
            let shadowed = scope.shadowed.contains(&name.to_lowercase());
            first_class_callable(arena, &name, shadowed, leading)
        }
    });
    true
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

/// The function or `Class::method` a string literal names.
fn callable_name(literal: &ScalarString<'_>) -> Option<String> {
    let raw = text(literal.value);
    if literal.minus_tkn.is_some() || raw.len() < 2 {
        return None;
    }
    let inner = &raw[1..raw.len() - 1];
    let name = match raw.as_bytes()[0] {
        b'\'' => {
            if inner.contains("\\'") {
                return None;
            }
            inner.replace("\\\\", "\\")
        }
        b'"' => {
            if inner.contains(['\\', '$']) {
                return None;
            }
            inner.to_string()
        }
        _ => return None,
    };
    if let Some((class_name, method_name)) = name.split_once("::") {
        if !is_function_name(class_name) || !is_identifier(method_name) {
            return None;
        }
        let bare = class_name.strip_prefix('\\').unwrap_or(class_name).to_lowercase();
        if matches!(bare.as_str(), "self" | "parent" | "static") {
            return None;
        }
        return Some(name);
    }
    if !is_function_name(&name) {
        return None;
    }
    let bare = name.strip_prefix('\\').unwrap_or(&name).to_lowercase();
    if SCOPE_READING_FUNCTIONS.contains(&bare.as_str()) {
        return None;
    }
    Some(name)
}

/// Whether text matches `^[A-Za-z_\x80-\xff][A-Za-z0-9_\x80-\xff]*$`, read per
/// character as Go's regexp does.
fn is_identifier(text: &str) -> bool {
    let allowed = |character: char, first: bool| {
        character.is_ascii_alphabetic()
            || character == '_'
            || ('\u{80}'..='\u{ff}').contains(&character)
            || (!first && character.is_ascii_digit())
    };
    let mut characters = text.chars();
    characters.next().is_some_and(|first| allowed(first, true)) && characters.all(|character| allowed(character, false))
}

/// Whether text is an optionally root-qualified, backslash-separated run of
/// identifiers.
fn is_function_name(text: &str) -> bool {
    text.strip_prefix('\\').unwrap_or(text).split('\\').all(is_identifier)
}

fn first_class_callable<'a>(arena: &'a Arena, name: &str, shadowed: bool, leading: Trivia<'a>) -> Node<'a> {
    let fully_qualified = name.starts_with('\\') || shadowed || name.contains('\\');
    let mut args = ArenaVec::new_in(arena);
    args.push(placeholder_argument(arena));
    ExprFunctionCall {
        function: Some(callable_name_node(arena, name, fully_qualified, leading)),
        args: Some(args),
        ..Default::default()
    }
    .node(arena)
}

/// Builds `Class::method(...)`. A string names the class from the global
/// namespace, so inside a namespace it is fully qualified.
fn static_first_class_callable<'a>(
    arena: &'a Arena,
    class_name: &str,
    method_name: &str,
    namespaced: bool,
    leading: Trivia<'a>,
) -> Node<'a> {
    let fully_qualified = class_name.starts_with('\\') || namespaced || class_name.contains('\\');
    let mut args = ArenaVec::new_in(arena);
    args.push(placeholder_argument(arena));
    ExprStaticCall {
        class: Some(callable_name_node(arena, class_name, fully_qualified, leading)),
        double_colon_tkn: Some(tokens::token(arena, TokenId::T_PAAMAYIM_NEKUDOTAYIM, "::")),
        call: Some(identifier(arena, TokenId::T_STRING, method_name)),
        args: Some(args),
        ..Default::default()
    }
    .node(arena)
}

fn callable_name_node<'a>(arena: &'a Arena, name: &str, fully_qualified: bool, leading: Trivia<'a>) -> Node<'a> {
    if fully_qualified {
        return fully_qualified_name(arena, name, leading);
    }
    let mut parts = ArenaVec::new_in(arena);
    for (index, segment) in name.split('\\').enumerate() {
        let value: &'a str = arena.alloc_str(segment);
        let string_tkn =
            (index == 0).then(|| tokens::with_trivia(arena, tokens::token(arena, TokenId::T_STRING, segment), leading));
        parts.push(
            NamePart {
                string_tkn,
                value: Some(value.as_bytes()),
                ..Default::default()
            }
            .node(arena),
        );
    }
    Name {
        parts: Some(parts),
        ..Default::default()
    }
    .node(arena)
}

fn placeholder_argument<'a>(arena: &'a Arena) -> Node<'a> {
    Argument {
        variadic_tkn: Some(tokens::token(arena, TokenId::T_ELLIPSIS, "...")),
        ..Default::default()
    }
    .node(arena)
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::StringCallableToFirstClassCallable;
    use rustor_base::testing::assert_rule;

    fn assert(source: &str, expected: &str) {
        assert_rule(
            &StringCallableToFirstClassCallable::with_version(Some(Version::new(8, 1))),
            source,
            expected,
        );
    }

    #[test]
    fn turns_a_callback_in_global_code_into_an_unqualified_callable() {
        assert(
            "<?php\n$values = array_map('trim', $items);\n$kept = array_filter($items, 'intval');",
            "<?php\n$values = array_map(trim(...), $items);\n$kept = array_filter($items, intval(...));",
        );
    }

    #[test]
    fn keeps_a_callable_unqualified_inside_a_namespace_unless_written_qualified() {
        assert(
            "<?php\nnamespace App;\n$values = \\array_map('\\trim', $items);\narray_walk($items, 'serialize', $extra);",
            "<?php\nnamespace App;\n$values = \\array_map(\\trim(...), $items);\narray_walk($items, serialize(...), $extra);",
        );
    }

    #[test]
    fn qualifies_a_callable_a_namespaced_or_imported_function_would_shadow() {
        assert(
            "<?php\nnamespace App;\nuse function Other\\strtoupper;\nfunction trim($value) {}\narray_map('trim', $items);\narray_map('strtoupper', $items);",
            "<?php\nnamespace App;\nuse function Other\\strtoupper;\nfunction trim($value) {}\narray_map(\\trim(...), $items);\narray_map(\\strtoupper(...), $items);",
        );
    }

    #[test]
    fn turns_a_static_method_string_into_a_static_callable() {
        assert(
            "<?php\nnamespace App;\narray_map('Cake\\Utility\\Inflector::underscore', $items);\narray_map('Foo::bar', $items);",
            "<?php\nnamespace App;\narray_map(\\Cake\\Utility\\Inflector::underscore(...), $items);\narray_map(\\Foo::bar(...), $items);",
        );
    }

    #[test]
    fn converts_a_named_callback_and_nested_calls() {
        assert(
            "<?php\n$values = array_map(callback: 'strtolower', array: array_map('trim', $items));",
            "<?php\n$values = array_map(callback: strtolower(...), array: array_map(trim(...), $items));",
        );
    }

    #[test]
    fn converts_the_callbacks_of_braced_namespaces_separately() {
        assert(
            "<?php\nnamespace App {\n    function strcmp() {}\n    usort($items, 'strcmp');\n}\nnamespace {\n    usort($items, 'strcmp');\n}",
            "<?php\nnamespace App {\n    function strcmp() {}\n    usort($items, \\strcmp(...));\n}\nnamespace {\n    usort($items, strcmp(...));\n}",
        );
    }

    #[test]
    fn converts_a_registered_callback() {
        assert(
            "<?php\nspl_autoload_register('loader');\nset_error_handler('handler');",
            "<?php\nspl_autoload_register(loader(...));\nset_error_handler(handler(...));",
        );
    }

    #[test]
    fn converts_each_callable_parameter() {
        assert(
            "<?php\nsession_set_save_handler($open, 'close', 'read', 'write', 'destroy', 'gc');",
            "<?php\nsession_set_save_handler($open, 'close', read(...), write(...), destroy(...), gc(...));",
        );
    }

    #[test]
    fn keeps_a_self_method_string_and_a_dynamic_name() {
        assert(
            "<?php\narray_map('self::bar', $items);\narray_map(\"trim$suffix\", $items);",
            "<?php\narray_map('self::bar', $items);\narray_map(\"trim$suffix\", $items);",
        );
    }

    #[test]
    fn keeps_a_string_at_another_position_and_after_a_spread() {
        assert(
            "<?php\narray_map($callback, 'trim');\narray_filter(...$arguments, 'intval');",
            "<?php\narray_map($callback, 'trim');\narray_filter(...$arguments, 'intval');",
        );
    }

    #[test]
    fn keeps_a_function_reading_its_caller_scope() {
        assert(
            "<?php\narray_map('compact', $names);",
            "<?php\narray_map('compact', $names);",
        );
    }

    #[test]
    fn below_php81() {
        let source = "<?php\narray_map('trim', $items);";
        assert_rule(
            &StringCallableToFirstClassCallable::with_version(Some(Version::new(8, 0))),
            source,
            source,
        );
    }
}
