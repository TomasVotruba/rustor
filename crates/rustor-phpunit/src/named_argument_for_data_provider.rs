//! Renames the string keys of a data provider's rows to the parameter names of
//! the test they feed. PHPUnit 11 passes string-keyed rows as named arguments,
//! so a key that names no parameter breaks a test PHPUnit 10 ran by position.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{
    Arena, ExprArray, ExprArrayItem, IntoNode, Node, ScalarString, StmtClass, StmtClassMethod, StmtForeach,
};
use php_parser::token::TokenId;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::string_value;
use rustor_base::rule::internal::nodeutil::{attributes, has_modifier, identifier_name};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, leading_token, set_leading_trivia};
use rustor_base::rule::internal::phpstring::{decode, encode};
use rustor_base::rule::internal::phpunit::{TestClasses, array_items, array_items_mut, variable_name};
use rustor_base::rule::internal::tokens;

const DATA_PROVIDER_ATTRIBUTE: &str = "PHPUnit\\Framework\\Attributes\\DataProvider";

/// Renames `'keyA' => true` to `'changeToKeyA' => true` in the rows of a
/// `#[DataProvider]` method feeding `testFilter(bool $changeToKeyA)`, by position.
#[derive(Default)]
pub struct NamedArgumentForDataProvider {
    class_registry: Option<Arc<Registry>>,
}

impl NamedArgumentForDataProvider {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for NamedArgumentForDataProvider {
    fn name(&self) -> &'static str {
        "named-argument-for-data-provider"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClass(class) = node
                && test_classes.is_test_case(class)
            {
                changed |= refactor_class(context.arena, class);
            }
            true
        });
        changed
    }
}

/// Whether the class may have changed.
fn refactor_class<'a>(arena: &'a Arena, class: &mut StmtClass<'a>) -> bool {
    let mut plans = std::vec::Vec::new();
    for statement in class.stmts.iter().flatten() {
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        if !is_public(method) || method.params.as_deref().unwrap_or_default().is_empty() {
            continue;
        }
        let names = parameter_names(method);
        for provider_name in data_provider_names(method) {
            if let Some(index) = find_method(class, &provider_name) {
                plans.push((index, names.clone(), is_variadic(method)));
            }
        }
    }
    let Some(statements) = class.stmts.as_mut() else {
        return false;
    };
    let mut changed = false;
    for (index, names, variadic) in plans {
        let Some(Node::StmtClassMethod(provider)) = statements.get_mut(index) else {
            continue;
        };
        let rows = data_provider_rows(provider);
        if rows.is_empty() {
            continue;
        }
        let Some(body) = provider.stmt.as_mut() else {
            continue;
        };
        inspect_mut(body, &mut |node| {
            if let Node::ExprArray(array) = node
                && let Some(count) = rows.get(&array_key(array))
            {
                for _ in 0..*count {
                    changed |= !variadic && add_missing_keys(arena, array, &names) || rename_keys(arena, array, &names);
                }
            }
            true
        });
    }
    changed
}

fn is_public(method: &StmtClassMethod<'_>) -> bool {
    !has_modifier(method, "private") && !has_modifier(method, "protected")
}

fn is_variadic(method: &StmtClassMethod<'_>) -> bool {
    method
        .params
        .iter()
        .flatten()
        .any(|parameter| matches!(parameter, Node::Parameter(parameter) if parameter.variadic_tkn.is_some()))
}

fn parameter_names(method: &StmtClassMethod<'_>) -> std::vec::Vec<String> {
    method
        .params
        .iter()
        .flatten()
        .filter_map(|parameter| match parameter {
            Node::Parameter(parameter) => parameter.var.as_ref().and_then(variable_name).map(str::to_string),
            _ => None,
        })
        .collect()
}

fn data_provider_names(method: &StmtClassMethod<'_>) -> std::vec::Vec<String> {
    let mut names = std::vec::Vec::new();
    for attribute in attributes(
        method.attr_groups.as_deref().unwrap_or_default(),
        DATA_PROVIDER_ATTRIBUTE,
    ) {
        for argument in attribute.args.iter().flatten() {
            if let Node::Argument(argument) = argument
                && let Some(name) = argument.expr.as_ref().and_then(string_value)
            {
                names.push(String::from_utf8_lossy(&name).into_owned());
            }
        }
    }
    names
}

