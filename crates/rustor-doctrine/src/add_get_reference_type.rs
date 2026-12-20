//! Passes the class a data fixture's getReference() result is handed to, which doctrine/data-fixtures 1.6 expects
//! as the second argument.

use std::sync::Arc;

use php_parser::ast::{Argument, ExprMethodCall, IntoNode, Node, Vec as ArenaVec};

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classscope::Kind;
use rustor_base::rule::internal::doctrine::{arguments, is_method, method_name};
use rustor_base::rule::internal::localcallee::is_this;
use rustor_base::rule::internal::nodewalk::{inspect_mut, set_leading_trivia};
use rustor_base::rule::internal::scope::{Scope, walk};
use rustor_base::rule::internal::snippet::parse_expression;
use rustor_base::rule::internal::tokens;
use rustor_base::rule::internal::types::Types;

const ABSTRACT_FIXTURE_CLASS: &str = "Doctrine\\Common\\DataFixtures\\AbstractFixture";

/// Turns `$entity->setOther($this->getReference('key'))` inside an AbstractFixture into
/// `$entity->setOther($this->getReference('key', \Other::class))`, the class read from the first parameter type of
/// the called method. The receiver must be proven an instance of a scanned class declaring the method with a single
/// class (or nullable class) first parameter.
#[derive(Default)]
pub struct AddGetReferenceType {
    class_registry: Option<Arc<Registry>>,
    collector: Option<Arc<Collector>>,
}

impl AddGetReferenceType {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads the called method's signature from the project.
    pub fn with_collector(class_registry: Option<Arc<Registry>>, collector: Option<Arc<Collector>>) -> Self {
        AddGetReferenceType {
            class_registry,
            collector,
        }
    }
}

impl Rule for AddGetReferenceType {
    fn name(&self) -> &'static str {
        "doctrine-add-get-reference-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let file_collector;
        let collector = match &self.collector {
            Some(collector) => &**collector,
            None => {
                let mut collector = Collector::new();
                collector.collect(root);
                file_collector = collector;
                &file_collector
            }
        };
        let mut references = Vec::new();
        {
            let resolver = context.object_types(root, self.class_registry.as_deref());
            walk(root, &mut |node, scope| {
                if let Node::ExprMethodCall(call) = node
                    && let Some(found) = reference_class(call, scope, &resolver, collector)
                {
                    references.push(found);
                }
            });
        }
        if references.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            let Node::ExprMethodCall(reference) = node else {
                return true;
            };
            let key = &**reference as *const ExprMethodCall<'_> as usize;
            let Some((_, class_name)) = references.iter().find(|(address, _)| *address == key) else {
                return true;
            };
            let Some(mut class_fetch) = parse_expression(arena, &format!("\\{class_name}::class")) else {
                return true;
            };
            set_leading_trivia(arena, &mut class_fetch, tokens::whitespace(arena, " "));
            reference.args.get_or_insert_with(|| ArenaVec::new_in(arena)).push(
                Argument {
                    expr: Some(class_fetch),
                    ..Default::default()
                }
                .node(arena),
            );
            reference
                .separator_tkns
                .get_or_insert_with(|| ArenaVec::new_in(arena))
                .push(tokens::char_token(arena, b','));
            true
        });
        true
    }
}

