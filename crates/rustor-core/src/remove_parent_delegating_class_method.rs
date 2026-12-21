//! Removes a method whose only statement hands its parameters, in order, to
//! the same parent method, when the inherited method behaves the same for
//! every caller: same visibility, static-ness, plain parameters and textually
//! equal types, no argument-list reading, no reference return. A delegation
//! without `return` goes only when the parent returns void. Constructors,
//! final, abstract, private, attributed and commented methods, methods a used
//! trait declares as well, and classes with property hooks are left alone.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{ExprStaticCall, Node, StmtClass, StmtClassMethod};
use php_parser::visitor::nsresolver::attributes_resolved_name;

use rustor_base::classsignature::{self, Collector, Method};
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::memberaccess::{self, Kind};
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier_name, text};
use rustor_base::rule::internal::nodewalk::{comment_text, inspect_mut, remove_statements};

/// Removes methods that only delegate to their parent.
pub struct RemoveParentDelegatingClassMethod {
    collector: Arc<Collector>,
    member_collector: Arc<memberaccess::Collector>,
}

impl RemoveParentDelegatingClassMethod {
    pub fn with_collector(collector: Arc<Collector>, member_collector: Arc<memberaccess::Collector>) -> Self {
        RemoveParentDelegatingClassMethod {
            collector,
            member_collector,
        }
    }
}

impl Rule for RemoveParentDelegatingClassMethod {
    fn name(&self) -> &'static str {
        "remove-parent-delegating-class-method"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["parent"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            if class.extends.is_none() || has_hidden_members(class) {
                return true;
            }
            let Some(class_fqn) = attributes_resolved_name(&class.attributes) else {
                return true;
            };
            let delegating: HashSet<usize> = class
                .stmts
                .iter()
                .flatten()
                .filter(|statement| {
                    matches!(statement, Node::StmtClassMethod(method)
                        if self.is_delegating(method, statement, class_fqn))
                })
                .map(address)
                .collect();
            if !delegating.is_empty()
                && let Some(statements) = &mut class.stmts
            {
                changed = true;
                remove_statements(arena, statements, &mut |statement| {
                    delegating.contains(&address(statement))
                });
            }
            true
        });
        changed
    }
}

impl RemoveParentDelegatingClassMethod {
    fn is_delegating(&self, method: &StmtClassMethod<'_>, node: &Node<'_>, class_fqn: &str) -> bool {
        let Some(method_name) = identifier_name(method.name.as_ref()) else {
            return false;
        };
        if method_name.eq_ignore_ascii_case("__construct") {
            return false;
        }
        if has_modifier(method, "final") || has_modifier(method, "abstract") || has_modifier(method, "private") {
            return false;
        }
        if method.ampersand_tkn.is_some()
            || method.attr_groups.as_ref().is_some_and(|groups| !groups.is_empty())
            || !comment_text(node).is_empty()
        {
            return false;
        }
        let Some(Node::StmtStmtList(body)) = &method.stmt else {
            return false;
        };
        let [statement] = body.stmts.as_deref().unwrap_or_default() else {
            return false;
        };
        let Some((call, returns_value)) = parent_call(statement, method_name) else {
            return false;
        };
        let params = method.params.as_deref().unwrap_or_default();
        if !passes_params(call, params) {
            return false;
        }
        let Some(parent_method) = self.collector.parent_method(class_fqn, method_name) else {
            return false;
        };
        // the trait method would replace the parent one
        if self
            .member_collector
            .trait_declares(class_fqn, Kind::Method, method_name)
            != (false, true)
        {
            return false;
        }
        // attributes are not inherited, removing the override would expose the parent ones
        if parent_method.has_attributes || !same_contract(method, params, parent_method) {
            return false;
        }
        // without `return` the child yields null whatever the parent returns
        returns_value || parent_method.return_type.text == "void"
    }
}

/// Matches `return parent::name(...);` or `parent::name(...);`, and whether it
/// returns.
fn parent_call<'t, 'a>(statement: &'t Node<'a>, method_name: &str) -> Option<(&'t ExprStaticCall<'a>, bool)> {
    let (expr, returns_value) = match statement {
        Node::StmtReturn(typed) => (typed.expr.as_ref(), true),
        Node::StmtExpression(typed) => (typed.expr.as_ref(), false),
        _ => return None,
    };
    let Some(Node::ExprStaticCall(call)) = expr else {
        return None;
    };
    if !is_parent(call.class.as_ref()) {
        return None;
    }
    let called_name = identifier_name(call.call.as_ref())?;
    called_name
        .eq_ignore_ascii_case(method_name)
        .then_some((call, returns_value))
}