fn find_method(class: &StmtClass<'_>, name: &str) -> Option<usize> {
    class.stmts.iter().flatten().position(|statement| match statement {
        Node::StmtClassMethod(method) => {
            matches!(&method.name, Some(Node::Identifier(_)))
                && identifier_name(method.name.as_ref()).is_some_and(|own| own.eq_ignore_ascii_case(name))
        }
        _ => false,
    })
}

/// The literal rows a provider hands out, each counted as often as it is
/// listed: each `yield [...]`, each array item of `return [...]`, the items of
/// a local array variable the returned array lists or unpacks, and those of one
/// a foreach only yields.
fn data_provider_rows(provider: &StmtClassMethod<'_>) -> HashMap<usize, usize> {
    let mut rows = HashMap::new();
    let Some(Node::StmtStmtList(body)) = &provider.stmt else {
        return rows;
    };
    let statements = body.stmts.as_deref().unwrap_or_default();
    let mut assigned_arrays = HashMap::new();
    for statement in statements {
        if let Node::StmtExpression(expression) = statement
            && let Some(Node::ExprAssign(assign)) = &expression.expr
            && let Some(Node::ExprArray(array)) = &assign.expr
            && let Some(name) = assign.var.as_ref().and_then(variable_name)
        {
            assigned_arrays.insert(name, &**array);
        }
    }
    let mut add = |row: &Node<'_>| {
        if let Node::ExprArray(array) = row {
            *rows.entry(array_key(array)).or_insert(0) += 1;
        }
    };
    for statement in statements {
        inspect(statement, &mut |node| {
            match node {
                Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => {
                    return false;
                }
                Node::ExprYield(yielded) => {
                    if let Some(row) = &yielded.val {
                        add(row);
                    }
                }
                Node::StmtForeach(foreach) => {
                    if let Some(name) = yielded_array_name(foreach)
                        && let Some(assigned) = assigned_arrays.get(name)
                        && is_only_assigned_and_iterated(statements, name)
                    {
                        for listed in items(assigned) {
                            if let Some(row) = &listed.val {
                                add(row);
                            }
                        }
                    }
                }
                _ => {}
            }
            true
        });
        if let Node::StmtReturn(returned) = statement {
            let Some(Node::ExprArray(returned)) = &returned.expr else {
                continue;
            };
            for item in items(returned) {
                let Some(value) = &item.val else {
                    continue;
                };
                add(value);
                let Some(assigned) = variable_name(value).and_then(|name| assigned_arrays.get(name)) else {
                    continue;
                };
                for listed in items(assigned) {
                    if let Some(row) = &listed.val {
                        add(row);
                    }
                }
            }
        }
    }
    rows
}

/// The `$cases` of `foreach ($cases as $key => $case) { yield $key => $case; }`.
fn yielded_array_name<'t>(foreach: &'t StmtForeach<'_>) -> Option<&'t str> {
    if foreach.ampersand_tkn.is_some() {
        return None;
    }
    let body = foreach.stmt.as_ref()?;
    let only_statement = match body {
        Node::StmtStmtList(list) => match list.stmts.as_deref()? {
            [only_statement] => only_statement,
            _ => return None,
        },
        _ => body,
    };
    let Node::StmtExpression(expression) = only_statement else {
        return None;
    };
    let Some(Node::ExprYield(yielded)) = &expression.expr else {
        return None;
    };
    let value_name = foreach.var.as_ref().and_then(variable_name)?;
    if yielded.val.as_ref().and_then(variable_name) != Some(value_name) {
        return None;
    }
    foreach.expr.as_ref().and_then(variable_name)
}

