//! Adds the `@extends` generic a service repository needs for static analysis to know its entity.

use php_parser::ast::{Node, StmtClass};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::{
    add_tags, class_leading_token, class_leading_token_mut, count_tags, doc_comment,
};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect_mut, token_text};
use rustor_base::rule::internal::propertyinit::constructor;

const REPOSITORY_CLASSES: [&str; 2] = [
    "Doctrine\\Bundle\\DoctrineBundle\\Repository\\ServiceEntityRepository",
    "Doctrine\\Bundle\\MongoDBBundle\\Repository\\ServiceDocumentRepository",
];

/// Adds `@extends \...\ServiceEntityRepository<\App\Entity\SomeEntity>` to a repository extending
/// ServiceEntityRepository (or the MongoDB ServiceDocumentRepository) whose constructor passes `SomeEntity::class`
/// to the parent constructor.
pub struct AddAnnotationToRepository;

impl Rule for AddAnnotationToRepository {
    fn name(&self) -> &'static str {
        "doctrine-add-annotation-to-repository"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            let Some(repository_class) = class.extends.as_ref().and_then(match_repository_class) else {
                return true;
            };
            let Some(entity_class) = constructor_entity_class(class) else {
                return true;
            };
            if doc_comment(class_leading_token(class)).is_some_and(|(_, comment)| count_tags(comment, "@extends") > 0) {
                return true;
            }
            changed |= add_tags(
                context.arena,
                class_leading_token_mut(class),
                &[format!("@extends \\{repository_class}<\\{entity_class}>")],
            );
            true
        });
        changed
    }
}

fn match_repository_class(extends: &Node<'_>) -> Option<&'static str> {
    let resolved = resolved_name(extends)?.trim_start_matches('\\');
    REPOSITORY_CLASSES
        .into_iter()
        .find(|repository_class| resolved.eq_ignore_ascii_case(repository_class))
}

/// Reads `X` from the first `parent::__construct($registry, X::class)` statement of the constructor.
fn constructor_entity_class(class: &StmtClass<'_>) -> Option<String> {
    let Some(Node::StmtStmtList(body)) = constructor(class)?.stmt.as_ref() else {
        return None;
    };
    for statement in body.stmts.iter().flatten() {
        let Node::StmtExpression(expression) = statement else {
            continue;
        };
        let Some(Node::ExprStaticCall(call)) = expression.expr.as_ref() else {
            continue;
        };
        if !call
            .class
            .as_ref()
            .is_some_and(|class| token_text(class).eq_ignore_ascii_case("parent"))
        {
            continue;
        }
        let arguments = call.args.as_deref().unwrap_or_default();
        if !identifier_name(call.call.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("__construct"))
            || arguments.len() < 2
        {
            continue;
        }
        let Node::Argument(argument) = &arguments[1] else {
            continue;
        };
        let Some(Node::ExprClassConstFetch(fetch)) = argument.expr.as_ref() else {
            continue;
        };
        if !identifier_name(fetch.r#const.as_ref()).is_some_and(|constant| constant.eq_ignore_ascii_case("class")) {
            return None;
        }
        let entity_class = fetch.class.as_ref().and_then(resolved_name)?.trim_start_matches('\\');
        return match entity_class.to_lowercase().as_str() {
            "self" | "static" | "parent" | "" => None,
            _ => Some(entity_class.to_string()),
        };
    }
    None
}

#[cfg(test)]
mod tests {
    use super::AddAnnotationToRepository;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&AddAnnotationToRepository, source, expected);
    }

    #[test]
    fn adds_the_extends_generic() {
        check(
            r#"<?php
use Doctrine\Bundle\DoctrineBundle\Repository\ServiceEntityRepository;
use Doctrine\Persistence\ManagerRegistry;
use App\Entity\SomeEntity;

final class AddMissingAnnotationRepository extends ServiceEntityRepository
{
    public function __construct(ManagerRegistry $registry)
    {
        parent::__construct($registry, SomeEntity::class);
    }
}"#,
            r#"<?php
use Doctrine\Bundle\DoctrineBundle\Repository\ServiceEntityRepository;
use Doctrine\Persistence\ManagerRegistry;
use App\Entity\SomeEntity;

/**
 * @extends \Doctrine\Bundle\DoctrineBundle\Repository\ServiceEntityRepository<\App\Entity\SomeEntity>
 */
final class AddMissingAnnotationRepository extends ServiceEntityRepository
{
    public function __construct(ManagerRegistry $registry)
    {
        parent::__construct($registry, SomeEntity::class);
    }
}"#,
        );
    }

    #[test]
    fn appends_to_an_existing_docblock() {
        check(
            r#"<?php
use Doctrine\Bundle\MongoDBBundle\Repository\ServiceDocumentRepository;
use App\Entity\SomeEntity;

/**
 * Some description.
 */
final class SomeRepository extends ServiceDocumentRepository
{
    public function __construct($registry)
    {
        parent::__construct($registry, SomeEntity::class);
    }
}"#,
            r#"<?php
use Doctrine\Bundle\MongoDBBundle\Repository\ServiceDocumentRepository;
use App\Entity\SomeEntity;

/**
 * Some description.
 * @extends \Doctrine\Bundle\MongoDBBundle\Repository\ServiceDocumentRepository<\App\Entity\SomeEntity>
 */
final class SomeRepository extends ServiceDocumentRepository
{
    public function __construct($registry)
    {
        parent::__construct($registry, SomeEntity::class);
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_repository_with_an_extends_tag_untouched() {
        check(
            r#"<?php
use Doctrine\Bundle\DoctrineBundle\Repository\ServiceEntityRepository;
use App\Entity\SomeEntity;

/**
 * @extends ServiceEntityRepository<SomeEntity>
 */
final class SkipRepository extends ServiceEntityRepository
{
    public function __construct($registry)
    {
        parent::__construct($registry, SomeEntity::class);
    }
}"#,
            r#"<?php
use Doctrine\Bundle\DoctrineBundle\Repository\ServiceEntityRepository;
use App\Entity\SomeEntity;

/**
 * @extends ServiceEntityRepository<SomeEntity>
 */
final class SkipRepository extends ServiceEntityRepository
{
    public function __construct($registry)
    {
        parent::__construct($registry, SomeEntity::class);
    }
}"#,
        );
    }
}
