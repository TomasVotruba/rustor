//! Types an untyped parameter the docblock documents as `Collection<...>`; a default value goes, as a Collection
//! takes none, while a test case keeps it as a nullable type with a null default. Beyond Rector the docblock name must resolve to Doctrine's Collection, and a method an ancestor or
//! interface declares, or a subclass may override, is left alone.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Arena, IntoNode, Node, Nullable, Parameter, StmtClassMethod};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::method_leading_token;
use rustor_base::rule::internal::docclass::{self, Imports};
use rustor_base::rule::internal::doctrine::{
    COLLECTION_CLASS, DocTypeKind, each_method, is_doc_collection, rewrite_doc_tags, set_parameter_type,
    signature_locked,
};
use rustor_base::rule::internal::jmspropertytype::null_default;
use rustor_base::rule::internal::methodreturn::file_registry;
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token, set_leading_trivia};
use rustor_base::rule::internal::phpunit::TestClasses;
use rustor_base::rule::internal::propertyinit::has_modifier;
use rustor_base::rule::internal::tokens;

/// Adds the native Collection type to the parameters documented as a generic Collection.
#[derive(Default)]
pub struct CollectionSetterParamNativeType {
    class_registry: Option<Arc<Registry>>,
}

impl CollectionSetterParamNativeType {
    pub fn new() -> Self {
        Self::default()
    }

    /// Proves against project-wide data that no related class declares the method.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        CollectionSetterParamNativeType {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for CollectionSetterParamNativeType {
    fn name(&self) -> &'static str {
        "doctrine-collection-setter-param-native-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut methods = Vec::new();
        {
            let file_class_registry;
            let class_registry = match self.class_registry.as_deref() {
                Some(class_registry) => class_registry,
                None => {
                    file_class_registry = file_registry(root);
                    &file_class_registry
                }
            };
            let imports = docclass::collect(root);
            let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
            each_method(root, &mut |class_like, method| {
                if has_modifier(method.modifiers.as_deref(), "abstract") {
                    return;
                }
                let param_types = collection_params(arena, method, &imports);
                if param_types.is_empty() || signature_locked(Some(class_like), method, Some(class_registry)) {
                    return;
                }
                let in_tests = matches!(class_like, Node::StmtClass(class) if test_classes.is_test_case(class));
                methods.push((method as *const StmtClassMethod<'_> as usize, param_types, in_tests));
            });
        }
        if methods.is_empty() {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClassMethod(method) = node else {
                return true;
            };
            let address = &**method as *const StmtClassMethod<'_> as usize;
            let Some((_, param_types, in_tests)) = methods.iter().find(|(method, ..)| *method == address) else {
                return true;
            };
            for parameter_node in method.params.iter_mut().flatten() {
                let Node::Parameter(parameter) = parameter_node else {
                    continue;
                };
                if parameter.r#type.is_some() || !param_types.contains(variable_name(parameter)) {
                    continue;
                }
                set_type(arena, parameter_node, *in_tests);
                changed = true;
            }
            true
        });
        changed
    }
}

/// Types the parameter: its default goes, or in a test case it turns to null under a nullable type.
fn set_type<'a>(arena: &'a Arena, parameter_node: &mut Node<'a>, in_tests: bool) {
    set_parameter_type(arena, parameter_node, COLLECTION_CLASS);
    let Node::Parameter(parameter) = parameter_node else {
        return;
    };
    if parameter.default_value.is_none() {
        return;
    }
    if !in_tests {
        parameter.equal_tkn = None;
        parameter.default_value = None;
        return;
    }
    let Some(mut type_node) = parameter.r#type.take() else {
        return;
    };
    // the `?` takes over the type's leading trivia
    let leading = leading_token(&type_node).and_then(|token| token.free_floating);
    set_leading_trivia(arena, &mut type_node, None);
    parameter.r#type = Some(
        Nullable {
            question_tkn: Some(tokens::with_trivia(arena, tokens::char_token(arena, b'?'), leading)),
            expr: Some(type_node),
            ..Default::default()
        }
        .node(arena),
    );
    let (equal, null) = null_default(arena);
    parameter.equal_tkn = Some(equal);
    parameter.default_value = Some(null);
}

/// The variables whose first `@param` tag is a generic Doctrine Collection.
fn collection_params<'a>(arena: &'a Arena, method: &StmtClassMethod<'a>, imports: &Imports) -> HashSet<String> {
    let mut collections = HashSet::new();
    let Some(mut carrier) = method_leading_token(method) else {
        return collections;
    };
    let mut seen = HashSet::new();
    rewrite_doc_tags(arena, &mut carrier, &mut |tag| {
        if tag.name != "@param" || !seen.insert(tag.variable.clone()) {
            return false;
        }
        if tag.r#type.kind == DocTypeKind::Generic && is_doc_collection(&tag.r#type.name, imports) {
            collections.insert(tag.variable.clone());
        }
        false
    });
    collections
}