/// Whether the variable is read nowhere else, as its keys might be needed there.
fn is_only_assigned_and_iterated(statements: &[Node<'_>], name: &str) -> bool {
    let mut count = 0;
    for statement in statements {
        inspect(statement, &mut |node| {
            if variable_name(node) == Some(name) {
                count += 1;
            }
            true
        });
    }
    count == 2
}

fn items<'t, 'a>(array: &'t ExprArray<'a>) -> std::vec::Vec<&'t ExprArrayItem<'a>> {
    array_items(array)
        .iter()
        .filter_map(|item| match item {
            Node::ExprArrayItem(item) if item.val.is_some() => Some(&**item),
            _ => None,
        })
        .collect()
}

fn array_key(array: &ExprArray<'_>) -> usize {
    array as *const ExprArray<'_> as usize
}

/// Keys the items without a key by position, once one of them follows a named
/// item: PHP fails on a positional argument after a named one. Every key has to
/// name the parameter at its position. Whether the row changed.
fn add_missing_keys<'a>(arena: &'a Arena, row: &mut ExprArray<'a>, parameter_names: &[String]) -> bool {
    let row_items = items(row);
    if row_items.len() > parameter_names.len() {
        return false;
    }
    let mut has_named = false;
    let mut is_missing = false;
    for (item, parameter) in row_items.iter().zip(parameter_names) {
        if item.ellipsis_tkn.is_some() {
            return false;
        }
        match &item.key {
            None => is_missing |= has_named,
            Some(Node::ScalarString(literal)) if literal_value(literal).as_ref() == Some(parameter) => has_named = true,
            Some(_) => return false,
        }
    }
    if !is_missing {
        return false;
    }
    let valued = array_items_mut(row).iter_mut().filter_map(|item| match item {
        Node::ExprArrayItem(item) if item.val.is_some() => Some(item),
        _ => None,
    });
    for (item, parameter) in valued.zip(parameter_names) {
        if item.key.is_none() {
            add_key(arena, item, parameter, b'\'');
        }
    }
    true
}

/// Renames a row's string keys by position to the parameter names, keying its
/// unkeyed items too once any item carries a string key. A row whose keys
/// already name every parameter, or name parameters only, stays as it is.
/// Whether the row may have changed.
fn rename_keys<'a>(arena: &'a Arena, row: &mut ExprArray<'a>, parameter_names: &[String]) -> bool {
    let mut key_names = std::vec::Vec::new();
    let mut positional_keys = std::vec::Vec::new();
    for item in items(row) {
        let key = item.key.as_ref();
        if let Some(key @ Node::ScalarString(_)) = key {
            let Some(name) = string_value(key) else {
                return false;
            };
            key_names.push(String::from_utf8_lossy(&name).into_owned());
        }
        positional_keys.push(
            key.and_then(string_value)
                .map(|name| String::from_utf8_lossy(&name).into_owned()),
        );
    }
    if key_names.is_empty() || contains_all(&key_names, parameter_names) || contains_all(parameter_names, &key_names) {
        return false;
    }
    let renamed = positional_keys
        .iter()
        .zip(parameter_names)
        .any(|(key, parameter)| key.as_ref().is_some_and(|key| key != parameter));
    if !renamed {
        return false;
    }
    let mut index = 0;
    for item in array_items_mut(row) {
        let Node::ExprArrayItem(item) = item else {
            continue;
        };
        if item.val.is_none() {
            continue;
        }
        let Some(parameter) = parameter_names.get(index) else {
            break;
        };
        index += 1;
        match &mut item.key {
            None if item.ellipsis_tkn.is_none() => add_key(arena, item, parameter, b'"'),
            Some(Node::ScalarString(literal)) if literal_value(literal).as_ref() != Some(parameter) => {
                set_string(arena, literal, parameter)
            }
            _ => {}
        }
    }
    true
}

fn literal_value(literal: &ScalarString<'_>) -> Option<String> {
    decode(literal.value.unwrap_or_default()).map(|(value, _)| String::from_utf8_lossy(&value).into_owned())
}

/// Whether haystack holds every one of the needles.
fn contains_all(haystack: &[String], needles: &[String]) -> bool {
    needles.iter().all(|needle| haystack.contains(needle))
}

