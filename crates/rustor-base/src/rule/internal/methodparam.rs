//! Declares a built-in type on an untyped method parameter.

use php_parser::ast::{Arena, IntoNode, Node, Nullable, Parameter};
use php_parser::token::TokenId;

use super::funccall::is_constant;
use super::nodeutil::identifier;
use super::nodewalk::set_leading_trivia;
use super::tokens;

/// Declares the given built-in type on the parameter. The variable's own
/// leading trivia moves ahead of the new type, and a single space goes between
/// the type and the variable, so `, $count` becomes `, int $count`. A leading
/// `?` declares the nullable form, `?int $count`. A by-reference parameter keeps its `&` with the variable,
/// `array &$row`.
pub fn add_type<'a>(arena: &'a Arena, parameter: &mut Parameter<'a>, type_name: &str) {
    let Some(Node::ExprVariable(variable)) = &mut parameter.var else {
        return;
    };
    let Some(Node::Identifier(name)) = &mut variable.name else {
        return;
    };
    let Some(mut name_token) = name.identifier_tkn else {
        return;
    };
    let ampersand = parameter.ampersand_tkn;
    if let Some(ampersand) = ampersand {
        name_token = ampersand;
    }

    let (bare_name, nullable) = match type_name.strip_prefix('?') {
        Some(bare_name) => (bare_name, true),
        None => (type_name, false),
    };
    let mut type_node = identifier(arena, TokenId::T_STRING, bare_name);
    if nullable {
        let question = tokens::with_trivia(arena, tokens::char_token(arena, b'?'), name_token.free_floating);
        type_node = Nullable {
            question_tkn: Some(question),
            expr: Some(type_node),
            ..Default::default()
        }
        .node(arena);
    } else {
        set_leading_trivia(arena, &mut type_node, name_token.free_floating);
    }
    parameter.r#type = Some(type_node);
    let spaced = Some(tokens::with_trivia(arena, name_token, tokens::whitespace(arena, " ")));
    match ampersand {
        Some(_) => parameter.ampersand_tkn = spaced,
        None => name.identifier_tkn = spaced,
    }
}

/// Whether the type may hold the literal default, as PHPStan's `accepts()` with strict types reads it: false only
/// when no member can, a default of unknown type may fit.
pub fn may_accept(type_name: &str, default: &Node<'_>) -> bool {
    let kind = match default {
        Node::ExprUnaryMinus(minus) if matches!(minus.expr, Some(Node::ScalarLnumber(_))) => "int",
        Node::ExprUnaryMinus(minus) if matches!(minus.expr, Some(Node::ScalarDnumber(_))) => "float",
        Node::ScalarLnumber(_) => "int",
        Node::ScalarDnumber(_) => "float",
        Node::ScalarString(_) => "string",
        Node::ExprArray(_) => "array",
        _ => match ["null", "true", "false"]
            .into_iter()
            .find(|name| is_constant(default, name))
        {
            Some(name) => name,
            None => return true,
        },
    };
    let type_name = type_name.to_ascii_lowercase();
    let (nullable, type_name) = match type_name.strip_prefix('?') {
        Some(inner) => (true, inner),
        None => (false, type_name.as_str()),
    };
    (nullable && kind == "null")
        || type_name
            .split('|')
            .any(|member| match member.trim_start_matches('\\') {
                "mixed" => true,
                "bool" => kind == "true" || kind == "false",
                "float" => kind == "float" || kind == "int",
                "iterable" => kind == "array",
                // a class or an intersection holds no literal
                member => kind == member,
            })
}

/// Whether a parameter is a plain, untyped, by-value, non-variadic,
/// defaultless variable - the only shape these rules type, so the declared
/// type and its spacing are always sound.
pub fn is_typeable(parameter: &Parameter<'_>) -> bool {
    parameter.default_value.is_none() && is_plain_untyped_variable(parameter)
}

/// Like [`is_typeable`], a default allowed.
pub fn is_plain_untyped_variable(parameter: &Parameter<'_>) -> bool {
    if parameter.r#type.is_some() || parameter.ampersand_tkn.is_some() || parameter.variadic_tkn.is_some() {
        return false;
    }
    let Some(Node::ExprVariable(variable)) = &parameter.var else {
        return false;
    };
    matches!(&variable.name, Some(Node::Identifier(name)) if name.identifier_tkn.is_some())
}

