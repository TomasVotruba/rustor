//! Turns the `@return` class of a method returning a Doctrine entity manager's
//! `getRepository()` result into its native return type, and drops the tag -
//! port of Rector's ReturnTypeFromGetRepositoryDocblockRector. The call is
//! returned directly or through a variable assigned once at the top of the
//! method; the receiver must be proven an EntityManagerInterface and the class
//! known to exist. A public or protected method is held back when an override or
//! an unknown ancestor could clash with the new type. Requires PHP 7.0+.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Node, StmtClassMethod, is_reserved_type};
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classscope::Kind;
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::docclass::{self, Imports};
use rustor_base::rule::internal::methodreturn::{
    OverrideCheck, add_type, body_write_count, collect_returns, contains_yield, file_registry, public_protected_gate,
};
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier_name};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::scope::{self, Scope};
use rustor_base::rule::internal::types::Types;

const ENTITY_MANAGER_INTERFACE: &str = "Doctrine\\ORM\\EntityManagerInterface";

/// Types methods returning a Doctrine repository from their `@return` tag.
#[derive(Default)]
pub struct AddMethodGetRepositoryReturnType {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
}

impl AddMethodGetRepositoryReturnType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddMethodGetRepositoryReturnType {
            php_version,
            class_registry: None,
        }
    }

    /// Resolves classes and subclasses against project-wide data.
    pub fn with_registry(php_version: Option<Version>, class_registry: Arc<Registry>) -> Self {
        AddMethodGetRepositoryReturnType {
            php_version,
            class_registry: Some(class_registry),
        }
    }

    /// The `@return` type naming one class known to exist, resolved.
    fn known_class(&self, type_text: &str, imports: &Imports) -> Option<String> {
        if is_reserved_type(type_text) {
            return None;
        }
        let class_name = imports.resolve(type_text)?;
        imports
            .known_in(&class_name, self.class_registry.as_deref())
            .then_some(class_name)
    }
}

impl Rule for AddMethodGetRepositoryReturnType {
    fn name(&self) -> &'static str {
        "add-method-get-repository-return-type"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["getrepository"]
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
            let imports = docclass::collect(tree);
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
                if method.return_type.is_some() || method.stmt.is_none() || scope.kind != Kind::Class {
                    return;
                }
                let Some((_, comment)) = docblock::doc_comment(docblock::method_leading_token(method)) else {
                    return;
                };
                let Some(return_tag) = docblock::parse(comment).return_tag else {
                    return;
                };
                let Some(class_name) = self.known_class(&return_tag.r#type, &imports) else {
                    return;
                };
                if !returns_repository(method, &resolver, scope) {
                    return;
                }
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
                docblock::remove_tags(arena, docblock::method_leading_token_mut(method), |tag| {
                    tag.name == "@return"
                });
            }
            true
        });
        true
    }
}

