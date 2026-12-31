//! Turns the string type of PHPUnit's `new IsType()` constraint into the
//! NativeType enum, the only type it accepts since PHPUnit 12 - port of
//! Rector's IsTypeStringToNativeTypeEnumRector.
//!
//! A variable of unknown type counts as a string when its function assigns it
//! one. Anything else that is not proven a string stays, as it can be the enum.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Arena, ExprClassConstFetch, ExprStaticCall, IntoNode, Node};
use php_parser::token::TokenId;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::string_value;
use rustor_base::rule::internal::flow::{Kind, TypeMap};
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, identifier, identifier_name};
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token, set_leading_trivia};
use rustor_base::rule::internal::phpunit::{argument, wrap_arguments};
use rustor_base::rule::internal::returnscope::variable_name;
use rustor_base::rule::internal::scope;
use rustor_base::rule::internal::tokens;

const IS_TYPE_CLASS: &str = "PHPUnit\\Framework\\Constraint\\IsType";
const NATIVE_TYPE_ENUM: &str = "PHPUnit\\Framework\\NativeType";

/// What replaces the type of a constraint.
#[derive(Clone, Copy)]
enum Replacement {
    /// `NativeType::Int`
    Case(&'static str),
    /// `NativeType::from($type)`
    From,
}

/// Turns `new IsType('int')` into `new IsType(\PHPUnit\Framework\NativeType::Int)`.
#[derive(Default)]
pub struct IsTypeStringToNativeTypeEnum {
    signatures: Option<Arc<Collector>>,
}

impl IsTypeStringToNativeTypeEnum {
    /// Also types the calls by the return type the collected classes declare.
    pub fn with_signatures(mut self, signatures: Arc<Collector>) -> Self {
        self.signatures = Some(signatures);
        self
    }
}

impl Rule for IsTypeStringToNativeTypeEnum {
    fn name(&self) -> &'static str {
        "is-type-string-to-native-type-enum"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let replacements = replacements(root, context, self.signatures.as_deref());
        if replacements.is_empty() {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::Argument(argument) = node
                && let Some(replacement) = argument.expr.as_ref().and_then(|expr| replacements.get(&address(expr)))
                && let Some(expr) = argument.expr.take()
            {
                argument.expr = Some(native_type(context.arena, expr, *replacement));
                changed = true;
                return false;
            }
            true
        });
        changed
    }
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node) as usize
}

/// The type of each constraint to replace, by the address of its expression.
fn replacements(
    root: &Node<'_>,
    context: &FileContext<'_>,
    signatures: Option<&Collector>,
) -> HashMap<usize, Replacement> {
    let mut types = Vec::new();
    scope::walk(root, &mut |node, scope| {
        if let Some(expr) = constraint_type(node) {
            types.push((expr, scope.function));
        }
    });
    if types.is_empty() {
        return HashMap::new();
    }
    let flow = context.types(root, signatures);
    types
        .into_iter()
        .filter_map(|(expr, function)| {
            let replacement = replacement(expr, &flow).or_else(|| {
                let name = variable_name(expr)?;
                assigns_string(function?, name, &flow).then_some(Replacement::From)
            })?;
            Some((address(expr), replacement))
        })
        .collect()
}

/// The type a `new IsType()` is given.
fn constraint_type<'t, 'a>(node: &'t Node<'a>) -> Option<&'t Node<'a>> {
    let Node::ExprNew(new) = node else {
        return None;
    };
    if !is_class(new.class.as_ref()?, IS_TYPE_CLASS) {
        return None;
    }
    let argument = argument(new.args.as_deref()?, "type", 0)?;
    if argument.variadic_tkn.is_some() {
        return None;
    }
    argument.expr.as_ref()
}

fn is_class(node: &Node<'_>, class_name: &str) -> bool {
    resolved_name(node).is_some_and(|name| scope::normalize(name).eq_ignore_ascii_case(class_name))
}