use std::collections::{HashMap, HashSet};

use php_parser::ast::{StmtClass, StmtClassMethod};
use php_parser::position::Position;

use super::classscope::has_final_modifier;
use super::localcallee::is_this;
use super::nodeutil::{has_modifier, identifier_name, name_text, text};
use super::nodewalk::{inspect, inspect_mut};

/// One call reaching a class-only method: a `$this->method()` call, or a
/// `self::`, `static::` or own-class static call.
pub struct Call<'t, 'a> {
    pub position: Option<&'t Position>,
    pub args: &'t [Node<'a>],
}

/// Maps the arguments at one parameter position, across every call to the
/// parameter's method, to a type name, or none to leave the parameter alone.
pub type Inferrer<'t, 'a> = Box<dyn Fn(&[Call<'t, 'a>], usize) -> Option<String> + 't>;

/// Declares a type on each untyped parameter of a class-only method that the
/// inferrer recognises from the calls within the class. inferrer_for builds
/// the inferrer once per class; treats_as_final reports a class Rector's
/// treatClassesAsFinal() makes final.
pub fn type_parameters<'a>(
    arena: &'a Arena,
    root: &mut Node<'a>,
    treats_as_final: &dyn Fn(&StmtClass<'a>) -> bool,
    inferrer_for: &dyn for<'t> Fn(&'t Node<'a>) -> Inferrer<'t, 'a>,
) {
    let mut decisions: HashMap<usize, std::vec::Vec<(usize, String)>> = HashMap::new();
    inspect(root, &mut |node| {
        if let Node::StmtClass(class) = node {
            decide_class(node, class, treats_as_final(class), inferrer_for, &mut decisions);
        }
        true
    });
    if decisions.is_empty() {
        return;
    }
    inspect_mut(root, &mut |node| {
        let address = std::ptr::from_ref(node.attributes()) as usize;
        if let Node::StmtClassMethod(method) = node
            && let Some(types) = decisions.get(&address)
        {
            for (index, type_name) in types {
                if let Some(Node::Parameter(parameter)) =
                    method.params.as_mut().and_then(|params| params.get_mut(*index))
                {
                    add_type(arena, parameter, type_name);
                }
            }
        }
        true
    });
}

fn decide_class<'t, 'a>(
    node: &'t Node<'a>,
    class: &'t StmtClass<'a>,
    treated_as_final: bool,
    inferrer_for: &dyn for<'s> Fn(&'s Node<'a>) -> Inferrer<'s, 'a>,
    decisions: &mut HashMap<usize, std::vec::Vec<(usize, String)>>,
) {
    let class_only_methods = class_only_methods(class, treated_as_final);
    if class_only_methods.is_empty() {
        return;
    }
    let infer = inferrer_for(node);
    let calls_by_method = this_calls_by_method(node, identifier_name(class.name.as_ref()).unwrap_or_default());
    let callable_names = callable_method_names(node);
    for (name, method_node) in class_only_methods {
        if callable_names.contains(&name.to_lowercase()) {
            continue;
        }
        let Some(calls) = calls_by_method.get(name) else {
            continue;
        };
        let Node::StmtClassMethod(method) = method_node else {
            continue;
        };
        let types = parameter_types(method, calls, &infer);
        if !types.is_empty() {
            decisions.insert(std::ptr::from_ref(method_node.attributes()) as usize, types);
        }
    }
}

/// The lowercased method names a callable may hold, whose arguments are unknown: the second item of a two-item array,
/// as in `[$this, 'clean']`, and what follows `::` in a string, as in `'self::clean'`.
fn callable_method_names(class_node: &Node<'_>) -> HashSet<String> {
    let mut names = HashSet::new();
    inspect(class_node, &mut |node| {
        match node {
            Node::ScalarString(string) => {
                if let Some((_, name)) = text(string.value).trim_matches(['\'', '"']).rsplit_once("::") {
                    names.insert(name.to_lowercase());
                }
            }
            Node::ExprArray(array) => {
                if let Some([_, Node::ExprArrayItem(item)]) = array.items.as_deref()
                    && let Some(Node::ScalarString(string)) = &item.val
                {
                    names.insert(text(string.value).trim_matches(['\'', '"']).to_lowercase());
                }
            }
            _ => {}
        }
        true
    });
    names
}

