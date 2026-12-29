//! Drops an (int), (float), (bool), (array), (string) or (object) cast whose operand provably has that type
//! already: a literal, a cast, a comparison, a typed parameter or local nothing retypes, or a call to an own
//! method declaring that return type - or, with the project-wide signatures, a method or typed property every
//! class the object is proven to be declares with that type. On PHP 8.0+ a native function call counts by the
//! type PHPStan gives it with the docblocks read, as Rector asks for it: `max()` or `min()` of one kind, `end()`
//! on a function result documented as a non-empty shape, or a call through a local holding native function names.
//! Like Rector, parentheses around the operand stay only where precedence needs them; the cast stays where it
//! separates two signs or carries a comment.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use php_parser::ast::{Arena, ExprFunctionCall, ExprPropertyFetch, Node};
use php_parser::token::Token;
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::{Collector, Method};
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::positional_arguments;
use rustor_base::rule::internal::docitemkind::non_empty_item_kind;
use rustor_base::rule::internal::flow::Kind;
use rustor_base::rule::internal::flow::Type;
use rustor_base::rule::internal::funccall::single_name_part;
use rustor_base::rule::internal::localvalue::Values;
use rustor_base::rule::internal::nativefunction;
use rustor_base::rule::internal::nodeutil::{identifier_name, name_text, node_id, text};
use rustor_base::rule::internal::nodewalk::{self, comment_text, leading_token, set_leading_trivia, token_comments};
use rustor_base::rule::internal::precedence;
use rustor_base::rule::internal::scope::{self, Scope};
use rustor_base::rule::internal::truthycall::truthy_repeated_calls;
use rustor_base::rule::internal::types::Types;

/// Removes casts to the type the operand already has.
#[derive(Default)]
pub struct RemoveRecasting {
    php_version: Option<Version>,
    signatures: Option<Arc<Collector>>,
    class_registry: Option<Arc<Registry>>,
}

impl RemoveRecasting {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_version(php_version: Version) -> Self {
        RemoveRecasting {
            php_version: Some(php_version),
            ..Self::default()
        }
    }

    /// Like [`RemoveRecasting::with_version`], reading the methods and properties of other classes from the
    /// project-wide signatures.
    pub fn with_collector(php_version: Option<Version>, signatures: Arc<Collector>) -> Self {
        RemoveRecasting {
            php_version,
            signatures: Some(signatures),
            class_registry: None,
        }
    }

    /// Judges test cases by the project-wide class hierarchy.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }

    /// The casts, by address, whose operand provably has the cast's type.
    fn redundant_casts(&self, root: &Node<'_>, context: &FileContext<'_>) -> HashSet<usize> {
        // php 8.0 changed the return type of some native functions, e.g. substr() returned false before
        let before_php80 = self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 0)));
        let project = match self.signatures.as_deref() {
            Some(signatures) if !before_php80 => Some(context.types(root, Some(signatures))),
            _ => None,
        };
        let resolver = match &project {
            Some(project) => Values::of(root, Rc::clone(project)),
            None => Values::new(root, context),
        };
        let file = if before_php80 {
            context.file_object_types_before_php80(root)
        } else {
            context.file_object_types(root)
        };
        let exact = |expr: &Node<'_>| {
            let known = match &project {
                Some(project) => project.get(expr),
                None => file.get(expr),
            };
            known.map_or(Kind::Unknown, Type::kind)
        };
        let truthy_int = |expr: &Node<'_>| {
            let known = match &project {
                Some(project) => project.get(expr),
                None => file.get(expr),
            };
            known.is_some_and(Type::is_truthy_int)
        };
        // Rector asks PHPStan for the type of a native function call with the docblocks read, not just the native type
        let documented = |expr: &Node<'_>| {
            let known = match &project {
                Some(project) => project.documented(expr),
                None => file.documented(expr),
            };
            known.map_or(Kind::Unknown, Type::kind)
        };
        let member_kinds = self.member_kinds(root, context);
        let namespaces = namespaces(root);
        let mut found = HashSet::new();
        nodewalk::inspect(root, &mut |node| {
            let Some((_, Some(operand), kind)) = cast(node) else {
                return true;
            };
            let member_kind = member_kinds.get(&node_id(operand)).copied().unwrap_or_default();
            let full_kind = if self.is_native_call(operand) {
                documented(operand)
            } else {
                Kind::Unknown
            };
            if exact(operand) != kind
                && full_kind != kind
                && self.pointer_kind(operand, &resolver, namespace_at(&namespaces, operand)) != kind
                && ((before_php80 && nativefunction::call_return_changed_in_php80(operand))
                    || native_kind(operand) != kind)
                && member_kind != kind
                && (kind != Kind::String || !is_loose_base64_decode(operand))
                && (kind != Kind::String || !is_throwing_json_encode(operand))
                && (kind != Kind::String || !is_string_replace(operand, &exact))
            {
                return true;
            }
            // Rector reads the native type, and PHPStan narrows a truthy int to a union of two int ranges
            if kind == Kind::Int && truthy_int(operand) {
                return true;
            }
            match operand {
                Node::ExprPropertyFetch(_) if member_kind != kind && exact(operand) != kind => return true,
                Node::ExprUnaryMinus(_)
                | Node::ExprUnaryPlus(_)
                | Node::ExprArrayDimFetch(_)
                | Node::ExprNullsafePropertyFetch(_)
                | Node::ExprStaticPropertyFetch(_) => return true,
                _ => {}
            }
            match leading_token(operand) {
                Some(leading) if token_comments(Some(leading)).is_empty() => {
                    found.insert(node_id(node));
                }
                _ => {}
            }
            true
        });
        found
    }

    /// Whether the node calls a native function by its name, not a project function of the namespace by that name.
    fn is_native_call(&self, operand: &Node<'_>) -> bool {
        let Node::ExprFunctionCall(call) = operand else {
            return false;
        };
        let Some(part) = single_name_part(call.function.as_ref()) else {
            return false;
        };
        let shadowed = self.signatures.as_deref().is_some_and(|signatures| {
            call.function
                .as_ref()
                .and_then(resolved_name)
                .is_some_and(|name| signatures.function(name).is_some())
        });
        nativefunction::lookup(text(part.value)).is_some() && !shadowed
    }

    /// The kind `end()`, `reset()` or `current()` returns on a local holding the result of a project function whose
    /// docblock gives a non-empty array of items of one kind. Rector asks PHPStan for the type of a native function
    /// call with the docblocks read, not just the native type.
    fn pointer_kind(&self, operand: &Node<'_>, resolver: &Values<'_, '_>, namespace: &str) -> Kind {
        let (Some(signatures), Node::ExprFunctionCall(call)) = (self.signatures.as_deref(), operand) else {
            return Kind::Unknown;
        };
        let is_pointer = single_name_part(call.function.as_ref())
            .is_some_and(|part| ["end", "reset", "current"].contains(&text(part.value).to_ascii_lowercase().as_str()));
        // a namespaced function of the project by that name is another function
        let shadowed = call
            .function
            .as_ref()
            .and_then(resolved_name)
            .is_some_and(|name| signatures.function(name).is_some());
        if !is_pointer || shadowed {
            return Kind::Unknown;
        }
        let arguments = positional_arguments(call.args.as_deref().unwrap_or_default());
        let Some([argument]) = arguments.as_deref() else {
            return Kind::Unknown;
        };
        let Some(Node::ExprFunctionCall(source)) = argument.expr.as_ref().and_then(|expr| resolver.get(expr)) else {
            return Kind::Unknown;
        };
        project_function(source, signatures, namespace).map_or(Kind::Unknown, |function| {
            non_empty_item_kind(&function.raw_doc_return_type)
        })
    }

    /// Types, by address, each method call whose object is proven to be of classes that all declare the method
    /// with the same scalar or array return type, and each property fetch likewise. An override declares that
    /// type too, so it holds for any subclass. A repeat of a call an `if` condition proved truthy drops the null
    /// and false of its type.
    fn member_kinds(&self, root: &Node<'_>, context: &FileContext<'_>) -> HashMap<usize, Kind> {
        let mut kinds = HashMap::new();
        let Some(signatures) = self.signatures.as_deref() else {
            return kinds;
        };
        let objects = context.object_types(root, Some(signatures));
        let truthy_calls = truthy_repeated_calls(root);
        scope::walk(root, &mut |node, scope| {
            if let Node::ExprPropertyFetch(fetch) = node {
                if let Some(kind) = property_kind(signatures, &objects, fetch, scope) {
                    kinds.insert(node_id(node), kind);
                }
                return;
            }
            let Node::ExprMethodCall(call) = node else {
                return;
            };
            let Some(method_name) = identifier_name(call.method.as_ref()) else {
                return;
            };
            let Some(class_names) = call.var.as_ref().and_then(|object| objects.object_types(object, scope)) else {
                return;
            };
            if class_names.is_empty() {
                return;
            }
            let mut kind = Kind::Unknown;
            for class_name in &class_names {
                let Some(method) = signatures.declared_method(class_name, method_name) else {
                    // a native class's method, as the stubs PHPStan reads declare it
                    match nativefunction::method_return_type(class_name, method_name).and_then(native_type_kind) {
                        Some(declared) if kind == Kind::Unknown || kind == declared => {
                            kind = declared;
                            continue;
                        }
                        _ => return,
                    }
                };
                if method.by_reference_return {
                    return;
                }
                let return_type = method.return_type.source.to_lowercase();
                let declared = if truthy_calls.contains(&node_id(node)) {
                    truthy_type_kind(&return_type)
                } else {
                    native_type_kind(&return_type)
                };
                let Some(declared) = declared else {
                    return;
                };
                if kind != Kind::Unknown && kind != declared {
                    return;
                }
                kind = declared;
            }
            kinds.insert(node_id(node), kind);
        });
        kinds
    }
}

