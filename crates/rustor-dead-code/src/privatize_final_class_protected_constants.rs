//! Narrows a protected class constant to private inside a final class. A
//! constant stays protected when an ancestor declares it, since PHP forbids a
//! redeclaration from reducing visibility, and when an ancestor or a used trait
//! reaches it through `self::`/`static::`.

use std::sync::Arc;

use php_parser::ast::{Node, StmtClass};
use php_parser::visitor::nsresolver::attributes_resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::memberaccess::{self, Kind};
use rustor_base::rule::internal::methodreturn::file_registry;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::privatize::{has_modifier, privatize, remove_modifiers};

/// Turns protected constants of a final class private.
#[derive(Default)]
pub struct PrivatizeFinalClassProtectedConstants {
    class_registry: Option<Arc<Registry>>,
    member_collector: Option<Arc<memberaccess::Collector>>,
}

impl PrivatizeFinalClassProtectedConstants {
    pub fn new() -> Self {
        Self::default()
    }

    /// Sees ancestors and traits declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>, member_collector: Arc<memberaccess::Collector>) -> Self {
        PrivatizeFinalClassProtectedConstants {
            class_registry: Some(class_registry),
            member_collector: Some(member_collector),
        }
    }
}

impl Rule for PrivatizeFinalClassProtectedConstants {
    fn name(&self) -> &'static str {
        "privatize-final-class-protected-constants"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let file_wide;
        let class_registry = match self.class_registry.as_deref() {
            Some(class_registry) => class_registry,
            None => {
                file_wide = file_registry(root);
                &file_wide
            }
        };
        let file_members;
        let member_collector = match self.member_collector.as_deref() {
            Some(member_collector) => member_collector,
            None => {
                let mut collector = memberaccess::Collector::new();
                collector.collect(root);
                file_members = collector;
                &file_members
            }
        };
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClass(class) = node {
                changed |= privatize_class(arena, class, class_registry, member_collector);
            }
            true
        });
        changed
    }
}

fn privatize_class<'a>(
    arena: &'a php_parser::ast::Arena,
    class: &mut StmtClass<'a>,
    class_registry: &Registry,
    member_collector: &memberaccess::Collector,
) -> bool {
    if class.name.is_none() || !has_modifier(class.modifiers.as_deref(), "final") {
        return false;
    }
    let Some(class_fqn) = attributes_resolved_name(&class.attributes) else {
        return false;
    };
    if !class_registry.is_unique(class_fqn) {
        return false;
    }
    let mut changed = false;
    for stmt in class.stmts.iter_mut().flatten() {
        let Node::StmtClassConstList(constant_list) = stmt else {
            continue;
        };
        if !has_modifier(constant_list.modifiers.as_deref(), "protected") {
            continue;
        }
        // one modifier covers every constant of a list, so only a constant
        // declared on its own is narrowed
        let name = match constant_list.consts.as_deref() {
            Some([Node::StmtConstant(constant)]) => identifier_name(constant.name.as_ref()),
            _ => continue,
        };
        if !name.is_some_and(|name| can_narrow(member_collector, class_fqn, name)) {
            continue;
        }
        changed = true;
        privatize(arena, constant_list.modifiers.as_mut());
        // a private constant cannot be final
        remove_modifiers(arena, constant_list.modifiers.as_mut(), &|name| name == "final");
    }
    changed
}

/// Whether no used trait and no ancestor declares or reaches the constant; an
/// ancestor or trait outside the collected files blocks it too.
fn can_narrow(member_collector: &memberaccess::Collector, class_fqn: &str, name: &str) -> bool {
    let (touched, resolvable) = member_collector.trait_touches(class_fqn, Kind::Constant, name);
    if touched || !resolvable {
        return false;
    }
    let (declared, resolvable) = member_collector.ancestor_declares(class_fqn, Kind::Constant, name);
    if declared || !resolvable {
        return false;
    }
    let (touched, resolvable) = member_collector.ancestor_touches(class_fqn, Kind::Constant, name);
    !touched && resolvable
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&PrivatizeFinalClassProtectedConstants::new(), source, expected);
    }

    #[test]
    fn narrows_a_protected_constant_of_a_final_class_to_private() {
        check(
            r"<?php
final class Handler
{
    protected const SOME_CONSTANT = 'some-value';
}",
            r"<?php
final class Handler
{
    private const SOME_CONSTANT = 'some-value';
}",
        );
    }

    #[test]
    fn drops_the_final_modifier_which_a_private_constant_cannot_carry() {
        check(
            r"<?php
final class Handler
{
    final protected const VALUE = 'value';

    protected final const OTHER = 'other';
}",
            r"<?php
final class Handler
{
    private const VALUE = 'value';

    private const OTHER = 'other';
}",
        );
    }

    #[test]
    fn leaves_a_non_final_class_untouched() {
        let source = r"<?php
/**
 * @final
 */
class Handler
{
    protected const SOME_CONSTANT = 'some-value';
}";
        check(source, source);
    }

    #[test]
    fn leaves_several_constants_sharing_one_declaration_untouched() {
        let source = r"<?php
final class Handler
{
    protected const FIRST = 'a', SECOND = 'b';
}";
        check(source, source);
    }

    #[test]
    fn keeps_a_constant_protected_when_the_parent_declares_it() {
        let source = r"<?php
abstract class ParentHandler
{
    protected const VALUE = 3;
}

final class Handler extends ParentHandler
{
    protected const VALUE = 5;
}";
        check(source, source);
    }

    #[test]
    fn narrows_a_constant_the_parent_does_not_declare() {
        check(
            r"<?php
abstract class ParentHandler
{
    protected const OTHER = 3;
}

final class Handler extends ParentHandler
{
    protected const VALUE = 5;
}",
            r"<?php
abstract class ParentHandler
{
    protected const OTHER = 3;
}

final class Handler extends ParentHandler
{
    private const VALUE = 5;
}",
        );
    }

    #[test]
    fn keeps_a_constant_protected_when_the_parent_reads_it_through_static() {
        let source = r"<?php
abstract class ParentHandler
{
    public function run()
    {
        return static::VALUE;
    }
}

final class Handler extends ParentHandler
{
    protected const VALUE = 5;
}";
        check(source, source);
    }

    #[test]
    fn keeps_a_constant_protected_when_a_used_trait_declares_it() {
        let source = r"<?php
trait ValueTrait
{
    protected const VALUE = 3;
}

final class Handler
{
    use ValueTrait;

    protected const VALUE = 3;
}";
        check(source, source);
    }

    #[test]
    fn keeps_every_constant_protected_when_the_parent_lives_outside_the_collected_files() {
        let source = r"<?php
final class Handler extends SomeUnknownParent
{
    protected const VALUE = 5;
}";
        check(source, source);
    }
}
