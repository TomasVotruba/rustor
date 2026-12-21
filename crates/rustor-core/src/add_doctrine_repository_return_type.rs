//! Types the public methods of a Doctrine repository from the entity its
//! `@extends EntityRepository<Entity>` tag names - port of Rector's
//! ChildDoctrineRepositoryClassTypeRector. A method whose every return is
//! `$this->findOneBy(...)`, or a `$this->createQueryBuilder(...)` chain ending in
//! `->getOneOrNullResult()`, gets `?Entity` (PHP 7.1+); one whose every return
//! is `$this->findBy(...)` gets `array` and an `@return Entity[]` tag.
//!
//! The call must be what the method returns; a query chain that picks its own
//! select, methods named like the EntityRepository API and methods a subclass
//! overrides are skipped.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{ExprMethodCall, Node, StmtClassMethod, StmtReturn, is_reserved_type};
use php_parser::token::{Token, TokenId};
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::docclass;
use rustor_base::rule::internal::methodreturn::{
    add_type, always_returns, collect_returns, contains_yield, file_registry, overridden_methods_in,
};
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier_name, text};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::scope;

const ENTITY_REPOSITORY_CLASS: &str = "Doctrine\\ORM\\EntityRepository";

/// The public EntityRepository methods, lowercased; a same-named method
/// overrides one and must keep its signature compatible.
const ENTITY_REPOSITORY_METHODS: &[&str] = &[
    "find",
    "findall",
    "findby",
    "findoneby",
    "count",
    "matching",
    "createquerybuilder",
    "createresultsetmappingbuilder",
    "getclassname",
    "__call",
];

/// Query builder methods that change what it hydrates, lowercased.
const SELECTING_METHODS: &[&str] = &["select", "addselect", "from", "add", "resetdqlpart", "resetdqlparts"];

/// What a method gets typed with.
enum Change {
    /// `array` plus an `@return Entity[]` docblock indented as given.
    Array { entity: String, indent: String },
    /// `?Entity`.
    Nullable(String),
}

/// Types Doctrine repository methods from the repository's entity.
#[derive(Default)]
pub struct AddDoctrineRepositoryReturnType {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
}

impl AddDoctrineRepositoryReturnType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddDoctrineRepositoryReturnType {
            php_version,
            class_registry: None,
        }
    }

    /// Resolves classes and subclasses against project-wide data.
    pub fn with_registry(php_version: Option<Version>, class_registry: Arc<Registry>) -> Self {
        AddDoctrineRepositoryReturnType {
            php_version,
            class_registry: Some(class_registry),
        }
    }

    fn change(&self, method: &StmtClassMethod<'_>, entity: &str) -> Option<Change> {
        let body = method.stmt.as_ref()?;
        let returns = collect_returns(body);
        if returns.is_empty() || contains_yield(body) || !always_returns(body) {
            return None;
        }
        if every_return(&returns, &|expr| is_this_call(expr, "findBy")) {
            let carrier = docblock::leading_token(method)?;
            let free_floating = carrier.free_floating.unwrap_or_default();
            if docblock::comment_index(free_floating).is_some() {
                return None;
            }
            let last = free_floating.last()?;
            if last.id != TokenId::T_WHITESPACE {
                return None;
            }
            let whitespace = text(last.value);
            let indent = whitespace
                .rfind('\n')
                .map_or(whitespace, |index| &whitespace[index + 1..]);
            return Some(Change::Array {
                entity: entity.to_string(),
                indent: indent.to_string(),
            });
        }
        if every_return(&returns, &is_single_result_call) {
            if self
                .php_version
                .is_some_and(|version| version.less(&Version::new(7, 1)))
            {
                return None;
            }
            return Some(Change::Nullable(entity.to_string()));
        }
        None
    }
}

impl Rule for AddDoctrineRepositoryReturnType {
    fn name(&self) -> &'static str {
        "add-doctrine-repository-return-type"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["entityrepository"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }

