//! Casts a `substr()` result to string: PHP 8.0 returns an empty string where older versions returned false. The
//! cast is left out where false and the empty string read the same - a condition, a negation, a comparison with
//! false, an operand, an array key - or where the value goes to a parameter accepting false.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{ExprBrackets, ExprCastString, ExprFunctionCall, IntoNode, Node, StmtClass};
use php_parser::token::TokenId;
use php_parser::visitor::walk::for_each_child;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::{
    is_binary_operation, lead_with_space, node_id, replace_with_parent, substitute,
};
use rustor_base::rule::internal::funccall::{named, single_name_part};
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::inspect;
use rustor_base::rule::internal::phpstring;
use rustor_base::rule::internal::samefile::{self, Declarations};
use rustor_base::rule::internal::scope;
use rustor_base::rule::internal::tokens;

/// Per native function, which parameters accept false - a mixed one; the last entry repeats for a variadic tail.
fn false_accepting_native(name: &str) -> Option<&'static [bool]> {
    Some(match name {
        "sprintf" | "printf" => &[false, true],
        "var_dump" | "serialize" | "gettype" | "strval" | "boolval" | "floatval" | "is_string" | "is_bool"
        | "is_null" | "is_scalar" => &[true],
        "var_export" | "print_r" | "intval" => &[true, false],
        "json_encode" | "in_array" => &[true, false, false],
        _ => return None,
    })
}

/// Whether a declared type name admits false.
fn is_false_accepting_type(name: &str) -> bool {
    matches!(name, "mixed" | "bool" | "false")
}

/// Casts `substr()` results that may be false to string.
pub struct SubstrFalsy;

impl Rule for SubstrFalsy {
    fn name(&self) -> &'static str {
        "downgrade-substr-falsy"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["substr"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut to_cast = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let mut parents: HashMap<usize, &Node<'a>> = HashMap::new();
            inspect(tree, &mut |node| {
                for_each_child(node, &mut |child| {
                    parents.insert(node_id(child), node);
                });
                true
            });

            let declarations = samefile::collect(tree);
            let mut false_accepting = HashSet::new();
            scope::walk(tree, &mut |node, scope| {
                let class = match scope.class_like {
                    Some(Node::StmtClass(class)) => Some(&**class),
                    _ => None,
                };
                if let Some((params, arguments)) = callee(node, declarations.as_ref(), class) {
                    mark_false_accepting(&params, arguments, &mut false_accepting);
                }
            });

            inspect(tree, &mut |node| {
                if let Some(call) = substr_call(node)
                    && !false_accepting.contains(&node_id(node))
                    && !reads_false_as_empty(node, &parents)
                    && !never_false(call)
                {
                    to_cast.insert(node_id(node));
                }
                true
            });
        }
        if to_cast.is_empty() {
            return false;
        }

        let arena = context.arena;
        replace_with_parent(root, &mut |node, parent| {
            if !to_cast.remove(&node_id(node)) {
                return None;
            }
            let mut call = std::mem::replace(node, ExprBrackets::default().node(arena));
            let cast = ExprCastString {
                cast_tkn: Some(tokens::token(arena, TokenId::T_STRING_CAST, "(string)")),
                ..Default::default()
            }
            .node(arena);
            let mut replacement = substitute(arena, cast, &mut call, parent);
            lead_with_space(arena, &mut call);
            let cast = match &mut replacement {
                Node::ExprBrackets(brackets) => match &mut brackets.expr {
                    Some(Node::ExprCastString(cast)) => cast,
                    _ => return None,
                },
                Node::ExprCastString(cast) => cast,
                _ => return None,
            };
            cast.expr = Some(call);
            Some(replacement)
        });
        true
    }
}

/// Matches `substr()` with an offset and an optional length.
fn substr_call<'t, 'a>(node: &'t Node<'a>) -> Option<&'t ExprFunctionCall<'a>> {
    named(node, "substr", 2).or_else(|| named(node, "substr", 3))
}