fn variable_name<'a>(parameter: &Parameter<'a>) -> &'a str {
    match &parameter.var {
        Some(Node::ExprVariable(variable)) => match &variable.name {
            Some(Node::Identifier(identifier)) => text(identifier.value),
            _ => "",
        },
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::CollectionSetterParamNativeType;
    use rustor_base::testing::assert_rule;

    const TEST_CASE: &str = r#"<?php
use Doctrine\Common\Collections\Collection;
use PHPUnit\Framework\TestCase;
final class SomeTest extends TestCase
{
    /**
     * @param Collection<int, string> $items
     */
    public function provide($items = []): void
    {
    }
}"#;

    fn check(source: &str, expected: &str) {
        assert_rule(&CollectionSetterParamNativeType::new(), source, expected);
    }

    #[test]
    fn types_a_parameter_documented_as_a_generic_collection() {
        check(
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @param Collection<int, string> $items
     */
    public function setItems($items): void
    {
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @param Collection<int, string> $items
     */
    public function setItems(\Doctrine\Common\Collections\Collection $items): void
    {
    }
}"#,
        );
    }

    #[test]
    fn drops_the_default_of_a_second_parameter_on_an_interface() {
        check(
            r#"<?php
use Doctrine\Common\Collections\Collection;
interface SetItemsWithArray
{
    /**
     * @param Collection<int, string> $items
     */
    public function setItems($values, $items = []): void;
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
interface SetItemsWithArray
{
    /**
     * @param Collection<int, string> $items
     */
    public function setItems($values, \Doctrine\Common\Collections\Collection $items): void;
}"#,
        );
    }

    #[test]
    fn leaves_a_test_case_method_alone_its_parent_being_out_of_reach() {
        check(TEST_CASE, TEST_CASE);
    }

    #[test]
    fn keeps_the_default_of_a_test_case_as_a_nullable_type() {
        let sources = [TEST_CASE];
        let mut registry = rustor_base::testing::registry(&sources);
        registry.set_signatures(Arc::new(rustor_base::testing::collector(&sources)));
        assert_rule(
            &CollectionSetterParamNativeType::with_registry(Arc::new(registry)),
            TEST_CASE,
            &TEST_CASE.replace("$items = []", r"?\Doctrine\Common\Collections\Collection $items = null"),
        );
    }

    #[test]
    fn types_a_promoted_property() {
        check(
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @param Collection<int, string> $items
     */
    public function __construct(
        private readonly int $count,
        private $items
    ) {
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @param Collection<int, string> $items
     */
    public function __construct(
        private readonly int $count,
        private \Doctrine\Common\Collections\Collection $items
    ) {
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_nullable_union_docblock_alone() {
        check(
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @param Collection<int, string>|null $items
     */
    public function setItems($items = null): void
    {
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
final class SomeClass
{
    /**
     * @param Collection<int, string>|null $items
     */
    public function setItems($items = null): void
    {
    }
}"#,
        );
    }

    #[test]
    fn leaves_another_type_alone() {
        check(
            r#"<?php
final class SomeClass
{
    /**
     * @param int[] $items
     */
    public function setItems($items): void
    {
    }
}"#,
            r#"<?php
final class SomeClass
{
    /**
     * @param int[] $items
     */
    public function setItems($items): void
    {
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_collection_of_another_vendor_alone() {
        check(
            r#"<?php
use Illuminate\Support\Collection;
final class SomeClass
{
    /**
     * @param Collection<int, string> $items
     */
    public function setItems($items): void
    {
    }
}"#,
            r#"<?php
use Illuminate\Support\Collection;
final class SomeClass
{
    /**
     * @param Collection<int, string> $items
     */
    public function setItems($items): void
    {
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_method_a_subclass_may_override_alone() {
        check(
            r#"<?php
use Doctrine\Common\Collections\Collection;
class SomeClass
{
    /**
     * @param Collection<int, string> $items
     */
    public function setItems($items): void
    {
    }
}
final class ChildClass extends SomeClass
{
    public function setItems($items): void
    {
    }
}"#,
            r#"<?php
use Doctrine\Common\Collections\Collection;
class SomeClass
{
    /**
     * @param Collection<int, string> $items
     */
    public function setItems($items): void
    {
    }
}
final class ChildClass extends SomeClass
{
    public function setItems($items): void
    {
    }
}"#,
        );
    }
}