        let mut changes = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = context.object_types(tree, self.class_registry.as_deref());
            let imports = docclass::collect(tree);
            let mut overridden: Option<HashSet<*const StmtClassMethod<'a>>> = None;
            scope::walk(tree, &mut |node, scope| {
                let Node::StmtClass(class) = node else {
                    return;
                };
                if class.name.is_none() || !resolver.is_subtype(&scope.class_name, ENTITY_REPOSITORY_CLASS) {
                    return;
                }
                let Some((_, comment)) = docblock::doc_comment(docblock::class_leading_token(class)) else {
                    return;
                };
                let Some(entity) = entity_name(comment) else {
                    return;
                };
                if !imports
                    .resolve(&entity)
                    .is_some_and(|class_name| imports.known_in(&class_name, self.class_registry.as_deref()))
                {
                    return;
                }
                let overridden = overridden.get_or_insert_with(|| match self.class_registry.as_deref() {
                    Some(class_registry) => overridden_methods_in(tree, class_registry),
                    None => overridden_methods_in(tree, &file_registry(tree)),
                });
                for statement in class.stmts.iter().flatten() {
                    let Node::StmtClassMethod(method) = statement else {
                        continue;
                    };
                    let pointer = std::ptr::from_ref::<StmtClassMethod<'a>>(method);
                    if overridden.contains(&pointer) || !is_candidate(method) {
                        continue;
                    }
                    if let Some(change) = self.change(method, &entity) {
                        changes.insert(pointer as usize, change);
                    }
                }
            });
        }
        if changes.is_empty() {
            return false;
        }

        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            let Node::StmtClassMethod(method) = node else {
                return true;
            };
            match changes.get(&(std::ptr::from_ref::<StmtClassMethod<'a>>(method) as usize)) {
                Some(Change::Array { entity, indent }) => {
                    if let Some(carrier) = docblock::leading_token_mut(method) {
                        let mut trivia: Vec<Token<'a>> = carrier.free_floating.unwrap_or_default().to_vec();
                        let comment: &'a str =
                            arena.alloc_str(&format!("/**\n{indent} * @return {entity}[]\n{indent} */"));
                        let whitespace: &'a str = arena.alloc_str(&format!("\n{indent}"));
                        for (id, value) in [(TokenId::T_DOC_COMMENT, comment), (TokenId::T_WHITESPACE, whitespace)] {
                            trivia.push(Token {
                                id,
                                value: Some(value.as_bytes()),
                                position: None,
                                free_floating: None,
                            });
                        }
                        let trivia: &'a [Token<'a>] = arena.alloc_slice_copy(&trivia);
                        *carrier = rustor_base::rule::internal::tokens::with_trivia(arena, carrier, Some(trivia));
                    }
                    add_type(arena, method, "array");
                }
                Some(Change::Nullable(entity)) => add_type(arena, method, &format!("?{entity}")),
                None => {}
            }
            true
        });
        true
    }
}

/// The entity of an `@extends EntityRepository<Entity>` tag, as spelled; a
/// template parameter is no class and is skipped.
fn entity_name(comment: &str) -> Option<String> {
    let mut entity = String::new();
    let mut templates = HashSet::new();
    for line in comment.split('\n') {
        let Some(tag) = docblock::parse_tag_line(line) else {
            continue;
        };
        if is_template_tag(&tag.name) {
            if let Some(first) = tag.description.split_whitespace().next() {
                templates.insert(first.to_string());
            }
            continue;
        }
        if !entity.is_empty() || !["@extends", "@phpstan-extends", "@psalm-extends"].contains(&tag.name.as_str()) {
            continue;
        }
        entity = extends_entity(&tag.description)?.to_string();
    }
    if entity.is_empty() || templates.contains(&entity) || is_reserved_type(&entity) {
        return None;
    }
    Some(entity)
}

/// Matches `@(phpstan-|psalm-)?template(-covariant|-contravariant)?`.
fn is_template_tag(name: &str) -> bool {
    let Some(rest) = name.strip_prefix('@') else {
        return false;
    };
    let rest = rest
        .strip_prefix("phpstan-")
        .or_else(|| rest.strip_prefix("psalm-"))
        .unwrap_or(rest);
    let Some(rest) = rest.strip_prefix("template") else {
        return false;
    };
    matches!(rest, "" | "-covariant" | "-contravariant")
}

/// Reads the class of a leading `EntityRepository<Class>`.
fn extends_entity(description: &str) -> Option<&str> {
    let is_space = |character: char| matches!(character, ' ' | '\t' | '\n' | '\r' | '\x0c');
    let rest = description
        .strip_prefix("EntityRepository<")?
        .trim_start_matches(is_space);
    let end = rest
        .find(|character: char| !(character.is_ascii_alphanumeric() || character == '_' || character == '\\'))
        .unwrap_or(rest.len());
    let name = &rest[..end];
    if !name
        .chars()
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_' || first == '\\')
    {
        return None;
    }
    rest[end..]
        .trim_start_matches(is_space)
        .starts_with('>')
        .then_some(name)
}

fn is_candidate(method: &StmtClassMethod<'_>) -> bool {
    if method.return_type.is_some() || method.stmt.is_none() {
        return false;
    }
    if has_modifier(method, "static") || has_modifier(method, "private") || has_modifier(method, "protected") {
        return false;
    }
    identifier_name(method.name.as_ref()).is_some_and(|name| {
        !ENTITY_REPOSITORY_METHODS.contains(&name.to_lowercase().as_str()) && !name.starts_with("__")
    })
}

fn every_return(returns: &[&StmtReturn<'_>], matches: &dyn Fn(&Node<'_>) -> bool) -> bool {
    returns
        .iter()
        .all(|return_node| return_node.expr.as_ref().is_some_and(matches))
}