/// The type of each untyped parameter the inferrer recognises, by position.
/// Named arguments make positional mapping unsound, so a single named-argument
/// call skips the whole method.
fn parameter_types<'t, 'a>(
    method: &StmtClassMethod<'a>,
    calls: &[Call<'t, 'a>],
    infer: &Inferrer<'t, 'a>,
) -> std::vec::Vec<(usize, String)> {
    let mut types = std::vec::Vec::new();
    if calls.iter().any(|call| has_named_argument(call.args)) {
        return types;
    }
    for (index, parameter) in method.params.iter().flatten().enumerate() {
        let Node::Parameter(parameter) = parameter else {
            continue;
        };
        if !is_plain_untyped_variable(parameter) {
            continue;
        }
        let Some(default_value) = &parameter.default_value else {
            if let Some(type_name) = infer(calls, index) {
                types.push((index, type_name));
            }
            continue;
        };
        // a call omitting the argument gets the default, so the default must
        // be of the type the calls passing it agree on
        let Some(default_type) = literal_type(default_value) else {
            continue;
        };
        let passing: std::vec::Vec<Call<'t, 'a>> = calls
            .iter()
            .filter(|call| index < call.args.len())
            .map(|call| Call {
                position: call.position,
                args: call.args,
            })
            .collect();
        if passing.is_empty() {
            continue;
        }
        if let Some(type_name) = infer(&passing, index)
            && type_name == default_type
        {
            types.push((index, type_name));
        }
    }
    types
}

/// The type of a scalar literal default: a string, int or float literal, or
/// `true`/`false`.
fn literal_type(expr: &Node<'_>) -> Option<&'static str> {
    match expr {
        Node::ScalarString(_) => Some("string"),
        Node::ScalarLnumber(_) => Some("int"),
        Node::ScalarDnumber(_) => Some("float"),
        Node::ExprConstFetch(fetch) => match &fetch.r#const {
            Some(Node::Name(name)) => match name.parts.as_deref() {
                Some([Node::NamePart(part)])
                    if text(part.value).eq_ignore_ascii_case("true")
                        || text(part.value).eq_ignore_ascii_case("false") =>
                {
                    Some("bool")
                }
                _ => None,
            },
            _ => None,
        },
        _ => None,
    }
}

/// The methods only the class itself can call - private ones, or protected
/// ones of a standalone final class, or final protected ones of a class with
/// no parent or interface - by name, from the class's direct statements. A
/// name declared more than once is ambiguous and dropped.
fn class_only_methods<'t, 'a>(class: &'t StmtClass<'a>, treated_as_final: bool) -> HashMap<&'a str, &'t Node<'a>> {
    let mut methods = HashMap::new();
    let mut duplicated = HashSet::new();
    let protected_is_class_only = is_standalone_final_class(class, treated_as_final);
    let without_parent = class.extends.is_none() && class.implements.as_deref().unwrap_or_default().is_empty();
    for statement in class.stmts.iter().flatten() {
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        if method.stmt.is_none() {
            continue;
        }
        let is_final_without_parent = has_modifier(method, "final") && without_parent;
        let is_class_only = has_modifier(method, "private")
            || ((protected_is_class_only || is_final_without_parent) && has_modifier(method, "protected"));
        if !is_class_only {
            continue;
        }
        let Some(name) = identifier_name(method.name.as_ref()) else {
            continue;
        };
        if methods.insert(name, statement).is_some() {
            duplicated.insert(name);
        }
    }
    for name in duplicated {
        methods.remove(name);
    }
    methods
}

/// Whether a class is final, or treated as final, and neither extends a class
/// nor implements an interface.
fn is_standalone_final_class(class: &StmtClass<'_>, treated_as_final: bool) -> bool {
    if class.extends.is_some() || !class.implements.as_deref().unwrap_or_default().is_empty() {
        return false;
    }
    treated_as_final || has_final_modifier(class)
}

