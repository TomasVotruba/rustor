//! Passes the entity and its alias of `delete()` and `update()` on a proven ORM QueryBuilder as two arguments, a
//! port of Rector's SplitDeleteUpdateAliasArgRector: `delete('App\Entity\User u')` becomes
//! `delete('App\Entity\User', 'u')` and `update(User::class . ' u')` becomes `update(User::class, 'u')`.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Argument, IntoNode, Node, ScalarString, Vec};
use php_parser::token::TokenId;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::{positional_arguments, string_value};
use rustor_base::rule::internal::doctrine::{QUERY_BUILDER_CLASS, is_instance, is_method, node_address};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::phpstring::encode;
use rustor_base::rule::internal::tokens;

/// The split of one call: the literal the entity string turns into, none for a class constant, and the alias.
struct Split {
    entity_literal: Option<std::vec::Vec<u8>>,
    alias: String,
}

/// Passes the entity and its alias as two arguments.
#[derive(Default)]
pub struct SplitDeleteUpdateAliasArg {
    registry: Option<Arc<Registry>>,
}

impl SplitDeleteUpdateAliasArg {
    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(registry: Arc<Registry>) -> Self {
        SplitDeleteUpdateAliasArg {
            registry: Some(registry),
        }
    }
}

impl Rule for SplitDeleteUpdateAliasArg {
    fn name(&self) -> &'static str {
        "doctrine-split-delete-update-alias-arg"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut splits: HashMap<usize, Split> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                if !is_method(call, &["delete", "update"]) {
                    return;
                }
                let Some(arguments) = positional_arguments(call.args.as_deref().unwrap_or_default()) else {
                    return;
                };
                let [argument] = arguments.as_slice() else {
                    return;
                };
                let Some(split) = argument.expr.as_ref().and_then(entity_and_alias) else {
                    return;
                };
                if call
                    .var
                    .as_ref()
                    .is_some_and(|expr| is_instance(&resolver, expr, scope, QUERY_BUILDER_CLASS))
                {
                    splits.insert(node_address(node), split);
                }
            });
        }
        if splits.is_empty() {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let address = node_address(node);
            let Node::ExprMethodCall(call) = node else {
                return true;
            };
            let Some(split) = splits.remove(&address) else {
                return true;
            };
            let Some(Node::Argument(argument)) = call.args.as_mut().and_then(|arguments| arguments.first_mut()) else {
                return true;
            };
            match (argument.expr.as_mut(), split.entity_literal) {
                (Some(Node::ScalarString(literal)), Some(entity_literal)) => {
                    let entity_literal = String::from_utf8_lossy(&entity_literal);
                    if let Some(token) = literal.string_tkn {
                        literal.string_tkn = Some(tokens::with_value(arena, token, &entity_literal));
                    }
                    literal.value = Some(arena.alloc_str(&entity_literal).as_bytes());
                }
                (Some(Node::ExprBinaryConcat(concat)), None) => {
                    argument.expr = concat.left.take();
                }
                _ => return true,
            }
            changed = true;
            let alias_literal = String::from_utf8_lossy(&encode(split.alias.as_bytes(), b'\'')).into_owned();
            let token = tokens::with_trivia(
                arena,
                tokens::token(arena, TokenId::T_CONSTANT_ENCAPSED_STRING, &alias_literal),
                tokens::whitespace(arena, " "),
            );
            let alias = ScalarString {
                string_tkn: Some(token),
                value: Some(arena.alloc_str(&alias_literal).as_bytes()),
                ..Default::default()
            }
            .node(arena);
            if let Some(arguments) = call.args.as_mut() {
                arguments.push(
                    Argument {
                        expr: Some(alias),
                        ..Default::default()
                    }
                    .node(arena),
                );
            }
            let mut separators = Vec::new_in(arena);
            separators.push(tokens::char_token(arena, b','));
            call.separator_tkns = Some(separators);
            true
        });
        changed
    }
}

