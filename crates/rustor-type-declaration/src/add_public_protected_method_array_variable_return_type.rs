//! Adds an `array` return type to a public or protected method that returns an
//! array through a variable only ever assigned array literals, calls through
//! `$this->`, `self::` or `static::` to a method of the same class declaring an
//! `array` return type, or calls on a parameter typed with a scanned class
//! whose method declares one. Requires PHP 7.0+.
//!
//! Any resolvable descendant override, or a hierarchy that cannot be proven,
//! holds the method back. Like Rector, it also adds a `@return list<T>` or
//! `@return mixed[]` tag when the items have a provable type.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Node, StmtClassMethod};
use php_parser::token::TokenId;
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::arrayvariable::{
    ArrayMethods, add_return_doc_with_array_methods, resolve_from_flow, resolve_return_type_with_array_methods,
};
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::methodreturn::{
    OverrideCheck, file_registry, is_written, overridable_gate, type_methods_matching,
};
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier_name, is_return_type_forbidden, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};

/// Types public and protected methods returning an array variable.
#[derive(Default)]
pub struct AddPublicProtectedMethodArrayVariableReturnType {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
    collector: Option<Arc<Collector>>,
}

impl AddPublicProtectedMethodArrayVariableReturnType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddPublicProtectedMethodArrayVariableReturnType {
            php_version,
            ..Self::default()
        }
    }

    /// Resolves subclasses against project-wide data and reads the methods of
    /// other classes, so `$parameter->method()` of a method declaring `array`
    /// counts as an array.
    pub fn with_collector(
        php_version: Option<Version>,
        class_registry: Option<Arc<Registry>>,
        collector: Option<Arc<Collector>>,
    ) -> Self {
        AddPublicProtectedMethodArrayVariableReturnType {
            php_version,
            class_registry,
            collector,
        }
    }

    /// Whether expr calls `$parameter->name()` on a parameter the method never
    /// writes, typed with a class whose method declares an `array` return type.
    fn is_parameter_array_call(&self, expr: &Node<'_>, parameters: Option<&Vec<ParameterInfo>>) -> bool {
        let (Node::ExprMethodCall(call), Some(collector), Some(parameters)) = (expr, &self.collector, parameters)
        else {
            return false;
        };
        let Some(Node::ExprVariable(variable)) = &call.var else {
            return false;
        };
        let (Some(variable_name), Some(method_name)) = (
            identifier_name(variable.name.as_ref()),
            identifier_name(call.method.as_ref()),
        ) else {
            return false;
        };
        let Some(parameter) = parameters.iter().find(|parameter| parameter.name == variable_name) else {
            return false;
        };
        let Some(class_name) = parameter.class_name.as_deref().filter(|_| !parameter.written) else {
            return false;
        };
        collector
            .declared_method(class_name, method_name)
            .is_some_and(|declared| !declared.is_static && declared.return_type.text == "array")
    }
}

/// A by-value, non-variadic parameter: its name, its resolved type and
/// whether the body writes it.
struct ParameterInfo {
    name: String,
    class_name: Option<String>,
    written: bool,
}

/// Bodies of methods with a `@return` tag besides `mixed`, by address, which Rector leaves as they are.
fn documented_bodies(root: &Node<'_>) -> HashSet<usize> {
    let mut bodies = HashSet::new();
    inspect(root, &mut |node| {
        if let Node::StmtClassMethod(method) = node
            && let Some(body) = &method.stmt
            && let Some((_, doc)) = docblock::doc_comment(docblock::leading_token(method))
            && doc.lines().any(|line| {
                line.split_once("@return")
                    .and_then(|(_, rest)| rest.split_whitespace().next())
                    .is_some_and(|type_name| !type_name.eq_ignore_ascii_case("mixed"))
            })
        {
            bodies.insert(std::ptr::from_ref(body) as usize);
        }
        true
    });
    bodies
}

impl Rule for AddPublicProtectedMethodArrayVariableReturnType {
    fn name(&self) -> &'static str {
        "add-public-protected-method-array-variable-return-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        let built;
        let class_registry = match &self.class_registry {
            Some(class_registry) => class_registry.as_ref(),
            None => {
                built = file_registry(root);
                &built
            }
        };
        let is_typable = overridable_gate(root, class_registry);
        let check = OverrideCheck::new(root, class_registry);
        let (array_methods_by_body, parameters_by_body) = collect_array_methods(root);
        let empty = ArrayMethods::new();
        let documented = documented_bodies(root);
        let types = (!documented.is_empty()).then(|| context.types(root, self.collector.as_deref()));

