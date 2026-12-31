//! Extends a test case and uses traits with pest() instead of uses() - port of
//! Rector's UsesToPestExtendRector.

use std::sync::Arc;

use php_parser::ast::{Arena, Node};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::positional_arguments;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::pest::is_function_call;
use rustor_base::rule::internal::snippet::{parse_expression, print, replacement};

/// Turns `uses(TestCase::class, RefreshDatabase::class)` into
/// `pest()->extend(TestCase::class)->use(RefreshDatabase::class)`.
#[derive(Default)]
pub struct PestUsesToPestExtend {
    registry: Option<Arc<Registry>>,
}

impl PestUsesToPestExtend {
    /// Tells a class from a trait by the collected and vendor declarations, a name of neither stays.
    pub fn with_registry(registry: Arc<Registry>) -> Self {
        PestUsesToPestExtend {
            registry: Some(registry),
        }
    }
}

impl Rule for PestUsesToPestExtend {
    fn name(&self) -> &'static str {
        "pest-uses-to-pest-extend"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let Some(registry) = self.registry.as_deref() else {
            return false;
        };
        let is_pest_file = context
            .path
            .and_then(|path| path.file_name())
            .is_some_and(|name| name == "Pest.php");
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtExpression(statement) = node
                && let Some(expr) = statement.expr.as_mut()
            {
                changed |= rewrite_chain(context.arena, expr, is_pest_file, registry).is_some();
            }
            true
        });
        changed
    }
}

fn rewrite_chain<'a>(arena: &'a Arena, mut expr: &mut Node<'a>, is_pest_file: bool, registry: &Registry) -> Option<()> {
    let mut has_in = false;
    while let Node::ExprMethodCall(call) = expr {
        let name = identifier_name(call.method.as_ref()).unwrap_or_default();
        // the uses()->compact() rule changes this one
        if name.eq_ignore_ascii_case("compact") {
            return None;
        }
        has_in |= name.eq_ignore_ascii_case("in");
        expr = call.var.as_mut()?;
    }
    // without in(), uses() in Pest.php applies to no test, where pest() applies to the whole directory
    if is_pest_file && !has_in {
        return None;
    }
    let pest = pest_of(expr, registry)?;
    let pest = parse_expression(arena, &pest)?;
    *expr = replacement(arena, pest, expr);
    Some(())
}

fn pest_of(uses: &Node<'_>, registry: &Registry) -> Option<String> {
    if !is_function_call(uses, &["uses"]) {
        return None;
    }
    let Node::ExprFunctionCall(call) = uses else {
        return None;
    };
    let mut classes = Vec::new();
    let mut traits = Vec::new();
    for argument in positional_arguments(call.args.as_deref()?)? {
        let name = argument.expr.as_ref()?;
        let Node::ExprClassConstFetch(fetch) = name else {
            return None;
        };
        if !identifier_name(fetch.r#const.as_ref())?.eq_ignore_ascii_case("class") {
            return None;
        }
        if registry.is_trait(resolved_name(fetch.class.as_ref()?)?)? {
            traits.push(print(name));
        } else {
            classes.push(print(name));
        }
    }
    if classes.is_empty() && traits.is_empty() {
        return None;
    }
    let mut pest = "pest()".to_string();
    for (method, names) in [("extend", classes), ("use", traits)] {
        if !names.is_empty() {
            pest.push_str(&format!("->{method}({})", names.join(", ")));
        }
    }
    Some(pest)
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use super::PestUsesToPestExtend;
    use rustor_base::testing::{apply_and_print_at, assert_rule, registry};

    fn rule() -> PestUsesToPestExtend {
        PestUsesToPestExtend::with_registry(Arc::new(registry(&[
            "<?php namespace Tests; class TestCase extends \\PHPUnit\\Framework\\TestCase {} trait SomeTrait {}",
        ])))
    }

    #[test]
    fn extends_the_class_and_uses_the_trait() {
        assert_rule(
            &rule(),
            "<?php
namespace Tests;

uses(TestCase::class);
uses(SomeTrait::class);
uses(SomeTrait::class, TestCase::class)->group('unit')->in('Feature');
uses(TestCase::class)->beforeEach(function () {
})->in(__DIR__);",
            "<?php
namespace Tests;

pest()->extend(TestCase::class);
pest()->use(SomeTrait::class);
pest()->extend(TestCase::class)->use(SomeTrait::class)->group('unit')->in('Feature');
pest()->extend(TestCase::class)->beforeEach(function () {
})->in(__DIR__);",
        );
    }

    #[test]
    fn leaves_other_uses_untouched() {
        let source = "<?php
namespace Tests;

uses(MissingClass::class);
uses(TestCase::class, MissingTrait::class)->in('Feature');
uses($class);
uses()->group('unit');
uses(TestCase::class)->compact()->in('Feature');
$builder->uses(SomeTrait::class);";
        assert_rule(&rule(), source, source);
    }

    #[test]
    fn leaves_uses_of_no_directory_in_the_pest_file_untouched() {
        let source = "<?php namespace Tests; uses(SomeTrait::class); uses(TestCase::class)->in('Feature');";
        assert_eq!(
            apply_and_print_at(&rule(), source, Path::new("tests/Pest.php")),
            "<?php namespace Tests; uses(SomeTrait::class); pest()->extend(TestCase::class)->in('Feature');"
        );
    }
}
