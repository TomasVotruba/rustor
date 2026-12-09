//! Turns the boolean flag arguments of Yaml::parse() and Yaml::dump() into the Yaml flag constants Symfony 3.1
//! introduced.

use php_parser::ast::{ExprStaticCall, Node};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::positional_arguments;
use rustor_base::rule::internal::nodeutil::{identifier_name, is_boolean_constant, text};
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token};
use rustor_base::rule::internal::paramremove::remove_items;
use rustor_base::rule::internal::snippet::parse_expression;
use rustor_base::rule::internal::symfony::{is_class_name, set_leading};

const YAML_CLASS: &str = "Symfony\\Component\\Yaml\\Yaml";

/// Replaces the booleans starting at the flag position, all of them equal to before, with the after expression.
struct Transform {
    before: &'static [bool],
    /// A transform of the flag argument alone, which keeps any arguments after it.
    scalar: bool,
    after: &'static str,
}

/// The flag position of a method and its transforms, tried in order.
fn method(name: &str) -> Option<(usize, &'static [Transform])> {
    const PARSE: &[Transform] = &[
        Transform {
            before: &[false, false, true],
            scalar: false,
            after: "\\Symfony\\Component\\Yaml\\Yaml::PARSE_OBJECT_FOR_MAP",
        },
        Transform {
            before: &[false, true],
            scalar: false,
            after: "\\Symfony\\Component\\Yaml\\Yaml::PARSE_OBJECT",
        },
        Transform {
            before: &[true],
            scalar: true,
            after: "\\Symfony\\Component\\Yaml\\Yaml::PARSE_EXCEPTION_ON_INVALID_TYPE",
        },
        Transform {
            before: &[false],
            scalar: true,
            after: "0",
        },
    ];
    const DUMP: &[Transform] = &[
        Transform {
            before: &[false, true],
            scalar: false,
            after: "\\Symfony\\Component\\Yaml\\Yaml::DUMP_OBJECT",
        },
        Transform {
            before: &[true],
            scalar: true,
            after: "\\Symfony\\Component\\Yaml\\Yaml::DUMP_EXCEPTION_ON_INVALID_TYPE",
        },
    ];
    match name.to_ascii_lowercase().as_str() {
        "parse" => Some((1, PARSE)),
        "dump" => Some((3, DUMP)),
        _ => None,
    }
}

/// Turns `Yaml::parse($yaml, false, true)` into `Yaml::parse($yaml, \Symfony\Component\Yaml\Yaml::PARSE_OBJECT)`,
/// and the like for the other parse() and dump() flags.
pub struct YamlFlagsToConstant;

impl Rule for YamlFlagsToConstant {
    fn name(&self) -> &'static str {
        "yaml-flags-to-constant"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::ExprStaticCall(call) = node else {
                return true;
            };
            if !call
                .class
                .as_ref()
                .is_some_and(|class| is_class_name(class, YAML_CLASS))
            {
                return true;
            }
            let Some((position, transforms)) = identifier_name(call.call.as_ref()).and_then(method) else {
                return true;
            };
            for candidate in transforms {
                if apply(arena, call, position, candidate) {
                    changed = true;
                    break;
                }
            }
            true
        });
        changed
    }
}

fn apply<'a>(
    arena: &'a php_parser::ast::Arena,
    call: &mut ExprStaticCall<'a>,
    position: usize,
    candidate: &Transform,
) -> bool {
    let arguments = call.args.as_deref().unwrap_or_default();
    if booleans(arguments, position, candidate.before.len()).as_deref() != Some(candidate.before) {
        return false;
    }
    let Some(mut after) = parse_expression(arena, candidate.after) else {
        return false;
    };
    let Some(Node::Argument(flag)) = call.args.as_mut().and_then(|arguments| arguments.get_mut(position)) else {
        return false;
    };
    if let Some(leading) = flag.expr.as_ref().and_then(leading_token) {
        set_leading(arena, &mut after, leading.free_floating);
    }
    flag.expr = Some(after);
    if candidate.scalar {
        return true;
    }
    let drop: Vec<usize> = (position + 1..position + candidate.before.len()).collect();
    remove_items(
        arena,
        &mut call.args,
        &mut call.separator_tkns,
        &mut call.close_parenthesis_tkn,
        &drop,
    );
    true
}

/// The true/false literals of the count positional arguments starting at position.
fn booleans(arguments: &[Node<'_>], position: usize, count: usize) -> Option<Vec<bool>> {
    let window = arguments.get(position..position + count)?;
    positional_arguments(window)?
        .into_iter()
        .map(|argument| {
            let Some(Node::ExprConstFetch(constant)) = argument.expr.as_ref() else {
                return None;
            };
            if !is_boolean_constant(constant) {
                return None;
            }
            let Some(Node::Name(name)) = constant.r#const.as_ref() else {
                return None;
            };
            let Some(Node::NamePart(part)) = name.parts.as_deref().and_then(<[Node<'_>]>::first) else {
                return None;
            };
            Some(text(part.value).eq_ignore_ascii_case("true"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::YamlFlagsToConstant;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&YamlFlagsToConstant, source, expected);
    }

    #[test]
    fn turns_parse_flags_into_constants() {
        check(
            r#"<?php
use Symfony\Component\Yaml\Yaml;
$objectForMap = Yaml::parse($yaml, false, false, true);
$object = Yaml::parse($yaml, false, true);
$exception = Yaml::parse($yaml, true);
$none = Yaml::parse($yaml, false);"#,
            r#"<?php
use Symfony\Component\Yaml\Yaml;
$objectForMap = Yaml::parse($yaml, \Symfony\Component\Yaml\Yaml::PARSE_OBJECT_FOR_MAP);
$object = Yaml::parse($yaml, \Symfony\Component\Yaml\Yaml::PARSE_OBJECT);
$exception = Yaml::parse($yaml, \Symfony\Component\Yaml\Yaml::PARSE_EXCEPTION_ON_INVALID_TYPE);
$none = Yaml::parse($yaml, 0);"#,
        );
    }

    #[test]
    fn turns_dump_flags_into_constants() {
        check(
            r#"<?php
use Symfony\Component\Yaml\Yaml;
$object = Yaml::dump($data, 2, 4, false, true);
$exception = Yaml::dump($data, 2, 4, true);"#,
            r#"<?php
use Symfony\Component\Yaml\Yaml;
$object = Yaml::dump($data, 2, 4, \Symfony\Component\Yaml\Yaml::DUMP_OBJECT);
$exception = Yaml::dump($data, 2, 4, \Symfony\Component\Yaml\Yaml::DUMP_EXCEPTION_ON_INVALID_TYPE);"#,
        );
    }

    #[test]
    fn leaves_a_call_without_flags_untouched() {
        let source = r#"<?php
use Symfony\Component\Yaml\Yaml;
return Yaml::parse($yaml);"#;
        check(source, source);
    }

    #[test]
    fn leaves_a_named_or_non_literal_flag_untouched() {
        let source = r#"<?php
use Symfony\Component\Yaml\Yaml;
Yaml::parse($yaml, flags: true);
Yaml::parse($yaml, $flag);"#;
        check(source, source);
    }
}
