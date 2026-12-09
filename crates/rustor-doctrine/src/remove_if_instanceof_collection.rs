//! Drops checks that a Doctrine Collection is a Collection, or is set:
//! `if ($items instanceof Collection)` and `if ($this->items)` keep their body,
//! `if (!$items instanceof Collection)` goes, `$items instanceof Collection && $x`
//! keeps `$x`, `$items ?? $default` keeps `$items`, a ternary on instanceof or
//! is_object() keeps its branch, and `!$items` and `$items === null` in an if
//! become `$items->isEmpty()`.
//!
//! The value must be proven a Collection that is never null. Test cases and
//! Behat contexts check on purpose and are left alone.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Node, StmtIf};
use php_parser::visitor::nsresolver::attributes_resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::{
    CollectionTypes, drops_comment, function_call, new_method_call, node_address,
};
use rustor_base::rule::internal::funccall::is_constant;
use rustor_base::rule::internal::ifunwrap::{self, Branch};
use rustor_base::rule::internal::nodewalk::{
    comment_text, inspect_mut, leading_token, replace_with_parent, set_leading_trivia, token_comments,
};
use rustor_base::rule::internal::objecttype::{self, Scope};
use rustor_base::rule::internal::phpunit::TestClasses;
use rustor_base::rule::internal::precedence;

const BEHAT_CONTEXT_CLASS: &str = "Behat\\Behat\\Context\\Context";
const TEST_CASE_CLASS: &str = "PHPUnit\\Framework\\TestCase";

/// What an `if` turns into.
#[derive(Clone, Copy)]
enum IfChange {
    Unwrap(Branch),
    /// The `$items === null` condition becomes `$items->isEmpty()`.
    IsEmpty,
}

/// The part of an expression that replaces it.
#[derive(Clone, Copy, PartialEq)]
enum Kept {
    /// `!$items` becomes `$items->isEmpty()`.
    IsEmpty,
    Left,
    Right,
    IfTrue,
    IfFalse,
}

/// Removes always-true Collection checks.
#[derive(Default)]
pub struct RemoveIfInstanceofCollection {
    class_registry: Option<Arc<Registry>>,
}

impl RemoveIfInstanceofCollection {
    /// Resolves Collection subtypes against project-wide data.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        RemoveIfInstanceofCollection {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for RemoveIfInstanceofCollection {
    fn name(&self) -> &'static str {
        "doctrine-remove-if-instanceof-collection"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut ifs = HashMap::new();
        let mut expressions = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let types = CollectionTypes::new(tree, self.class_registry.as_deref());
            if !types.names_collection_class(tree) {
                return false;
            }
            let test_classes = TestClasses::new(tree, None);
            objecttype::walk(tree, &mut |node, scope| {
                if let Some(Node::StmtClass(class)) = scope.class_like {
                    let is_test_case = test_classes.is_test_case(class)
                        || self.class_registry.as_deref().is_some_and(|registry| {
                            attributes_resolved_name(&class.attributes)
                                .is_some_and(|name| registry.is_subtype_of(name, TEST_CASE_CLASS))
                        });
                    if is_test_case || types.resolver().is_subtype(&scope.class_name, BEHAT_CONTEXT_CLASS) {
                        return;
                    }
                }
                if let Node::StmtIf(if_node) = node {
                    if let Some(change) = decide_if(if_node, &types, scope) {
                        ifs.insert(node_address(node), change);
                    }
                    return;
                }
                if let Some((kept, kept_node)) = kept_part(node, &types, scope)
                    && !drops_comment(node, kept_node)
                {
                    expressions.insert(node_address(node), kept);
                }
            });
        }
        if ifs.is_empty() && expressions.is_empty() {
            return false;
        }

        if ifs.values().any(|change| matches!(change, IfChange::IsEmpty)) {
            inspect_mut(root, &mut |node| {
                if matches!(ifs.get(&node_address(node)), Some(IfChange::IsEmpty))
                    && let Node::StmtIf(if_node) = node
                    && let Some(Node::ExprBinaryIdentical(identical)) = if_node.cond.as_mut()
                    && let Some(receiver) = identical.left.take()
                {
                    let call = new_method_call(context.arena, receiver, "isEmpty", None, None);
                    if_node.cond = Some(call);
                }
                true
            });
        }
        if ifs.values().any(|change| matches!(change, IfChange::Unwrap(_))) {
            ifunwrap::rewrite(context.arena, root, &mut |if_node| match ifs
                .get(&(std::ptr::from_ref(&if_node.attributes) as usize))
            {
                Some(IfChange::Unwrap(branch)) => *branch,
                _ => Branch::Keep,
            });
        }
        if expressions.is_empty() {
            return true;
        }

        let wrapped = RefCell::new(HashSet::new());
        replace_with_parent(
            root,
            &mut |child, parent| {
                let address = node_address(child);
                let Some(&kept) = expressions.get(&address) else {
                    return false;
                };
                if let Some(kept_node) = part(child, kept)
                    && kept != Kept::IsEmpty
                    && precedence::needs_brackets(parent, precedence::level(kept_node))
                {
                    wrapped.borrow_mut().insert(address);
                }
                true
            },
            &mut |child| {
                let address = node_address(child);
                let kept = *expressions.get(&address)?;
                // read before a part is taken, which may hold the leading token
                let trivia = leading_token(child).and_then(|token| token.free_floating);
                let mut replacement = match (kept, &mut *child) {
                    (Kept::IsEmpty, Node::ExprBooleanNot(not)) => {
                        let receiver = not.expr.take()?;
                        new_method_call(context.arena, receiver, "isEmpty", None, None)
                    }
                    (Kept::Left, Node::ExprBinaryBooleanAnd(and)) => and.left.take()?,
                    (Kept::Right, Node::ExprBinaryBooleanAnd(and)) => and.right.take()?,
                    (Kept::Left, Node::ExprBinaryCoalesce(coalesce)) => coalesce.left.take()?,
                    (Kept::IfTrue, Node::ExprTernary(ternary)) => ternary.if_true.take()?,
                    (Kept::IfFalse, Node::ExprTernary(ternary)) => ternary.if_false.take()?,
                    _ => return None,
                };
                set_leading_trivia(context.arena, &mut replacement, trivia);
                if wrapped.borrow().contains(&address) {
                    return Some(precedence::wrap(context.arena, replacement));
                }
                Some(replacement)
            },
        );
        true
    }
}

