//! Adds an `array` return type to a private method that returns an array
//! through a variable only ever assigned array literals. Requires PHP 7.0+.
//!
//! Like Rector, it also adds a `@return list<T>` or `@return mixed[]` tag when
//! the array's items have a provable type and the method carries no comment yet.

use std::collections::HashSet;

use php_parser::ast::{Node, StmtClassMethod};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::arrayvariable::{add_return_doc, resolve_return_type};
use rustor_base::rule::internal::methodreturn::type_methods_matching;
use rustor_base::rule::internal::nodeutil::has_modifier;
use rustor_base::rule::internal::nodewalk::inspect_mut;

/// Types private methods returning an array variable.
#[derive(Default)]
pub struct AddPrivateMethodArrayVariableReturnType {
    php_version: Option<Version>,
}

impl AddPrivateMethodArrayVariableReturnType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddPrivateMethodArrayVariableReturnType { php_version }
    }
}

impl Rule for AddPrivateMethodArrayVariableReturnType {
    fn name(&self) -> &'static str {
        "add-private-method-array-variable-return-type"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["private"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        let mut candidates: HashSet<*const StmtClassMethod<'a>> = HashSet::new();
        type_methods_matching(
            context.arena,
            root,
            &mut |method| {
                if !has_modifier(method, "private") {
                    return false;
                }
                candidates.insert(std::ptr::from_ref(method));
                true
            },
            &mut |returns, body| resolve_return_type(returns, body),
        );

        // a candidate is only offered while untyped, so a return type now means
        // this rule added it
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClassMethod(method) = node
                && candidates.contains(&std::ptr::from_ref(&**method))
                && method.return_type.is_some()
            {
                add_return_doc(context.arena, method);
                changed = true;
            }
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use php_parser::ast::Arena;
    use php_parser::version::Version;
    use php_parser::{Config, parse};

    use super::*;
    use rustor_base::testing::{assert_rule, print};

    #[test]
    fn types_a_private_method_returning_a_variable_assigned_an_array_literal() {
        assert_rule(
            &AddPrivateMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    private function items()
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
    private function items(): array
    {
        $values = [];
        $values[] = 1;
        return $values;
    }
}"#,
        );
    }

    #[test]
    fn adds_a_list_tag_when_one_string_item_is_appended() {
        assert_rule(
            &AddPrivateMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    private function items()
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
    private function items(): array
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
            &AddPrivateMethodArrayVariableReturnType::default(),
            r#"<?php
namespace App;

use App\Entity\Product;

class Repository
{
    private function items()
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
    private function items(): array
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
            &AddPrivateMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    private function items(int $id)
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
    private function items(int $id): array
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
            &AddPrivateMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    private function items($rows)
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
    private function items($rows): array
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
            &AddPrivateMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    private function items()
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
    private function items(): array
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
            &AddPrivateMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    private function items($flag)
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
    private function items($flag): array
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
            &AddPrivateMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    /**
     * Lists the items.
     */
    private function items()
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
    private function items(): array
    {
        $values = [];
        $values[] = 1;
        return $values;
    }
}"#,
        );
    }

