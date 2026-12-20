//! Removes the CsvEncoder escape char context option and the CsvEncoderContextBuilder::withEscapeChar() call Symfony
//! 7.2 deprecated - port of Rector's RemoveCsvEncoderEscapeCharRector.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::Node;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodeutil::{identifier_name, name_text, text};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::paramremove::remove_items;
use rustor_base::rule::internal::phpstring;
use rustor_base::rule::internal::scope::{self, Scope};
use rustor_base::rule::internal::symfony::{
    is_identifier, is_name, is_receiver_instance_of, is_subtype, remove_fluent_calls,
};
use rustor_base::rule::internal::types::Types;

const CSV_ENCODER_CLASS: &str = "Symfony\\Component\\Serializer\\Encoder\\CsvEncoder";
const CONTEXT_BUILDER_CLASS: &str = "Symfony\\Component\\Serializer\\Context\\Encoder\\CsvEncoderContextBuilder";

/// Drops the `'csv_escape_char'` and `CsvEncoder::ESCAPE_CHAR_KEY` items of an array, and the `->withEscapeChar()`
/// call of a CsvEncoderContextBuilder: the builder is immutable, so a standalone call does nothing and goes with its
/// statement.
#[derive(Default)]
pub struct RemoveCsvEncoderEscapeChar {
    class_registry: Option<Arc<Registry>>,
    collector: Option<Arc<Collector>>,
}

impl RemoveCsvEncoderEscapeChar {
    /// Proves the builder and the CsvEncoder subclasses through the scanned classes and method return types.
    pub fn with_collector(class_registry: Arc<Registry>, collector: Arc<Collector>) -> Self {
        RemoveCsvEncoderEscapeChar {
            class_registry: Some(class_registry),
            collector: Some(collector),
        }
    }
}

impl Rule for RemoveCsvEncoderEscapeChar {
    fn name(&self) -> &'static str {
        "remove-csv-encoder-escape-char"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut picked = HashSet::new();
        let mut arrays: HashMap<usize, Vec<usize>> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = context.object_types(tree, self.class_registry.as_deref());
            scope::walk(tree, &mut |node, scope| match node {
                Node::ExprMethodCall(call) => {
                    if !is_identifier(call.method.as_ref(), "withEscapeChar") {
                        return;
                    }
                    if call.var.as_ref().is_some_and(|receiver| {
                        is_receiver_instance_of(
                            &resolver,
                            self.collector.as_deref(),
                            builder_root(receiver),
                            scope,
                            &[CONTEXT_BUILDER_CLASS],
                        )
                    }) {
                        picked.insert(node_address(node));
                    }
                }
                Node::ExprArray(array) => {
                    let drop: Vec<usize> = array
                        .items
                        .iter()
                        .flatten()
                        .enumerate()
                        .filter(|(_, item)| {
                            matches!(item, Node::ExprArrayItem(item)
                                if item.key.as_ref().is_some_and(|key| is_escape_char_key(&resolver, key, scope)))
                        })
                        .map(|(index, _)| index)
                        .collect();
                    if !drop.is_empty() {
                        arrays.insert(node_address(node), drop);
                    }
                }
                _ => {}
            });
        }
        if !arrays.is_empty() {
            inspect_mut(root, &mut |node| {
                if let Some(drop) = arrays.get(&node_address(node))
                    && let Node::ExprArray(array) = node
                {
                    remove_items(
                        arena,
                        &mut array.items,
                        &mut array.separator_tkns,
                        &mut array.close_bracket_tkn,
                        drop,
                    );
                }
                true
            });
        }
        let changed = !arrays.is_empty() || !picked.is_empty();
        remove_fluent_calls(arena, root, &picked);
        changed
    }
}

/// Steps down a chain of `with*()` calls, each of which returns a new builder of the same class:
/// CsvEncoderContextBuilder sits in vendor/, so its return types are never scanned.
fn builder_root<'t, 'a>(receiver: &'t Node<'a>) -> &'t Node<'a> {
    let mut receiver = receiver;
    loop {
        let Node::ExprMethodCall(call) = receiver else {
            return receiver;
        };
        let Some(name) = identifier_name(call.method.as_ref()) else {
            return receiver;
        };
        if !name.to_lowercase().starts_with("with") {
            return receiver;
        }
        let Some(inner) = call.var.as_ref() else {
            return receiver;
        };
        receiver = inner;
    }
}