/// The address of the `$this->getReference()` call passed alone to the call, with the class to add to it.
fn reference_class<'t, 'a>(
    call: &ExprMethodCall<'_>,
    scope: &Scope<'t, 'a>,
    resolver: &Types<'_>,
    collector: &Collector,
) -> Option<(usize, String)> {
    if scope.kind != Kind::Class || !resolver.is_subtype(&scope.class_name, ABSTRACT_FIXTURE_CLASS) {
        return None;
    }
    let call_arguments = arguments(call.args.as_deref())?;
    let [argument] = call_arguments.as_slice() else {
        return None;
    };
    if argument.name.is_some() || argument.variadic_tkn.is_some() {
        return None;
    }
    let Some(Node::ExprMethodCall(reference)) = argument.expr.as_ref() else {
        return None;
    };
    if !is_this(reference.var.as_ref()) || !is_method(reference, &["getReference"]) {
        return None;
    }
    let reference_arguments = arguments(reference.args.as_deref())?;
    let [reference_argument] = reference_arguments.as_slice() else {
        return None;
    };
    if reference
        .separator_tkns
        .as_ref()
        .is_some_and(|separators| !separators.is_empty())
        || reference_argument.name.is_some()
        || reference_argument.variadic_tkn.is_some()
    {
        return None;
    }
    let class_name = first_parameter_class(call, scope, resolver, collector)?;
    Some((&**reference as *const ExprMethodCall<'_> as usize, class_name))
}

/// The class the called method's first parameter is typed with, null aside.
fn first_parameter_class<'t, 'a>(
    call: &ExprMethodCall<'_>,
    scope: &Scope<'t, 'a>,
    resolver: &Types<'_>,
    collector: &Collector,
) -> Option<String> {
    let method_name = method_name(call)?;
    let names = resolver.object_types(call.var.as_ref()?, scope)?;
    let [name] = names.as_slice() else {
        return None;
    };
    let method = collector.declared_method(name, method_name)?;
    let parameter = method.params.first()?;
    let source = &parameter.r#type.source;
    let members: Vec<&str> = source
        .strip_prefix('?')
        .unwrap_or(source)
        .split('|')
        .filter(|member| !member.eq_ignore_ascii_case("null"))
        .collect();
    let [member] = members.as_slice() else {
        return None;
    };
    if !member.starts_with('\\') || member.contains(['&', '(', ')']) {
        return None;
    }
    Some(member[1..].to_string())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::AddGetReferenceType;
    use rustor_base::classresolver::Registry;
    use rustor_base::testing::{assert_rule, with_root};

    fn check(source: &str, expected: &str) {
        let mut registry = Registry::new();
        with_root(source, |_, root| registry.collect(root));
        assert_rule(
            &AddGetReferenceType::with_collector(Some(Arc::new(registry)), None),
            source,
            expected,
        );
    }

    #[test]
    fn adds_the_class_of_the_receiving_parameter() {
        check(
            r#"<?php
use Doctrine\Common\DataFixtures\AbstractFixture;
final class SomeEntity
{
    public function setSomePassedEntity(?SomePassedEntity $somePassedEntity)
    {
    }
}
final class SimpleGetReference extends AbstractFixture
{
    public function run(SomeEntity $someEntity)
    {
        $someEntity->setSomePassedEntity(
            $this->getReference('some-id')
        );
    }
}"#,
            r#"<?php
use Doctrine\Common\DataFixtures\AbstractFixture;
final class SomeEntity
{
    public function setSomePassedEntity(?SomePassedEntity $somePassedEntity)
    {
    }
}
final class SimpleGetReference extends AbstractFixture
{
    public function run(SomeEntity $someEntity)
    {
        $someEntity->setSomePassedEntity(
            $this->getReference('some-id', \SomePassedEntity::class)
        );
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_filled_type_untouched() {
        check(
            r#"<?php
use Doctrine\Common\DataFixtures\AbstractFixture;
final class SomeEntity
{
    public function setSomePassedEntity(?SomePassedEntity $somePassedEntity)
    {
    }
}
final class SkipFilled extends AbstractFixture
{
    public function run(SomeEntity $someEntity)
    {
        $someEntity->setSomePassedEntity($this->getReference('some-id', SomePassedEntity::class));
    }
}"#,
            r#"<?php
use Doctrine\Common\DataFixtures\AbstractFixture;
final class SomeEntity
{
    public function setSomePassedEntity(?SomePassedEntity $somePassedEntity)
    {
    }
}
final class SkipFilled extends AbstractFixture
{
    public function run(SomeEntity $someEntity)
    {
        $someEntity->setSomePassedEntity($this->getReference('some-id', SomePassedEntity::class));
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_class_that_is_not_a_fixture_untouched() {
        check(
            r#"<?php
final class SomeEntity
{
    public function setSomePassedEntity(?SomePassedEntity $somePassedEntity)
    {
    }
}
final class NotFixture
{
    public function run(SomeEntity $someEntity)
    {
        $someEntity->setSomePassedEntity($this->getReference('some-id'));
    }
}"#,
            r#"<?php
final class SomeEntity
{
    public function setSomePassedEntity(?SomePassedEntity $somePassedEntity)
    {
    }
}
final class NotFixture
{
    public function run(SomeEntity $someEntity)
    {
        $someEntity->setSomePassedEntity($this->getReference('some-id'));
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_scalar_parameter_untouched() {
        check(
            r#"<?php
use Doctrine\Common\DataFixtures\AbstractFixture;
final class SomeEntity
{
    public function setName(string $name)
    {
    }
}
final class SkipScalar extends AbstractFixture
{
    public function run(SomeEntity $someEntity)
    {
        $someEntity->setName($this->getReference('some-id'));
    }
}"#,
            r#"<?php
use Doctrine\Common\DataFixtures\AbstractFixture;
final class SomeEntity
{
    public function setName(string $name)
    {
    }
}
final class SkipScalar extends AbstractFixture
{
    public function run(SomeEntity $someEntity)
    {
        $someEntity->setName($this->getReference('some-id'));
    }
}"#,
        );
    }
}