/// Reads `'Entity alias'` or `Entity::class . ' alias'` into the split.
fn entity_and_alias(expr: &Node<'_>) -> Option<Split> {
    if let Node::ScalarString(_) = expr {
        let value = string_value(expr)?;
        let (entity, alias) = match_entity_alias(std::str::from_utf8(&value).ok()?)?;
        return Some(Split {
            entity_literal: Some(encode(entity.as_bytes(), b'\'')),
            alias: alias.to_string(),
        });
    }
    let Node::ExprBinaryConcat(concat) = expr else {
        return None;
    };
    let Some(Node::ExprClassConstFetch(class_constant)) = concat.left.as_ref() else {
        return None;
    };
    if !identifier_name(class_constant.r#const.as_ref())?.eq_ignore_ascii_case("class") {
        return None;
    }
    let value = string_value(concat.right.as_ref()?)?;
    let alias = match_alias(std::str::from_utf8(&value).ok()?)?;
    Some(Split {
        entity_literal: None,
        alias: alias.to_string(),
    })
}

fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0c)
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// Whether text is an identifier: `[A-Za-z_]\w*`.
fn is_identifier(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes
        .first()
        .is_some_and(|&first| first.is_ascii_alphabetic() || first == b'_')
        && bytes.iter().all(|&byte| is_word(byte))
}

/// Matches `^\s*([A-Za-z_\\][\w\\:]*)\s+([A-Za-z_]\w*)\s*$`.
fn match_entity_alias(value: &str) -> Option<(&str, &str)> {
    let trimmed = value.trim_matches(|character: char| character.is_ascii() && is_space(character as u8));
    let split = trimmed.find(|character: char| character.is_ascii() && is_space(character as u8))?;
    let entity = &trimmed[..split];
    let alias =
        trimmed[split..].trim_start_matches(|character: char| character.is_ascii() && is_space(character as u8));
    let entity_bytes = entity.as_bytes();
    let entity_ok = entity_bytes
        .first()
        .is_some_and(|&first| first.is_ascii_alphabetic() || first == b'_' || first == b'\\')
        && entity_bytes
            .iter()
            .all(|&byte| is_word(byte) || byte == b'\\' || byte == b':');
    (entity_ok && is_identifier(alias)).then_some((entity, alias))
}

/// Matches `^\s+([A-Za-z_]\w*)\s*$`.
fn match_alias(value: &str) -> Option<&str> {
    if !value.as_bytes().first().is_some_and(|&first| is_space(first)) {
        return None;
    }
    let alias = value.trim_matches(|character: char| character.is_ascii() && is_space(character as u8));
    is_identifier(alias).then_some(alias)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::SplitDeleteUpdateAliasArg;
    use rustor_base::classresolver::Registry;
    use rustor_base::testing::{assert_rule, with_root};

    fn assert_applies(source: &str, expected: &str) {
        let mut registry = Registry::new();
        with_root(source, |_, root| registry.collect(root));
        assert_rule(
            &SplitDeleteUpdateAliasArg::with_registry(Arc::new(registry)),
            source,
            expected,
        );
    }

    #[test]
    fn splits_the_alias_out_of_a_string_and_a_class_constant() {
        assert_applies(
            r#"<?php
use Doctrine\ORM\QueryBuilder;
final class Remover
{
    public function run(QueryBuilder $queryBuilder)
    {
        $queryBuilder->delete('App\Entity\User u');
        $queryBuilder->update('User  u ');
        $queryBuilder->update(Remover::class . ' r');
    }
}"#,
            r#"<?php
use Doctrine\ORM\QueryBuilder;
final class Remover
{
    public function run(QueryBuilder $queryBuilder)
    {
        $queryBuilder->delete('App\Entity\User', 'u');
        $queryBuilder->update('User', 'u');
        $queryBuilder->update(Remover::class, 'r');
    }
}"#,
        );
    }

    #[test]
    fn leaves_split_dynamic_and_dbal_calls() {
        let source = r#"<?php
use Doctrine\DBAL\Query\QueryBuilder as DbalQueryBuilder;
use Doctrine\ORM\QueryBuilder;
final class Skip
{
    public function run(QueryBuilder $queryBuilder, DbalQueryBuilder $dbalQueryBuilder, string $entity)
    {
        $queryBuilder->delete('App\Entity\User', 'u');
        $queryBuilder->update('App\Entity\User AS u');
        $queryBuilder->update($entity . ' u');
        $dbalQueryBuilder->delete('users u');
    }
}"#;
        assert_applies(source, source);
    }
}