fn replacement(expr: &Node<'_>, flow: &TypeMap) -> Option<Replacement> {
    if matches!(expr, Node::ScalarString(_)) {
        return enum_case(&string_value(expr)?).map(Replacement::Case);
    }
    if let Node::ExprClassConstFetch(fetch) = expr
        && fetch.class.as_ref().is_some_and(|class| is_class(class, IS_TYPE_CLASS))
    {
        return constant_case(identifier_name(fetch.r#const.as_ref())?).map(Replacement::Case);
    }
    (flow.kind(expr) == Kind::String).then_some(Replacement::From)
}

/// Whether the function itself, not a closure in it, assigns the variable a string.
fn assigns_string(function: &Node<'_>, name: &str, flow: &TypeMap) -> bool {
    let mut found = false;
    scope::walk(function, &mut |node, scope| {
        let Node::ExprAssign(assign) = node else {
            return;
        };
        found |= scope.function.is_some_and(|around| std::ptr::eq(around, function))
            && assign.var.as_ref().and_then(variable_name) == Some(name)
            && assign.expr.as_ref().is_some_and(|expr| flow.kind(expr) == Kind::String);
    });
    found
}

/// The enum case of a type name, PHPUnit 11 aliases included.
fn enum_case(type_name: &[u8]) -> Option<&'static str> {
    Some(match type_name {
        b"array" => "Array",
        b"bool" | b"boolean" => "Bool",
        b"callable" => "Callable",
        b"double" | b"float" | b"real" => "Float",
        b"int" | b"integer" => "Int",
        b"iterable" => "Iterable",
        b"null" => "Null",
        b"numeric" => "Numeric",
        b"object" => "Object",
        b"resource" => "Resource",
        b"resource (closed)" => "ClosedResource",
        b"scalar" => "Scalar",
        b"string" => "String",
        _ => return None,
    })
}

/// The enum case of an `IsType::TYPE_*` constant, removed in PHPUnit 12.
fn constant_case(constant: &str) -> Option<&'static str> {
    if constant == "TYPE_CLOSED_RESOURCE" {
        return Some("ClosedResource");
    }
    let name = constant.strip_prefix("TYPE_")?;
    [
        "Array", "Bool", "Callable", "Float", "Int", "Iterable", "Null", "Numeric", "Object", "Resource", "Scalar",
        "String",
    ]
    .into_iter()
    .find(|case| case.to_ascii_uppercase() == name)
}

