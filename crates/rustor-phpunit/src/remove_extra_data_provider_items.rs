//! Removes the data provider items past the parameters of the tests they feed - port of Rector's
//! RemoveExtraDataProviderItemsRector.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Arena, ExprArray, Node, StmtClass, StmtClassMethod};
use php_parser::visitor::nsresolver::attributes_resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classmember;
use rustor_base::rule::internal::docblock::method_leading_token;
use rustor_base::rule::internal::funccall::single_name_part;
use rustor_base::rule::internal::nativefunction::has_no_side_effects;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{comment_text, inspect, inspect_mut, token_comments};
use rustor_base::rule::internal::paramremove::{has_comment_after, remove_items};
use rustor_base::rule::internal::phpunit::{
    DataProviderCollector, TestClasses, array_items, call_name, inspect_local_scope, method_data_provider_names,
    method_statements,
};
use rustor_base::rule::internal::sideeffect::is_write;

const FUNC_ARGS_FUNCTIONS: [&str; 3] = ["func_get_args", "func_get_arg", "func_num_args"];

/// Test case methods that return the whole data set.
const PROVIDED_DATA_METHODS: [&str; 2] = ["providedData", "getProvidedData"];

/// Turns `['first', 1]` into `['first']` in the provider of `test(string $content)`.
#[derive(Default)]
pub struct RemoveExtraDataProviderItems {
    providers: Option<Arc<DataProviderCollector>>,
    class_registry: Option<Arc<Registry>>,
}

impl RemoveExtraDataProviderItems {
    /// Reads the providers the tests of parent classes name from project-wide data.
    pub fn with_providers(providers: Arc<DataProviderCollector>) -> Self {
        RemoveExtraDataProviderItems {
            providers: Some(providers),
            class_registry: None,
        }
    }

    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for RemoveExtraDataProviderItems {
    fn name(&self) -> &'static str {
        "remove-extra-data-provider-items"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["dataprovider"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let local;
        let collector = match &self.providers {
            Some(providers) => providers.as_ref(),
            None => {
                let mut file_collector = DataProviderCollector::new();
                file_collector.collect(root);
                local = file_collector;
                &local
            }
        };
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let mut extra = HashMap::new();
        test_classes.each(root, &mut |class| collect_extra(class, collector, &mut extra));
        if extra.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            if let Node::ExprArray(array) = node
                && let Some(accepted) = extra.get(&array_key(array))
            {
                keep_first_items(context.arena, array, *accepted);
            }
            true
        });
        true
    }
}

/// Collects the data sets to shorten, by address, with the count of items to keep.
fn collect_extra(class: &StmtClass<'_>, collector: &DataProviderCollector, extra: &mut HashMap<usize, usize>) {
    // child classes can use the data provider too
    if class
        .modifiers
        .iter()
        .flatten()
        .any(|modifier| identifier_name(Some(modifier)).is_some_and(|name| name.eq_ignore_ascii_case("abstract")))
    {
        return;
    }
    let accepted_counts = accepted_counts(class);
    for provider in classmember::methods(class) {
        let Some(name) = identifier_name(provider.name.as_ref()) else {
            continue;
        };
        let Some(&accepted) = accepted_counts.get(&name.to_lowercase()).filter(|count| **count > 0) else {
            continue;
        };
        // the array shape would not match anymore
        if token_comments(method_leading_token(provider)).contains("array{") {
            continue;
        }
        let arrays: std::vec::Vec<_> = data_sets(provider)
            .into_iter()
            .filter(|array| has_only_extra_items_to_remove(array, accepted))
            .collect();
        if arrays.is_empty() || is_used_elsewhere(class, name, collector) {
            continue;
        }
        extra.extend(arrays.into_iter().map(|array| (array_key(array), accepted)));
    }
}

/// The highest count of parameters out of the tests using each provider, by its lowercased name.
fn accepted_counts(class: &StmtClass<'_>) -> HashMap<String, usize> {
    let mut counts = HashMap::new();
    for method in classmember::methods(class) {
        let names = method_data_provider_names(method);
        if names.is_empty() {
            continue;
        }
        let accepted = if accepts_any_count(method) {
            usize::MAX
        } else {
            method.params.as_deref().unwrap_or_default().len()
        };
        for name in names {
            let count = counts.entry(name).or_insert(0);
            *count = accepted.max(*count);
        }
    }
    counts
}

fn accepts_any_count(method: &StmtClassMethod<'_>) -> bool {
    let is_variadic = method
        .params
        .iter()
        .flatten()
        .any(|parameter| matches!(parameter, Node::Parameter(parameter) if parameter.variadic_tkn.is_some()));
    is_variadic
        || contains(method_statements(method), &|node| {
            function_name(node).is_some_and(|name| {
                FUNC_ARGS_FUNCTIONS
                    .iter()
                    .any(|function| name.eq_ignore_ascii_case(function))
            })
        })
}