fn set_string<'a>(arena: &'a Arena, literal: &mut ScalarString<'a>, value: &str) {
    let quote = if literal.value.unwrap_or_default().first() == Some(&b'"') {
        b'"'
    } else {
        b'\''
    };
    let encoded = String::from_utf8_lossy(&encode(value.as_bytes(), quote)).into_owned();
    let stored: &'a str = arena.alloc_str(&encoded);
    literal.value = Some(stored.as_bytes());
    if let Some(token) = literal.string_tkn {
        literal.string_tkn = Some(tokens::with_value(arena, token, &encoded));
    }
}

/// Keys an item as `"name" => value`, renamed rows with the double-quoted
/// literal Rector's String_::fromString() prints.
fn add_key<'a>(arena: &'a Arena, item: &mut ExprArrayItem<'a>, name: &str, quote: u8) {
    let mut leading = None;
    if let Some(value) = item.val.as_mut() {
        leading = leading_token(value).and_then(|token| token.free_floating);
        set_leading_trivia(arena, value, tokens::whitespace(arena, " "));
    }
    let encoded = String::from_utf8_lossy(&encode(name.as_bytes(), quote)).into_owned();
    let token = tokens::with_trivia(
        arena,
        tokens::token(arena, TokenId::T_CONSTANT_ENCAPSED_STRING, &encoded),
        leading,
    );
    item.key = Some(
        ScalarString {
            string_tkn: Some(token),
            value: token.value,
            ..Default::default()
        }
        .node(arena),
    );
    item.double_arrow_tkn = Some(tokens::with_trivia(
        arena,
        tokens::token(arena, TokenId::T_DOUBLE_ARROW, "=>"),
        tokens::whitespace(arena, " "),
    ));
}

#[cfg(test)]
mod tests {
    use super::NamedArgumentForDataProvider;
    use rustor_base::testing::assert_rule;

    fn test_class(provider_body: &str, parameters: &str) -> String {
        format!(
            r"<?php

use PHPUnit\Framework\Attributes\DataProvider;
use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{{
    public static function provideData(): iterable
    {{
        {provider_body}
    }}

    #[DataProvider('provideData')]
    public function testFilter({parameters}): void
    {{
    }}
}}
"
        )
    }

    #[test]
    fn applies() {
        let both = "bool $changeToKeyA, bool $changeToKeyB";
        let cases = [
            (
                test_class("return [\n            [\n                'keyA' => true,\n                'keyB' => false,\n            ],\n        ];", both),
                test_class("return [\n            [\n                'changeToKeyA' => true,\n                'changeToKeyB' => false,\n            ],\n        ];", both),
            ),
            (
                test_class("yield ['keyA' => true, 'keyB' => false];", both),
                test_class("yield ['changeToKeyA' => true, 'changeToKeyB' => false];", both),
            ),
            (
                test_class("return [\n            [\n                'keyA' => true,\n                false,\n            ],\n        ];", both),
                test_class("return [\n            [\n                'changeToKeyA' => true,\n                \"changeToKeyB\" => false,\n            ],\n        ];", both),
            ),
            (
                test_class("$unpack = ['first' => ['a' => true, 'b' => true]]; return [...$unpack];", both),
                test_class("$unpack = ['first' => ['changeToKeyA' => true, 'changeToKeyB' => true]]; return [...$unpack];", both),
            ),
            (
                test_class("yield ['keyB' => false, 'keyA' => true];", "bool $keyA, bool $keyB"),
                test_class("yield ['keyB' => false, 'keyA' => true];", "bool $keyA, bool $keyB"),
            ),
            (
                test_class("yield ['keyA' => false, 'keyC' => true];", "bool $keyA, bool $keyB = false, bool $keyC = false"),
                test_class("yield ['keyA' => false, 'keyC' => true];", "bool $keyA, bool $keyB = false, bool $keyC = false"),
            ),
            (
                test_class("return [[true, false]];", both),
                test_class("return [[true, false]];", both),
            ),
            (
                r"<?php final class Service { public static function provide(): array { return [['keyA' => true]]; } #[\PHPUnit\Framework\Attributes\DataProvider('provide')] public function testFilter(bool $changeToKeyA): void {} }".to_string(),
                r"<?php final class Service { public static function provide(): array { return [['keyA' => true]]; } #[\PHPUnit\Framework\Attributes\DataProvider('provide')] public function testFilter(bool $changeToKeyA): void {} }".to_string(),
            ),
        ];
        for (source, expected) in cases {
            assert_rule(&NamedArgumentForDataProvider::default(), &source, &expected);
        }
    }