/// Every call under the node reaching a method of the class, by method name.
fn this_calls_by_method<'t, 'a>(node: &'t Node<'a>, class_name: &str) -> HashMap<&'a str, std::vec::Vec<Call<'t, 'a>>> {
    let mut calls_by_method: HashMap<&'a str, std::vec::Vec<Call<'t, 'a>>> = HashMap::new();
    inspect(node, &mut |child| {
        match child {
            Node::ExprStaticCall(call) if is_own_class(call.class.as_ref(), class_name) => {
                if let Some(name) = identifier_name(call.call.as_ref()) {
                    calls_by_method.entry(name).or_default().push(Call {
                        position: call.position.as_ref(),
                        args: call.args.as_deref().unwrap_or_default(),
                    });
                }
            }
            Node::ExprMethodCall(call) if is_this(call.var.as_ref()) => {
                if let Some(name) = identifier_name(call.method.as_ref()) {
                    calls_by_method.entry(name).or_default().push(Call {
                        position: call.position.as_ref(),
                        args: call.args.as_deref().unwrap_or_default(),
                    });
                }
            }
            _ => {}
        }
        true
    });
    calls_by_method
}

/// Whether a static call's class is `static`, `self` or the class's own short
/// name, as Rector's LocalMethodCallFinder reads it.
fn is_own_class(class: Option<&Node<'_>>, class_name: &str) -> bool {
    if let Some(identifier) = identifier_name(class) {
        return identifier.eq_ignore_ascii_case("static");
    }
    let Some(class @ Node::Name(name)) = class else {
        return false;
    };
    if name.parts.as_deref().unwrap_or_default().len() != 1 {
        return false;
    }
    let text = name_text(class);
    text.eq_ignore_ascii_case("self") || (!class_name.is_empty() && text.eq_ignore_ascii_case(class_name))
}

fn has_named_argument(arguments: &[Node<'_>]) -> bool {
    arguments
        .iter()
        .any(|argument| matches!(argument, Node::Argument(argument) if argument.name.is_some()))
}

/// An inferrer typing a parameter when classify maps the argument at its
/// position, in every call, to one and the same type.
pub fn same_argument_type<'t, 'a>(classify: fn(&Node<'a>) -> Option<String>) -> Inferrer<'t, 'a> {
    Box::new(move |calls, index| {
        let mut inferred: Option<String> = None;
        for call in calls {
            let Some(Node::Argument(argument)) = call.args.get(index) else {
                return None;
            };
            let type_name = classify(argument.expr.as_ref()?)?;
            match &inferred {
                None => inferred = Some(type_name),
                Some(previous) if *previous != type_name => return None,
                Some(_) => {}
            }
        }
        inferred.filter(|inferred| !inferred.is_empty())
    })
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;
    use php_parser::visitor::printer::Printer;
    use php_parser::{Config, parse};

    use super::super::nodewalk::inspect_mut;
    use super::*;

    fn type_and_print(source: &str, types: &[&str]) -> String {
        let arena = Arena::new();
        let mut root = parse(
            &arena,
            source.as_bytes(),
            Config {
                version: Some(Version::new(8, 0)),
            },
        )
        .expect("version")
        .root
        .expect("root");
        let mut types = types.iter();
        inspect_mut(&mut root, &mut |node| {
            if let Node::Parameter(parameter) = node
                && is_typeable(parameter)
                && let Some(type_name) = types.next()
            {
                add_type(&arena, parameter, type_name);
            }
            true
        });
        let mut printer = Printer::new(Vec::new());
        printer.print(&root).expect("print");
        String::from_utf8(printer.into_inner()).expect("utf-8")
    }

    #[test]
    fn adds_types() {
        assert_eq!(
            type_and_print("<?php function render($label, $count) {}", &["string", "?int"]),
            "<?php function render(string $label, ?int $count) {}"
        );
        assert_eq!(
            type_and_print("<?php function render( $label,\n    $count) {}", &["string", "int"]),
            "<?php function render( string $label,\n    int $count) {}"
        );
    }

    #[test]
    fn skips_parameters_it_cannot_type() {
        let source = "<?php function render(int $typed, &$reference, ...$rest, $default = 'yes') {}";
        assert_eq!(
            type_and_print(source, &["string", "string", "string", "string"]),
            source
        );
    }
}