/// The literal data sets a provider yields, or lists in the array it returns.
pub(crate) fn data_sets<'t, 'a>(provider: &'t StmtClassMethod<'a>) -> std::vec::Vec<&'t ExprArray<'a>> {
    let mut yielded = std::vec::Vec::new();
    let mut returned = std::vec::Vec::new();
    let mut is_generator = false;
    inspect_local_scope(method_statements(provider), &mut |node| match node {
        Node::ExprYield(node) => {
            is_generator = true;
            if let Some(Node::ExprArray(array)) = &node.val {
                yielded.push(&**array);
            }
        }
        Node::ExprYieldFrom(_) => is_generator = true,
        Node::StmtReturn(node) => {
            let Some(Node::ExprArray(list)) = &node.expr else {
                return;
            };
            for item in array_items(list) {
                if let Node::ExprArrayItem(item) = item
                    && item.ellipsis_tkn.is_none()
                    && let Some(Node::ExprArray(array)) = &item.val
                {
                    returned.push(&**array);
                }
            }
        }
        _ => {}
    });
    if is_generator { yielded } else { returned }
}

fn has_only_extra_items_to_remove(array: &ExprArray<'_>, accepted: usize) -> bool {
    let items = array_items(array);
    items.len() > accepted
        && items.iter().enumerate().all(|(position, item)| {
            let Node::ExprArrayItem(item_node) = item else {
                return false;
            };
            // named arguments and unknown count
            item_node.key.is_none()
                && item_node.ellipsis_tkn.is_none()
                && (position < accepted
                    || item_node.ampersand_tkn.is_none()
                        && comment_text(item).is_empty()
                        && !has_side_effect(item))
        })
        // a comment between the removed items, or after the last kept one
        && (accepted - 1..items.len()).all(|position| {
            !has_comment_after(
                items,
                array.separator_tkns.as_deref(),
                array.close_bracket_tkn,
                position,
            )
        })
}

/// Whether the item calls or writes anything, closures are not entered. Creating an object is fine.
fn has_side_effect(item: &Node<'_>) -> bool {
    let mut found = false;
    inspect_local_scope(std::slice::from_ref(item), &mut |node| {
        found |= is_write(node)
            || matches!(
                node,
                Node::ExprMethodCall(_)
                    | Node::ExprNullsafeMethodCall(_)
                    | Node::ExprStaticCall(_)
                    | Node::ExprYield(_)
                    | Node::ExprYieldFrom(_)
                    | Node::ExprInclude(_)
                    | Node::ExprIncludeOnce(_)
                    | Node::ExprRequire(_)
                    | Node::ExprRequireOnce(_)
                    | Node::ExprThrow(_)
                    | Node::ExprExit(_)
            )
            || matches!(node, Node::ExprFunctionCall(_)) && !function_name(node).is_some_and(has_no_side_effects);
    });
    found
}

/// Whether the provider is called directly, read as a whole data set or named by a test of a parent class.
fn is_used_elsewhere(class: &StmtClass<'_>, name: &str, collector: &DataProviderCollector) -> bool {
    let is_called = contains(class.stmts.as_deref().unwrap_or_default(), &|node| {
        matches!(node, Node::ExprMethodCall(_) | Node::ExprStaticCall(_))
            && call_name(node).is_some_and(|called| {
                called.eq_ignore_ascii_case(name)
                    || PROVIDED_DATA_METHODS
                        .iter()
                        .any(|method| called.eq_ignore_ascii_case(method))
            })
    });
    is_called
        || attributes_resolved_name(&class.attributes)
            .filter(|_| class.name.is_some())
            .is_some_and(|class_name| {
                collector
                    .inherited_provider_names(class_name)
                    .is_none_or(|names: HashSet<String>| names.contains(&name.to_lowercase()))
            })
}

/// Drops the items past the accepted ones, with the empty one a trailing comma leaves kept in place.
fn keep_first_items<'a>(arena: &'a Arena, array: &mut ExprArray<'a>, accepted: usize) {
    let drop: std::vec::Vec<_> = (accepted..array_items(array).len()).collect();
    remove_items(
        arena,
        &mut array.items,
        &mut array.separator_tkns,
        &mut array.close_bracket_tkn,
        &drop,
    );
}

fn contains(nodes: &[Node<'_>], matches: &dyn Fn(&Node<'_>) -> bool) -> bool {
    let mut found = false;
    for node in nodes {
        inspect(node, &mut |node| {
            found = found || matches(node);
            !found
        });
    }
    found
}