/// Matches `$this->findOneBy(...)`, and a query chain rooted at
/// `$this->createQueryBuilder(...)` ending in `->getOneOrNullResult()` with no
/// call that changes what it selects.
fn is_single_result_call(expr: &Node<'_>) -> bool {
    if is_this_call(expr, "findOneBy") {
        return true;
    }
    let Node::ExprMethodCall(call) = expr else {
        return false;
    };
    if !is_named(call, "getOneOrNullResult") || call.args.as_ref().is_some_and(|args| !args.is_empty()) {
        return false;
    }
    let mut call: &ExprMethodCall<'_> = call;
    loop {
        let Some(inner @ Node::ExprMethodCall(inner_call)) = &call.var else {
            return false;
        };
        if is_this_call(inner, "createQueryBuilder") {
            return true;
        }
        match identifier_name(inner_call.method.as_ref()) {
            Some(name) if !SELECTING_METHODS.contains(&name.to_lowercase().as_str()) => {}
            _ => return false,
        }
        call = inner_call;
    }
}

fn is_this_call(expr: &Node<'_>, method_name: &str) -> bool {
    let Node::ExprMethodCall(call) = expr else {
        return false;
    };
    if !is_named(call, method_name) {
        return false;
    }
    matches!(&call.var, Some(Node::ExprVariable(variable)) if identifier_name(variable.name.as_ref()) == Some("$this"))
}

fn is_named(call: &ExprMethodCall<'_>, method_name: &str) -> bool {
    identifier_name(call.method.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case(method_name))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::version::Version;

    use super::AddDoctrineRepositoryReturnType;
    use rustor_base::classresolver::Registry;
    use rustor_base::testing::{assert_rule, with_root};

    const HEADER: &str = r"<?php

namespace App\Repository;

use Doctrine\ORM\EntityRepository;
use App\Entity\SomeObject;

/**
 * @extends EntityRepository<SomeObject>
 */
";

    fn assert_applies(source: &str, expected: &str) {
        let mut registry = Registry::new();
        with_root(source, |_, root| registry.collect(root));
        let rule = AddDoctrineRepositoryReturnType::with_registry(Some(Version::new(8, 4)), Arc::new(registry));
        assert_rule(&rule, source, expected);
    }

    #[test]
    fn applies() {
        let cases = [
            // types a findOneBy() return as nullable entity
            (
                r"final class ProductRepository extends EntityRepository
{
    public function findSome($userId)
    {
        return $this->findOneBy([
                'userId' => $userId,
        ]);
    }
}",
                r"final class ProductRepository extends EntityRepository
{
    public function findSome($userId): ?SomeObject
    {
        return $this->findOneBy([
                'userId' => $userId,
        ]);
    }
}",
            ),
            // types a getOneOrNullResult() chain as nullable entity
            (
                r"final class GetOneOrNull extends EntityRepository
{
    public function findSome()
    {
        return $this->createQueryBuilder('p')
            ->getQuery()
            ->getOneOrNullResult();
    }
}",
                r"final class GetOneOrNull extends EntityRepository
{
    public function findSome(): ?SomeObject
    {
        return $this->createQueryBuilder('p')
            ->getQuery()
            ->getOneOrNullResult();
    }
}",
            ),
            // types a findBy() return as array with an item tag
            (
                r"final class ArrayFindBy extends EntityRepository
{
    public function findSome($userId)
    {
        return $this->findBy([
            'userId' => $userId,
        ]);
    }
}",
                r"final class ArrayFindBy extends EntityRepository
{
    /**
     * @return SomeObject[]
     */
    public function findSome($userId): array
    {
        return $this->findBy([
            'userId' => $userId,
        ]);
    }
}",
            ),
            // skips a chain selecting something else
            (
                r"final class SelectRepository extends EntityRepository
{
    public function countSome()
    {
        return $this->createQueryBuilder('p')
            ->select('COUNT(p.id)')
            ->getQuery()
            ->getOneOrNullResult();
    }
}",
                "",
            ),
            // skips a method that only calls findOneBy() along the way
            (
                r"final class AlongTheWayRepository extends EntityRepository
{
    public function hasSome($userId)
    {
        $entity = $this->findOneBy(['userId' => $userId]);
        return $entity !== null;
    }
}",
                "",
            ),
            // skips an override of the repository API
            (
                r"final class OverrideRepository extends EntityRepository
{
    public function findOneBy(array $criteria, ?array $orderBy = null)
    {
        return $this->findOneBy($criteria, $orderBy);
    }
}",
                "",
            ),
            // skips a class not extending EntityRepository
            (
                r"final class NotRepository
{
    public function findSome($userId)
    {
        return $this->findOneBy(['userId' => $userId]);
    }
}",
                "",
            ),
        ];
        for (source, expected) in cases {
            let source = format!("{HEADER}{source}");
            let expected = if expected.is_empty() {
                source.clone()
            } else {
                format!("{HEADER}{expected}")
            };
            assert_applies(&source, &expected);
        }
    }

    #[test]
    fn skips_a_template_entity() {
        let source = r"<?php

use Doctrine\ORM\EntityRepository;

/**
 * @template T of object
 * @extends EntityRepository<T>
 */
final class ExtendedEntityRepository extends EntityRepository
{
    public function findOneByOrThrow(array $conditions)
    {
        return $this->findOneBy($conditions);
    }
}";
        assert_applies(source, source);
    }
}
