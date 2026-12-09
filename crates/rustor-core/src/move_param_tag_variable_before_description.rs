//! Repairs a `@param` line whose description sits between the type and the
//! variable, which PHPStan cannot parse: `@param string Given Name $name`
//! becomes `@param string $name Given Name`. The line changes only when its
//! last word is a parameter no other `@param` line documents.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Arena, Node};
use php_parser::token::Token;
use php_parser::visitor::walk_mut::walk_mut;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::{
    comment_index, function_leading_token_mut, method_leading_token_mut, parse_param_line, update,
};
use rustor_base::rule::internal::nodeutil::{identifier_name, text};

/// Moves the trailing `@param` variable in front of its description.
pub struct MoveParamTagVariableBeforeDescription;

impl Rule for MoveParamTagVariableBeforeDescription {
    fn name(&self) -> &'static str {
        "move-param-tag-variable-before-description"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        walk_mut(root, &mut |node| match node {
            Node::StmtClassMethod(method) => {
                if method.attr_groups.as_ref().is_some_and(|groups| !groups.is_empty()) {
                    return;
                }
                let names = parameter_names(method.params.as_deref().unwrap_or_default());
                changed |= move_variables(arena, method_leading_token_mut(method), &names);
            }
            Node::StmtFunction(function) => {
                let names = parameter_names(function.params.as_deref().unwrap_or_default());
                changed |= move_variables(arena, function_leading_token_mut(function), &names);
            }
            _ => {}
        });
        changed
    }
}

/// Returns whether the docblock was rewritten.
fn move_variables<'a>(arena: &'a Arena, carrier: Option<&mut &'a Token<'a>>, names: &HashSet<String>) -> bool {
    let Some(carrier) = carrier else {
        return false;
    };
    let free_floating = carrier.free_floating.unwrap_or_default();
    let Some(doc_index) = comment_index(free_floating) else {
        return false;
    };
    let comment = text(free_floating[doc_index].value);
    let Some(new_value) = move_variables_before_description(comment, names) else {
        return false;
    };
    update(arena, carrier, doc_index, &new_value);
    true
}

/// Rewrites every `@param <type> <description> $name` line to
/// `@param <type> $name <description>`, or none when nothing changed.
fn move_variables_before_description(comment: &str, names: &HashSet<String>) -> Option<String> {
    let mut lines: Vec<String> = comment.split('\n').map(str::to_string).collect();

    let mut documented_count: HashMap<String, usize> = HashMap::new();
    for line in &lines {
        if let Some(param) = parse_param_line(line) {
            *documented_count.entry(param.name).or_default() += 1;
        }
    }

    let mut changed = false;
    for line in &mut lines {
        let Some(parts) = match_trailing_variable(line) else {
            continue;
        };
        if !names.contains(parts.variable) || documented_count.get(parts.variable) != Some(&1) {
            continue;
        }
        if !is_complete_type(parts.type_text) {
            continue;
        }
        *line = format!(
            "{}{} {} {}{}",
            parts.prefix, parts.type_text, parts.variable, parts.description, parts.suffix
        );
        changed = true;
    }

    changed.then(|| lines.join("\n"))
}

/// The pieces of a `@param <type> <description> $name` line.
struct TrailingVariableLine<'l> {
    prefix: &'l str,
    type_text: &'l str,
    description: &'l str,
    variable: &'l str,
    suffix: &'l str,
}

fn is_space(character: char) -> bool {
    matches!(character, ' ' | '\t' | '\n' | '\r' | '\x0C')
}

/// Matches `^(\s*(?:/\*\*|\*)?\s*@param\s+)([^\s$]\S*)\s+([^\s$|&<{(\[][^$]*?)\s+(\$\w+)(\s*(?:\*/)?\s*)$`.
/// The description holds no `$`, so the trailing variable is the line's only
/// one, and cannot open with a bracket: `array <string,mixed> $keys` is a
/// generic type split by a space.
fn match_trailing_variable(line: &str) -> Option<TrailingVariableLine<'_>> {
    let mut rest = line.trim_start_matches(is_space);
    rest = rest
        .strip_prefix("/**")
        .or_else(|| rest.strip_prefix('*'))
        .unwrap_or(rest);
    rest = rest.trim_start_matches(is_space).strip_prefix("@param")?;
    let after_tag = rest.trim_start_matches(is_space);
    if after_tag.len() == rest.len() {
        return None;
    }
    let prefix = &line[..line.len() - after_tag.len()];

    let type_end = after_tag.find(is_space)?;
    let type_text = &after_tag[..type_end];
    if type_text.is_empty() || type_text.starts_with('$') {
        return None;
    }
    let after_type = after_tag[type_end..].trim_start_matches(is_space);

    let dollar = after_type.find('$')?;
    let description_and_space = &after_type[..dollar];
    let description = description_and_space.trim_end_matches(is_space);
    if description.is_empty() || description.len() == description_and_space.len() {
        return None;
    }
    if description.starts_with(['|', '&', '<', '{', '(', '[']) {
        return None;
    }

    let after_dollar = &after_type[dollar + 1..];
    let word_end = after_dollar
        .find(|character: char| !(character.is_ascii_alphanumeric() || character == '_'))
        .unwrap_or(after_dollar.len());
    if word_end == 0 {
        return None;
    }
    let variable = &after_type[dollar..dollar + 1 + word_end];
    let suffix = &after_dollar[word_end..];
    let tail = suffix.trim_start_matches(is_space);
    let tail = tail.strip_prefix("*/").unwrap_or(tail);
    if !tail.trim_start_matches(is_space).is_empty() {
        return None;
    }

    Some(TrailingVariableLine {
        prefix,
        type_text,
        description,
        variable,
        suffix,
    })
}