fn function_name<'a>(node: &Node<'a>) -> Option<&'a str> {
    match node {
        Node::ExprFunctionCall(call) => single_name_part(call.function.as_ref()).map(|part| text(part.value)),
        _ => None,
    }
}

fn array_key(array: &ExprArray<'_>) -> usize {
    array as *const ExprArray<'_> as usize
}

#[cfg(test)]
mod tests {
    use super::RemoveExtraDataProviderItems;
    use rustor_base::testing::assert_rule;

    const TEST: &str = "#[DataProvider('provideData')]\n    public function test(string $content): void {}";

    fn assert_class(declaration: &str, tests: &str, body: &str, expected: &str) {
        let file = |body: &str| {
            format!(
                "<?php\n\nuse PHPUnit\\Framework\\Attributes\\DataProvider;\nuse PHPUnit\\Framework\\TestCase;\n\n{declaration}\n{{\n    {tests}\n\n    public static function provideData(): iterable\n    {{\n        {body}\n    }}\n}}\n"
            )
        };
        assert_rule(&RemoveExtraDataProviderItems::default(), &file(body), &file(expected));
    }

    fn assert_body(tests: &str, body: &str, expected: &str) {
        assert_class("final class SomeTest extends TestCase", tests, body, expected);
    }

    #[test]
    fn removes_extra_items() {
        for (body, expected) in [
            (
                "return [['first', 1], ['second', 2, new Size(3)]];",
                "return [['first'], ['second']];",
            ),
            (
                "return [['first', 1,], ['second']];",
                "return [['first',], ['second']];",
            ),
            ("return [array('first', 1)];", "return [array('first')];"),
            (
                "return [\n            'named' => [\n                'first',\n                1,\n                2,\n            ],\n        ];",
                "return [\n            'named' => [\n                'first',\n            ],\n        ];",
            ),
            (
                "yield 'first' => ['first', 1];\n        foreach ([1, 2] as $size) {\n            yield ['next', $size, strlen('next')];\n        }",
                "yield 'first' => ['first'];\n        foreach ([1, 2] as $size) {\n            yield ['next'];\n        }",
            ),
        ] {
            assert_body(TEST, body, expected);
        }
    }

    #[test]
    fn reads_the_annotation() {
        assert_body(
            "/**\n     * @dataProvider provideData()\n     */\n    public function test(string $content): void {}",
            "return [['first', 1]];",
            "return [['first']];",
        );
    }

    #[test]
    fn keeps_what_the_longest_test_takes() {
        assert_body(
            &format!(
                "{TEST}\n\n    #[DataProvider('provideData')]\n    public function testTwo(string $content, int $size): void {{}}"
            ),
            "return [['first', 1, true]];",
            "return [['first', 1]];",
        );
    }

    #[test]
    fn keeps_data_sets_it_cannot_shorten() {
        for body in [
            "return [['content' => 'first', 'size' => 1], [0 => 'second', 1 => 2]];",
            "return [['first', ...[1, 2]], ...[['second', 2], ['third', 3]]];",
            "return [['first', self::create()], ['second', $size = 5], ['third', $size++], ['fourth', unlink('file')]];",
            "return [\n            [\n                'first',\n                // the size\n                1,\n            ],\n        ];",
            "return [\n            [\n                'first', // the content\n                1,\n            ],\n        ];",
            "return [\n            [\n                'first',\n                1, // the size\n            ],\n        ];",
        ] {
            assert_body(TEST, body, body);
        }
    }

    #[test]
    fn keeps_data_sets_read_another_way() {
        let body = "return [['first', 1]];";
        for tests in [
            "#[DataProvider('provideData')]\n    public function test(string ...$contents): void {}",
            "#[DataProvider('provideData')]\n    public function test(): void {}",
            "#[DataProvider('provideData')]\n    public function test(string $content): void { func_get_args(); }",
            "#[DataProvider('provideData')]\n    public function test(string $content): void { $this->providedData(); }",
            &format!("{TEST}\n\n    public static function provideMore() {{ return self::provideData(); }}"),
            &format!("{TEST}\n\n    /** @return array<array{{string, int}}> */"),
        ] {
            assert_body(tests, body, body);
        }
        assert_class("abstract class SomeTest extends TestCase", TEST, body, body);
    }

    #[test]
    fn keeps_the_provider_a_parent_test_uses() {
        let source = "<?php

abstract class ParentTestCase extends \\PHPUnit\\Framework\\TestCase
{
    /** @dataProvider provideData */
    public function testParent(string $content, int $size): void {}
}

final class SomeTest extends ParentTestCase
{
    /** @dataProvider provideData */
    public function test(string $content): void {}

    public static function provideData(): array
    {
        return [['first', 1]];
    }
}
";
        assert_rule(&RemoveExtraDataProviderItems::default(), source, source);
    }
}
