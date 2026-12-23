//! Downgrades the `mixed` parameter and return types, which PHP 8.0 added, to
//! `@param mixed` and `@return mixed` tags.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::{
    FunctionLike, add_return_type_will_change, each_function_like, needs_return_type_will_change, node_id,
    remove_param_type,
};
use rustor_base::rule::internal::nodeutil::{name_text, text};
use rustor_base::rule::internal::scope;

/// Moves `mixed` types into the docblock.
#[derive(Default)]
pub struct DowngradeMixedTypeDeclaration {
    class_registry: Option<Arc<Registry>>,
}

impl DowngradeMixedTypeDeclaration {
    /// Resolves ArrayAccess implementations declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        DowngradeMixedTypeDeclaration {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for DowngradeMixedTypeDeclaration {
    fn name(&self) -> &'static str {
        "downgrade-mixed-type-declaration"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["mixed"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut will_change = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let resolver = context.object_types(tree, self.class_registry.as_deref());
            scope::walk(tree, &mut |node, scope| {
                let Node::StmtClassMethod(method) = node else {
                    return;
                };
                if method.return_type.as_ref().is_some_and(is_mixed)
                    && needs_return_type_will_change(method, scope, &resolver)
                {
                    will_change.insert(node_id(node));
                }
            });
        }
        let arena = context.arena;
        let mut changed = false;
        each_function_like(root, &mut |function: &mut FunctionLike<'_, 'a>| {
            for index in 0..function.params().len() {
                let mixed = matches!(
                    &function.params()[index],
                    Node::Parameter(param) if param.r#type.as_ref().is_some_and(is_mixed)
                );
                if !mixed {
                    continue;
                }
                changed = true;
                if let Some(param) = function.param_mut(index) {
                    remove_param_type(arena, param);
                }
                function.document_param(index, "mixed");
            }
            if function.return_type().is_some_and(is_mixed) {
                changed = true;
                function.remove_return_type();
                function.document_return("mixed");
                let id = node_id(function.node);
                if will_change.contains(&id)
                    && let Some(method) = function.method_mut()
                {
                    add_return_type_will_change(arena, method);
                }
            }
            function.write_tags(arena);
        });
        changed
    }
}

/// Whether the type is `mixed`.
fn is_mixed(type_node: &Node<'_>) -> bool {
    match type_node {
        Node::Identifier(identifier) => text(identifier.value).eq_ignore_ascii_case("mixed"),
        Node::Name(name) => {
            name.parts.as_ref().is_some_and(|parts| parts.len() == 1)
                && name_text(type_node).eq_ignore_ascii_case("mixed")
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeMixedTypeDeclaration;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(
            &DowngradeMixedTypeDeclaration::default(),
            Version::new(8, 0),
            source,
            expected,
        );
    }

    #[test]
    fn moves_a_mixed_parameter_into_a_new_docblock() {
        check(
            "<?php
class Fixture
{
    public function someFunction(mixed $anything, string $other, mixed $object)
    {
    }
}
",
            "<?php
class Fixture
{
    /**
     * @param mixed $anything
     * @param mixed $object
     */
    public function someFunction($anything, string $other, $object)
    {
    }
}
",
        );
    }

    #[test]
    fn appends_to_an_existing_docblock_and_keeps_an_existing_tag() {
        check(
            "<?php
class Fixture
{
    /**
     * The best one
     * @param mixed $anything
     */
    public function run(mixed $anything): mixed
    {
    }
}
",
            "<?php
class Fixture
{
    /**
     * The best one
     * @param mixed $anything
     * @return mixed
     */
    public function run($anything)
    {
    }
}
",
        );
    }

    #[test]
    fn adds_returntypewillchange_to_an_arrayaccess_offsetget() {
        check(
            "<?php
interface Bridge extends ArrayAccess
{
    public function offsetGet($offset): mixed;
}
",
            "<?php
interface Bridge extends ArrayAccess
{
    /**
     * @return mixed
     */
    #[\\ReturnTypeWillChange]
    public function offsetGet($offset);
}
",
        );
    }

    #[test]
    fn drops_the_type_of_a_closure_and_an_arrow_function_without_a_docblock() {
        check(
            "<?php
$filter = function (mixed $value) {};
$value = fn () : mixed => 1;
",
            "<?php
$filter = function ($value) {};
$value = fn () => 1;
",
        );
    }

    #[test]
    fn skips_other_types() {
        let source = "<?php
function run(string $value): int {}
";
        check(source, source);
    }
}
