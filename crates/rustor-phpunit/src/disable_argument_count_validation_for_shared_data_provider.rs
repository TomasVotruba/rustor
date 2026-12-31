//! Turns off the argument count validation of `#[DataProvider]` in a test that takes fewer arguments than another test
//! sharing the data provider needs - port of Rector's DisableArgumentCountValidationForSharedDataProviderRector.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Arena, Argument, Attribute, IntoNode, Node, StmtClass, StmtClassMethod, Vec as ArenaVec};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::{positional_arguments, string_value};
use rustor_base::rule::internal::classmember;
use rustor_base::rule::internal::nodeutil::attributes;
use rustor_base::rule::internal::nodewalk::{inspect_mut, set_leading_trivia};
use rustor_base::rule::internal::phpunit::TestClasses;
use rustor_base::rule::internal::snippet::parse_expression;
use rustor_base::rule::internal::tokens;

const DATA_PROVIDER: &str = "PHPUnit\\Framework\\Attributes\\DataProvider";

/// Turns `#[DataProvider('provideData')]` into `#[DataProvider('provideData', false)]`.
#[derive(Default)]
pub struct DisableArgumentCountValidationForSharedDataProvider {
    class_registry: Option<Arc<Registry>>,
}

impl DisableArgumentCountValidationForSharedDataProvider {
    /// Resolves the test case ancestry against project-wide data.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for DisableArgumentCountValidationForSharedDataProvider {
    fn name(&self) -> &'static str {
        "disable-argument-count-validation-for-shared-data-provider"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["dataprovider"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let mut validated = std::vec::Vec::new();
        test_classes.each(root, &mut |class| collect_validated(class, &mut validated));
        if validated.is_empty() {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::Attribute(attribute) = node
                && validated.contains(&attribute_key(attribute))
            {
                changed |= disable_validation(context.arena, attribute);
            }
            true
        });
        changed
    }
}

/// Adds `false` after the only argument.
fn disable_validation<'a>(arena: &'a Arena, attribute: &mut Attribute<'a>) -> bool {
    let (Some(arguments), Some(mut disabled)) = (attribute.args.as_mut(), parse_expression(arena, "false")) else {
        return false;
    };
    set_leading_trivia(arena, &mut disabled, tokens::whitespace(arena, " "));
    arguments.push(
        Argument {
            expr: Some(disabled),
            ..Default::default()
        }
        .node(arena),
    );
    let separators = attribute.separator_tkns.get_or_insert_with(|| ArenaVec::new_in(arena));
    // a trailing comma separates them already
    if separators.is_empty() {
        separators.push(tokens::char_token(arena, b','));
    }
    true
}

/// Collects the attributes, by address, of the tests that accept fewer arguments than their data provider gives.
fn collect_validated(class: &StmtClass<'_>, validated: &mut std::vec::Vec<usize>) {
    let mut required_counts: HashMap<String, usize> = HashMap::new();
    for method in classmember::methods(class) {
        let required = required_count(method);
        for (_, name) in data_providers(method) {
            let count = required_counts.entry(name).or_default();
            *count = required.max(*count);
        }
    }
    for method in classmember::methods(class) {
        // PHPUnit does not validate the count here
        if is_variadic(method) {
            continue;
        }
        let accepted = method.params.as_deref().unwrap_or_default().len();
        for (attribute, name) in data_providers(method) {
            if attribute.args.as_deref().unwrap_or_default().len() == 1 && required_counts[&name] > accepted {
                validated.push(attribute_key(attribute));
            }
        }
    }
}

/// The `#[DataProvider]` attributes of a method, with the lowercased name of the provider.
fn data_providers<'t, 'a>(method: &'t StmtClassMethod<'a>) -> std::vec::Vec<(&'t Attribute<'a>, String)> {
    attributes(method.attr_groups.as_deref().unwrap_or_default(), DATA_PROVIDER)
        .into_iter()
        .filter_map(|attribute| {
            let arguments = attribute.args.as_deref().unwrap_or_default();
            let first = positional_arguments(arguments.get(..1)?)?;
            let name = string_value(first.first()?.expr.as_ref()?)?;
            Some((attribute, String::from_utf8_lossy(&name).to_lowercase()))
        })
        .collect()
}