impl Rule for RemoveRecasting {
    fn name(&self) -> &'static str {
        "remove-recasting"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let redundant = self.redundant_casts(root, context);
        if redundant.is_empty() {
            return false;
        }
        let arena = context.arena;
        // `$value = (string) $value;` would become a self-assignment, drop the whole statement
        nodewalk::rewrite_statements(root, &mut |statements| {
            nodewalk::remove_statements(arena, statements, &mut |statement| {
                is_self_recast(statement, &redundant)
            });
        });
        // whether each picked cast, by address, may drop the parentheses around its operand
        let unbracketed: RefCell<HashMap<usize, bool>> = RefCell::new(HashMap::new());
        nodewalk::replace_with_parent(
            root,
            &mut |node, parent| {
                if !redundant.contains(&node_id(node)) {
                    return false;
                }
                let unbracket = matches!(
                    cast(node),
                    Some((_, Some(Node::ExprBrackets(brackets)), _))
                        if brackets.expr.as_ref().is_some_and(|inner| {
                            !precedence::needs_brackets(parent, precedence::level(inner))
                        })
                );
                unbracketed.borrow_mut().insert(node_id(node), unbracket);
                true
            },
            &mut |node| {
                let unbracket = *unbracketed.borrow().get(&node_id(node))?;
                remove_cast(arena, node, unbracket)
            },
        );
        true
    }
}

/// Whether the statement assigns a redundant cast of a plain variable back to the same variable.
fn is_self_recast(statement: &Node<'_>, redundant: &HashSet<usize>) -> bool {
    let Node::StmtExpression(expression) = statement else {
        return false;
    };
    let Some(Node::ExprAssign(assign)) = &expression.expr else {
        return false;
    };
    let Some(right) = assign.expr.as_ref() else {
        return false;
    };
    if !redundant.contains(&node_id(right)) || !comment_text(statement).is_empty() {
        return false;
    }
    let Some((_, Some(operand), _)) = cast(right) else {
        return false;
    };
    let (Some(Node::ExprVariable(left)), Node::ExprVariable(operand)) = (assign.var.as_ref(), operand) else {
        return false;
    };
    let left = identifier_name(left.name.as_ref());
    left.is_some() && left == identifier_name(operand.name.as_ref())
}

/// The operand of the cast, taking over the cast's trivia, without parentheses when unbracket allows it.
fn remove_cast<'a>(arena: &'a Arena, node: &mut Node<'a>, unbracket: bool) -> Option<Node<'a>> {
    let (cast_token, operand) = match node {
        Node::ExprCastInt(cast) => (cast.cast_tkn, &mut cast.expr),
        Node::ExprCastDouble(cast) => (cast.cast_tkn, &mut cast.expr),
        Node::ExprCastBool(cast) => (cast.cast_tkn, &mut cast.expr),
        Node::ExprCastArray(cast) => (cast.cast_tkn, &mut cast.expr),
        Node::ExprCastString(cast) => (cast.cast_tkn, &mut cast.expr),
        Node::ExprCastObject(cast) => (cast.cast_tkn, &mut cast.expr),
        _ => return None,
    };
    let trivia = cast_token.and_then(|token| token.free_floating);
    let mut operand = operand.take()?;
    set_leading_trivia(arena, &mut operand, trivia);
    if unbracket
        && comment_text(&operand) == token_comments(leading_token(&operand))
        && let Node::ExprBrackets(brackets) = &mut operand
        && brackets.expr.as_ref().and_then(leading_token).is_some()
        && let Some(mut inner) = brackets.expr.take()
    {
        set_leading_trivia(arena, &mut inner, trivia);
        return Some(inner);
    }
    Some(operand)
}

/// Whether the operand is `base64_decode()` without its strict flag, which returns no false.
fn is_loose_base64_decode(operand: &Node<'_>) -> bool {
    let Node::ExprFunctionCall(call) = operand else {
        return false;
    };
    single_name_part(call.function.as_ref()).is_some_and(|part| text(part.value).eq_ignore_ascii_case("base64_decode"))
        && positional_arguments(call.args.as_deref().unwrap_or_default()).is_some_and(|arguments| arguments.len() == 1)
}

/// The kind of a property fetch whose object is proven to be of classes that all declare the property with the
/// same scalar or array type. Property types are invariant, so it holds for any subclass.
fn property_kind<'t, 'a>(
    signatures: &Collector,
    objects: &Types<'_>,
    fetch: &ExprPropertyFetch<'_>,
    scope: &Scope<'t, 'a>,
) -> Option<Kind> {
    let property_name = identifier_name(fetch.prop.as_ref())?;
    let class_names = objects.object_types(fetch.var.as_ref()?, scope)?;
    if class_names.is_empty() {
        return None;
    }
    let mut kind = Kind::Unknown;
    for class_name in &class_names {
        let declared = signatures.property_type(class_name, property_name, false)?;
        let property_kind = native_type_kind(&declared.source.to_lowercase())?;
        if kind != Kind::Unknown && kind != property_kind {
            return None;
        }
        kind = property_kind;
    }
    Some(kind)
}

/// The cast token, operand and target kind of a cast this rule handles.
fn cast<'t, 'a>(node: &'t Node<'a>) -> Option<(Option<&'a Token<'a>>, Option<&'t Node<'a>>, Kind)> {
    match node {
        Node::ExprCastInt(cast) => Some((cast.cast_tkn, cast.expr.as_ref(), Kind::Int)),
        Node::ExprCastDouble(cast) => Some((cast.cast_tkn, cast.expr.as_ref(), Kind::Float)),
        Node::ExprCastBool(cast) => Some((cast.cast_tkn, cast.expr.as_ref(), Kind::Bool)),
        Node::ExprCastArray(cast) => Some((cast.cast_tkn, cast.expr.as_ref(), Kind::Array)),
        Node::ExprCastString(cast) => Some((cast.cast_tkn, cast.expr.as_ref(), Kind::String)),
        Node::ExprCastObject(cast) => Some((cast.cast_tkn, cast.expr.as_ref(), Kind::Object)),
        _ => None,
    }
}

/// The kind of a declared scalar or array type.
fn native_type_kind(type_name: &str) -> Option<Kind> {
    match type_name {
        "bool" => Some(Kind::Bool),
        "int" => Some(Kind::Int),
        "float" => Some(Kind::Float),
        "string" => Some(Kind::String),
        "array" => Some(Kind::Array),
        _ => None,
    }
}