/// Whether the type closes every bracket it opens and does not end in a
/// character that joins it to the next word.
fn is_complete_type(type_text: &str) -> bool {
    if type_text.ends_with([':', ',', '|', '&']) {
        return false;
    }
    let mut depth = 0i32;
    for character in type_text.chars() {
        match character {
            '{' | '<' | '(' | '[' => depth += 1,
            '}' | '>' | ')' | ']' => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            _ => {}
        }
    }
    depth == 0
}

/// The parameters' variable names, each with its leading `$`.
fn parameter_names(params: &[Node<'_>]) -> HashSet<String> {
    params
        .iter()
        .filter_map(|param| match param {
            Node::Parameter(parameter) => match &parameter.var {
                Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()),
                _ => None,
            },
            _ => None,
        })
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn moves_the_trailing_variable_in_front_of_the_description() {
        assert_rule(
            &MoveParamTagVariableBeforeDescription,
            "<?php\nclass Service\n{\n    /**\n     * @param string Given Name (mandatory) $name\n     * @param bool 0 = NO mail sending 1 = send mail $send_mail\n     */\n    public function register($name, $send_mail)\n    {\n    }\n}",
            "<?php\nclass Service\n{\n    /**\n     * @param string $name Given Name (mandatory)\n     * @param bool $send_mail 0 = NO mail sending 1 = send mail\n     */\n    public function register($name, $send_mail)\n    {\n    }\n}",
        );
    }

    #[test]
    fn moves_the_variable_in_a_single_line_docblock_of_a_function() {
        assert_rule(
            &MoveParamTagVariableBeforeDescription,
            "<?php\n/** @param int number of rooms $count */\nfunction book($count)\n{\n}",
            "<?php\n/** @param int $count number of rooms */\nfunction book($count)\n{\n}",
        );
    }

    #[test]
    fn leaves_a_generic_type_split_from_its_base_by_a_space_untouched() {
        let source = "<?php\nclass Service\n{\n    /**\n     * @param array <string,mixed> $keys\n     * @param array {id: int} $row\n     */\n    public function save($keys, $row)\n    {\n    }\n}";
        assert_rule(&MoveParamTagVariableBeforeDescription, source, source);
    }

    #[test]
    fn leaves_a_well_formed_param_tag_untouched() {
        let source = "<?php\nclass Service\n{\n    /**\n     * @param ?TwigTemplate $template the template to render\n     */\n    public function render($template)\n    {\n    }\n}";
        assert_rule(&MoveParamTagVariableBeforeDescription, source, source);
    }

    #[test]
    fn leaves_a_trailing_variable_that_is_no_parameter() {
        let source = "<?php\nclass Service\n{\n    /**\n     * @param string Given Name $other\n     */\n    public function register($name)\n    {\n    }\n}";
        assert_rule(&MoveParamTagVariableBeforeDescription, source, source);
    }

    #[test]
    fn leaves_a_variable_another_param_tag_already_documents() {
        let source = "<?php\nclass Service\n{\n    /**\n     * @param string $name\n     * @param string Given Name $name\n     */\n    public function register($name)\n    {\n    }\n}";
        assert_rule(&MoveParamTagVariableBeforeDescription, source, source);
    }

    #[test]
    fn leaves_a_type_spread_over_several_words() {
        let source = "<?php\nclass Service\n{\n    /**\n     * @param array<int, string> $names\n     * @param callable(int): void $callback\n     * @param string | null $label\n     */\n    public function register($names, $callback, $label)\n    {\n    }\n}";
        assert_rule(&MoveParamTagVariableBeforeDescription, source, source);
    }
}
