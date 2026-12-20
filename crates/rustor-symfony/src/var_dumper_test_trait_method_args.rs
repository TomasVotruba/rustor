//! Inserts the `$filter` argument of VarDumperTestTrait's assertDumpEquals() and assertDumpMatchesFormat() - port
//! of Rector's VarDumperTestTraitMethodArgsRector.
//!
//! Rector moves the string message to the fourth position, overwriting a fourth argument; a call with more than three
//! arguments, or a named or spread one, is declined here.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Arena, Argument, ExprMethodCall, IntoNode, Node, ScalarLnumber};
use php_parser::token::TokenId;

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::scope::{self, Scope};
use rustor_base::rule::internal::symfony::{is_instance_of_across_assignments, plain_arguments, space};
use rustor_base::rule::internal::tokens;
use rustor_base::rule::internal::types::Types;

const VAR_DUMPER_TEST_TRAIT: &str = "Symfony\\Component\\VarDumper\\Test\\VarDumperTestTrait";

/// Turns `assertDumpEquals($dump, $data, 'message')` into `assertDumpEquals($dump, $data, 0, 'message')`.
#[derive(Default)]
pub struct VarDumperTestTraitMethodArgs {
    class_registry: Option<Arc<Registry>>,
    collector: Option<Arc<Collector>>,
}

impl VarDumperTestTraitMethodArgs {
    /// Proves classes using the trait declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        VarDumperTestTraitMethodArgs {
            class_registry: Some(class_registry),
            collector: None,
        }
    }

    /// Also reads the trait uses of classes declared in other files.
    pub fn with_collector(class_registry: Option<Arc<Registry>>, collector: Arc<Collector>) -> Self {
        VarDumperTestTraitMethodArgs {
            class_registry,
            collector: Some(collector),
        }
    }

    /// Whether every class the object may be uses the trait, as the project declarations prove.
    fn uses_trait<'t, 'a>(&self, resolver: &Types<'_>, expr: &Node<'_>, scope: &Scope<'t, 'a>) -> bool {
        let Some(collector) = self.collector.as_deref() else {
            return false;
        };
        let Some(types) = resolver.object_types(expr, scope) else {
            return false;
        };
        !types.is_empty()
            && types
                .iter()
                .all(|class_name| collector.uses_trait(class_name, VAR_DUMPER_TEST_TRAIT))
    }
}

impl Rule for VarDumperTestTraitMethodArgs {
    fn name(&self) -> &'static str {
        "symfony-var-dumper-test-trait-method-args"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut calls: HashSet<usize> = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let resolver = context.object_types(tree, self.class_registry.as_deref());
            scope::walk(tree, &mut |node, scope| {
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                let arguments = call.args.as_deref().unwrap_or_default();
                if arguments.len() != 3 || !is_assert_dump(call) || !plain_arguments(arguments) {
                    return;
                }
                let Node::Argument(message) = &arguments[2] else {
                    return;
                };
                if !matches!(message.expr, Some(Node::ScalarString(_))) {
                    return;
                }
                let Some(var) = call.var.as_ref() else {
                    return;
                };
                if !is_instance_of_across_assignments(&resolver, var, scope, &[VAR_DUMPER_TEST_TRAIT])
                    && !self.uses_trait(&resolver, var, scope)
                {
                    return;
                }
                calls.insert(node_address(node));
            });
        }
        if calls.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if calls.contains(&node_address(node))
                && let Node::ExprMethodCall(call) = node
            {
                insert_filter(arena, call);
                changed = true;
            }
            true
        });
        changed
    }
}

fn is_assert_dump(call: &ExprMethodCall<'_>) -> bool {
    identifier_name(call.method.as_ref()).is_some_and(|name| {
        name.eq_ignore_ascii_case("assertDumpEquals") || name.eq_ignore_ascii_case("assertDumpMatchesFormat")
    })
}

/// Puts `0` before the message argument.
fn insert_filter<'a>(arena: &'a Arena, call: &mut ExprMethodCall<'a>) {
    let number = tokens::with_trivia(arena, tokens::token(arena, TokenId::T_LNUMBER, "0"), space(arena));
    let filter = Argument {
        expr: Some(
            ScalarLnumber {
                number_tkn: Some(number),
                value: number.value,
                ..Default::default()
            }
            .node(arena),
        ),
        ..Default::default()
    }
    .node(arena);
    let Some(arguments) = call.args.as_mut() else {
        return;
    };
    arguments.insert(2, filter);
    let separators = call
        .separator_tkns
        .get_or_insert_with(|| php_parser::ast::Vec::new_in(arena));
    let at = separators.len().min(2);
    separators.insert(at, tokens::char_token(arena, b','));
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::VarDumperTestTraitMethodArgs;
    use rustor_base::classsignature::Collector;
    use rustor_base::testing::{assert_rule, with_root};

    #[test]
    fn inserts_the_filter_before_the_message() {
        assert_rule(
            &VarDumperTestTraitMethodArgs::default(),
            r#"<?php
use Symfony\Component\VarDumper\Test\VarDumperTestTrait;
final class DumpTest
{
    use VarDumperTestTrait;
    public function test()
    {
        $this->assertDumpEquals($dump, $data, 'Custom message');
        $this->assertDumpMatchesFormat($dump, $data, 'Custom message');
    }
}"#,
            r#"<?php
use Symfony\Component\VarDumper\Test\VarDumperTestTrait;
final class DumpTest
{
    use VarDumperTestTrait;
    public function test()
    {
        $this->assertDumpEquals($dump, $data, 0, 'Custom message');
        $this->assertDumpMatchesFormat($dump, $data, 0, 'Custom message');
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_call_already_passing_the_filter_untouched() {
        assert_rule(
            &VarDumperTestTraitMethodArgs::default(),
            r#"<?php
use Symfony\Component\VarDumper\Test\VarDumperTestTrait;
final class DumpTest
{
    use VarDumperTestTrait;
    public function test()
    {
        $this->assertDumpEquals($dump, $data, 0, 'Custom message');
        $this->assertDumpEquals($dump, $data, SOME_FILTER);
    }
}"#,
            r#"<?php
use Symfony\Component\VarDumper\Test\VarDumperTestTrait;
final class DumpTest
{
    use VarDumperTestTrait;
    public function test()
    {
        $this->assertDumpEquals($dump, $data, 0, 'Custom message');
        $this->assertDumpEquals($dump, $data, SOME_FILTER);
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_class_without_the_trait_untouched() {
        assert_rule(
            &VarDumperTestTraitMethodArgs::default(),
            r#"<?php
final class DumpTest
{
    public function test()
    {
        $this->assertDumpEquals($dump, $data, 'Custom message');
    }
}"#,
            r#"<?php
final class DumpTest
{
    public function test()
    {
        $this->assertDumpEquals($dump, $data, 'Custom message');
    }
}"#,
        );
    }

    #[test]
    fn applies_to_a_trait_used_in_another_file() {
        let mut collector = Collector::new();
        with_root(
            r#"<?php
namespace App;
use Symfony\Component\VarDumper\Test\VarDumperTestTrait;
final class Dumper { use VarDumperTestTrait; }"#,
            |_, root| collector.collect(root),
        );
        assert_rule(
            &VarDumperTestTraitMethodArgs::with_collector(None, Arc::new(collector)),
            r#"<?php
function run()
{
    $dumper = new \App\Dumper();
    $dumper->assertDumpEquals($dump, $data, 'message');
}"#,
            r#"<?php
function run()
{
    $dumper = new \App\Dumper();
    $dumper->assertDumpEquals($dump, $data, 0, 'message');
}"#,
        );
    }
}