/// The kind a value of a declared type has once proven truthy: the type without null and false.
fn truthy_type_kind(type_name: &str) -> Option<Kind> {
    let mut kinds = type_name
        .strip_prefix('?')
        .unwrap_or(type_name)
        .split('|')
        .filter(|member| *member != "null" && *member != "false");
    let kind = native_type_kind(kinds.next()?)?;
    kinds.next().is_none().then_some(kind)
}

/// The start of each namespace declaration with its name, in source order.
fn namespaces(root: &Node<'_>) -> std::vec::Vec<(i32, String)> {
    let mut namespaces = std::vec::Vec::new();
    nodewalk::inspect(root, &mut |node| {
        if let Node::StmtNamespace(namespace) = node
            && let Some(position) = namespace.position
        {
            namespaces.push((
                position.start_pos,
                namespace.name.as_ref().map(name_text).unwrap_or_default(),
            ));
        }
        true
    });
    namespaces
}

/// The name of the namespace a node sits in: the last one declared before it.
fn namespace_at<'n>(namespaces: &'n [(i32, String)], node: &Node<'_>) -> &'n str {
    let start = node.position().map_or(i32::MAX, |position| position.start_pos);
    namespaces
        .iter()
        .rev()
        .find(|(namespace_start, _)| *namespace_start <= start)
        .map_or("", |(_, name)| name.as_str())
}

/// The project function a call in the namespace surely reaches: a qualified or imported name the namespace
/// resolver resolved to a declared function, or an unqualified one PHP cannot fall back to a global function for.
fn project_function<'s>(call: &ExprFunctionCall<'_>, signatures: &'s Collector, namespace: &str) -> Option<&'s Method> {
    if call.args.iter().flatten().any(|argument| {
        matches!(argument, Node::Argument(argument)
            if argument.placeholder_tkn.is_some() || (argument.variadic_tkn.is_some() && argument.expr.is_none()))
    }) {
        return None;
    }
    let function = call.function.as_ref()?;
    let resolved = resolved_name(function)?;
    let declared = signatures.function(resolved)?;
    match function {
        Node::NameFullyQualified(_) => Some(declared),
        Node::Name(name) => match name.parts.as_deref().unwrap_or_default() {
            [Node::NamePart(part)] => {
                let short = text(part.value);
                let local = if namespace.is_empty() {
                    short.to_string()
                } else {
                    format!("{namespace}\\{short}")
                };
                // a name differing from the local one came from a `use function` import, which never falls back
                let imported = !resolved.trim_start_matches('\\').eq_ignore_ascii_case(&local);
                let no_fallback = namespace.is_empty()
                    || (signatures.function(short).is_none() && nativefunction::lookup(short).is_none());
                (imported || no_fallback).then_some(declared)
            }
            _ => Some(declared),
        },
        _ => None,
    }
}

/// The kind a native function call returns, or unknown.
fn native_kind(operand: &Node<'_>) -> Kind {
    nativefunction::return_type(operand)
        .and_then(native_type_kind)
        .unwrap_or_default()
}

/// Whether the node is a `json_encode()` call whose flags bitwise-or in `JSON_THROW_ON_ERROR`, so it never
/// returns false - like PHPStan's JsonThrowOnErrorDynamicReturnTypeExtension.
fn is_throwing_json_encode(operand: &Node<'_>) -> bool {
    let Node::ExprFunctionCall(call) = operand else {
        return false;
    };
    if !single_name_part(call.function.as_ref())
        .is_some_and(|part| text(part.value).eq_ignore_ascii_case("json_encode"))
    {
        return false;
    }
    let mut flags = None;
    for (position, argument) in call.args.iter().flatten().enumerate() {
        let Node::Argument(argument) = argument else {
            return false;
        };
        if argument.variadic_tkn.is_some() {
            return false;
        }
        let is_flags = match identifier_name(argument.name.as_ref()) {
            Some(name) => name == "flags",
            None => position == 1,
        };
        if is_flags {
            flags = argument.expr.as_ref();
        }
    }
    flags.is_some_and(contains_json_throw_on_error)
}

/// Whether the node is a `str_replace()` or `str_ireplace()` call on a string subject, so it returns a string -
/// like PHPStan's ReplaceFunctionsDynamicReturnTypeExtension.
fn is_string_replace(operand: &Node<'_>, kind: &dyn Fn(&Node<'_>) -> Kind) -> bool {
    let Node::ExprFunctionCall(call) = operand else {
        return false;
    };
    if !single_name_part(call.function.as_ref()).is_some_and(|part| {
        let name = text(part.value);
        name.eq_ignore_ascii_case("str_replace") || name.eq_ignore_ascii_case("str_ireplace")
    }) {
        return false;
    }
    let arguments: Vec<_> = call.args.iter().flatten().collect();
    if arguments.len() < 3 {
        return false;
    }
    let mut subject = None;
    for (position, argument) in arguments.iter().enumerate() {
        let Node::Argument(argument) = argument else {
            return false;
        };
        if argument.variadic_tkn.is_some() || argument.name.is_some() {
            return false;
        }
        if position == 2 {
            subject = argument.expr.as_ref();
        }
    }
    subject.is_some_and(|subject| kind(subject) == Kind::String)
}