fn required_count(method: &StmtClassMethod<'_>) -> usize {
    method
        .params
        .iter()
        .flatten()
        .filter(|parameter| {
            matches!(parameter, Node::Parameter(parameter)
                if parameter.default_value.is_none() && parameter.variadic_tkn.is_none())
        })
        .count()
}

fn is_variadic(method: &StmtClassMethod<'_>) -> bool {
    method
        .params
        .iter()
        .flatten()
        .any(|parameter| matches!(parameter, Node::Parameter(parameter) if parameter.variadic_tkn.is_some()))
}

fn attribute_key(attribute: &Attribute<'_>) -> usize {
    attribute as *const Attribute<'_> as usize
}

#[cfg(test)]
mod tests {
    use super::DisableArgumentCountValidationForSharedDataProvider;
    use rustor_base::testing::assert_rule;

    /// A test case with a test per attribute and its parameters.
    fn test_class(tests: &[(&str, &str)]) -> String {
        let methods: String = tests
            .iter()
            .enumerate()
            .map(|(index, (attribute, parameters))| {
                format!("    #[{attribute}]\n    public function test{index}({parameters}): void\n    {{\n    }}\n\n")
            })
            .collect();
        format!(
            r"<?php

use PHPUnit\Framework\Attributes\DataProvider;
use PHPUnit\Framework\TestCase;

final class SomeTest extends TestCase
{{
{methods}    public static function provideData(): array
    {{
        return [['first', 5]];
    }}
}}
"
        )
    }

    const VALIDATED: &str = "DataProvider('provideData')";
    const NOT_VALIDATED: &str = "DataProvider('provideData', false)";
    const CONTENT: &str = "string $content";
    const SIZE: &str = "string $content, int $size";

    #[test]
    fn disables_validation() {
        for (source, expected) in [
            (
                vec![(VALIDATED, CONTENT), (VALIDATED, SIZE)],
                vec![(NOT_VALIDATED, CONTENT), (VALIDATED, SIZE)],
            ),
            (
                vec![("DataProvider('provideData',)", CONTENT), (VALIDATED, SIZE)],
                vec![(NOT_VALIDATED, CONTENT), (VALIDATED, SIZE)],
            ),
            (
                vec![(VALIDATED, ""), (VALIDATED, CONTENT), (VALIDATED, SIZE)],
                vec![(NOT_VALIDATED, ""), (NOT_VALIDATED, CONTENT), (VALIDATED, SIZE)],
            ),
            (
                vec![
                    ("DataProvider('provideMore'), DataProvider('provideData')", CONTENT),
                    (VALIDATED, SIZE),
                ],
                vec![
                    (
                        "DataProvider('provideMore'), DataProvider('provideData', false)",
                        CONTENT,
                    ),
                    (VALIDATED, SIZE),
                ],
            ),
        ] {
            assert_rule(
                &DisableArgumentCountValidationForSharedDataProvider::default(),
                &test_class(&source),
                &test_class(&expected),
            );
        }
    }

    #[test]
    fn keeps_validation() {
        for tests in [
            vec![(VALIDATED, CONTENT)],
            vec![(VALIDATED, SIZE), (VALIDATED, SIZE)],
            vec![(VALIDATED, CONTENT), (VALIDATED, "string $content, int $size = 5")],
            vec![(VALIDATED, "string ...$contents"), (VALIDATED, SIZE)],
            vec![("DataProvider('provideData', true)", CONTENT), (VALIDATED, SIZE)],
            vec![("DataProvider(methodName: 'provideData')", CONTENT), (VALIDATED, SIZE)],
            vec![("DataProvider('provideOther')", CONTENT), (VALIDATED, SIZE)],
        ] {
            let source = test_class(&tests);
            assert_rule(
                &DisableArgumentCountValidationForSharedDataProvider::default(),
                &source,
                &source,
            );
        }
    }
}