/// The enum case or `from()` call replacing the type, in its place.
fn native_type<'a>(arena: &'a Arena, mut expr: Node<'a>, replacement: Replacement) -> Node<'a> {
    let trivia = leading_token(&expr).and_then(|token| token.free_floating);
    let class = Some(fully_qualified_name(arena, NATIVE_TYPE_ENUM, trivia));
    let double_colon_tkn = Some(tokens::token(arena, TokenId::T_PAAMAYIM_NEKUDOTAYIM, "::"));
    match replacement {
        Replacement::Case(case) => ExprClassConstFetch {
            class,
            double_colon_tkn,
            r#const: Some(identifier(arena, TokenId::T_STRING, case)),
            ..Default::default()
        }
        .node(arena),
        Replacement::From => {
            set_leading_trivia(arena, &mut expr, None);
            let mut close_parenthesis_tkn = Some(tokens::char_token(arena, b')'));
            let (args, separators) = wrap_arguments(arena, vec![expr], &mut close_parenthesis_tkn);
            ExprStaticCall {
                class,
                double_colon_tkn,
                call: Some(identifier(arena, TokenId::T_STRING, "from")),
                open_parenthesis_tkn: Some(tokens::char_token(arena, b'(')),
                args: Some(args),
                separator_tkns: Some(separators),
                close_parenthesis_tkn,
                ..Default::default()
            }
            .node(arena)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::IsTypeStringToNativeTypeEnum;
    use rustor_base::testing::assert_rule;

    fn test_case(parameters: &str, body: &str) -> String {
        format!(
            r"<?php

use PHPUnit\Framework\Constraint\IsType;
use PHPUnit\Framework\NativeType;
use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{{
    public function test({parameters}): void
    {{
        {body}
    }}
}}
"
        )
    }

    fn assert_body(parameters: &str, body: &str, expected: &str) {
        assert_rule(
            &IsTypeStringToNativeTypeEnum::default(),
            &test_case(parameters, body),
            &test_case(parameters, expected),
        );
    }

    #[test]
    fn replaces_a_literal_type_and_its_aliases() {
        for (name, case) in [
            ("array", "Array"),
            ("bool", "Bool"),
            ("boolean", "Bool"),
            ("callable", "Callable"),
            ("double", "Float"),
            ("float", "Float"),
            ("int", "Int"),
            ("integer", "Int"),
            ("iterable", "Iterable"),
            ("null", "Null"),
            ("numeric", "Numeric"),
            ("object", "Object"),
            ("real", "Float"),
            ("resource", "Resource"),
            ("resource (closed)", "ClosedResource"),
            ("scalar", "Scalar"),
            ("string", "String"),
        ] {
            assert_body(
                "$value",
                &format!("$this->assertThat($value, new IsType('{name}'));"),
                &format!(r"$this->assertThat($value, new IsType(\PHPUnit\Framework\NativeType::{case}));"),
            );
        }
    }

    #[test]
    fn replaces_a_removed_type_constant() {
        for (constant, case) in [
            ("ARRAY", "Array"),
            ("CLOSED_RESOURCE", "ClosedResource"),
            ("INT", "Int"),
        ] {
            assert_body(
                "$value",
                &format!("$this->assertThat($value, new IsType(IsType::TYPE_{constant}));"),
                &format!(r"$this->assertThat($value, new IsType(\PHPUnit\Framework\NativeType::{case}));"),
            );
        }
    }

    #[test]
    fn wraps_an_expression_of_string_type() {
        for expr in ["$type", "substr($type, 1)"] {
            assert_body(
                "$value, string $type",
                &format!("$this->assertThat($value, new IsType({expr}));"),
                &format!(r"$this->assertThat($value, new IsType(\PHPUnit\Framework\NativeType::from({expr})));"),
            );
        }
        assert_body(
            "string $type",
            "$isType = fn () => new IsType($type);",
            r"$isType = fn () => new IsType(\PHPUnit\Framework\NativeType::from($type));",
        );
    }

    #[test]
    fn keeps_the_layout_of_the_argument() {
        assert_body(
            "$value",
            "$this->assertThat($value, new IsType(\n            // the type\n            'int',\n        ));",
            "$this->assertThat($value, new IsType(\n            // the type\n            \\PHPUnit\\Framework\\NativeType::Int,\n        ));",
        );
    }

    #[test]
    fn wraps_a_variable_assigned_a_string_in_its_function() {
        let body = |argument: &str| {
            format!(
                "foreach ($types as $key => $type) {{
            if (strtolower($type) === 'datetime') {{
                $type = 'string';
            }}

            static::assertThat($result[$key], new IsType({argument}), 'Unexpected type');
        }}"
            )
        };
        assert_body(
            "array $result, array $types",
            &body("$type"),
            &body(r"\PHPUnit\Framework\NativeType::from($type)"),
        );
    }

    #[test]
    fn skips_what_is_not_proven_a_string() {
        for body in [
            "$this->assertThat($value, new IsType($type));",
            "$this->assertThat($value, new IsType('list'));",
            "$this->assertThat($value, new IsType(NativeType::Int));",
            "$this->assertThat($value, new IsType(NativeType::from('int')));",
            "$this->assertThat($value, new IsType($enum));",
            "$this->assertThat($value, new IsType($union));",
            "$this->assertThat($value, new IsType(...$types));",
            "$type = 'string'; $isType = function ($type) { return new IsType($type); };",
            "$this->assertThat($value, new OtherType('int'));",
        ] {
            assert_body(
                "$value, $type, NativeType $enum, string|NativeType $union, array $types",
                body,
                body,
            );
        }
    }
}
