//! Turns a `%param%` or `%env(NAME)%` value of an #[Autowire] constructor parameter into the `param:` or `env:`
//! argument Symfony 6.3 added.

use php_parser::ast::{Arena, Argument, IntoNode, Node, ScalarString};
use php_parser::token::TokenId;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{identifier, identifier_name};
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token, set_leading_trivia};
use rustor_base::rule::internal::phpstring;
use rustor_base::rule::internal::symfony::{is_identifier, is_name, space};
use rustor_base::rule::internal::tokens::{self, Trivia};

const AUTOWIRE_ATTRIBUTE: &str = "Symfony\\Component\\DependencyInjection\\Attribute\\Autowire";

/// Turns `#[Autowire('%kernel.debug%')]` into `#[Autowire(param: 'kernel.debug')]` and
/// `#[Autowire('%env(NAME)%')]` into `#[Autowire(env: 'NAME')]` on constructor parameters.
///
/// Unlike Rector, only the value argument converts and the whole string must be the placeholder, so
/// `'prefix%name%'` or a service id keeps its meaning.
pub struct ParamAndEnvAttribute;

impl Rule for ParamAndEnvAttribute {
    fn name(&self) -> &'static str {
        "param-and-env-attribute"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            for statement in class.stmts.iter_mut().flatten() {
                let Node::StmtClassMethod(method) = statement else {
                    continue;
                };
                if !is_identifier(method.name.as_ref(), "__construct") {
                    continue;
                }
                for parameter in method.params.iter_mut().flatten() {
                    let Node::Parameter(parameter) = parameter else {
                        continue;
                    };
                    for group in parameter.attr_groups.iter_mut().flatten() {
                        let Node::AttributeGroup(group) = group else {
                            continue;
                        };
                        for attribute in group.attrs.iter_mut().flatten() {
                            let Node::Attribute(attribute) = attribute else {
                                continue;
                            };
                            let resolved = attribute.name.as_ref().and_then(resolved_name).unwrap_or_default();
                            if is_name(resolved, AUTOWIRE_ATTRIBUTE) {
                                changed |= convert_value(arena, attribute.args.iter_mut().flatten());
                            }
                        }
                    }
                }
            }
            true
        });
        changed
    }
}

fn convert_value<'t, 'a: 't>(arena: &'a Arena, arguments: impl Iterator<Item = &'t mut Node<'a>>) -> bool {
    let mut changed = false;
    for (index, node) in arguments.enumerate() {
        let leading = leading_token(node).and_then(|token| token.free_floating);
        let Node::Argument(argument) = node else {
            continue;
        };
        if !is_value_argument(argument, index) {
            continue;
        }
        let Some(Node::ScalarString(scalar)) = argument.expr.as_ref() else {
            continue;
        };
        let Some((value, _)) = phpstring::decode(scalar.value.unwrap_or_default()) else {
            continue;
        };
        let Ok(value) = String::from_utf8(value) else {
            continue;
        };
        if let Some(name) = environment_name(&value) {
            rename(arena, argument, leading, "env", name);
            changed = true;
        } else if let Some(name) = parameter_name(&value) {
            rename(arena, argument, leading, "param", name);
            changed = true;
        }
    }
    changed
}

/// Reports the first positional or the named value argument.
fn is_value_argument(argument: &Argument<'_>, index: usize) -> bool {
    if argument.name.is_none() {
        return index == 0 && argument.variadic_tkn.is_none();
    }
    identifier_name(argument.name.as_ref()) == Some("value")
}

/// The NAME of `%env(NAME)%`, NAME made of word characters.
fn environment_name(value: &str) -> Option<&str> {
    let name = value.strip_prefix("%env(")?.strip_suffix(")%")?;
    (!name.is_empty() && name.bytes().all(is_word)).then_some(name)
}

/// The name of `%name%`, made of word characters and dots.
fn parameter_name(value: &str) -> Option<&str> {
    let name = value.strip_prefix('%')?.strip_suffix('%')?;
    (!name.is_empty() && name.bytes().all(|byte| is_word(byte) || byte == b'.')).then_some(name)
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn rename<'a>(arena: &'a Arena, argument: &mut Argument<'a>, leading: Trivia<'a>, name: &str, value: &str) {
    let literal = String::from_utf8_lossy(&phpstring::encode(value.as_bytes(), b'\'')).into_owned();
    let mut identifier = identifier(arena, TokenId::T_STRING, name);
    set_leading_trivia(arena, &mut identifier, leading);
    argument.name = Some(identifier);
    argument.colon_tkn = Some(tokens::char_token(arena, b':'));
    let string_token = tokens::token(arena, TokenId::T_CONSTANT_ENCAPSED_STRING, &literal);
    argument.expr = Some(
        ScalarString {
            string_tkn: Some(tokens::with_trivia(arena, string_token, space(arena))),
            value: string_token.value,
            ..Default::default()
        }
        .node(arena),
    );
}

#[cfg(test)]
mod tests {
    use super::ParamAndEnvAttribute;
    use rustor_base::testing::assert_rule;

    #[test]
    fn converts_a_parameter_and_an_environment_variable() {
        assert_rule(
            &ParamAndEnvAttribute,
            "<?php
use Symfony\\Component\\DependencyInjection\\Attribute\\Autowire;

final class SimpleConvert
{
    public function __construct(
        #[Autowire('%kernel.debug%')]
        bool $debugMode,

        #[Autowire(value: '%env(SOME_ENV_VAR)%')]
        string $senderName,
    ) {
    }
}",
            "<?php
use Symfony\\Component\\DependencyInjection\\Attribute\\Autowire;

final class SimpleConvert
{
    public function __construct(
        #[Autowire(param: 'kernel.debug')]
        bool $debugMode,

        #[Autowire(env: 'SOME_ENV_VAR')]
        string $senderName,
    ) {
    }
}",
        );
    }

    #[test]
    fn leaves_an_already_converted_argument_untouched() {
        let source = "<?php
use Symfony\\Component\\DependencyInjection\\Attribute\\Autowire;

final class SkipAlreadyConverted
{
    public function __construct(
        #[Autowire(param: '%kernel.debug%')]
        bool $debugMode,
    ) {
    }
}";
        assert_rule(&ParamAndEnvAttribute, source, source);
    }

    #[test]
    fn leaves_a_placeholder_inside_a_longer_string_untouched() {
        let source = "<?php
use Symfony\\Component\\DependencyInjection\\Attribute\\Autowire;

final class SkipPrefixed
{
    public function __construct(
        #[Autowire('prefix%kernel.debug%')]
        string $value,
        #[Autowire('%kernel_ebug')]
        bool $debugMode,
    ) {
    }
}";
        assert_rule(&ParamAndEnvAttribute, source, source);
    }
}