        let mut candidates: HashSet<*const StmtClassMethod<'a>> = HashSet::new();
        type_methods_matching(
            context.arena,
            root,
            &mut |method| {
                // no visibility modifier means public; the constructor family cannot carry a return type
                if has_modifier(method, "private")
                    || is_return_type_forbidden(method)
                    || !is_typable(method)
                    || !check.fits(method, "array")
                {
                    return false;
                }
                candidates.insert(std::ptr::from_ref(method));
                true
            },
            &mut |returns, body| {
                let address = std::ptr::from_ref(body) as usize;
                let parameters = parameters_by_body.get(&address);
                let array_call = |expr: &Node<'_>| self.is_parameter_array_call(expr, parameters);
                let array_methods = array_methods_by_body.get(&address).unwrap_or(&empty);
                resolve_return_type_with_array_methods(returns, body, array_methods, Some(&array_call)).or_else(|| {
                    // a documented method needs no docblock written, so native types alone decide
                    let types = types.as_deref().filter(|_| documented.contains(&address))?;
                    resolve_from_flow(returns, body, types)
                })
            },
        );

        let mut changed = false;
        // a candidate is only offered while untyped, so a return type now means
        // this rule added it
        inspect_mut(root, &mut |node| {
            let Node::StmtClassMethod(method) = node else {
                return true;
            };
            if !candidates.contains(&std::ptr::from_ref(&**method)) || method.return_type.is_none() {
                return true;
            }
            let Some(body) = &method.stmt else {
                return true;
            };
            let address = std::ptr::from_ref(body) as usize;
            let parameters = parameters_by_body.get(&address);
            let array_call = |expr: &Node<'_>| self.is_parameter_array_call(expr, parameters);
            changed = true;
            add_return_doc_with_array_methods(
                context.arena,
                method,
                array_methods_by_body.get(&address),
                Some(&array_call),
            );
            true
        });
        changed
    }
}

/// Maps each class method body, by address, to the methods its class declares
/// with an `array` return type, and to its method's parameters.
fn collect_array_methods(root: &Node<'_>) -> (HashMap<usize, ArrayMethods>, HashMap<usize, Vec<ParameterInfo>>) {
    let mut array_methods_by_body = HashMap::new();
    let mut parameters_by_body = HashMap::new();
    inspect(root, &mut |node| {
        let Node::StmtClass(class) = node else {
            return true;
        };
        let methods = || {
            class.stmts.iter().flatten().filter_map(|statement| match statement {
                Node::StmtClassMethod(method) => Some(&**method),
                _ => None,
            })
        };
        let mut array_methods = ArrayMethods::new();
        for method in methods() {
            if let (Some(Node::Identifier(return_type)), Some(method_name)) =
                (&method.return_type, identifier_name(method.name.as_ref()))
                && text(return_type.value).eq_ignore_ascii_case("array")
            {
                array_methods.insert(method_name.to_lowercase(), !has_doc_comment(method));
            }
        }
        for method in methods() {
            if let Some(body) = &method.stmt {
                let address = std::ptr::from_ref(body) as usize;
                array_methods_by_body.insert(address, array_methods.clone());
                parameters_by_body.insert(address, parameters(method, body));
            }
        }
        true
    });
    (array_methods_by_body, parameters_by_body)
}

fn parameters(method: &StmtClassMethod<'_>, body: &Node<'_>) -> Vec<ParameterInfo> {
    method
        .params
        .iter()
        .flatten()
        .filter_map(|parameter| {
            let Node::Parameter(parameter) = parameter else {
                return None;
            };
            if parameter.variadic_tkn.is_some() || parameter.ampersand_tkn.is_some() {
                return None;
            }
            let Some(Node::ExprVariable(variable)) = &parameter.var else {
                return None;
            };
            let name = identifier_name(variable.name.as_ref())?;
            Some(ParameterInfo {
                name: name.to_string(),
                class_name: parameter.r#type.as_ref().and_then(resolved_name).map(str::to_string),
                written: is_written(body, name),
            })
        })
        .collect()
}