    #[test]
    fn adds_missing_keys() {
        let parameters = "array $items, int $daysBefore, int $max, bool $expected";
        assert_rule(
            &NamedArgumentForDataProvider::default(),
            &test_class("yield [['first'], 'daysBefore' => 1, 'max' => 5, false];", parameters),
            &test_class(
                "yield ['items' => ['first'], 'daysBefore' => 1, 'max' => 5, 'expected' => false];",
                parameters,
            ),
        );
        assert_rule(
            &NamedArgumentForDataProvider::default(),
            &test_class(
                "return [\n            [\n                [\n                    'first' => null,\n                ],\n                'daysBefore' => 1, 'max' => 5, true,\n            ],\n        ];",
                parameters,
            ),
            &test_class(
                "return [\n            [\n                'items' => [\n                    'first' => null,\n                ],\n                'daysBefore' => 1, 'max' => 5, 'expected' => true,\n            ],\n        ];",
                parameters,
            ),
        );
    }

    #[test]
    fn keeps_rows_without_a_safe_name() {
        let parameters = "array $items, int $daysBefore, int $max, bool $expected";
        for (row, parameters) in [
            ("[['first'], 1, 'max' => 5, 'expected' => false]", parameters),
            ("[['first'], 'max' => 5, 'daysBefore' => 1, false]", parameters),
            ("[['first'], 'daysBefore' => 1, 'max' => 5, false, 'extra']", parameters),
            ("[['first'], 'daysBefore' => 1, ...[5, false]]", parameters),
            (
                "[['first'], 'daysBefore' => 1, 5]",
                "array $items, int $daysBefore, int ...$rest",
            ),
        ] {
            let source = test_class(&format!("yield {row};"), parameters);
            assert_rule(&NamedArgumentForDataProvider::default(), &source, &source);
        }
    }

    const CASES: &str = "$cases = ['first' => ['service_name' => 'some', 'expected' => true], 'second' => ['service_name' => 'other', 'expected' => false]];";

    fn renamed(source: &str) -> String {
        source
            .replace("'service_name'", "'serviceName'")
            .replace("'expected'", "'isExpected'")
    }

    #[test]
    fn renames_rows_yielded_in_foreach() {
        let parameters = "string $serviceName, bool $isExpected";
        for body in [
            "foreach (['a', 'b'] as $service) { yield $service => ['service_name' => $service, 'expected' => true]; if ($service === 'a') { yield ['service_name' => $service, 'expected' => false]; } }".to_string(),
            format!("{CASES} foreach ($cases as $key => $case) {{ yield $key => $case; }}"),
            format!("{CASES} foreach ($cases as $case) yield $case;"),
        ] {
            let source = test_class(&body, parameters);
            assert_rule(&NamedArgumentForDataProvider::default(), &source, &renamed(&source));
        }
    }

    #[test]
    fn keeps_foreach_rows_used_elsewhere() {
        let parameters = "string $serviceName, bool $isExpected";
        for body in [
            format!("{CASES} echo $cases['first']['service_name']; foreach ($cases as $case) {{ yield $case; }}"),
            format!("{CASES} foreach ($cases as $case) {{ unset($case['service_name']); yield $case; }}"),
            format!("{CASES} foreach ($cases as $case) {{ yield array_values($case); }}"),
            "$items = function () { yield ['service_name' => 'some', 'expected' => true]; }; foreach ($items() as $item) { yield array_values($item); }".to_string(),
        ] {
            let source = test_class(&body, parameters);
            assert_rule(&NamedArgumentForDataProvider::default(), &source, &source);
        }
    }
}