/// Whether the call sits where false reads like the empty string.
fn reads_false_as_empty<'a>(call: &Node<'a>, parents: &HashMap<usize, &Node<'a>>) -> bool {
    let mut child = node_id(call);
    let mut parent = parents.get(&child).copied();
    while let Some(brackets @ Node::ExprBrackets(_)) = parent {
        child = node_id(brackets);
        parent = parents.get(&child).copied();
    }
    let Some(parent) = parent else {
        return false;
    };
    let is_child = |slot: &Option<Node<'_>>| slot.as_ref().is_some_and(|slot| node_id(slot) == child);

    match parent {
        Node::ExprCastArray(_)
        | Node::ExprCastBool(_)
        | Node::ExprCastDouble(_)
        | Node::ExprCastInt(_)
        | Node::ExprCastObject(_)
        | Node::ExprCastString(_)
        | Node::ExprCastUnset(_)
        | Node::ExprEmpty(_)
        | Node::ExprBooleanNot(_) => true,
        Node::ExprAssignBitwiseAnd(_)
        | Node::ExprAssignBitwiseOr(_)
        | Node::ExprAssignBitwiseXor(_)
        | Node::ExprAssignCoalesce(_)
        | Node::ExprAssignConcat(_)
        | Node::ExprAssignDiv(_)
        | Node::ExprAssignMinus(_)
        | Node::ExprAssignMod(_)
        | Node::ExprAssignMul(_)
        | Node::ExprAssignPlus(_)
        | Node::ExprAssignPow(_)
        | Node::ExprAssignShiftLeft(_)
        | Node::ExprAssignShiftRight(_) => true,
        Node::ExprTernary(typed) => typed.if_true.is_none() && is_child(&typed.cond),
        Node::StmtIf(typed) => is_child(&typed.cond),
        Node::StmtWhile(typed) => is_child(&typed.cond),
        Node::StmtDo(typed) => is_child(&typed.cond),
        Node::ExprArrayItem(typed) => is_child(&typed.key),
        Node::ExprArrayDimFetch(typed) => is_child(&typed.dim),
        _ => is_binary_operation(parent),
    }
}

/// Whether the call provably returns a string: a literal call with a non-empty result, a non-positive offset
/// without a length, or with a non-negative one.
fn never_false(call: &ExprFunctionCall<'_>) -> bool {
    let arguments = call.args.as_deref().unwrap_or_default();
    let expression = |index: usize| match arguments.get(index) {
        Some(Node::Argument(argument)) => argument.expr.as_ref(),
        _ => None,
    };
    let haystack = expression(0).and_then(string_literal);
    let offset = expression(1).and_then(int_literal);
    let has_length = arguments.len() == 3;
    let length = if has_length {
        expression(2).and_then(int_literal)
    } else {
        None
    };

    if let (Some(haystack), Some(offset)) = (&haystack, offset)
        && (!has_length || length.is_some())
        && !substr_is_empty(haystack.len() as i64, offset, length.unwrap_or(0), has_length)
    {
        return true;
    }
    let Some(offset) = offset else {
        return false;
    };
    if offset > 0 {
        return false;
    }
    !has_length || length.is_some_and(|length| length >= 0)
}

/// Whether PHP 8 `substr()` returns the empty string.
fn substr_is_empty(size: i64, mut offset: i64, length: i64, has_length: bool) -> bool {
    if offset < 0 {
        offset = size.wrapping_add(offset).max(0);
    }
    if offset > size {
        return true;
    }
    let mut end = size;
    if has_length {
        end = if length < 0 {
            size.wrapping_add(length)
        } else {
            offset.wrapping_add(length).min(size)
        };
    }
    end <= offset
}

fn string_literal(expr: &Node<'_>) -> Option<Vec<u8>> {
    let Node::ScalarString(literal) = expr else {
        return None;
    };
    phpstring::decode(literal.value.unwrap_or_default()).map(|(value, _)| value)
}

/// Reads a decimal int literal, negated or not.
fn int_literal(expr: &Node<'_>) -> Option<i64> {
    let (sign, expr) = match expr {
        Node::ExprUnaryMinus(minus) => (-1, minus.expr.as_ref()?),
        _ => (1, expr),
    };
    let Node::ScalarLnumber(number) = expr else {
        return None;
    };
    let value: i64 = text(number.value).parse().ok()?;
    Some(sign * value)
}

struct ParamInfo {
    name: String,
    accepts_false: bool,
    variadic: bool,
}

