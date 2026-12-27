//! Adds the deserialized class as return type to a method whose only statement
//! returns `$serializer->deserialize($data, Foo::class, $format)` on a proven
//! Symfony Serializer - port of Rector's ReturnTypeFromSymfonySerializerRector.
//! A public or protected method is held back when an override or an unknown
//! ancestor could clash with the new type. Requires PHP 7.0+.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Node, StmtClassMethod, is_reserved_type};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classscope::Kind;
use rustor_base::rule::internal::methodreturn::{OverrideCheck, add_type, file_registry, public_protected_gate};
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier_name};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::scope::{self, Scope};
use rustor_base::rule::internal::types::Types;

const SERIALIZER_CLASS: &str = "Symfony\\Component\\Serializer\\Serializer";

/// Types methods returning a Symfony Serializer's `deserialize()` result.
#[derive(Default)]
pub struct AddMethodSymfonySerializerReturnType {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
}

impl AddMethodSymfonySerializerReturnType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddMethodSymfonySerializerReturnType {
            php_version,
            class_registry: None,
        }
    }

    /// Resolves classes and subclasses against project-wide data.
    pub fn with_registry(php_version: Option<Version>, class_registry: Arc<Registry>) -> Self {
        AddMethodSymfonySerializerReturnType {
            php_version,
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for AddMethodSymfonySerializerReturnType {
    fn name(&self) -> &'static str {
        "add-method-symfony-serializer-return-type"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["deserialize"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }

        let mut types = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = context.object_types(tree, self.class_registry.as_deref());
            let file_wide;
            let class_registry = match self.class_registry.as_deref() {
                Some(class_registry) => class_registry,
                None => {
                    file_wide = file_registry(tree);
                    &file_wide
                }
            };
            let mut gate = None;
            scope::walk(tree, &mut |node, scope| {
                let Node::StmtClassMethod(method) = node else {
                    return;
                };
                if method.return_type.is_some() || scope.kind != Kind::Class {
                    return;
                }
                let Some(class_name) = deserialized_class(method, &resolver, scope) else {
                    return;
                };
                if !has_modifier(method, "private") {
                    let gate = gate.get_or_insert_with(|| public_protected_gate(tree, class_registry));
                    if !gate(method)
                        || !OverrideCheck::new(tree, class_registry).fits(method, &format!("\\{class_name}"))
                    {
                        return;
                    }
                }
                types.insert(std::ptr::from_ref::<StmtClassMethod<'a>>(method) as usize, class_name);
            });
        }
        if types.is_empty() {
            return false;
        }

        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClassMethod(method) = node
                && let Some(class_name) = types.get(&(std::ptr::from_ref::<StmtClassMethod<'a>>(method) as usize))
            {
                add_type(arena, method, &format!("\\{class_name}"));
            }
            true
        });
        true
    }
}

/// The class of a method whose sole statement returns a `deserialize()` call
/// with three positional arguments on a Serializer.
fn deserialized_class<'t, 'a>(
    method: &'t StmtClassMethod<'a>,
    resolver: &Types<'_>,
    scope: &Scope<'t, 'a>,
) -> Option<String> {
    let Some(Node::StmtStmtList(statement_list)) = &method.stmt else {
        return None;
    };
    let [Node::StmtReturn(return_node)] = statement_list.stmts.as_deref()? else {
        return None;
    };
    let Some(Node::ExprMethodCall(call)) = &return_node.expr else {
        return None;
    };
    if !identifier_name(call.method.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("deserialize")) {
        return None;
    }
    let args = call.args.as_deref().unwrap_or_default();
    if args.len() != 3 {
        return None;
    }
    let mut expressions = Vec::new();
    for arg in args {
        let Node::Argument(argument) = arg else {
            return None;
        };
        if argument.name.is_some() || argument.variadic_tkn.is_some() {
            return None;
        }
        expressions.push(argument.expr.as_ref()?);
    }

    let receiver_types = resolver.object_types(call.var.as_ref()?, scope)?;
    if !resolver.all_subtypes(&receiver_types, SERIALIZER_CLASS) {
        return None;
    }
    class_constant(expressions[1])
}

/// Resolves a `Foo::class` naming a class directly.
fn class_constant(expr: &Node<'_>) -> Option<String> {
    let Node::ExprClassConstFetch(fetch) = expr else {
        return None;
    };
    if !identifier_name(fetch.r#const.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("class")) {
        return None;
    }
    let class = fetch.class.as_ref()?;
    if !matches!(class, Node::Name(_) | Node::NameFullyQualified(_)) {
        return None;
    }
    let class_name = resolved_name(class)?;
    if is_reserved_type(class_name)
        || ["self", "static", "parent"]
            .iter()
            .any(|keyword| class_name.eq_ignore_ascii_case(keyword))
    {
        return None;
    }
    Some(class_name.strip_prefix('\\').unwrap_or(class_name).to_string())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::version::Version;

    use super::AddMethodSymfonySerializerReturnType;
    use rustor_base::classresolver::Registry;
    use rustor_base::testing::{assert_rule, with_root};

    fn assert_applies(source: &str, expected: &str) {
        let mut registry = Registry::new();
        with_root(source, |_, root| registry.collect(root));
        let rule = AddMethodSymfonySerializerReturnType::with_registry(Some(Version::new(8, 4)), Arc::new(registry));
        assert_rule(&rule, source, expected);
    }

    #[test]
    fn types_the_deserialized_class() {
        assert_applies(
            r"<?php
final class SomeClass
{
    private \Symfony\Component\Serializer\Serializer $serializer;

    public function resolveEntity($data)
    {
        return $this->serializer->deserialize($data, \stdClass::class, 'json');
    }
}",
            r"<?php
final class SomeClass
{
    private \Symfony\Component\Serializer\Serializer $serializer;

    public function resolveEntity($data): \stdClass
    {
        return $this->serializer->deserialize($data, \stdClass::class, 'json');
    }
}",
        );
    }

    #[test]
    fn resolves_an_imported_class() {
        assert_applies(
            r"<?php
namespace App;
use Symfony\Component\Serializer\Serializer;
use App\Dto\Order;
final class SomeClass
{
    public function __construct(private Serializer $serializer) {}

    private function resolve($data)
    {
        return $this->serializer->deserialize($data, Order::class, 'json');
    }
}",
            r"<?php
namespace App;
use Symfony\Component\Serializer\Serializer;
use App\Dto\Order;
final class SomeClass
{
    public function __construct(private Serializer $serializer) {}

    private function resolve($data): \App\Dto\Order
    {
        return $this->serializer->deserialize($data, Order::class, 'json');
    }
}",
        );
    }

    #[test]
    fn skips() {
        let cases = [
            // skips another object with a deserialize method
            r"<?php
final class SkipDifferentObject
{
    private DifferentType $serializer;

    public function resolveEntity($data)
    {
        return $this->serializer->deserialize($data, \stdClass::class, 'json');
    }
}",
            // skips a type given as a string
            r"<?php
final class SomeClass
{
    private \Symfony\Component\Serializer\Serializer $serializer;

    public function resolveEntity($data)
    {
        return $this->serializer->deserialize($data, 'Foo[]', 'json');
    }
}",
            // skips a method with more statements
            r"<?php
final class SomeClass
{
    private \Symfony\Component\Serializer\Serializer $serializer;

    public function resolveEntity($data)
    {
        $data = trim($data);
        return $this->serializer->deserialize($data, \stdClass::class, 'json');
    }
}",
            // skips named arguments
            r"<?php
final class SomeClass
{
    private \Symfony\Component\Serializer\Serializer $serializer;

    public function resolveEntity($data)
    {
        return $this->serializer->deserialize(data: $data, type: \stdClass::class, format: 'json');
    }
}",
            // skips a public method of a class with an unknown parent
            r"<?php
final class SomeClass extends UnknownBase
{
    private \Symfony\Component\Serializer\Serializer $serializer;

    public function resolveEntity($data)
    {
        return $this->serializer->deserialize($data, \stdClass::class, 'json');
    }
}",
        ];
        for source in cases {
            assert_applies(source, source);
        }
    }
}