    #[test]
    fn types_when_a_literal_and_an_array_variable_are_both_returned() {
        assert_rule(
            &AddPrivateMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    private function items($flag)
    {
        if ($flag) {
            return [1];
        }
        $values = [];
        return $values;
    }
}"#,
            r#"<?php
class Repository
{
    private function items($flag): array
    {
        if ($flag) {
            return [1];
        }
        $values = [];
        return $values;
    }
}"#,
        );
    }

    #[test]
    fn leaves_an_all_literal_method_to_the_array_literal_rule() {
        assert_rule(
            &AddPrivateMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    private function items($flag)
    {
        if ($flag) {
            return [1];
        }
        return [];
    }
}"#,
            r#"<?php
class Repository
{
    private function items($flag)
    {
        if ($flag) {
            return [1];
        }
        return [];
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_public_method_untouched() {
        assert_rule(
            &AddPrivateMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    public function items()
    {
        $values = [];
        return $values;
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
}"#,
        );
    }

    #[test]
    fn leaves_a_method_with_a_non_array_return_untouched() {
        assert_rule(
            &AddPrivateMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    private function items($flag)
    {
        $values = [];
        if ($flag) {
            return $values;
        }
        return null;
    }
}"#,
            r#"<?php
class Repository
{
    private function items($flag)
    {
        $values = [];
        if ($flag) {
            return $values;
        }
        return null;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_method_that_falls_through_a_conditional_return_untouched() {
        assert_rule(
            &AddPrivateMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    private function items($flag)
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
    private function items($flag)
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
    fn leaves_a_returned_variable_reassigned_to_a_non_array_untouched() {
        assert_rule(
            &AddPrivateMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    private function items($flag)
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
    private function items($flag)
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
    fn ignores_returns_inside_a_nested_closure() {
        assert_rule(
            &AddPrivateMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    private function items()
    {
        $callback = function () {
            $values = [];
            return $values;
        };
        return $callback;
    }
}"#,
            r#"<?php
class Repository
{
    private function items()
    {
        $callback = function () {
            $values = [];
            return $values;
        };
        return $callback;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_method_with_no_return_untouched() {
        assert_rule(
            &AddPrivateMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    private function items()
    {
        $noop = true;
    }
}"#,
            r#"<?php
class Repository
{
    private function items()
    {
        $noop = true;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_variable_passed_to_a_call_that_may_take_it_by_reference_untouched() {
        assert_rule(
            &AddPrivateMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    private function items()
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
class Repository
{
    private function items()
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
            &AddPrivateMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    private function items()
    {
        $values = [];
        $alias = &$values;
        $alias = 1;
        return $values;
    }
}"#,
            r#"<?php
class Repository
{
    private function items()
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
            &AddPrivateMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    private function items()
    {
        $values = [];
        $holder = [&$values];
        $holder[0] = 1;
        return $values;
    }
}"#,
            r#"<?php
class Repository
{
    private function items()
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
            &AddPrivateMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    private function items()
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
class Repository
{
    private function items()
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
            &AddPrivateMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    private function items($rows)
    {
        $values = [];
        foreach ($rows as &$values) {
        }
        return $values;
    }
}"#,
            r#"<?php
class Repository
{
    private function items($rows)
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
            &AddPrivateMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    private function items($rows)
    {
        $values = [];
        foreach ($rows as $values) {
        }
        return $values;
    }
}"#,
            r#"<?php
class Repository
{
    private function items($rows)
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
            &AddPrivateMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    private function items($rows)
    {
        $values = [];
        foreach ($rows as $values => $row) {
        }
        return $values;
    }
}"#,
            r#"<?php
class Repository
{
    private function items($rows)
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
            &AddPrivateMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    private function items($rows)
    {
        $values = [];
        foreach ($rows as [$values]) {
        }
        return $values;
    }
}"#,
            r#"<?php
class Repository
{
    private function items($rows)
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
            &AddPrivateMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    private function items($pair)
    {
        $values = [];
        [$values] = $pair;
        return $values;
    }
}"#,
            r#"<?php
class Repository
{
    private function items($pair)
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
            &AddPrivateMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    private function items($pair)
    {
        $values = [];
        list(, $values) = $pair;
        return $values;
    }
}"#,
            r#"<?php
class Repository
{
    private function items($pair)
    {
        $values = [];
        list(, $values) = $pair;
        return $values;
    }
}"#,
        );
    }

    #[test]
    fn types_a_variable_merged_with_a_native_array_call() {
        assert_rule(
            &AddPrivateMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    private function items(array $items)
    {
        $values = [];
        foreach ($items as $item) {
            $values = array_merge($values, $item);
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
    private function items(array $items): array
    {
        $values = [];
        foreach ($items as $item) {
            $values = array_merge($values, $item);
        }
        return $values;
    }
}"#,
        );
    }

    #[test]
    fn types_a_variable_filled_by_array_push() {
        assert_rule(
            &AddPrivateMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    private function items(array $items)
    {
        $values = [];
        foreach ($items as $item) {
            array_push($values, ...$item);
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
    private function items(array $items): array
    {
        $values = [];
        foreach ($items as $item) {
            array_push($values, ...$item);
        }
        return $values;
    }
}"#,
        );
    }

    #[test]
    fn types_a_variable_assigned_a_native_array_call_then_sorted() {
        assert_rule(
            &AddPrivateMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    private function items(array $items)
    {
        $values = array_values($items);
        sort($values);
        return $values;
    }
}"#,
            r#"<?php
class Repository
{
    /**
     * @return mixed[]
     */
    private function items(array $items): array
    {
        $values = array_values($items);
        sort($values);
        return $values;
    }
}"#,
        );
    }

    #[test]
    fn types_a_variable_read_by_a_native_function() {
        assert_rule(
            &AddPrivateMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    private function items()
    {
        $values = [];
        if (count($values) > 0) {
            $values[] = 1;
        }
        return $values;
    }
}"#,
            r#"<?php
class Repository
{
    private function items(): array
    {
        $values = [];
        if (count($values) > 0) {
            $values[] = 1;
        }
        return $values;
    }
}"#,
        );
    }

    #[test]
    fn leaves_an_untyped_parameter_given_an_array_in_a_branch_untouched() {
        assert_rule(
            &AddPrivateMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    private function items($items)
    {
        if (is_string($items)) {
            $items = ['disk' => $items];
        }
        return $items;
    }
}"#,
            r#"<?php
class Repository
{
    private function items($items)
    {
        if (is_string($items)) {
            $items = ['disk' => $items];
        }
        return $items;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_variable_returned_before_its_array_assignment_untouched() {
        assert_rule(
            &AddPrivateMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    private function items($items)
    {
        if (rand(0, 1)) {
            return $items;
        }
        $items = [];
        return $items;
    }
}"#,
            r#"<?php
class Repository
{
    private function items($items)
    {
        if (rand(0, 1)) {
            return $items;
        }
        $items = [];
        return $items;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_variable_passed_by_reference_to_a_native_function_untouched() {
        assert_rule(
            &AddPrivateMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    private function items()
    {
        $values = [];
        preg_match('/a/', 'a', $values);
        return $values;
    }
}"#,
            r#"<?php
class Repository
{
    private function items()
    {
        $values = [];
        preg_match('/a/', 'a', $values);
        return $values;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_variable_written_by_a_compound_assignment_untouched() {
        assert_rule(
            &AddPrivateMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    private function items()
    {
        $values = [];
        $values .= 'suffix';
        return $values;
    }
}"#,
            r#"<?php
class Repository
{
    private function items()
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
            &AddPrivateMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    private function items()
    {
        $values = [];
        unset($values);
        return $values;
    }
}"#,
            r#"<?php
class Repository
{
    private function items()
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
            &AddPrivateMethodArrayVariableReturnType::default(),
            r#"<?php
class Repository
{
    private function items()
    {
        $values = [];
        foreach ($values as &$item) {
            $item = 1;
        }
        return $values;
    }
}"#,
            r#"<?php
class Repository
{
    private function items(): array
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
    fn skips_below_php70() {
        let source = r#"<?php
class Repository
{
    private function items()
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
        let before = print(&root);
        let changed = AddPrivateMethodArrayVariableReturnType::new(Some(Version::new(5, 6))).apply(&mut root, &context);
        let after = print(&root);
        assert!(changed || before == after, "changed the tree but returned false");
        assert_eq!(after, source);
    }
}