/// Whether the call passes exactly the plain parameters, each as its own
/// variable, in declaration order.
fn passes_params(call: &ExprStaticCall<'_>, params: &[Node<'_>]) -> bool {
    let arguments = call.args.as_deref().unwrap_or_default();
    if arguments.len() != params.len() {
        return false;
    }
    params.iter().zip(arguments).all(|(parameter, argument)| {
        let Node::Parameter(parameter) = parameter else {
            return false;
        };
        if parameter.default_value.is_some()
            || parameter.ampersand_tkn.is_some()
            || parameter.variadic_tkn.is_some()
            || parameter.attr_groups.as_ref().is_some_and(|groups| !groups.is_empty())
            || parameter
                .modifiers
                .as_ref()
                .is_some_and(|modifiers| !modifiers.is_empty())
        {
            return false;
        }
        let Node::Argument(argument) = argument else {
            return false;
        };
        if argument.name.is_some() || argument.variadic_tkn.is_some() || argument.ampersand_tkn.is_some() {
            return false;
        }
        let Some(parameter_name) = variable_name(parameter.var.as_ref()) else {
            return false;
        };
        variable_name(argument.expr.as_ref()) == Some(parameter_name)
    })
}

/// Whether calling the parent method directly behaves as calling the child.
fn same_contract(method: &StmtClassMethod<'_>, params: &[Node<'_>], parent_method: &Method) -> bool {
    if parent_method.visibility != visibility(method) || parent_method.is_static != has_modifier(method, "static") {
        return false;
    }
    if parent_method.is_abstract
        || parent_method.reads_arguments
        || parent_method.by_reference_return
        || parent_method.params.len() != params.len()
    {
        return false;
    }
    if parent_method
        .params
        .iter()
        .any(|parameter| parameter.has_default || parameter.by_reference || parameter.variadic)
    {
        return false;
    }
    for (parameter, parent_parameter) in params.iter().zip(&parent_method.params) {
        let Node::Parameter(parameter) = parameter else {
            return false;
        };
        if !classsignature::type_of(parameter.r#type.as_ref()).equal(&parent_parameter.r#type) {
            return false;
        }
    }
    match &method.return_type {
        None => true,
        Some(return_type) => classsignature::type_of(Some(return_type)).equal(&parent_method.return_type),
    }
}

fn visibility(method: &StmtClassMethod<'_>) -> &'static str {
    ["private", "protected"]
        .into_iter()
        .find(|name| has_modifier(method, name))
        .unwrap_or("public")
}

fn is_parent(node: Option<&Node<'_>>) -> bool {
    let Some(Node::Name(name)) = node else {
        return false;
    };
    matches!(name.parts.as_deref(), Some([Node::NamePart(part)]) if text(part.value).eq_ignore_ascii_case("parent"))
}

fn variable_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::ExprVariable(variable)) = node else {
        return None;
    };
    identifier_name(variable.name.as_ref())
}

