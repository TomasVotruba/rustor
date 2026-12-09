//! Reads a YAML file before parsing it - port of Rector's ParseFileRector.

use php_parser::ast::{Arena, Argument, ExprFunctionCall, IntoNode, Name, Node, Vec as ArenaVec};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{move_leading_trivia, name_part};
use rustor_base::rule::internal::nodewalk::{inspect_mut, set_leading_trivia, token_text};
use rustor_base::rule::internal::symfony::{is_class_name, is_identifier, positional_argument_mut};
use rustor_base::rule::internal::tokens;

/// Wraps the argument of `Yaml::parse()` in `file_get_contents()` when it reads as a file path: a string ending in
/// .yml or .yaml, or an expression ending in `File` like `$configFile`.
///
/// Rector also follows the constant string value PHPStan infers; rustor reads only the written expression.
pub struct ParseFile;

impl Rule for ParseFile {
    fn name(&self) -> &'static str {
        "symfony-parse-file"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::ExprStaticCall(call) = node else {
                return true;
            };
            if !is_identifier(call.call.as_ref(), "parse")
                || !call
                    .class
                    .as_ref()
                    .is_some_and(|class| is_class_name(class, "Symfony\\Component\\Yaml\\Yaml"))
            {
                return true;
            }
            let Some(argument) = positional_argument_mut(call.args.as_deref_mut().unwrap_or_default(), 0) else {
                return true;
            };
            let Some(path) = argument.expr.take() else {
                return true;
            };
            let text = token_text(&path);
            if !is_yaml_path(&text) && !text.ends_with("File") {
                argument.expr = Some(path);
                return true;
            }
            argument.expr = Some(file_get_contents(arena, path));
            changed = true;
            true
        });
        changed
    }
}

/// Whether the text ends in `.yml` or `.yaml` followed by a closing quote.
fn is_yaml_path(text: &str) -> bool {
    let Some(unquoted) = text.strip_suffix('\'').or_else(|| text.strip_suffix('"')) else {
        return false;
    };
    unquoted.ends_with(".yml") || unquoted.ends_with(".yaml")
}

/// Builds `file_get_contents(path)`, taking over the leading trivia of path.
fn file_get_contents<'a>(arena: &'a Arena, mut path: Node<'a>) -> Node<'a> {
    let mut parts = ArenaVec::new_in(arena);
    parts.push(name_part(arena, "file_get_contents", None));
    let mut function = Name {
        parts: Some(parts),
        ..Default::default()
    }
    .node(arena);
    move_leading_trivia(arena, &path, &mut function);
    set_leading_trivia(arena, &mut path, None);
    let mut arguments = ArenaVec::new_in(arena);
    arguments.push(
        Argument {
            expr: Some(path),
            ..Default::default()
        }
        .node(arena),
    );
    ExprFunctionCall {
        function: Some(function),
        open_parenthesis_tkn: Some(tokens::char_token(arena, b'(')),
        args: Some(arguments),
        close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
        ..Default::default()
    }
    .node(arena)
}

#[cfg(test)]
mod tests {
    use super::ParseFile;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&ParseFile, source, expected);
    }

    #[test]
    fn reads_a_yaml_path_before_parsing_it() {
        check(
            r#"<?php
use Symfony\Component\Yaml\Yaml;
$config = Yaml::parse('config.yml');
$config = Yaml::parse(__DIR__ . "/config.yaml");"#,
            r#"<?php
use Symfony\Component\Yaml\Yaml;
$config = Yaml::parse(file_get_contents('config.yml'));
$config = Yaml::parse(file_get_contents(__DIR__ . "/config.yaml"));"#,
        );
    }

    #[test]
    fn reads_a_variable_named_like_a_file() {
        check(
            r#"<?php
use Symfony\Component\Yaml\Yaml;
function load($configFile) {
    return Yaml::parse($configFile);
}"#,
            r#"<?php
use Symfony\Component\Yaml\Yaml;
function load($configFile) {
    return Yaml::parse(file_get_contents($configFile));
}"#,
        );
    }

    #[test]
    fn skips_yaml_content() {
        check(
            r#"<?php
use Symfony\Component\Yaml\Yaml;
$config = Yaml::parse("key: value");
$config = Yaml::parse($content);"#,
            r#"<?php
use Symfony\Component\Yaml\Yaml;
$config = Yaml::parse("key: value");
$config = Yaml::parse($content);"#,
        );
    }

    #[test]
    fn skips_another_class() {
        check(
            r#"<?php
use App\Yaml;
$config = Yaml::parse('config.yml');"#,
            r#"<?php
use App\Yaml;
$config = Yaml::parse('config.yml');"#,
        );
    }
}