fn decide_if<'t, 'a>(
    if_node: &StmtIf<'a>,
    types: &CollectionTypes<'t, 'a, '_>,
    scope: &Scope<'t, 'a>,
) -> Option<IfChange> {
    let condition = if_node.cond.as_ref()?;
    match condition {
        Node::ExprBooleanNot(not) => not
            .expr
            .as_ref()
            .is_some_and(|expr| types.is_collection_instanceof(expr, scope))
            .then_some(IfChange::Unwrap(Branch::Else)),
        Node::ExprBinaryIdentical(identical) => {
            let (left, right) = (identical.left.as_ref()?, identical.right.as_ref()?);
            if is_constant(right, "false") && types.is_collection_instanceof(left, scope) {
                return Some(IfChange::Unwrap(Branch::Else));
            }
            (is_constant(right, "null")
                && types.non_null_collection(left, scope)
                && token_comments(identical.op_tkn).is_empty()
                && comment_text(right).is_empty())
            .then_some(IfChange::IsEmpty)
        }
        Node::ExprPropertyFetch(_) => types
            .non_null_collection(condition, scope)
            .then_some(IfChange::Unwrap(Branch::Body)),
        _ => types
            .is_collection_instanceof(condition, scope)
            .then_some(IfChange::Unwrap(Branch::Body)),
    }
}

/// The part of an expression that replaces it, with the node it reads.
fn kept_part<'t, 'a>(
    node: &'t Node<'a>,
    types: &CollectionTypes<'t, 'a, '_>,
    scope: &Scope<'t, 'a>,
) -> Option<(Kept, &'t Node<'a>)> {
    let kept = match node {
        Node::ExprBooleanNot(not) => {
            let expr = not.expr.as_ref()?;
            types.non_null_collection(expr, scope).then_some(Kept::IsEmpty)?
        }
        Node::ExprBinaryBooleanAnd(and) => {
            if and
                .left
                .as_ref()
                .is_some_and(|left| types.is_collection_instanceof(left, scope))
            {
                Kept::Right
            } else if and
                .right
                .as_ref()
                .is_some_and(|right| types.is_collection_instanceof(right, scope))
            {
                Kept::Left
            } else {
                return None;
            }
        }
        Node::ExprBinaryCoalesce(coalesce) => {
            let left = coalesce.left.as_ref()?;
            types.non_null_collection(left, scope).then_some(Kept::Left)?
        }
        Node::ExprTernary(ternary) => ternary_branch(ternary, types, scope)?,
        _ => return None,
    };
    Some((kept, part(node, kept)?))
}

/// The node a kept part reads: the negated expression for `IsEmpty`.
fn part<'t, 'a>(node: &'t Node<'a>, kept: Kept) -> Option<&'t Node<'a>> {
    match (kept, node) {
        (Kept::IsEmpty, Node::ExprBooleanNot(not)) => not.expr.as_ref(),
        (Kept::Left, Node::ExprBinaryBooleanAnd(and)) => and.left.as_ref(),
        (Kept::Right, Node::ExprBinaryBooleanAnd(and)) => and.right.as_ref(),
        (Kept::Left, Node::ExprBinaryCoalesce(coalesce)) => coalesce.left.as_ref(),
        (Kept::IfTrue, Node::ExprTernary(ternary)) => ternary.if_true.as_ref(),
        (Kept::IfFalse, Node::ExprTernary(ternary)) => ternary.if_false.as_ref(),
        _ => None,
    }
}