/// Whether the method's single return, its last statement, yields a
/// `getRepository()` call on an entity manager, directly or through a variable
/// assigned once by a top-level statement.
fn returns_repository<'t, 'a>(method: &'t StmtClassMethod<'a>, resolver: &Types<'_>, scope: &Scope<'t, 'a>) -> bool {
    let Some(body) = &method.stmt else {
        return false;
    };
    let returns = collect_returns(body);
    if returns.len() != 1 || contains_yield(body) {
        return false;
    }
    let Node::StmtStmtList(statement_list) = body else {
        return false;
    };
    let is_last = match statement_list.stmts.as_deref().and_then(<[Node<'a>]>::last) {
        Some(Node::StmtReturn(last)) => std::ptr::eq::<php_parser::ast::StmtReturn<'a>>(&**last, returns[0]),
        _ => false,
    };
    if !is_last {
        return false;
    }
    let Some(mut returned) = returns[0].expr.as_ref() else {
        return false;
    };
    if let Node::ExprVariable(variable) = returned {
        let Some(assigned) = single_assigned_value(body, variable.name.as_ref()) else {
            return false;
        };
        returned = assigned;
    }

    let Node::ExprMethodCall(call) = returned else {
        return false;
    };
    if !identifier_name(call.method.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("getRepository")) {
        return false;
    }
    call.var
        .as_ref()
        .and_then(|receiver| resolver.object_types(receiver, scope))
        .is_some_and(|receiver_types| resolver.all_subtypes(&receiver_types, ENTITY_MANAGER_INTERFACE))
}

fn single_assigned_value<'t, 'a>(body: &'t Node<'a>, variable_name: Option<&Node<'a>>) -> Option<&'t Node<'a>> {
    let name = identifier_name(variable_name)?;
    if body_write_count(body, name) != 1 {
        return None;
    }
    let Node::StmtStmtList(statement_list) = body else {
        return None;
    };
    for statement in statement_list.stmts.iter().flatten() {
        let Node::StmtExpression(expression) = statement else {
            continue;
        };
        let Some(Node::ExprAssign(assign)) = &expression.expr else {
            continue;
        };
        let Some(Node::ExprVariable(target)) = &assign.var else {
            continue;
        };
        if identifier_name(target.name.as_ref()) == Some(name) {
            return assign.expr.as_ref();
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::version::Version;

    use super::AddMethodGetRepositoryReturnType;
    use rustor_base::classresolver::Registry;
    use rustor_base::testing::{assert_rule, with_root};

    const HEADER: &str = r"<?php

namespace App;

use Doctrine\ORM\EntityManagerInterface;
use App\Repository\EventRepository;

";

    fn assert_applies(source: &str, expected: &str) {
        let source = format!("{HEADER}{source}");
        let expected = format!("{HEADER}{expected}");
        let mut registry = Registry::new();
        with_root(&source, |_, root| registry.collect(root));
        let rule = AddMethodGetRepositoryReturnType::with_registry(Some(Version::new(8, 4)), Arc::new(registry));
        assert_rule(&rule, &source, &expected);
    }

    #[test]
    fn types_a_direct_get_repository_return() {
        assert_applies(
            r"final class GetRepository
{
    public function __construct(private EntityManagerInterface $em)
    {
    }

    /**
     * @return EventRepository
     */
    public function getRepository()
    {
        return $this->em->getRepository(Event::class);
    }
}",
            r"final class GetRepository
{
    public function __construct(private EntityManagerInterface $em)
    {
    }

    public function getRepository(): \App\Repository\EventRepository
    {
        return $this->em->getRepository(Event::class);
    }
}",
        );
    }

    #[test]
    fn types_a_return_through_a_variable() {
        assert_applies(
            r"final class GetRepositoryViaVariable
{
    public function __construct(private EntityManagerInterface $em)
    {
    }

    /**
     * @return EventRepository
     */
    public function getRepository()
    {
        /** @var EventRepository $repo */
        $repo = $this->em->getRepository(Event::class);

        $repo->setDispatcher($this->dispatcher);

        return $repo;
    }
}",
            r"final class GetRepositoryViaVariable
{
    public function __construct(private EntityManagerInterface $em)
    {
    }

    public function getRepository(): \App\Repository\EventRepository
    {
        /** @var EventRepository $repo */
        $repo = $this->em->getRepository(Event::class);

        $repo->setDispatcher($this->dispatcher);

        return $repo;
    }
}",
        );
    }

    #[test]
    fn skips() {
        let cases = [
            // skips a reassigned variable
            r"final class SkipReassignedVariable
{
    public function __construct(private EntityManagerInterface $em)
    {
    }

    /**
     * @return EventRepository
     */
    public function getRepository()
    {
        $repo = $this->em->getRepository(Event::class);
        $repo = someOther();

        return $repo;
    }
}",
            // skips another receiver
            r"final class SkipNotEntityManager
{
    public function __construct(private \stdClass $registry)
    {
    }

    /**
     * @return EventRepository
     */
    public function getRepository()
    {
        return $this->registry->getRepository(Event::class);
    }
}",
            // skips a class not known to exist
            r"final class SkipNonExistingRepository
{
    public function __construct(private EntityManagerInterface $em)
    {
    }

    /**
     * @return \App\NonExisting\MissingRepository
     */
    public function getRepository()
    {
        return $this->em->getRepository(Event::class);
    }
}",
            // skips a method without docblock
            r"final class SkipNoDocblock
{
    public function __construct(private EntityManagerInterface $em)
    {
    }

    public function getRepository()
    {
        return $this->em->getRepository(Event::class);
    }
}",
            // skips a conditional return
            r"final class SkipConditional
{
    public function __construct(private EntityManagerInterface $em)
    {
    }

    /**
     * @return EventRepository
     */
    public function getRepository($flag)
    {
        if ($flag) {
            return $this->em->getRepository(Event::class);
        }
    }
}",
        ];
        for source in cases {
            assert_applies(source, source);
        }
    }
}
