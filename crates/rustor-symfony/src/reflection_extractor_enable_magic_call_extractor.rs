//! Replaces the "enable_magic_call_extraction" context option of ReflectionExtractor, which Symfony 5.2 deprecated,
//! with "enable_magic_methods_extraction" flags.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{ExprArray, Node};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodeutil::{identifier_name, move_leading_trivia};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::phpstring;
use rustor_base::rule::internal::symfony::{bool_constant, is_instance_of, magic_flags};
use rustor_base::rule::internal::tokens;

const REFLECTION_EXTRACTOR_CLASS: &str = "Symfony\\Component\\PropertyInfo\\Extractor\\ReflectionExtractor";
const OLD_OPTION_NAME: &[u8] = b"enable_magic_call_extraction";
const NEW_OPTION_NAME: &str = "enable_magic_methods_extraction";

/// Turns the `'enable_magic_call_extraction' => true` option of a getReadInfo()/getWriteInfo() call into
/// `'enable_magic_methods_extraction' => MAGIC_CALL | MAGIC_GET | MAGIC_SET`, a false into MAGIC_GET | MAGIC_SET.
///
/// Only a receiver proven a ReflectionExtractor and a true/false option value change; the option keeps its place in
/// the array.
#[derive(Default)]
pub struct ReflectionExtractorEnableMagicCallExtractor {
    class_registry: Option<Arc<Registry>>,
}

impl ReflectionExtractorEnableMagicCallExtractor {
    /// Proves receivers through project classes.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        ReflectionExtractorEnableMagicCallExtractor {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for ReflectionExtractorEnableMagicCallExtractor {
    fn name(&self) -> &'static str {
        "reflection-extractor-enable-magic-call-extractor"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut items = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                let arguments = call.args.as_deref().unwrap_or_default();
                if arguments.len() < 3 {
                    return;
                }
                let Some(name) = identifier_name(call.method.as_ref()) else {
                    return;
                };
                if !name.eq_ignore_ascii_case("getReadInfo") && !name.eq_ignore_ascii_case("getWriteInfo") {
                    return;
                }
                let Node::Argument(argument) = &arguments[2] else {
                    return;
                };
                let Some(Node::ExprArray(options)) = argument.expr.as_ref() else {
                    return;
                };
                if let Some(item) = option_item(options)
                    && call.var.as_ref().is_some_and(|receiver| {
                        is_instance_of(&resolver, receiver, scope, &[REFLECTION_EXTRACTOR_CLASS])
                    })
                {
                    items.insert(node_address(item));
                }
            });
        }
        if items.is_empty() {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if !items.contains(&node_address(node)) {
                return true;
            }
            let Node::ExprArrayItem(item) = node else {
                return true;
            };
            let Some(value) = item.val.as_mut() else {
                return true;
            };
            let magic_call = bool_constant(value).unwrap_or_default();
            let Some(mut flags) = magic_flags(arena, REFLECTION_EXTRACTOR_CLASS, magic_call) else {
                return true;
            };
            changed = true;
            if let Some(Node::ScalarString(key)) = item.key.as_mut()
                && let Some(token) = key.string_tkn
            {
                let quote = char::from(key.value.unwrap_or_default().first().copied().unwrap_or(b'\''));
                let renamed = format!("{quote}{NEW_OPTION_NAME}{quote}");
                key.value = Some(arena.alloc_str(&renamed).as_bytes());
                key.string_tkn = Some(tokens::with_value(arena, token, &renamed));
            }
            move_leading_trivia(arena, value, &mut flags);
            *value = flags;
            true
        });
        changed
    }
}

/// The single old option item holding a true/false value, in an array not setting the new option yet.
fn option_item<'t, 'a>(options: &'t ExprArray<'a>) -> Option<&'t Node<'a>> {
    let mut found = None;
    for item_node in options.items.iter().flatten() {
        let Node::ExprArrayItem(item) = item_node else {
            continue;
        };
        let Some(Node::ScalarString(key)) = item.key.as_ref() else {
            continue;
        };
        if key.string_tkn.is_none() {
            continue;
        }
        let decoded = phpstring::decode(key.value.unwrap_or_default());
        if decoded
            .as_ref()
            .is_some_and(|(value, _)| value == NEW_OPTION_NAME.as_bytes())
        {
            return None;
        }
        if !decoded.is_some_and(|(value, _)| value == OLD_OPTION_NAME) {
            continue;
        }
        if found.is_some() {
            return None;
        }
        bool_constant(item.val.as_ref()?)?;
        found = Some(item_node);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::ReflectionExtractorEnableMagicCallExtractor;
    use rustor_base::testing::assert_rule;

    #[test]
    fn replaces_a_false_option() {
        assert_rule(
            &ReflectionExtractorEnableMagicCallExtractor::default(),
            "<?php
use Symfony\\Component\\PropertyInfo\\Extractor\\ReflectionExtractor;
function run() {
    $reflectionExtractor = new ReflectionExtractor();
    $readInfo = $reflectionExtractor->getReadInfo(Dummy::class, 'bar', [
        'enable_magic_call_extraction' => false,
    ]);
}",
            "<?php
use Symfony\\Component\\PropertyInfo\\Extractor\\ReflectionExtractor;
function run() {
    $reflectionExtractor = new ReflectionExtractor();
    $readInfo = $reflectionExtractor->getReadInfo(Dummy::class, 'bar', [
        'enable_magic_methods_extraction' => \\Symfony\\Component\\PropertyInfo\\Extractor\\ReflectionExtractor::MAGIC_GET | \\Symfony\\Component\\PropertyInfo\\Extractor\\ReflectionExtractor::MAGIC_SET,
    ]);
}",
        );
    }

    #[test]
    fn replaces_a_true_option() {
        assert_rule(
            &ReflectionExtractorEnableMagicCallExtractor::default(),
            "<?php
use Symfony\\Component\\PropertyInfo\\Extractor\\ReflectionExtractor;
function run(ReflectionExtractor $reflectionExtractor) {
    $writeInfo = $reflectionExtractor->getWriteInfo(Dummy::class, 'bar', ['enable_magic_call_extraction' => true]);
}",
            "<?php
use Symfony\\Component\\PropertyInfo\\Extractor\\ReflectionExtractor;
function run(ReflectionExtractor $reflectionExtractor) {
    $writeInfo = $reflectionExtractor->getWriteInfo(Dummy::class, 'bar', ['enable_magic_methods_extraction' => \\Symfony\\Component\\PropertyInfo\\Extractor\\ReflectionExtractor::MAGIC_CALL | \\Symfony\\Component\\PropertyInfo\\Extractor\\ReflectionExtractor::MAGIC_GET | \\Symfony\\Component\\PropertyInfo\\Extractor\\ReflectionExtractor::MAGIC_SET]);
}",
        );
    }

    #[test]
    fn leaves_no_options_a_variable_value_and_an_unproven_receiver_untouched() {
        let source = "<?php
use Symfony\\Component\\PropertyInfo\\Extractor\\ReflectionExtractor;
function run(ReflectionExtractor $reflectionExtractor, $other, $value) {
    $first = $reflectionExtractor->getReadInfo(Dummy::class, 'bar');
    $second = $reflectionExtractor->getReadInfo(Dummy::class, 'bar', ['enable_magic_call_extraction' => $value]);
    $third = $other->getReadInfo(Dummy::class, 'bar', ['enable_magic_call_extraction' => true]);
}";
        assert_rule(&ReflectionExtractorEnableMagicCallExtractor::default(), source, source);
    }
}