/// Whether the class renames trait methods, one of them maybe to the removed
/// one, or declares property hooks.
fn has_hidden_members(class: &StmtClass<'_>) -> bool {
    class.stmts.iter().flatten().any(|statement| match statement {
        Node::StmtTraitUse(trait_use) => trait_use
            .adaptations
            .as_ref()
            .is_some_and(|adaptations| !adaptations.is_empty()),
        Node::StmtPropertyList(list) => list.hooks.is_some(),
        Node::StmtClassMethod(method) => method
            .params
            .iter()
            .flatten()
            .any(|parameter| matches!(parameter, Node::Parameter(parameter) if parameter.hooks.is_some())),
        _ => false,
    })
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::RemoveParentDelegatingClassMethod;
    use rustor_base::classsignature::Collector;
    use rustor_base::rule::internal::memberaccess;
    use rustor_base::testing::{assert_rule, with_root};

    const PARENT_CLASS: &str = "<?php
namespace App;

class Command
{
    protected function configure(): void {}
    public function process(int $value): int { return $value; }
    public function untyped($value) { return $value; }
    public function find(Item $item): ?Item { return $item; }
    public function optional($value = 1) { return $value; }
    public function reads($value) { return func_get_args(); }
    public static function create($value) { return new static(); }
    private function hidden($value) { return $value; }
    public function many($first, $second) { return $first; }
}
";

    fn check(source: &str, expected: &str) {
        let mut collector = Collector::new();
        let mut member_collector = memberaccess::Collector::new();
        for collected in [PARENT_CLASS, source] {
            with_root(collected, |_, root| {
                collector.collect(root);
                member_collector.collect(root);
            });
        }
        assert_rule(
            &RemoveParentDelegatingClassMethod::with_collector(Arc::new(collector), Arc::new(member_collector)),
            source,
            expected,
        );
    }

    #[test]
    fn removes_a_void_method_delegating_to_its_parent() {
        check(
            "<?php
namespace App;

final class SomeCommand extends Command
{
    protected function configure(): void
    {
        parent::configure();
    }
}",
            "<?php
namespace App;

final class SomeCommand extends Command
{
}",
        );
    }

    #[test]
    fn removes_a_method_returning_the_parent_result() {
        check(
            "<?php
namespace App;

final class SomeCommand extends Command
{
    public function run()
    {
    }

    public function process(int $value): int
    {
        return parent::process($value);
    }

    public function find(Item $item): ?Item
    {
        return parent::find($item);
    }

    public static function create($value)
    {
        return parent::create($value);
    }
}",
            "<?php
namespace App;

final class SomeCommand extends Command
{
    public function run()
    {
    }
}",
        );
    }

    #[test]
    fn keeps_a_delegation_that_drops_the_parent_result() {
        let source = "<?php
namespace App;

class SomeCommand extends Command
{
    public function untyped($value)
    {
        parent::untyped($value);
    }
}";
        check(source, source);
    }

    #[test]
    fn keeps_a_method_typing_a_parameter_the_parent_leaves_untyped() {
        let source = "<?php
namespace App;

class SomeCommand extends Command
{
    public function untyped(int $value)
    {
        return parent::untyped($value);
    }
}";
        check(source, source);
    }

    #[test]
    fn keeps_a_method_leaving_untyped_a_parameter_the_parent_types() {
        let source = "<?php
namespace App;

class SomeCommand extends Command
{
    public function process($value): int
    {
        return parent::process($value);
    }
}";
        check(source, source);
    }

    #[test]
    fn keeps_a_method_widening_visibility() {
        let source = "<?php
namespace App;

class SomeCommand extends Command
{
    public function configure(): void
    {
        parent::configure();
    }
}";
        check(source, source);
    }

    #[test]
    fn keeps_a_method_requiring_an_argument_the_parent_makes_optional() {
        let source = "<?php
namespace App;

class SomeCommand extends Command
{
    public function optional($value)
    {
        return parent::optional($value);
    }
}";
        check(source, source);
    }

    #[test]
    fn keeps_a_method_over_a_parent_reading_its_arguments() {
        let source = "<?php
namespace App;

class SomeCommand extends Command
{
    public function reads($value)
    {
        return parent::reads($value);
    }
}";
        check(source, source);
    }

    #[test]
    fn keeps_swapped_arguments() {
        let source = "<?php
namespace App;

class SomeCommand extends Command
{
    public function many($first, $second)
    {
        return parent::many($second, $first);
    }
}";
        check(source, source);
    }

    #[test]
    fn keeps_a_method_over_a_private_parent_method() {
        let source = "<?php
namespace App;

class SomeCommand extends Command
{
    public function hidden($value)
    {
        return parent::hidden($value);
    }
}";
        check(source, source);
    }

    #[test]
    fn keeps_a_commented_final_or_attributed_method() {
        let source = "<?php
namespace App;

class SomeCommand extends Command
{
    /** @deprecated */
    public function untyped($value)
    {
        return parent::untyped($value);
    }

    final public function process(int $value): int
    {
        return parent::process($value);
    }

    #[\\Override]
    public function many($first, $second)
    {
        return parent::many($first, $second);
    }
}";
        check(source, source);
    }

    #[test]
    fn keeps_a_method_in_a_class_using_an_unknown_trait() {
        let source = "<?php
namespace App;

class SomeCommand extends Command
{
    use SomeTrait;

    public function untyped($value)
    {
        return parent::untyped($value);
    }
}";
        check(source, source);
    }

    #[test]
    fn removes_a_method_the_used_trait_does_not_declare() {
        check(
            "<?php
namespace App;

trait Helpers
{
    public function help() {}
}

final class SomeCommand extends Command
{
    use Helpers;

    protected function configure(): void
    {
        parent::configure();
    }
}",
            "<?php
namespace App;

trait Helpers
{
    public function help() {}
}

final class SomeCommand extends Command
{
    use Helpers;
}",
        );
    }

    #[test]
    fn keeps_a_method_the_used_trait_declares_or_renames() {
        for (nested, adaptations) in [
            ("protected function configure(): void {}", ";"),
            ("protected function other(): void {}", "{ other as configure; }"),
            ("use Inner { inner as configure; }", ";"),
        ] {
            let source = format!(
                "<?php
namespace App;

trait Inner
{{
    protected function inner(): void {{}}
}}

trait Helpers
{{
    {nested}
}}

final class SomeCommand extends Command
{{
    use Helpers{adaptations}

    protected function configure(): void
    {{
        parent::configure();
    }}
}}"
            );
            check(&source, &source);
        }
    }

    #[test]
    fn keeps_a_method_of_a_class_with_an_unknown_parent() {
        let source = "<?php
namespace App;

class SomeCommand extends \\Vendor\\Command
{
    public function untyped($value)
    {
        return parent::untyped($value);
    }
}";
        check(source, source);
    }

    #[test]
    fn keeps_a_constructor() {
        let source = "<?php
namespace App;

class SomeCommand extends Command
{
    public function __construct()
    {
        parent::__construct();
    }
}";
        check(source, source);
    }

    #[test]
    fn keeps_a_method_whose_parent_method_has_attributes() {
        let source = "<?php
namespace App;

class ParentWithAttribute
{
    #[\\Deprecated]
    public function run(int $amount): int
    {
        return $amount;
    }
}

final class Child extends ParentWithAttribute
{
    public function run(int $amount): int
    {
        return parent::run($amount);
    }
}";
        check(source, source);
    }
}