/// The branch a ternary on an always-true Collection check takes.
fn ternary_branch<'t, 'a>(
    ternary: &'t php_parser::ast::ExprTernary<'a>,
    types: &CollectionTypes<'t, 'a, '_>,
    scope: &Scope<'t, 'a>,
) -> Option<Kept> {
    ternary.if_true.as_ref()?;
    let condition = ternary.cond.as_ref()?;
    if types.is_collection_instanceof(condition, scope) {
        return Some(Kept::IfTrue);
    }
    let (condition, negated) = match condition {
        Node::ExprBinaryIdentical(identical)
            if identical
                .right
                .as_ref()
                .is_some_and(|right| is_constant(right, "false")) =>
        {
            (identical.left.as_ref()?, true)
        }
        _ => (condition, false),
    };
    let (_, arguments) = function_call(condition, "is_object")?;
    let [argument] = arguments.as_slice() else {
        return None;
    };
    if !argument
        .expr
        .as_ref()
        .is_some_and(|expr| types.non_null_collection(expr, scope))
    {
        return None;
    }
    Some(if negated { Kept::IfFalse } else { Kept::IfTrue })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::RemoveIfInstanceofCollection;
    use rustor_base::classresolver::Registry;
    use rustor_base::testing::{apply_and_print, assert_rule, with_root};

    /// The rule with a registry collected from another file.
    fn with_registry(other_file: &str) -> RemoveIfInstanceofCollection {
        let mut registry = Registry::new();
        with_root(other_file, |_, root| registry.collect(root));
        RemoveIfInstanceofCollection::with_registry(Arc::new(registry))
    }

    #[test]
    fn reads_a_collection_named_only_in_a_property_docblock() {
        assert_rule(
            &RemoveIfInstanceofCollection::default(),
            r#"<?php
namespace App;

final class DocOnly
{
    /** @var \Doctrine\Common\Collections\Collection */
    private $items;

    public function someMethod()
    {
        return $this->items ?? [];
    }
}
"#,
            r#"<?php
namespace App;

final class DocOnly
{
    /** @var \Doctrine\Common\Collections\Collection */
    private $items;

    public function someMethod()
    {
        return $this->items;
    }
}
"#,
        );
    }

    #[test]
    fn reads_a_collection_subclass_declared_in_another_file() {
        let rule = with_registry(
            r#"<?php
namespace App;

abstract class ItemList implements \Doctrine\Common\Collections\Collection
{
}
"#,
        );
        assert_rule(
            &rule,
            r#"<?php
namespace App;

final class UsesItemList
{
    public function someMethod(ItemList $items)
    {
        if (! $items) {
            return null;
        }

        return $items;
    }
}
"#,
            r#"<?php
namespace App;

final class UsesItemList
{
    public function someMethod(ItemList $items)
    {
        if ($items->isEmpty()) {
            return null;
        }

        return $items;
    }
}
"#,
        );
    }

    #[test]
    fn reads_a_subclass_of_array_collection_declared_in_another_file() {
        let rule = with_registry(
            r#"<?php
namespace App;

use Doctrine\Common\Collections\ArrayCollection;

final class ItemList extends ArrayCollection
{
}
"#,
        );
        assert_rule(
            &rule,
            r#"<?php
namespace App;

final class UsesItemList
{
    public function someMethod(ItemList $items)
    {
        if (! $items) {
            return null;
        }

        return $items;
    }
}
"#,
            r#"<?php
namespace App;

final class UsesItemList
{
    public function someMethod(ItemList $items)
    {
        if ($items->isEmpty()) {
            return null;
        }

        return $items;
    }
}
"#,
        );
    }

    #[test]
    fn reads_a_self_typed_property_of_a_class_extending_a_collection_from_another_file() {
        let rule = with_registry(
            r#"<?php
namespace App;

abstract class BaseList implements \Doctrine\Common\Collections\Collection
{
}
"#,
        );
        let source = r#"<?php
namespace App;

abstract class Node extends BaseList
{
    public function __construct(private self $next)
    {
    }

    public function someMethod()
    {
        return $this->next ?? null;
    }
}
"#;
        assert_rule(&rule, source, &source.replace("$this->next ?? null", "$this->next"));
        assert_eq!(
            apply_and_print(&RemoveIfInstanceofCollection::default(), source),
            source
        );
    }

    #[test]
    fn leaves_a_file_naming_no_collection() {
        let rule = with_registry("<?php\nnamespace App;\n\nclass Other\n{\n}\n");
        let source = r#"<?php
namespace App;

final class NoCollection
{
    public function someMethod(Other $other)
    {
        if (! $other) {
            return null;
        }

        return $other ?? null;
    }
}
"#;
        assert_eq!(apply_and_print(&rule, source), source);
    }

    #[test]
    fn keeps_the_body_of_an_instanceof_check() {
        assert_rule(
            &RemoveIfInstanceofCollection::default(),
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class RemoveIfInstance
{
    public Collection $items;

    public function someMethod()
    {
        if ($this->items instanceof Collection) {
            $this->items->remove(0);
        }
    }
}
"#,
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class RemoveIfInstance
{
    public Collection $items;

    public function someMethod()
    {
        $this->items->remove(0);
    }
}
"#,
        );
    }

    #[test]
    fn removes_a_negated_check_and_keeps_its_else_body() {
        assert_rule(
            &RemoveIfInstanceofCollection::default(),
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class RemoveNegated
{
    public Collection $items;

    public function someMethod()
    {
        if (! $this->items instanceof Collection) {
            return null;
        } else {
            return $this->items;
        }
    }
}
"#,
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class RemoveNegated
{
    public Collection $items;

    public function someMethod()
    {
        return $this->items;
    }
}
"#,
        );
    }

    #[test]
    fn turns_negation_and_null_into_isempty() {
        assert_rule(
            &RemoveIfInstanceofCollection::default(),
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class NegatedCollection
{
    public Collection $items;

    public function someMethod()
    {
        if (! $this->items) {
            return null;
        }
        if ($this->items === null) {
            return null;
        }

        return $this->items;
    }
}
"#,
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class NegatedCollection
{
    public Collection $items;

    public function someMethod()
    {
        if ($this->items->isEmpty()) {
            return null;
        }
        if ($this->items->isEmpty()) {
            return null;
        }

        return $this->items;
    }
}
"#,
        );
    }

    #[test]
    fn drops_instanceof_from_and_the_coalesce_fallback() {
        assert_rule(
            &RemoveIfInstanceofCollection::default(),
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class IfAnd
{
    public Collection $items;

    public function someMethod()
    {
        if ($this->items->count() === 5 && $this->items instanceof Collection) {
            return null;
        }

        return $this->items ?? new \Doctrine\Common\Collections\ArrayCollection();
    }
}
"#,
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class IfAnd
{
    public Collection $items;

    public function someMethod()
    {
        if ($this->items->count() === 5) {
            return null;
        }

        return $this->items;
    }
}
"#,
        );
    }

    #[test]
    fn keeps_the_taken_ternary_branch() {
        assert_rule(
            &RemoveIfInstanceofCollection::default(),
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class TernaryInstanceOf
{
    public Collection $items;

    public function someMethod()
    {
        return [$this->items instanceof Collection ? 1 : 2, is_object($this->items) ? 3 : 4, is_object($this->items) === false ? 5 : 6];
    }
}
"#,
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class TernaryInstanceOf
{
    public Collection $items;

    public function someMethod()
    {
        return [1, 3, 6];
    }
}
"#,
        );
    }

    #[test]
    fn keeps_checks_of_a_nullable_collection_another_class_and_in_a_test_case() {
        assert_rule(
            &RemoveIfInstanceofCollection::default(),
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class SkipNullable
{
    public ?Collection $items;

    public function someMethod($item)
    {
        if (! $this->items instanceof Collection) {
            return null;
        }
        if ($this->items instanceof \Doctrine\Common\Collections\ArrayCollection) {
            return 1;
        }
        if ($item instanceof Collection) {
            return 2;
        }
    }
}

final class KeepInTests extends \PHPUnit\Framework\TestCase
{
    public function testSomething(Collection $collection)
    {
        if ($collection instanceof Collection) {
            $this->assertTrue($collection->isEmpty());
        }
    }
}
"#,
            r#"<?php
namespace App;

use Doctrine\Common\Collections\Collection;

final class SkipNullable
{
    public ?Collection $items;

    public function someMethod($item)
    {
        if (! $this->items instanceof Collection) {
            return null;
        }
        if ($this->items instanceof \Doctrine\Common\Collections\ArrayCollection) {
            return 1;
        }
        if ($item instanceof Collection) {
            return 2;
        }
    }
}

final class KeepInTests extends \PHPUnit\Framework\TestCase
{
    public function testSomething(Collection $collection)
    {
        if ($collection instanceof Collection) {
            $this->assertTrue($collection->isEmpty());
        }
    }
}
"#,
        );
    }
}