/// Whether the flags are `JSON_THROW_ON_ERROR`, or a bitwise or of flags including it.
fn contains_json_throw_on_error(flags: &Node<'_>) -> bool {
    match flags {
        Node::ExprConstFetch(fetch) => {
            single_name_part(fetch.r#const.as_ref()).is_some_and(|part| text(part.value) == "JSON_THROW_ON_ERROR")
        }
        Node::ExprBinaryBitwiseOr(or) => {
            or.left.as_ref().is_some_and(contains_json_throw_on_error)
                || or.right.as_ref().is_some_and(contains_json_throw_on_error)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{assert_rule, with_root};

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveRecasting::new(), source, expected);
    }

    #[test]
    fn removes_casts_of_typed_parameters_and_literals() {
        check(
            "<?php\nfunction run(bool $isStrict = true, int $count, array $items)\n{\n    $strict = (bool) $isStrict;\n    $total = (int) $count + (int) 5;\n    $list = (array) $items;\n    $flag = (bool) ($count > 1);\n}",
            "<?php\nfunction run(bool $isStrict = true, int $count, array $items)\n{\n    $strict = $isStrict;\n    $total = $count + 5;\n    $list = $items;\n    $flag = $count > 1;\n}",
        );
    }

    #[test]
    fn removes_a_cast_of_a_call_on_an_object_an_instanceof_check_narrowed_and_joined_back() {
        let interfaces = "interface User { public function getRoles(): array; } interface Password {} interface Legacy extends Password {}";
        let bodies = [
            "if ($original instanceof Password || $refreshed instanceof Password) { if (!$original instanceof Password || !$refreshed instanceof Password) { return true; } }",
            "if ($refreshed instanceof Password) { if ($original instanceof Legacy xor $refreshed instanceof Legacy) { return true; } }",
        ];
        for body in bodies {
            let source = |cast: &str| {
                format!(
                    "<?php {interfaces} class C {{ private static function changed(User $original, User $refreshed): bool {{ {body} return [] === {cast}$refreshed->getRoles(); }} }}"
                )
            };
            check(&source("(array) "), &source(""));
        }
    }

    #[test]
    fn removes_a_statement_assigning_a_redundant_cast_back_to_the_same_variable() {
        check(
            "<?php\nfunction run(string $value, string $name)\n{\n    $value = (string) $value;\n    // keep\n    $name = (string) $name;\n    $name = (string) $value;\n}",
            "<?php\nfunction run(string $value, string $name)\n{\n    // keep\n    $name = $name;\n    $name = $value;\n}",
        );
    }

    #[test]
    fn removes_casts_of_a_shift_and_a_ternary_of_ints_keeping_their_brackets() {
        check(
            "<?php\nfunction run(int $bits, int $a, int $b, bool $flag)\n{\n    $filter = (int) (1 << $bits) - 1;\n    $value = (int) ($flag ? $a : $b) + 1;\n    $short = (int) ($a ?: $b);\n}",
            "<?php\nfunction run(int $bits, int $a, int $b, bool $flag)\n{\n    $filter = (1 << $bits) - 1;\n    $value = ($flag ? $a : $b) + 1;\n    $short = $a ?: $b;\n}",
        );
    }

    #[test]
    fn keeps_a_cast_of_a_ternary_with_branches_of_different_types() {
        check(
            "<?php\nfunction run(int $a, string $b, bool $flag)\n{\n    $value = (int) ($flag ? $a : $b);\n}",
            "<?php\nfunction run(int $a, string $b, bool $flag)\n{\n    $value = (int) ($flag ? $a : $b);\n}",
        );
    }

    #[test]
    fn removes_a_cast_of_an_own_method_declaring_the_type() {
        check(
            "<?php\nclass SomeClass\n{\n    public function run()\n    {\n        return (int) $this->count();\n    }\n\n    private function count(): int\n    {\n        return 1;\n    }\n}",
            "<?php\nclass SomeClass\n{\n    public function run()\n    {\n        return $this->count();\n    }\n\n    private function count(): int\n    {\n        return 1;\n    }\n}",
        );
    }

    #[test]
    fn removes_string_and_object_casts_of_typed_locals() {
        check(
            "<?php\nfunction run(string $name)\n{\n    $greeting = 'Hello ' . $name;\n    $greeting .= '!';\n    $object = new \\stdClass();\n    $text = (string) $greeting . (string) $name;\n    return (object) $object;\n}",
            "<?php\nfunction run(string $name)\n{\n    $greeting = 'Hello ' . $name;\n    $greeting .= '!';\n    $object = new \\stdClass();\n    $text = $greeting . $name;\n    return $object;\n}",
        );
    }

    #[test]
    fn removes_a_cast_of_a_local_reassigned_to_another_type_afterwards() {
        check(
            "<?php\nfunction run()\n{\n    $object = new \\stdClass();\n    $object = (object) $object;\n    $object = (array) $object;\n}",
            "<?php\nfunction run()\n{\n    $object = new \\stdClass();\n    $object = (array) $object;\n}",
        );
    }

    #[test]
    fn removes_a_cast_of_a_native_function_declaring_the_type() {
        check(
            "<?php\nfunction run(string $name)\n{\n    $short = (string) substr($name, 0, 3);\n    return (int) strlen($name);\n}",
            "<?php\nfunction run(string $name)\n{\n    $short = substr($name, 0, 3);\n    return strlen($name);\n}",
        );
    }

    #[test]
    fn removes_a_cast_of_json_encode_with_the_throw_on_error_flag() {
        check(
            "<?php\nfunction run($output, $client)\n{\n    $output->writeln((string) json_encode([\n        'client_id' => $client->getPublicId(),\n    ], \\JSON_PRETTY_PRINT | \\JSON_THROW_ON_ERROR));\n    return (string) json_encode($client, flags: JSON_THROW_ON_ERROR);\n}",
            "<?php\nfunction run($output, $client)\n{\n    $output->writeln(json_encode([\n        'client_id' => $client->getPublicId(),\n    ], \\JSON_PRETTY_PRINT | \\JSON_THROW_ON_ERROR));\n    return json_encode($client, flags: JSON_THROW_ON_ERROR);\n}",
        );
    }

    #[test]
    fn keeps_a_cast_of_json_encode_that_may_return_false() {
        check(
            "<?php\nfunction run($data, int $flags)\n{\n    $a = (string) json_encode($data);\n    $b = (string) json_encode($data, JSON_PRETTY_PRINT);\n    $c = (string) json_encode($data, $flags);\n    $d = (string) json_encode($data, JSON_PRETTY_PRINT & JSON_THROW_ON_ERROR);\n    $e = (string) json_encode($data, 0, JSON_THROW_ON_ERROR);\n}",
            "<?php\nfunction run($data, int $flags)\n{\n    $a = (string) json_encode($data);\n    $b = (string) json_encode($data, JSON_PRETTY_PRINT);\n    $c = (string) json_encode($data, $flags);\n    $d = (string) json_encode($data, JSON_PRETTY_PRINT & JSON_THROW_ON_ERROR);\n    $e = (string) json_encode($data, 0, JSON_THROW_ON_ERROR);\n}",
        );
    }

    #[test]
    fn removes_a_cast_of_str_replace_on_a_string_subject() {
        check(
            "<?php\nfunction insert(string $str, string $tmpHash, $tmpValue)\n{\n    $str = (string)str_replace($tmpHash, $tmpValue, $str);\n    return (string)STR_IREPLACE('a', 'b', $str);\n}",
            "<?php\nfunction insert(string $str, string $tmpHash, $tmpValue)\n{\n    $str = str_replace($tmpHash, $tmpValue, $str);\n    return STR_IREPLACE('a', 'b', $str);\n}",
        );
    }

    #[test]
    fn keeps_a_cast_of_str_replace_on_a_subject_maybe_an_array() {
        let source = "<?php\nfunction insert($str, array $items, string $text)\n{\n    $a = (string)str_replace('a', 'b', $str);\n    $b = (string)str_replace('a', 'b', $items);\n    $c = (string)str_replace('a', 'b', subject: $text);\n    $d = (string)str_replace(...['a', 'b', $text]);\n    $e = (string)Some\\str_replace('a', 'b', $text);\n}";
        check(source, source);
    }

    #[test]
    fn removes_a_cast_of_a_call_through_a_local_holding_native_function_names() {
        check(
            "<?php\nfunction substring(string $text, int $start, int $length, array $options): string\n{\n    if (empty($options['trimWidth'])) {\n        $substr = 'mb_substr';\n    } else {\n        $substr = 'mb_strimwidth';\n    }\n\n    return (string)$substr($text, $start, $length);\n}",
            "<?php\nfunction substring(string $text, int $start, int $length, array $options): string\n{\n    if (empty($options['trimWidth'])) {\n        $substr = 'mb_substr';\n    } else {\n        $substr = 'mb_strimwidth';\n    }\n\n    return $substr($text, $start, $length);\n}",
        );
    }

    #[test]
    fn keeps_a_cast_of_a_call_through_a_local_maybe_holding_another_callable() {
        let source = "<?php\nfunction run(string $text, array $options, $param)\n{\n    $a = $options['trimWidth'] ? 'mb_substr' : 'substr';\n    $b = 'mb_substr';\n    $b = $options['callback'];\n    $c = 'strpos';\n    $d = 'my_substr';\n    $e = 'mb_substr';\n    foo($e);\n    $param = 'mb_substr';\n    $f = 'substr';\n    return [(string)$a($text, 1), (string)$b($text, 1), (int)$c($text, 'a'), (string)$d($text, 1), (string)$e($text, 1), (string)$param($text, 1), (array)$f(...)];\n}";
        // a ternary of names, a local passed to an unknown function and a rewritten parameter still hold a name
        let expected = source
            .replace("(string)$a(", "$a(")
            .replace("(string)$e(", "$e(")
            .replace("(string)$param(", "$param(");
        check(source, &expected);
        assert_rule(
            &RemoveRecasting::with_version(Version::new(7, 4)),
            "<?php\nfunction run(string $text)\n{\n    $substr = 'substr';\n    return (string)$substr($text, 1);\n}",
            "<?php\nfunction run(string $text)\n{\n    $substr = 'substr';\n    return (string)$substr($text, 1);\n}",
        );
    }

    #[test]
    fn removes_a_cast_of_max_or_min_over_ints() {
        check(
            "<?php\nclass BannerHelper\n{\n    private int $padding = 2;\n\n    public function output(array $args): void\n    {\n        $lengths = array_map(mb_strlen(...), $args);\n        $maxLength = max($lengths);\n        $bannerLength = $maxLength + $this->padding * 2;\n        foreach ($args as $line) {\n            $lineLength = mb_strlen($line);\n            $linePadding = (int)max($this->padding, $bannerLength - $lineLength - $this->padding);\n            $shortest = (int)min(array_map('strlen', $args));\n        }\n    }\n}",
            "<?php\nclass BannerHelper\n{\n    private int $padding = 2;\n\n    public function output(array $args): void\n    {\n        $lengths = array_map(mb_strlen(...), $args);\n        $maxLength = max($lengths);\n        $bannerLength = $maxLength + $this->padding * 2;\n        foreach ($args as $line) {\n            $lineLength = mb_strlen($line);\n            $linePadding = max($this->padding, $bannerLength - $lineLength - $this->padding);\n            $shortest = min(array_map('strlen', $args));\n        }\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_cast_of_max_or_min_of_values_maybe_of_another_type() {
        let source = "<?php\nclass BannerHelper\n{\n    private ?int $padding = 2;\n    private static int $width = 2;\n\n    public function output(array $args, $untyped, int $count): void\n    {\n        $lengths = array_map(mb_strlen(...), $args);\n        $maxLength = max($lengths);\n        $a = (int)$maxLength;\n        $b = (int)max($this->padding, 1);\n        $c = (int)max(self::$width, 1);\n        $d = (int)max($count, 1.5);\n        $e = (int)max($untyped);\n        $f = (int)max(array_map(fn($item) => 1, $args));\n        $g = (int)max(...$args);\n        $h = (string)max('a', $count);\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_cast_of_a_namespaced_or_first_class_callable_native_function_name() {
        check(
            "<?php\nfunction run(string $name)\n{\n    $short = (string) Some\\substr($name, 0, 3);\n    return (array) strlen(...);\n}",
            "<?php\nfunction run(string $name)\n{\n    $short = (string) Some\\substr($name, 0, 3);\n    return (array) strlen(...);\n}",
        );
    }

    #[test]
    fn keeps_a_cast_of_a_local_written_in_between() {
        check(
            "<?php\nfunction run($items)\n{\n    $object = new \\stdClass();\n    foreach ($items as $item) {\n        $object = $item;\n    }\n    $object = (object) $object;\n    $object = [];\n}",
            "<?php\nfunction run($items)\n{\n    $object = new \\stdClass();\n    foreach ($items as $item) {\n        $object = $item;\n    }\n    $object = (object) $object;\n    $object = [];\n}",
        );
    }

    #[test]
    fn keeps_a_cast_of_a_local_aliased_by_reference() {
        check(
            "<?php\nfunction run()\n{\n    $alias = &$object;\n    $object = new \\stdClass();\n    $alias = 1;\n    $object = (object) $object;\n    $object = [];\n}",
            "<?php\nfunction run()\n{\n    $alias = &$object;\n    $object = new \\stdClass();\n    $alias = 1;\n    $object = (object) $object;\n    $object = [];\n}",
        );
    }

    #[test]
    fn removes_a_cast_of_a_native_class_constant_of_the_type() {
        // MemcachedEngineTest of cakephp
        check(
            "<?php\nnamespace App;\nuse Memcached;\nfunction run()\n{\n    return [(bool) Memcached::HAVE_JSON, (string) Memcached::HAVE_JSON, (int) \\PDO::PARAM_INT];\n}",
            "<?php\nnamespace App;\nuse Memcached;\nfunction run()\n{\n    return [Memcached::HAVE_JSON, (string) Memcached::HAVE_JSON, \\PDO::PARAM_INT];\n}",
        );
    }

    #[test]
    fn keeps_a_cast_to_another_type() {
        check(
            "<?php\nfunction run(int $count)\n{\n    return (float) $count;\n}",
            "<?php\nfunction run(int $count)\n{\n    return (float) $count;\n}",
        );
    }

    #[test]
    fn keeps_a_cast_of_an_untyped_or_nullable_parameter() {
        check(
            "<?php\nfunction run($count, ?int $other, int $third = null)\n{\n    return [(int) $count, (int) $other, (int) $third];\n}",
            "<?php\nfunction run($count, ?int $other, int $third = null)\n{\n    return [(int) $count, (int) $other, (int) $third];\n}",
        );
    }

    #[test]
    fn keeps_an_int_cast_of_an_int_parameter_a_condition_proved_truthy() {
        let source = "<?php\nfunction run(int $start, int $limit, ?int $owner, bool $flag)\n{\n    if ($start) {\n        go((int) $start);\n    }\n    if ($limit && $flag) {\n        go((int) $limit);\n    }\n    if (!$owner) {\n        return;\n    }\n    go((int) $owner);\n}";
        check(source, source);
    }

    #[test]
    fn removes_an_int_cast_of_an_int_parameter_after_a_truthy_branch() {
        check(
            "<?php\nfunction run(int $start, int $limit, string $name)\n{\n    if ($start) {\n        go(1);\n    }\n    go((int) $start);\n    if (!$limit) {\n        go((int) $limit);\n    }\n    if ($name) {\n        go((string) $name);\n    }\n}",
            "<?php\nfunction run(int $start, int $limit, string $name)\n{\n    if ($start) {\n        go(1);\n    }\n    go($start);\n    if (!$limit) {\n        go($limit);\n    }\n    if ($name) {\n        go($name);\n    }\n}",
        );
    }

    #[test]
    fn removes_a_cast_of_a_parameter_passed_to_a_phpunit_assert() {
        check(
            "<?php\nclass SomeTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function testRedirectByCode(int $code): void\n    {\n        $response = $this->controller->redirect('http://cakephp.org', (int)$code);\n        $this->assertSame($code, $response->getStatusCode());\n    }\n}",
            "<?php\nclass SomeTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function testRedirectByCode(int $code): void\n    {\n        $response = $this->controller->redirect('http://cakephp.org', $code);\n        $this->assertSame($code, $response->getStatusCode());\n    }\n}",
        );
    }

    #[test]
    fn removes_a_cast_of_a_parameter_ahead_of_its_by_reference_call() {
        check(
            "<?php\nclass SomeTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test(int $code): void\n    {\n        $value = (int)$code;\n        $this->assertCode($code);\n    }\n\n    private function assertCode(&$code): void\n    {\n    }\n}",
            "<?php\nclass SomeTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test(int $code): void\n    {\n        $value = $code;\n        $this->assertCode($code);\n    }\n\n    private function assertCode(&$code): void\n    {\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_cast_of_a_reassigned_parameter() {
        check(
            "<?php\nfunction run(int $count)\n{\n    $count = 'a';\n    return (int) $count;\n}",
            "<?php\nfunction run(int $count)\n{\n    $count = 'a';\n    return (int) $count;\n}",
        );
    }

    #[test]
    fn removes_a_cast_passed_as_an_argument_as_rector_does() {
        check(
            "<?php\nfunction run(int $count)\n{\n    modify((int) $count);\n}",
            "<?php\nfunction run(int $count)\n{\n    modify($count);\n}",
        );
    }

    #[test]
    fn removes_a_cast_iterated_by_foreach() {
        check(
            "<?php\nfunction run(array $items)\n{\n    foreach ((array) $items as $item) {\n    }\n}",
            "<?php\nfunction run(array $items)\n{\n    foreach ($items as $item) {\n    }\n}",
        );
    }

    #[test]
    fn removes_a_cast_returned_by_reference_as_rector_does() {
        check(
            "<?php\nfunction &run(array $items)\n{\n    return (array) $items;\n}",
            "<?php\nfunction &run(array $items)\n{\n    return $items;\n}",
        );
    }

    #[test]
    fn keeps_a_cast_of_a_signed_operand() {
        check(
            "<?php\nfunction run(int $count)\n{\n    return 1-(int)-$count;\n}",
            "<?php\nfunction run(int $count)\n{\n    return 1-(int)-$count;\n}",
        );
    }

    #[test]
    fn keeps_native_function_cast_before_php80() {
        let source = "<?php\nfunction run(string $name)\n{\n    return (string) substr($name, 0, 3);\n}";
        assert_rule(&RemoveRecasting::with_version(Version::new(7, 4)), source, source);
    }

    #[test]
    fn keeps_a_cast_of_a_local_from_a_native_function_php80_changed_before_php80() {
        let source = "<?php\nfunction run(string $name)\n{\n    $name = substr($name, 0, 3);\n    return trim((string) $name);\n}";
        assert_rule(&RemoveRecasting::with_version(Version::new(7, 4)), source, source);
    }

    #[test]
    fn removes_a_native_function_cast_php80_kept_the_type_of_before_php80() {
        let source = "<?php\nfunction run(string $name)\n{\n    return (string) ucfirst($name);\n}";
        let expected = "<?php\nfunction run(string $name)\n{\n    return ucfirst($name);\n}";
        assert_rule(&RemoveRecasting::with_version(Version::new(7, 4)), source, expected);
    }

    #[test]
    fn removes_a_cast_of_a_local_from_a_native_function_before_php80() {
        let source = "<?php\nfunction run($title)\n{\n    $title = preg_replace('/[^a-z]+/u', ' ', $title);\n    $title = ucfirst($title);\n\n    return trim((string)$title);\n}";
        let expected = "<?php\nfunction run($title)\n{\n    $title = preg_replace('/[^a-z]+/u', ' ', $title);\n    $title = ucfirst($title);\n\n    return trim($title);\n}";
        assert_rule(&RemoveRecasting::with_version(Version::new(7, 4)), source, expected);
    }

    #[test]
    fn removes_a_json_encode_cast_with_the_throw_on_error_flag_before_php80() {
        let source = "<?php\nfunction run($data)\n{\n    return (string) json_encode($data, JSON_THROW_ON_ERROR);\n}";
        let expected = "<?php\nfunction run($data)\n{\n    return json_encode($data, JSON_THROW_ON_ERROR);\n}";
        assert_rule(&RemoveRecasting::with_version(Version::new(7, 3)), source, expected);
    }

    const OTHER: &str = "<?php\nnamespace Lib;\n\nclass Result\n{\n    public int $count = 1;\n    public ?int $maybeCount = null;\n\n    public function text(): string\n    {\n        return '';\n    }\n\n    public function maybe(): ?string\n    {\n        return null;\n    }\n}";

    fn check_with_signatures(body: &str, expected: &str) {
        let template =
            |body: &str| format!("<?php\nnamespace App;\n\nuse Lib\\Result;\n\nfunction run()\n{{\n    {body}\n}}");
        let mut signatures = Collector::new();
        with_root(OTHER, |_, root| signatures.collect(root));
        let rule = RemoveRecasting::with_collector(Some(Version::new(8, 0)), Arc::new(signatures));
        assert_rule(&rule, &template(body), &template(expected));
    }

    #[test]
    fn signatures_drops_a_cast_of_a_method_declaring_that_type() {
        check_with_signatures(
            "$result = new Result();\n    return (string) $result->text();",
            "$result = new Result();\n    return $result->text();",
        );
    }

    #[test]
    fn signatures_drops_a_cast_of_end_on_a_function_documenting_a_non_empty_shape() {
        let source = "<?php\nnamespace Cake\\Core {\n    if (!function_exists('Cake\\Core\\namespaceSplit')) {\n        /**\n         * @return array{0: string, 1: string} Array with 2 indexes.\n         */\n        function namespaceSplit(string $class): array\n        {\n            return ['', $class];\n        }\n    }\n\n    /**\n     * @return list<string>\n     */\n    function names(): array\n    {\n        return [];\n    }\n\n    /**\n     * @return array{a?: string}\n     */\n    function maybe(): array\n    {\n        return [];\n    }\n\n    /**\n     * @return array{0: string, 1: int}\n     */\n    function pair(): array\n    {\n        return ['', 1];\n    }\n\n    function local(): string\n    {\n        $parts = namespaceSplit(self::class);\n\n        return (string)end($parts);\n    }\n}\n\nnamespace {\n    if (!function_exists('namespaceSplit')) {\n        /**\n         * @return array{0: string, 1: string}\n         */\n        function namespaceSplit(string $class): array\n        {\n            return ['', $class];\n        }\n    }\n}\n\nnamespace Cake\\ORM {\n    use function Cake\\Core\\maybe;\n    use function Cake\\Core\\namespaceSplit;\n    use function Cake\\Core\\names;\n    use function Cake\\Core\\pair;\n\n    class Table\n    {\n        public function getTable(): string\n        {\n            if ($this->_table === null) {\n                $table = namespaceSplit(static::class);\n                $table = substr((string)end($table), 0, -5) ?: $this->_alias;\n                $this->_table = $table;\n            }\n\n            return $this->_table;\n        }\n\n        public function others(): array\n        {\n            $parts = namespaceSplit(static::class);\n            $names = names();\n            $maybe = maybe();\n            $pair = pair();\n            $sorted = namespaceSplit(static::class);\n            sort($sorted);\n\n            return [(string)reset($parts), (string)current($parts), (string)end($names), (string)end($maybe), (string)end($pair), (string)end($sorted)];\n        }\n    }\n}";
        let expected = "<?php\nnamespace Cake\\Core {\n    if (!function_exists('Cake\\Core\\namespaceSplit')) {\n        /**\n         * @return array{0: string, 1: string} Array with 2 indexes.\n         */\n        function namespaceSplit(string $class): array\n        {\n            return ['', $class];\n        }\n    }\n\n    /**\n     * @return list<string>\n     */\n    function names(): array\n    {\n        return [];\n    }\n\n    /**\n     * @return array{a?: string}\n     */\n    function maybe(): array\n    {\n        return [];\n    }\n\n    /**\n     * @return array{0: string, 1: int}\n     */\n    function pair(): array\n    {\n        return ['', 1];\n    }\n\n    function local(): string\n    {\n        $parts = namespaceSplit(self::class);\n\n        return (string)end($parts);\n    }\n}\n\nnamespace {\n    if (!function_exists('namespaceSplit')) {\n        /**\n         * @return array{0: string, 1: string}\n         */\n        function namespaceSplit(string $class): array\n        {\n            return ['', $class];\n        }\n    }\n}\n\nnamespace Cake\\ORM {\n    use function Cake\\Core\\maybe;\n    use function Cake\\Core\\namespaceSplit;\n    use function Cake\\Core\\names;\n    use function Cake\\Core\\pair;\n\n    class Table\n    {\n        public function getTable(): string\n        {\n            if ($this->_table === null) {\n                $table = namespaceSplit(static::class);\n                $table = substr(end($table), 0, -5) ?: $this->_alias;\n                $this->_table = $table;\n            }\n\n            return $this->_table;\n        }\n\n        public function others(): array\n        {\n            $parts = namespaceSplit(static::class);\n            $names = names();\n            $maybe = maybe();\n            $pair = pair();\n            $sorted = namespaceSplit(static::class);\n            sort($sorted);\n\n            return [reset($parts), current($parts), (string)end($names), (string)end($maybe), (string)end($pair), (string)end($sorted)];\n        }\n    }\n}";
        let mut signatures = Collector::new();
        with_root(source, |_, root| signatures.collect(root));
        let rule = RemoveRecasting::with_collector(Some(Version::new(8, 0)), Arc::new(signatures));
        assert_rule(&rule, source, expected);
    }

    #[test]
    fn signatures_keeps_a_cast_of_a_nullable_return() {
        check_with_signatures(
            "$result = new Result();\n    return (string) $result->maybe();",
            "$result = new Result();\n    return (string) $result->maybe();",
        );
    }

    #[test]
    fn signatures_keeps_a_cast_of_an_unproven_object() {
        check_with_signatures("return (string) $other->text();", "return (string) $other->text();");
    }

    #[test]
    fn signatures_drops_a_cast_of_a_property_declaring_that_type() {
        check_with_signatures(
            "$result = new Result();\n    $count = (int) $result->count;",
            "$result = new Result();\n    $count = $result->count;",
        );
    }

    fn check_own_signatures(source: &str, expected: &str) {
        let mut signatures = Collector::new();
        with_root(source, |_, root| signatures.collect(root));
        let rule = RemoveRecasting::with_collector(Some(Version::new(8, 0)), Arc::new(signatures));
        assert_rule(&rule, source, expected);
    }

    const FOREIGN_KEY: &str =
        "class ForeignKey\n{\n    public function getReferencedColumns(): array\n    {\n        return [];\n    }\n}";

    #[test]
    fn signatures_drops_a_cast_of_a_method_on_a_variable_narrowed_by_instanceof() {
        let source = |cast: &str| {
            format!(
                "<?php\n{FOREIGN_KEY}\n\nfunction run(array $constraints, string $name)\n{{\n    $constraint = $constraints[$name] ?? null;\n    if ($constraint instanceof ForeignKey) {{\n        return array_merge({cast}$constraint->getReferencedColumns(), []);\n    }}\n    return [];\n}}"
            )
        };
        check_own_signatures(&source("(array) "), &source(""));
    }

    #[test]
    fn signatures_keeps_a_cast_of_a_method_on_a_variable_reassigned_after_instanceof() {
        let source = format!(
            "<?php\n{FOREIGN_KEY}\n\nfunction run($constraint, $other)\n{{\n    if ($constraint instanceof ForeignKey) {{\n        $constraint = $other;\n        return (array) $constraint->getReferencedColumns();\n    }}\n    return (array) $constraint->getReferencedColumns();\n}}"
        );
        check_own_signatures(&source, &source);
    }

    #[test]
    fn signatures_drops_a_cast_of_a_method_on_a_variable_narrowed_by_an_assertion() {
        let source = |cast: &str| {
            format!(
                "<?php\n{FOREIGN_KEY}\n\nclass ForeignKeyTest extends \\PHPUnit\\Framework\\TestCase\n{{\n    public function testBuild(): void\n    {{\n        $key = make();\n        $this->assertInstanceOf(ForeignKey::class, $key);\n        $this->assertSame([], {cast}$key->getReferencedColumns());\n        $other = make();\n        assert($other instanceof ForeignKey);\n        $this->assertSame([], {cast}$other->getReferencedColumns());\n    }}\n}}"
            )
        };
        check_own_signatures(&source("(array) "), &source(""));
    }

    const REQUEST: &str = "class ServerRequest\n{\n    private bool $trustProxy = false;\n\n    public function getEnv(string $key): ?string\n    {\n        return null;\n    }\n\n    public function scheme(): string\n    {\n        if ($this->trustProxy && $this->getEnv('HTTP_X_FORWARDED_PROTO')) {\n            return CAST$this->getEnv('HTTP_X_FORWARDED_PROTO');\n        }\n        return 'http';\n    }\n\n    public function clientIp(): string\n    {\n        if ($this->trustProxy && $this->getEnv('HTTP_X_FORWARDED_FOR')) {\n            $addresses = array_map('trim', explode(',', CAST$this->getEnv('HTTP_X_FORWARDED_FOR')));\n            return $addresses[0];\n        }\n        return '';\n    }\n}";

    #[test]
    fn signatures_drops_a_cast_of_a_nullable_method_call_a_condition_proved_truthy() {
        let source = |cast: &str| format!("<?php\n{}", REQUEST.replace("CAST", cast));
        check_own_signatures(&source("(string) "), &source(""));
    }

    #[test]
    fn signatures_keeps_a_cast_of_a_truthy_call_repeated_after_a_side_effect() {
        for body in [
            "$this->reset();\n            return (string) $this->getEnv('X');",
            "return $this->reset() . (string) $this->getEnv('X');",
            "return (string) $this->getEnv('Y');",
        ] {
            let source = format!(
                "<?php\nclass ServerRequest\n{{\n    public function getEnv(string $key): ?string\n    {{\n        return null;\n    }}\n\n    public function reset(): string\n    {{\n        return '';\n    }}\n\n    public function scheme(): string\n    {{\n        if ($this->getEnv('X')) {{\n            {body}\n        }}\n        return '';\n    }}\n}}"
            );
            check_own_signatures(&source, &source);
        }
    }

    #[test]
    fn signatures_drops_a_cast_of_a_native_method_on_an_asserted_object() {
        let source = |cast: &str| {
            format!(
                "<?php\nclass XmlTest extends \\PHPUnit\\Framework\\TestCase\n{{\n    public function testBuild(): void\n    {{\n        $obj = Xml::build('<tag>value</tag>');\n        $this->assertInstanceOf(\\SimpleXMLElement::class, $obj);\n        $this->assertSame('tag', {cast}$obj->getName());\n    }}\n}}"
            )
        };
        check_own_signatures(&source("(string) "), &source(""));
    }

    #[test]
    fn signatures_drops_a_cast_of_a_parameter_passed_to_a_by_value_method() {
        check_own_signatures(
            "<?php\nclass Text\n{\n    public static function insert(int $count): int\n    {\n        static::clean($count);\n        $this->clean($count);\n        return (int) $count;\n    }\n\n    public static function clean(int $count): void\n    {\n    }\n}",
            "<?php\nclass Text\n{\n    public static function insert(int $count): int\n    {\n        static::clean($count);\n        $this->clean($count);\n        return $count;\n    }\n\n    public static function clean(int $count): void\n    {\n    }\n}",
        );
    }

    #[test]
    fn signatures_keeps_a_cast_of_a_parameter_passed_to_a_by_reference_method() {
        let text = |call: &str, cast: &str| {
            format!(
                "<?php\nclass Text\n{{\n    public static function insert(int $count): int\n    {{\n        {call}\n        return {cast}$count;\n    }}\n\n    public static function clean(&$count): void\n    {{\n    }}\n}}"
            )
        };
        let source = text("static::clean($count);", "(int) ");
        check_own_signatures(&source, &source);
        // the reference binds another argument, or PHPStan knows no such method
        for call in ["static::clean(1, $count);", "static::other($count);"] {
            check_own_signatures(&text(call, "(int) "), &text(call, ""));
        }
    }

    #[test]
    fn signatures_removes_a_cast_of_a_parameter_passed_past_the_declared_parameters() {
        check_own_signatures(
            "<?php\nclass Text\n{\n    public function insert(int $count): int\n    {\n        $this->clean(1, $count);\n        return (int) $count;\n    }\n\n    public function clean(int $count): void\n    {\n    }\n}",
            "<?php\nclass Text\n{\n    public function insert(int $count): int\n    {\n        $this->clean(1, $count);\n        return $count;\n    }\n\n    public function clean(int $count): void\n    {\n    }\n}",
        );
    }

    #[test]
    fn signatures_keeps_a_cast_of_a_nullable_property() {
        check_with_signatures(
            "$result = new Result();\n    $count = (int) $result->maybeCount;",
            "$result = new Result();\n    $count = (int) $result->maybeCount;",
        );
    }
    #[test]
    fn signatures_drops_a_cast_of_a_method_called_on_a_returned_object() {
        let source = |cast: &str| {
            format!(
                "<?php\nnamespace App;\n\ninterface Article\n{{\n    public function getUuid(): string;\n}}\n\ninterface ArticleRepository\n{{\n    public function getOneBy(array $filters): Article;\n}}\n\nfinal class CopyHandler\n{{\n    public function __construct(private ArticleRepository $articleRepository)\n    {{\n    }}\n\n    public function __invoke(array $filters): string\n    {{\n        $sourceArticle = $this->articleRepository->getOneBy($filters);\n        return {cast}$sourceArticle->getUuid();\n    }}\n}}"
            )
        };
        check_own_signatures(&source("(string) "), &source(""));
    }

    #[test]
    fn signatures_keeps_a_cast_of_a_method_called_on_a_scalar_return() {
        let source = "<?php\nnamespace App;\n\ninterface ArticleRepository\n{\n    public function getOneBy(array $filters): ?string;\n}\n\nfinal class CopyHandler\n{\n    public function __construct(private ArticleRepository $articleRepository)\n    {\n    }\n\n    public function __invoke(array $filters): string\n    {\n        $source = $this->articleRepository->getOneBy($filters);\n        return (string) $source->getUuid();\n    }\n}";
        check_own_signatures(source, source);
    }
    #[test]
    fn removes_a_cast_of_a_local_narrowed_to_string_by_an_elseif_chain() {
        let source = |cast: &str| {
            format!(
                "<?php\nfunction run(array $array): array\n{{\n    $parameters = [];\n    foreach ($array as $key => $value) {{\n        if (\\is_null($value)) {{\n            $parameters[$key] = 'null';\n        }} elseif (\\is_bool($value)) {{\n            $parameters[$key] = $value ? 'true' : 'false';\n        }} elseif (\\is_numeric($value)) {{\n            $parameters[$key] = $value;\n        }} elseif (\\is_scalar($value)) {{\n            $value = {cast}$value;\n            $parameters[$key] = $value;\n        }}\n    }}\n    return $parameters;\n}}"
            )
        };
        let expected = source("(string) ").replace("            $value = (string) $value;\n", "");
        check(&source("(string) "), &expected);
    }

    #[test]
    fn removes_a_cast_of_a_local_narrowed_by_an_early_exit() {
        check(
            "<?php\nfunction run($value)\n{\n    if (!is_string($value) || null === $value) {\n        return '';\n    }\n    return (string) $value;\n}",
            "<?php\nfunction run($value)\n{\n    if (!is_string($value) || null === $value) {\n        return '';\n    }\n    return $value;\n}",
        );
    }

    #[test]
    fn keeps_a_cast_of_a_local_narrowed_to_several_types() {
        for source in [
            "<?php\nfunction run($value)\n{\n    if (is_null($value)) {\n    } elseif (is_numeric($value)) {\n    } elseif (is_scalar($value)) {\n        return (string) $value;\n    }\n}",
            "<?php\nfunction run($value)\n{\n    if (null !== $value) {\n        return (string) $value;\n    }\n}",
            "<?php\nfunction run($value)\n{\n    if (is_int($value)) {\n        echo 1;\n    }\n    return (int) $value;\n}",
        ] {
            check(source, source);
        }
    }

    #[test]
    fn keeps_a_cast_of_a_narrowed_local_written_since() {
        for write in [
            "$value = load();",
            "modify($value);",
            "$value .= 'a';",
            "foreach (find() as $value) {\n        }",
        ] {
            let source = format!(
                "<?php\nfunction run($value)\n{{\n    if (is_int($value)) {{\n        {write}\n        return (int) $value;\n    }}\n}}"
            );
            check(&source, &source);
        }
        let aliased = "<?php\nfunction run($value)\n{\n    $alias = &$value;\n    if (is_int($value)) {\n        $alias = 'a';\n        return (int) $value;\n    }\n}";
        check(aliased, aliased);
    }
    #[test]
    fn removes_a_cast_of_locals_narrowed_by_webmozart_assertions() {
        let source = |cast: &str, end: &str| {
            format!(
                "<?php\nnamespace App;\n\nuse Webmozart\\Assert\\Assert;\n\nfunction run(array $filters, $queryBuilder)\n{{\n    $limit = $filters['limit'] ?? null;\n    if (null !== $limit) {{\n        Assert::integer($limit);\n        $queryBuilder->setMaxResults($limit);\n    }}\n\n    $page = $filters['page'] ?? null;\n    if (null !== $page) {{\n        Assert::integer($page);\n        Assert::notNull($limit);\n        $offset = {cast}($limit * ($page - 1)){end};\n    }}\n}}"
            )
        };
        check(
            &source("(int) ", ""),
            &source("", "").replace("($limit * ($page - 1))", "$limit * ($page - 1)"),
        );
    }

    #[test]
    fn keeps_a_cast_of_a_local_asserted_otherwise() {
        for assertion in [
            "Assert::nullOrInteger($limit);",
            "Assert::integer($other);",
            "\\Other\\Assert::integer($limit);",
        ] {
            let source = format!(
                "<?php\nnamespace App;\n\nuse Webmozart\\Assert\\Assert;\n\nfunction run($limit, $other)\n{{\n    {assertion}\n    return (int) $limit;\n}}"
            );
            check(&source, &source);
        }
        let without_not_null = "<?php\nnamespace App;\n\nuse Webmozart\\Assert\\Assert;\n\nfunction run($limit)\n{\n    if (null !== $limit) {\n        Assert::integer($limit);\n    }\n    return (int) $limit;\n}";
        check(without_not_null, without_not_null);
    }
    #[test]
    fn signatures_drops_a_cast_of_a_method_called_on_an_object_asserted_by_webmozart() {
        let source = |cast: &str| {
            format!(
                "<?php\nnamespace App;\n\nuse Webmozart\\Assert\\Assert;\n\ninterface CustomUrl\n{{\n    public function getUuid(): string;\n}}\n\nfinal class TrashHandler\n{{\n    public function store(object $customUrl): string\n    {{\n        Assert::isInstanceOf($customUrl, CustomUrl::class);\n        Assert::notNull($customUrl);\n        return {cast}$customUrl->getUuid();\n    }}\n}}"
            )
        };
        check_own_signatures(&source("(string) "), &source(""));
        let reversed = source("(string) ").replace(
            "Assert::isInstanceOf($customUrl, CustomUrl::class)",
            "Assert::isInstanceOf(CustomUrl::class, $customUrl)",
        );
        check_own_signatures(&reversed, &reversed);
    }

    #[test]
    fn signatures_drops_a_cast_of_a_call_a_ternary_checks_for_null() {
        let source = |cast: &str| {
            format!(
                "<?php\nclass Order\n{{\n    public function getWeight(): ?float\n    {{\n        return null;\n    }}\n}}\n\nfunction map(Order $order, $dto)\n{{\n    $dto->weight = $order->getWeight() !== null ? {cast}$order->getWeight() : null;\n}}"
            )
        };
        check_own_signatures(&source("(float) "), &source(""));
    }

    #[test]
    fn signatures_drops_a_bool_cast_of_a_method_declaring_bool() {
        let source = |cast: &str| {
            format!(
                "<?php\nclass Module\n{{\n    public function isEnabled(): bool\n    {{\n        return true;\n    }}\n}}\n\nfunction run(Module $module)\n{{\n    return {cast}$module->isEnabled();\n}}"
            )
        };
        check_own_signatures(&source("(bool) "), &source(""));
    }

    #[test]
    fn drops_a_cast_of_base64_decode_without_the_strict_flag() {
        check(
            "<?php\nfunction run(string $key)\n{\n    return [(string) base64_decode($key), (string) base64_decode($key, true)];\n}",
            "<?php\nfunction run(string $key)\n{\n    return [base64_decode($key), (string) base64_decode($key, true)];\n}",
        );
    }

    #[test]
    fn signatures_drops_a_cast_of_a_property_narrowed_by_a_null_coalescing_assignment() {
        let source = |cast: &str| {
            format!(
                "<?php\nclass Collection\n{{\n    protected ?int $total = null;\n\n    public function getSize(): int\n    {{\n        $this->total ??= count([]);\n        return {cast}$this->total;\n    }}\n}}"
            )
        };
        check_own_signatures(&source("(int) "), &source(""));
    }

    #[test]
    fn drops_a_cast_below_a_switch_covering_both_bools() {
        let source = |cases: &str, cast: &str| {
            format!(
                "<?php\nfunction run(bool $value): bool\n{{\n    switch ($enabled = $value) {{\n{cases}    }}\n\n    return {cast}$enabled;\n}}"
            )
        };
        let both = "        case true:\n            return true;\n        case false:\n            return false;\n";
        check(&source(both, "(bool) "), &source(both, ""));
        // with a case left out the return runs, and PHPStan reads the subject as the cases left it
        let one = "        case true:\n            return true;\n";
        check(&source(one, "(bool) "), &source(one, "(bool) "));
    }

    #[test]
    fn signatures_drops_an_int_cast_of_abs_of_a_documented_int() {
        // laravel/framework src/Illuminate/Support/Pluralizer.php
        let source = |cast: &str| {
            format!(
                "<?php\nclass Pluralizer\n{{\n    /**\n     * @param  int|array|\\Countable  $count\n     * @param  int  $other\n     */\n    public static function plural($count, $other, $value)\n    {{\n        if (is_countable($count)) {{\n            $count = count($count);\n        }}\n\n        return [{cast}abs($count), {cast}abs($other), (int) abs($value)];\n    }}\n}}"
            )
        };
        check_own_signatures(&source("(int) "), &source(""));
    }
}