fn is_escape_char_key<'t, 'a>(resolver: &Types<'_>, key: &Node<'_>, scope: &Scope<'t, 'a>) -> bool {
    match key {
        Node::ScalarString(literal) => {
            phpstring::decode(literal.value.unwrap_or_default()).is_some_and(|(value, _)| value == b"csv_escape_char")
        }
        Node::ExprClassConstFetch(fetch) => {
            if identifier_name(fetch.r#const.as_ref()) != Some("ESCAPE_CHAR_KEY") {
                return false;
            }
            let Some(class) = fetch.class.as_ref() else {
                return false;
            };
            if is_name(resolved_name(class).unwrap_or_default(), CSV_ENCODER_CLASS) {
                return true;
            }
            // self:: or static:: inside a CsvEncoder subclass
            let class_name = match class {
                Node::Name(_) => name_text(class),
                Node::Identifier(identifier) => text(identifier.value).to_string(),
                _ => String::new(),
            };
            if !class_name.eq_ignore_ascii_case("self") && !class_name.eq_ignore_ascii_case("static") {
                return false;
            }
            resolver
                .class_types(class, scope)
                .is_some_and(|owners| owners.len() == 1 && is_subtype(resolver, &owners[0], CSV_ENCODER_CLASS))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::RemoveCsvEncoderEscapeChar;
    use rustor_base::testing::assert_rule;

    #[test]
    fn removes_the_escape_char_context_keys() {
        assert_rule(
            &RemoveCsvEncoderEscapeChar::default(),
            "<?php
use Symfony\\Component\\Serializer\\Encoder\\CsvEncoder;
$encoder->encode($data, 'csv', [
    CsvEncoder::ESCAPE_CHAR_KEY => '\\\\',
    CsvEncoder::DELIMITER_KEY => ';',
]);
$defaultContext = ['csv_escape_char' => '\\\\', 'csv_delimiter' => ';'];",
            "<?php
use Symfony\\Component\\Serializer\\Encoder\\CsvEncoder;
$encoder->encode($data, 'csv', [
    CsvEncoder::DELIMITER_KEY => ';',
]);
$defaultContext = ['csv_delimiter' => ';'];",
        );
    }

    #[test]
    fn removes_the_self_key_in_a_subclass_only() {
        assert_rule(
            &RemoveCsvEncoderEscapeChar::default(),
            "<?php
use Symfony\\Component\\Serializer\\Encoder\\CsvEncoder;
final class SomeEncoder extends CsvEncoder
{
    public function getContext(): array
    {
        return [self::ESCAPE_CHAR_KEY => '\\\\', static::ESCAPE_CHAR_KEY => '\\\\', self::DELIMITER_KEY => ';'];
    }
}
final class OtherClass
{
    public const ESCAPE_CHAR_KEY = 'escape';

    public function getContext(): array
    {
        return [self::ESCAPE_CHAR_KEY => '\\\\'];
    }
}",
            "<?php
use Symfony\\Component\\Serializer\\Encoder\\CsvEncoder;
final class SomeEncoder extends CsvEncoder
{
    public function getContext(): array
    {
        return [self::DELIMITER_KEY => ';'];
    }
}
final class OtherClass
{
    public const ESCAPE_CHAR_KEY = 'escape';

    public function getContext(): array
    {
        return [self::ESCAPE_CHAR_KEY => '\\\\'];
    }
}",
        );
    }

    #[test]
    fn removes_the_builder_call() {
        assert_rule(
            &RemoveCsvEncoderEscapeChar::default(),
            "<?php
use Symfony\\Component\\Serializer\\Context\\Encoder\\CsvEncoderContextBuilder;
function run(CsvEncoderContextBuilder $builder): array {
    $builder->withEscapeChar('\\\\');
    return (new CsvEncoderContextBuilder())
        ->withDelimiter(';')
        ->withEscapeChar('\\\\')
        ->toArray();
}",
            "<?php
use Symfony\\Component\\Serializer\\Context\\Encoder\\CsvEncoderContextBuilder;
function run(CsvEncoderContextBuilder $builder): array {
    return (new CsvEncoderContextBuilder())
        ->withDelimiter(';')
        ->toArray();
}",
        );
    }
}