/// The parameters of a call declared in the same file, or the false-accepting positions of a known native
/// function, with the call's arguments.
fn callee<'t, 'a>(
    node: &'t Node<'a>,
    declarations: Option<&Declarations<'_, 'a>>,
    class: Option<&StmtClass<'a>>,
) -> Option<(Vec<ParamInfo>, &'t [Node<'a>])> {
    match node {
        Node::ExprFunctionCall(call) => {
            let part = single_name_part(call.function.as_ref())?;
            let name = text(part.value).to_lowercase();
            let arguments = call.args.as_deref().unwrap_or_default();
            if let Some(function) = declarations.and_then(|declarations| declarations.functions.get(&name)) {
                return Some((
                    declared_params(function.params.as_deref().unwrap_or_default()),
                    arguments,
                ));
            }
            let positions = false_accepting_native(&name)?;
            let params = positions
                .iter()
                .enumerate()
                .map(|(index, &accepts_false)| ParamInfo {
                    name: String::new(),
                    accepts_false,
                    variadic: index == positions.len() - 1,
                })
                .collect();
            Some((params, arguments))
        }
        Node::ExprMethodCall(call) => {
            if !samefile::is_this(call.var.as_ref()) {
                return None;
            }
            let name = identifier_name(call.method.as_ref())?;
            let method = samefile::find_method(class, name)?;
            Some((
                declared_params(method.params.as_deref().unwrap_or_default()),
                call.args.as_deref().unwrap_or_default(),
            ))
        }
        Node::ExprStaticCall(call) => {
            let name = identifier_name(call.call.as_ref())?;
            let target = named_class(call.class.as_ref(), declarations, class)?;
            let method = samefile::find_method(Some(target), name)?;
            Some((
                declared_params(method.params.as_deref().unwrap_or_default()),
                call.args.as_deref().unwrap_or_default(),
            ))
        }
        Node::ExprNew(call) => {
            let target = named_class(call.class.as_ref(), declarations, class)?;
            let method = samefile::find_method(Some(target), "__construct")?;
            Some((
                declared_params(method.params.as_deref().unwrap_or_default()),
                call.args.as_deref().unwrap_or_default(),
            ))
        }
        _ => None,
    }
}

/// Resolves `self`, `static` or a same-file class name.
fn named_class<'c, 'a>(
    name: Option<&Node<'a>>,
    declarations: Option<&Declarations<'c, 'a>>,
    class: Option<&'c StmtClass<'a>>,
) -> Option<&'c StmtClass<'a>> {
    if let Some(Node::Identifier(identifier)) = name
        && text(identifier.value).eq_ignore_ascii_case("static")
    {
        return class;
    }
    let short = samefile::unqualified_name(name)?;
    if short.eq_ignore_ascii_case("self") || short.eq_ignore_ascii_case("static") {
        return class;
    }
    declarations?.classes.get(&short.to_lowercase()).copied()
}