fn has_doc_comment(method: &StmtClassMethod<'_>) -> bool {
    docblock::leading_token(method).is_some_and(|token| {
        token
            .free_floating
            .unwrap_or_default()
            .iter()
            .any(|trivia| trivia.id == TokenId::T_DOC_COMMENT)
    })
}

#[cfg(test)]
mod tests {
    use php_parser::ast::Arena;
    use php_parser::{Config, parse};

    use super::*;
    use rustor_base::testing::{apply_and_print, assert_rule, print, with_root};

    #[test]
    fn types_a_public_method_returning_a_variable_assigned_an_array_literal() {
        assert_rule(
            &AddPublicProtectedMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    public function items()
    {
        $values = [];
        $values[] = 1;
        return $values;
    }
}"#,
            r#"<?php
class Repository
{
    /**
     * @return list<1>
     */
    public function items(): array
    {
        $values = [];
        $values[] = 1;
        return $values;
    }
}"#,
        );
    }

    #[test]
    fn types_a_documented_method_by_the_native_types_of_its_array_variable() {
        // the overridden one is no array alone, the union rule types it
        assert_rule(
            &AddPublicProtectedMethodArrayVariableReturnType::default(),
            r#"<?php
class Store
{
    /**
     * @return array<array-key, bool>
     */
    public function foreverMany(array $values)
    {
        $results = [];
        foreach (array_chunk($values, 250, true) as $chunk) {
            $results += array_fill_keys(array_keys($chunk), true);
        }

        return $results;
    }

    /**
     * @return array<int, int>
     */
    public function lastSorted()
    {
        $items = [3, 1];
        sort($items);
        end($items);

        return $items;
    }

    /**
     * @return array<int, int>|string
     */
    public function overridden($flag)
    {
        $items = [3, 1];
        if ($flag) {
            $items = implode(',', $items);
        }

        return $items;
    }
}"#,
            r#"<?php
class Store
{
    /**
     * @return array<array-key, bool>
     */
    public function foreverMany(array $values): array
    {
        $results = [];
        foreach (array_chunk($values, 250, true) as $chunk) {
            $results += array_fill_keys(array_keys($chunk), true);
        }

        return $results;
    }

    /**
     * @return array<int, int>
     */
    public function lastSorted(): array
    {
        $items = [3, 1];
        sort($items);
        end($items);

        return $items;
    }

    /**
     * @return array<int, int>|string
     */
    public function overridden($flag)
    {
        $items = [3, 1];
        if ($flag) {
            $items = implode(',', $items);
        }

        return $items;
    }
}"#,
        );
    }

    #[test]
    fn adds_a_list_tag_when_one_string_item_is_appended() {
        assert_rule(
            &AddPublicProtectedMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    public function items()
    {
        $values = [];
        $values[] = 'item';
        return $values;
    }
}"#,
            r#"<?php
class Repository
{
    /**
     * @return list<'item'>
     */
    public function items(): array
    {
        $values = [];
        $values[] = 'item';
        return $values;
    }
}"#,
        );
    }

    #[test]
    fn adds_a_list_tag_naming_the_class_of_the_one_new_item() {
        assert_rule(
            &AddPublicProtectedMethodArrayVariableReturnType::default(),
            r#"<?php
namespace App;

use App\Entity\Product;

class Repository
{
    public function items()
    {
        $values = [];
        $values[] = new Product();
        return $values;
    }
}"#,
            r#"<?php
namespace App;

use App\Entity\Product;

class Repository
{
    /**
     * @return list<\App\Entity\Product>
     */
    public function items(): array
    {
        $values = [];
        $values[] = new Product();
        return $values;
    }
}"#,
        );
    }

    #[test]
    fn adds_a_list_tag_with_the_native_type_of_the_appended_parameter() {
        assert_rule(
            &AddPublicProtectedMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    public function items(int $id)
    {
        $values = [];
        $values[] = $id;
        return $values;
    }
}"#,
            r#"<?php
class Repository
{
    /**
     * @return list<int>
     */
    public function items(int $id): array
    {
        $values = [];
        $values[] = $id;
        return $values;
    }
}"#,
        );
    }

    #[test]
    fn adds_a_mixed_tag_for_untyped_items_under_computed_keys() {
        assert_rule(
            &AddPublicProtectedMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    public function items($rows)
    {
        if ($rows === null) {
            return [];
        }
        $values = [];
        foreach ($rows as $row) {
            $values[$row->id . '-' . $row->type] = $row;
        }
        return $values;
    }
}"#,
            r#"<?php
class Repository
{
    /**
     * @return mixed[]
     */
    public function items($rows): array
    {
        if ($rows === null) {
            return [];
        }
        $values = [];
        foreach ($rows as $row) {
            $values[$row->id . '-' . $row->type] = $row;
        }
        return $values;
    }
}"#,
        );
    }

    #[test]
    fn adds_no_tag_for_several_items_which_rector_leaves_undocumented() {
        assert_rule(
            &AddPublicProtectedMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    public function items()
    {
        $values = [];
        $values[] = 1;
        $values[] = 2;
        return $values;
    }
}"#,
            r#"<?php
class Repository
{
    public function items(): array
    {
        $values = [];
        $values[] = 1;
        $values[] = 2;
        return $values;
    }
}"#,
        );
    }

    #[test]
    fn adds_no_tag_for_an_item_appended_inside_a_branch() {
        assert_rule(
            &AddPublicProtectedMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    public function items($flag)
    {
        $values = [];
        if ($flag) {
            $values[] = 1;
        }
        return $values;
    }
}"#,
            r#"<?php
class Repository
{
    public function items($flag): array
    {
        $values = [];
        if ($flag) {
            $values[] = 1;
        }
        return $values;
    }
}"#,
        );
    }

    #[test]
    fn adds_no_tag_to_a_method_that_already_has_a_docblock() {
        assert_rule(
            &AddPublicProtectedMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    /**
     * Lists the items.
     */
    public function items()
    {
        $values = [];
        $values[] = 1;
        return $values;
    }
}"#,
            r#"<?php
class Repository
{
    /**
     * Lists the items.
     */
    public function items(): array
    {
        $values = [];
        $values[] = 1;
        return $values;
    }
}"#,
        );
    }

    #[test]
    fn types_a_protected_method_returning_an_array_variable() {
        assert_rule(
            &AddPublicProtectedMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    protected function items()
    {
        $values = [];
        return $values;
    }
}"#,
            r#"<?php
class Repository
{
    protected function items(): array
    {
        $values = [];
        return $values;
    }
}"#,
        );
    }

    #[test]
    fn types_a_method_with_no_visibility_modifier_which_is_public_in_php() {
        assert_rule(
            &AddPublicProtectedMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    function items()
    {
        $values = [];
        return $values;
    }
}"#,
            r#"<?php
class Repository
{
    function items(): array
    {
        $values = [];
        return $values;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_private_method_to_the_sibling_private_rule() {
        assert_rule(
            &AddPublicProtectedMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    private function items()
    {
        $values = [];
        return $values;
    }
}"#,
            r#"<?php
class Repository
{
    private function items()
    {
        $values = [];
        return $values;
    }
}"#,
        );
    }

    #[test]
    fn skips_a_public_method_a_same_file_subclass_overrides() {
        assert_rule(
            &AddPublicProtectedMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    public function items()
    {
        $values = [];
        return $values;
    }
}
class SpecialRepository extends Repository
{
    public function items()
    {
        return 'not an array';
    }
}"#,
            r#"<?php
class Repository
{
    public function items()
    {
        $values = [];
        return $values;
    }
}
class SpecialRepository extends Repository
{
    public function items()
    {
        return 'not an array';
    }
}"#,
        );
    }

    #[test]
    fn types_a_protected_method_a_trait_declares() {
        assert_rule(
            &AddPublicProtectedMethodArrayVariableReturnType::default(),
            r#"<?php
trait RepositoryTrait
{
    protected function items()
    {
        $values = [];
        return $values;
    }
}"#,
            r#"<?php
trait RepositoryTrait
{
    protected function items(): array
    {
        $values = [];
        return $values;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_constructor_untouched_it_cannot_carry_a_return_type() {
        assert_rule(
            &AddPublicProtectedMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    public function __construct()
    {
        $values = [];
        return $values;
    }
}"#,
            r#"<?php
class Repository
{
    public function __construct()
    {
        $values = [];
        return $values;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_returned_variable_reassigned_to_a_non_array_untouched() {
        assert_rule(
            &AddPublicProtectedMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    public function items($flag)
    {
        $values = [];
        if ($flag) {
            $values = null;
        }
        return $values;
    }
}"#,
            r#"<?php
class Repository
{
    public function items($flag)
    {
        $values = [];
        if ($flag) {
            $values = null;
        }
        return $values;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_method_that_falls_through_a_conditional_return_untouched() {
        assert_rule(
            &AddPublicProtectedMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    public function items($flag)
    {
        if ($flag) {
            $values = [];
            return $values;
        }
    }
}"#,
            r#"<?php
class Repository
{
    public function items($flag)
    {
        if ($flag) {
            $values = [];
            return $values;
        }
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_variable_passed_to_a_call_that_may_take_it_by_reference_untouched() {
        assert_rule(
            &AddPublicProtectedMethodArrayVariableReturnType::default(),
            r#"<?php
final class Repository
{
    public function items()
    {
        $values = [];
        $this->fill($values);
        return $values;
    }

    private function fill(&$values)
    {
        $values = 1;
    }
}"#,
            r#"<?php
final class Repository
{
    public function items()
    {
        $values = [];
        $this->fill($values);
        return $values;
    }

    private function fill(&$values)
    {
        $values = 1;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_variable_aliased_by_reference_untouched() {
        assert_rule(
            &AddPublicProtectedMethodArrayVariableReturnType::default(),
            r#"<?php
final class Repository
{
    public function items()
    {
        $values = [];
        $alias = &$values;
        $alias = 1;
        return $values;
    }
}"#,
            r#"<?php
final class Repository
{
    public function items()
    {
        $values = [];
        $alias = &$values;
        $alias = 1;
        return $values;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_variable_referenced_in_an_array_literal_untouched() {
        assert_rule(
            &AddPublicProtectedMethodArrayVariableReturnType::default(),
            r#"<?php
final class Repository
{
    public function items()
    {
        $values = [];
        $holder = [&$values];
        $holder[0] = 1;
        return $values;
    }
}"#,
            r#"<?php
final class Repository
{
    public function items()
    {
        $values = [];
        $holder = [&$values];
        $holder[0] = 1;
        return $values;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_variable_captured_by_reference_in_a_closure_untouched() {
        assert_rule(
            &AddPublicProtectedMethodArrayVariableReturnType::default(),
            r#"<?php
final class Repository
{
    public function items()
    {
        $values = [];
        $reset = function () use (&$values) {
            $values .= 'suffix';
        };
        $reset();
        return $values;
    }
}"#,
            r#"<?php
final class Repository
{
    public function items()
    {
        $values = [];
        $reset = function () use (&$values) {
            $values .= 'suffix';
        };
        $reset();
        return $values;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_variable_bound_as_a_by_reference_foreach_value_untouched() {
        assert_rule(
            &AddPublicProtectedMethodArrayVariableReturnType::default(),
            r#"<?php
final class Repository
{
    public function items($rows)
    {
        $values = [];
        foreach ($rows as &$values) {
        }
        return $values;
    }
}"#,
            r#"<?php
final class Repository
{
    public function items($rows)
    {
        $values = [];
        foreach ($rows as &$values) {
        }
        return $values;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_variable_overwritten_as_a_foreach_value_untouched() {
        assert_rule(
            &AddPublicProtectedMethodArrayVariableReturnType::default(),
            r#"<?php
final class Repository
{
    public function items($rows)
    {
        $values = [];
        foreach ($rows as $values) {
        }
        return $values;
    }
}"#,
            r#"<?php
final class Repository
{
    public function items($rows)
    {
        $values = [];
        foreach ($rows as $values) {
        }
        return $values;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_variable_overwritten_as_a_foreach_key_untouched() {
        assert_rule(
            &AddPublicProtectedMethodArrayVariableReturnType::default(),
            r#"<?php
final class Repository
{
    public function items($rows)
    {
        $values = [];
        foreach ($rows as $values => $row) {
        }
        return $values;
    }
}"#,
            r#"<?php
final class Repository
{
    public function items($rows)
    {
        $values = [];
        foreach ($rows as $values => $row) {
        }
        return $values;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_variable_overwritten_by_a_foreach_destructuring_untouched() {
        assert_rule(
            &AddPublicProtectedMethodArrayVariableReturnType::default(),
            r#"<?php
final class Repository
{
    public function items($rows)
    {
        $values = [];
        foreach ($rows as [$values]) {
        }
        return $values;
    }
}"#,
            r#"<?php
final class Repository
{
    public function items($rows)
    {
        $values = [];
        foreach ($rows as [$values]) {
        }
        return $values;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_variable_overwritten_by_array_destructuring_untouched() {
        assert_rule(
            &AddPublicProtectedMethodArrayVariableReturnType::default(),
            r#"<?php
final class Repository
{
    public function items($pair)
    {
        $values = [];
        [$values] = $pair;
        return $values;
    }
}"#,
            r#"<?php
final class Repository
{
    public function items($pair)
    {
        $values = [];
        [$values] = $pair;
        return $values;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_variable_overwritten_by_list_destructuring_untouched() {
        assert_rule(
            &AddPublicProtectedMethodArrayVariableReturnType::default(),
            r#"<?php
final class Repository
{
    public function items($pair)
    {
        $values = [];
        list(, $values) = $pair;
        return $values;
    }
}"#,
            r#"<?php
final class Repository
{
    public function items($pair)
    {
        $values = [];
        list(, $values) = $pair;
        return $values;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_variable_written_by_a_compound_assignment_untouched() {
        assert_rule(
            &AddPublicProtectedMethodArrayVariableReturnType::default(),
            r#"<?php
final class Repository
{
    public function items()
    {
        $values = [];
        $values .= 'suffix';
        return $values;
    }
}"#,
            r#"<?php
final class Repository
{
    public function items()
    {
        $values = [];
        $values .= 'suffix';
        return $values;
    }
}"#,
        );
    }

    #[test]
    fn leaves_an_unset_variable_untouched() {
        assert_rule(
            &AddPublicProtectedMethodArrayVariableReturnType::default(),
            r#"<?php
final class Repository
{
    public function items()
    {
        $values = [];
        unset($values);
        return $values;
    }
}"#,
            r#"<?php
final class Repository
{
    public function items()
    {
        $values = [];
        unset($values);
        return $values;
    }
}"#,
        );
    }

    #[test]
    fn types_a_variable_whose_items_are_iterated_by_reference() {
        assert_rule(
            &AddPublicProtectedMethodArrayVariableReturnType::default(),
            r#"<?php
final class Repository
{
    public function items()
    {
        $values = [];
        foreach ($values as &$item) {
            $item = 1;
        }
        return $values;
    }
}"#,
            r#"<?php
final class Repository
{
    public function items(): array
    {
        $values = [];
        foreach ($values as &$item) {
            $item = 1;
        }
        return $values;
    }
}"#,
        );
    }

    #[test]
    fn types_a_variable_reassigned_from_an_array_method_of_the_class_tagging_mixed_items() {
        assert_rule(
            &AddPublicProtectedMethodArrayVariableReturnType::default(),
            r#"<?php
final class Gallery
{
    public function paths($size)
    {
        $paths = [];
        if ($size) {
            $paths = $this->filePaths();
        } else {
            $paths = self::filePaths();
        }
        return $paths;
    }

    private function filePaths(): array
    {
        return [];
    }
}"#,
            r#"<?php
final class Gallery
{
    /**
     * @return mixed[]
     */
    public function paths($size): array
    {
        $paths = [];
        if ($size) {
            $paths = $this->filePaths();
        } else {
            $paths = self::filePaths();
        }
        return $paths;
    }

    private function filePaths(): array
    {
        return [];
    }
}"#,
        );
    }

    #[test]
    fn types_but_adds_no_tag_when_the_array_method_documents_its_items() {
        assert_rule(
            &AddPublicProtectedMethodArrayVariableReturnType::default(),
            r#"<?php
final class Gallery
{
    public function paths()
    {
        $paths = $this->filePaths();
        return $paths;
    }

    /**
     * @return string[]
     */
    protected function filePaths(): array
    {
        return [];
    }
}"#,
            r#"<?php
final class Gallery
{
    public function paths(): array
    {
        $paths = $this->filePaths();
        return $paths;
    }

    /**
     * @return string[]
     */
    protected function filePaths(): array
    {
        return [];
    }
}"#,
        );
    }

    #[test]
    fn skips_a_variable_assigned_from_a_nullable_array_method() {
        assert_rule(
            &AddPublicProtectedMethodArrayVariableReturnType::default(),
            r#"<?php
final class Gallery
{
    public function paths()
    {
        $paths = $this->filePaths();
        return $paths;
    }

    private function filePaths(): ?array
    {
        return null;
    }
}"#,
            r#"<?php
final class Gallery
{
    public function paths()
    {
        $paths = $this->filePaths();
        return $paths;
    }

    private function filePaths(): ?array
    {
        return null;
    }
}"#,
        );
    }

    #[test]
    fn skips_a_variable_assigned_from_an_untyped_method() {
        assert_rule(
            &AddPublicProtectedMethodArrayVariableReturnType::default(),
            r#"<?php
final class Gallery
{
    public function paths()
    {
        $paths = $this->filePaths();
        return $paths;
    }

    private function filePaths()
    {
        return [];
    }
}"#,
            r#"<?php
final class Gallery
{
    public function paths()
    {
        $paths = $this->filePaths();
        return $paths;
    }

    private function filePaths()
    {
        return [];
    }
}"#,
        );
    }

    #[test]
    fn skips_an_array_method_called_on_another_object() {
        assert_rule(
            &AddPublicProtectedMethodArrayVariableReturnType::default(),
            r#"<?php
final class Gallery
{
    public function paths(Gallery $other)
    {
        $paths = $other->filePaths();
        return $paths;
    }

    public function filePaths(): array
    {
        return [];
    }
}"#,
            r#"<?php
final class Gallery
{
    public function paths(Gallery $other)
    {
        $paths = $other->filePaths();
        return $paths;
    }

    public function filePaths(): array
    {
        return [];
    }
}"#,
        );
    }

    #[test]
    fn skips_a_first_class_callable_of_an_array_method_which_yields_a_closure() {
        assert_rule(
            &AddPublicProtectedMethodArrayVariableReturnType::default(),
            r#"<?php
final class Gallery
{
    public function paths()
    {
        $paths = $this->filePaths(...);
        return $paths;
    }

    private function filePaths(): array
    {
        return [];
    }
}"#,
            r#"<?php
final class Gallery
{
    public function paths()
    {
        $paths = $this->filePaths(...);
        return $paths;
    }

    private function filePaths(): array
    {
        return [];
    }
}"#,
        );
    }

    #[test]
    fn skips_below_php70() {
        let source = r#"<?php
class Repository
{
    public function items()
    {
        $values = [];
        return $values;
    }
}"#;
        let arena = Arena::new();
        let config = Config {
            version: Some(Version::new(5, 6)),
        };
        let result = parse(&arena, source.as_bytes(), config).expect("supported version");
        let mut root = result.root.expect("root node");
        let context = FileContext::new(&arena, &mut root);
        assert!(
            !AddPublicProtectedMethodArrayVariableReturnType::new(Some(Version::new(5, 6))).apply(&mut root, &context)
        );
        assert_eq!(print(&root), source);
    }

    fn assert_parameter_array_call(call: &str, expected: bool) {
        let repository = r#"<?php
namespace App;

final class OrderRepository
{
    public function fetchAll(): array
    {
        return [];
    }

    public function fetchOne()
    {
        return [];
    }
}"#;
        let mut signatures = Collector::new();
        with_root(repository, |_, root| signatures.collect(root));
        let source = format!(
            "<?php\nnamespace App;\n\nfinal class Orders\n{{\n    public function all(OrderRepository $repository)\n    {{\n        $orders = $repository->{call}();\n        foreach ($orders as $order) {{\n        }}\n\n        return $orders;\n    }}\n}}"
        );
        let rule = AddPublicProtectedMethodArrayVariableReturnType::with_collector(
            Some(Version::new(8, 0)),
            None,
            Some(Arc::new(signatures)),
        );
        let actual = apply_and_print(&rule, &source);
        let typed = actual
            .contains("     * @return mixed[]\n     */\n    public function all(OrderRepository $repository): array");
        assert_eq!(typed, expected, "got:\n{actual}");
    }

    #[test]
    fn types_a_variable_assigned_a_parameter_s_array_method_call() {
        assert_parameter_array_call("fetchAll", true);
    }

    #[test]
    fn keeps_a_variable_assigned_a_parameter_s_untyped_method_call() {
        assert_parameter_array_call("fetchOne", false);
    }
}
