//! Drops an (int), (float), (bool), (array), (string) or (object) cast whose operand provably has that type
//! already: a literal, a cast, a comparison, a typed parameter or local nothing retypes, or a call to an own
//! method declaring that return type - or, with the project-wide signatures, a method or typed property every
//! class the object is proven to be declares with that type. Like Rector, parentheses around the operand stay
//! only where precedence needs them; the cast stays where it separates two signs or carries a comment.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Arena, ExprPropertyFetch, Node};
use php_parser::token::Token;
use php_parser::version::Version;

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall::single_name_part;
use rustor_base::rule::internal::nativefunction;
use rustor_base::rule::internal::nativetype::{Kind, Options, Resolver};
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{self, comment_text, leading_token, set_leading_trivia, token_comments};
use rustor_base::rule::internal::objecttype::{self, Scope};
use rustor_base::rule::internal::phpunit::by_value_assert_calls;
use rustor_base::rule::internal::precedence;
use rustor_base::rule::internal::truthycall::truthy_repeated_calls;

/// Removes casts to the type the operand already has.
#[derive(Default)]
pub struct RemoveRecasting {
    php_version: Option<Version>,
    signatures: Option<Arc<Collector>>,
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
        }
    }

    /// The casts, by address, whose operand provably has the cast's type.
    fn redundant_casts(&self, root: &Node<'_>) -> HashSet<usize> {
        // a variable passed to a PHPUnit assert or to a method taking every argument by value keeps its type
        let by_value_asserts = by_value_assert_calls(root);
        let by_value_calls = self.by_value_member_calls(root);
        // php 8.0 made native functions throw on bad input instead of returning null or false
        let knows_native_functions = self
            .php_version
            .is_none_or(|version| !version.less(&Version::new(8, 0)));
        let options = Options {
            native_functions: knows_native_functions,
        };
        let resolver = Resolver::with_options(
            root,
            &|call| by_value_asserts.contains(call) || by_value_calls.contains(&address(call)),
            options,
        );
        let member_kinds = self.member_kinds(root);
        let mut found = HashSet::new();
        nodewalk::inspect(root, &mut |node| {
            let Some((_, Some(operand), kind)) = cast(node) else {
                return true;
            };
            let member_kind = member_kinds.get(&address(operand)).copied().unwrap_or_default();
            if resolver.kind(operand) != kind
                && (!knows_native_functions || native_kind(operand) != kind)
                && member_kind != kind
                && (kind != Kind::String || !is_throwing_json_encode(operand))
                && (kind != Kind::String || !is_string_replace(operand, &resolver))
            {
                return true;
            }
            match operand {
                Node::ExprPropertyFetch(_) if member_kind != kind => return true,
                Node::ExprUnaryMinus(_)
                | Node::ExprUnaryPlus(_)
                | Node::ExprArrayDimFetch(_)
                | Node::ExprNullsafePropertyFetch(_)
                | Node::ExprStaticPropertyFetch(_) => return true,
                _ => {}
            }
            match leading_token(operand) {
                Some(leading) if token_comments(Some(leading)).is_empty() => {
                    found.insert(address(node));
                }
                _ => {}
            }
            true
        });
        found
    }

    /// The method and static calls, by address, whose object or class is proven and every method they may reach
    /// takes the passed arguments by value. An override must take the same parameters by reference, so it holds
    /// for any subclass; an argument past the declared parameters could bind an extra one of an override.
    fn by_value_member_calls(&self, root: &Node<'_>) -> HashSet<usize> {
        let mut calls = HashSet::new();
        let Some(signatures) = self.signatures.as_deref() else {
            return calls;
        };
        let objects = objecttype::Resolver::new(root, None);
        objecttype::walk(root, &mut |node, scope| {
            let (class_names, method, arguments) = match node {
                Node::ExprMethodCall(call) => (
                    call.var.as_ref().and_then(|object| objects.object_types(object, scope)),
                    call.method.as_ref(),
                    &call.args,
                ),
                Node::ExprStaticCall(call) => (
                    call.class.as_ref().and_then(|class| objects.class_types(class, scope)),
                    call.call.as_ref(),
                    &call.args,
                ),
                _ => return,
            };
            let (Some(class_names), Some(method_name)) = (class_names, identifier_name(method)) else {
                return;
            };
            let arguments: Vec<_> = arguments.iter().flatten().collect();
            let positional = arguments.iter().all(|argument| {
                matches!(argument, Node::Argument(argument) if argument.name.is_none() && argument.variadic_tkn.is_none())
            });
            if class_names.is_empty() || !positional {
                return;
            }
            let by_value = class_names.iter().all(|class_name| {
                signatures
                    .declared_method(class_name, method_name)
                    .is_some_and(|method| {
                        arguments.len() <= method.params.len()
                            && method
                                .params
                                .iter()
                                .all(|parameter| !parameter.by_reference && !parameter.variadic)
                    })
            });
            if by_value {
                calls.insert(address(node));
            }
        });
        calls
    }

    /// Types, by address, each method call whose object is proven to be of classes that all declare the method
    /// with the same scalar or array return type, and each property fetch likewise. An override declares that
    /// type too, so it holds for any subclass. A repeat of a call an `if` condition proved truthy drops the null
    /// and false of its type.
    fn member_kinds(&self, root: &Node<'_>) -> HashMap<usize, Kind> {
        let mut kinds = HashMap::new();
        let Some(signatures) = self.signatures.as_deref() else {
            return kinds;
        };
        let objects = objecttype::Resolver::new(root, None);
        let truthy_calls = truthy_repeated_calls(root);
        objecttype::walk(root, &mut |node, scope| {
            if let Node::ExprPropertyFetch(fetch) = node {
                if let Some(kind) = property_kind(signatures, &objects, fetch, scope) {
                    kinds.insert(address(node), kind);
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
                let declared = if truthy_calls.contains(&address(node)) {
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
            kinds.insert(address(node), kind);
        });
        kinds
    }
}

impl Rule for RemoveRecasting {
    fn name(&self) -> &'static str {
        "remove-recasting"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let redundant = self.redundant_casts(root);
        if redundant.is_empty() {
            return false;
        }
        let arena = context.arena;
        // whether each picked cast, by address, may drop the parentheses around its operand
        let unbracketed: RefCell<HashMap<usize, bool>> = RefCell::new(HashMap::new());
        nodewalk::replace_with_parent(
            root,
            &mut |node, parent| {
                if !redundant.contains(&address(node)) {
                    return false;
                }
                let unbracket = matches!(
                    cast(node),
                    Some((_, Some(Node::ExprBrackets(brackets)), _))
                        if brackets.expr.as_ref().is_some_and(|inner| {
                            !precedence::needs_brackets(parent, precedence::level(inner))
                        })
                );
                unbracketed.borrow_mut().insert(address(node), unbracket);
                true
            },
            &mut |node| {
                let unbracket = *unbracketed.borrow().get(&address(node))?;
                remove_cast(arena, node, unbracket)
            },
        );
        true
    }
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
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

/// The kind of a property fetch whose object is proven to be of classes that all declare the property with the
/// same scalar or array type. Property types are invariant, so it holds for any subclass.
fn property_kind<'t, 'a>(
    signatures: &Collector,
    objects: &objecttype::Resolver<'t, 'a, '_>,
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
fn is_string_replace(operand: &Node<'_>, resolver: &Resolver<'_, '_>) -> bool {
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
    subject.is_some_and(|subject| resolver.kind(subject) == Kind::String)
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
            "<?php\nfunction run()\n{\n    $object = new \\stdClass();\n    $object = $object;\n    $object = (array) $object;\n}",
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
        check(source, source);
        assert_rule(
            &RemoveRecasting::with_version(Version::new(7, 4)),
            "<?php\nfunction run(string $text)\n{\n    $substr = 'mb_substr';\n    return (string)$substr($text, 1);\n}",
            "<?php\nfunction run(string $text)\n{\n    $substr = 'mb_substr';\n    return (string)$substr($text, 1);\n}",
        );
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
    fn removes_a_cast_of_a_parameter_passed_to_a_phpunit_assert() {
        check(
            "<?php\nclass SomeTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function testRedirectByCode(int $code): void\n    {\n        $response = $this->controller->redirect('http://cakephp.org', (int)$code);\n        $this->assertSame($code, $response->getStatusCode());\n    }\n}",
            "<?php\nclass SomeTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function testRedirectByCode(int $code): void\n    {\n        $response = $this->controller->redirect('http://cakephp.org', $code);\n        $this->assertSame($code, $response->getStatusCode());\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_cast_of_a_parameter_passed_to_an_own_assert_helper() {
        let source = "<?php\nclass SomeTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test(int $code): void\n    {\n        $value = (int)$code;\n        $this->assertCode($code);\n    }\n\n    private function assertCode(&$code): void\n    {\n    }\n}";
        check(source, source);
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
        for call in [
            "static::clean($count);",
            "static::clean(1, $count);",
            "static::other($count);",
        ] {
            let source = format!(
                "<?php\nclass Text\n{{\n    public static function insert(int $count): int\n    {{\n        {call}\n        return (int) $count;\n    }}\n\n    public static function clean(&$count): void\n    {{\n    }}\n}}"
            );
            check_own_signatures(&source, &source);
        }
    }

    #[test]
    fn signatures_keeps_a_cast_of_a_parameter_passed_past_the_declared_parameters() {
        let source = "<?php\nclass Text\n{\n    public function insert(int $count): int\n    {\n        $this->clean(1, $count);\n        return (int) $count;\n    }\n\n    public function clean(int $count): void\n    {\n    }\n}";
        check_own_signatures(source, source);
    }

    #[test]
    fn signatures_keeps_a_cast_of_a_nullable_property() {
        check_with_signatures(
            "$result = new Result();\n    $count = (int) $result->maybeCount;",
            "$result = new Result();\n    $count = (int) $result->maybeCount;",
        );
    }
}