fn declared_params(params: &[Node<'_>]) -> Vec<ParamInfo> {
    params
        .iter()
        .filter_map(|param| {
            let Node::Parameter(param) = param else {
                return None;
            };
            let name = match &param.var {
                Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()).unwrap_or_default(),
                _ => "",
            };
            Some(ParamInfo {
                name: name.strip_prefix('$').unwrap_or(name).to_string(),
                accepts_false: type_accepts_false(param.r#type.as_ref()),
                variadic: param.variadic_tkn.is_some(),
            })
        })
        .collect()
}

/// Whether a declared parameter type admits false: an untyped parameter, mixed, bool or false, alone or in a union.
fn type_accepts_false(type_node: Option<&Node<'_>>) -> bool {
    match type_node {
        None => true,
        Some(Node::Union(typed)) => typed
            .types
            .iter()
            .flatten()
            .any(|member| type_accepts_false(Some(member))),
        Some(name @ Node::Name(_)) => {
            samefile::unqualified_name(Some(name)).is_some_and(|name| is_false_accepting_type(&name.to_lowercase()))
        }
        Some(Node::Identifier(typed)) => is_false_accepting_type(&text(typed.value).to_lowercase()),
        _ => false,
    }
}

/// Marks the arguments passed to a parameter accepting false.
fn mark_false_accepting(params: &[ParamInfo], arguments: &[Node<'_>], false_accepting: &mut HashSet<usize>) {
    for (index, argument) in arguments.iter().enumerate() {
        let Node::Argument(argument) = argument else {
            continue;
        };
        let Some(expr) = &argument.expr else {
            continue;
        };
        if param_at(params, index, argument.name.as_ref()).is_some_and(|param| param.accepts_false) {
            false_accepting.insert(node_id(expr));
        }
    }
}

fn param_at<'p>(params: &'p [ParamInfo], index: usize, name: Option<&Node<'_>>) -> Option<&'p ParamInfo> {
    if let Some(name) = name {
        let argument_name = identifier_name(Some(name))?;
        return params.iter().find(|param| param.name == argument_name);
    }
    if index < params.len() {
        return params.get(index);
    }
    params.last().filter(|param| param.variadic)
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::SubstrFalsy;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&SubstrFalsy, Version::new(8, 0), source, expected);
    }

    #[test]
    fn casts_a_possibly_false_result() {
        check(
            "<?php function run(string $name) { return substr($name, 2); }",
            "<?php function run(string $name) { return (string) substr($name, 2); }",
        );
    }

    #[test]
    fn casts_a_literal_call_with_an_empty_result() {
        check(
            "<?php return substr(\"a\", 2);",
            "<?php return (string) substr(\"a\", 2);",
        );
    }

    #[test]
    fn casts_a_zero_offset_with_a_negative_length() {
        check(
            "<?php return substr($name, 0, -5);",
            "<?php return (string) substr($name, 0, -5);",
        );
    }

    #[test]
    fn casts_an_argument_of_a_parameter_rejecting_false() {
        check(
            "<?php class Some { public function run() { return $this->execute(substr('a', 2)); } private function execute(string $value) {} }",
            "<?php class Some { public function run() { return $this->execute((string) substr('a', 2)); } private function execute(string $value) {} }",
        );
    }

    #[test]
    fn skips_an_argument_of_a_parameter_accepting_false() {
        check(
            "<?php class Some { public function run() { return $this->execute(substr('a', 2)); } private function execute(false|string $value) {} }",
            "<?php class Some { public function run() { return $this->execute(substr('a', 2)); } private function execute(false|string $value) {} }",
        );
    }

    #[test]
    fn skips_a_constructor_argument_accepting_false() {
        check(
            "<?php class Some { public function __construct(false|string $value) {} public function run() { new self(substr('a', 2)); } }",
            "<?php class Some { public function __construct(false|string $value) {} public function run() { new self(substr('a', 2)); } }",
        );
    }

    #[test]
    fn skips_a_sprintf_value() {
        check(
            "<?php return sprintf('Value: %s', substr($name, 2));",
            "<?php return sprintf('Value: %s', substr($name, 2));",
        );
    }

    #[test]
    fn skips_the_contexts_reading_false_like_an_empty_string() {
        check(
            "<?php (bool) substr($a, 2); empty(substr($a, 2)); ! substr($a, 2); $a .= substr($a, 2); substr($a, 2) ?: 'x'; substr($a, 2) === false; substr($a, 2) . substr($b, 2); if (substr($a, 2)) {} $data[substr($a, 2)] = 1; $items = [substr($a, 2) => 1];",
            "<?php (bool) substr($a, 2); empty(substr($a, 2)); ! substr($a, 2); $a .= substr($a, 2); substr($a, 2) ?: 'x'; substr($a, 2) === false; substr($a, 2) . substr($b, 2); if (substr($a, 2)) {} $data[substr($a, 2)] = 1; $items = [substr($a, 2) => 1];",
        );
    }

    #[test]
    fn skips_a_result_that_is_never_false() {
        check(
            "<?php substr(\"abc\", 2); substr($name, -1); substr($name, 0); substr($name, 0, 10);",
            "<?php substr(\"abc\", 2); substr($name, -1); substr($name, 0); substr($name, 0, 10);",
        );
    }

    #[test]
    fn skips_a_result_already_cast() {
        check(
            "<?php return (string) substr(\"a\", 2);",
            "<?php return (string) substr(\"a\", 2);",
        );
    }
}
