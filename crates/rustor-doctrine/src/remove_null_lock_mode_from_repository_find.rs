//! Drops the null lock mode argument ORM 3.7 deprecates from `EntityRepository::find()`, a port of Rector's
//! RemoveNullLockModeFromRepositoryFindRector: `find($id, null)` becomes `find($id)` and
//! `find($id, null, $version)` becomes `find($id, lockVersion: $version)`.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::Node;
use php_parser::token::TokenId;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::positional_arguments;
use rustor_base::rule::internal::doctrine::{ENTITY_REPOSITORY_CLASS, is_instance, is_method, node_address};
use rustor_base::rule::internal::funccall::is_constant;
use rustor_base::rule::internal::nodeutil::identifier;
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token, set_leading_trivia};
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::tokens;

/// Removes the null lock mode from find() on a proven EntityRepository.
#[derive(Default)]
pub struct RemoveNullLockModeFromRepositoryFind {
    registry: Option<Arc<Registry>>,
}

impl RemoveNullLockModeFromRepositoryFind {
    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(registry: Arc<Registry>) -> Self {
        RemoveNullLockModeFromRepositoryFind {
            registry: Some(registry),
        }
    }
}

impl Rule for RemoveNullLockModeFromRepositoryFind {
    fn name(&self) -> &'static str {
        "doctrine-remove-null-lock-mode-from-repository-find"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        // call address -> whether a lock version stays
        let mut changed: HashMap<usize, bool> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                if !is_method(call, &["find"]) {
                    return;
                }
                let Some(arguments) = positional_arguments(call.args.as_deref().unwrap_or_default()) else {
                    return;
                };
                let is_null = |index: usize| {
                    arguments
                        .get(index)
                        .and_then(|argument| argument.expr.as_ref())
                        .is_some_and(|expr| is_constant(expr, "null"))
                };
                if !(2..=3).contains(&arguments.len()) || !is_null(1) {
                    return;
                }
                if call
                    .var
                    .as_ref()
                    .is_some_and(|expr| is_instance(&resolver, expr, scope, ENTITY_REPOSITORY_CLASS))
                {
                    changed.insert(node_address(node), arguments.len() == 3 && !is_null(2));
                }
            });
        }
        if changed.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            let address = node_address(node);
            let Node::ExprMethodCall(call) = node else {
                return true;
            };
            let Some(&keeps_version) = changed.get(&address) else {
                return true;
            };
            let (Some(arguments), Some(separators)) = (call.args.as_mut(), call.separator_tkns.as_mut()) else {
                return true;
            };
            if !keeps_version {
                arguments.truncate(1);
                call.separator_tkns = None;
                return true;
            }
            arguments.remove(1);
            separators.truncate(1);
            if let Some(Node::Argument(lock_version)) = arguments.get_mut(1) {
                let trivia = lock_version
                    .expr
                    .as_ref()
                    .and_then(leading_token)
                    .map(|token| token.free_floating);
                let mut name = identifier(arena, TokenId::T_STRING, "lockVersion");
                if let Some(trivia) = trivia {
                    set_leading_trivia(arena, &mut name, trivia);
                    if let Some(expr) = lock_version.expr.as_mut() {
                        set_leading_trivia(arena, expr, tokens::whitespace(arena, " "));
                    }
                }
                lock_version.name = Some(name);
                lock_version.colon_tkn = Some(tokens::char_token(arena, b':'));
            }
            true
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::RemoveNullLockModeFromRepositoryFind;
    use rustor_base::classresolver::Registry;
    use rustor_base::testing::{assert_rule, with_root};

    fn assert_applies(source: &str, expected: &str) {
        let mut registry = Registry::new();
        with_root(source, |_, root| registry.collect(root));
        assert_rule(
            &RemoveNullLockModeFromRepositoryFind::with_registry(Arc::new(registry)),
            source,
            expected,
        );
    }

    #[test]
    fn drops_the_null_lock_mode_and_names_a_lock_version() {
        assert_applies(
            r#"<?php
use Doctrine\ORM\EntityRepository;
final class Finder
{
    public function run(EntityRepository $entityRepository, int $id, int $version)
    {
        $entityRepository->find($id, null);
        $entityRepository->find($id, null, null);
        $entityRepository->find($id, null, $version);
    }
}"#,
            r#"<?php
use Doctrine\ORM\EntityRepository;
final class Finder
{
    public function run(EntityRepository $entityRepository, int $id, int $version)
    {
        $entityRepository->find($id);
        $entityRepository->find($id);
        $entityRepository->find($id, lockVersion: $version);
    }
}"#,
        );
    }

    #[test]
    fn handles_a_serviceentityrepository_subclass() {
        assert_applies(
            r#"<?php
use Doctrine\Bundle\DoctrineBundle\Repository\ServiceEntityRepository;
final class UserRepository extends ServiceEntityRepository
{
    public function run(int $id)
    {
        return $this->find($id, null);
    }
}"#,
            r#"<?php
use Doctrine\Bundle\DoctrineBundle\Repository\ServiceEntityRepository;
final class UserRepository extends ServiceEntityRepository
{
    public function run(int $id)
    {
        return $this->find($id);
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_real_lock_mode_a_named_one_and_an_unknown_receiver() {
        let source = r#"<?php
use Doctrine\DBAL\LockMode;
use Doctrine\ORM\EntityRepository;
final class Skip
{
    public function run(EntityRepository $entityRepository, $finder, int $id)
    {
        $entityRepository->find($id, LockMode::OPTIMISTIC, 5);
        $entityRepository->find($id, lockMode: null);
        $finder->find($id, null);
    }
}"#;
        assert_applies(source, source);
    }
}
