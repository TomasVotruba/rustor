//! Rewrites the `${name}` string interpolation form into the equivalent
//! `{$name}` form, deprecated in PHP 8.2. The variable-variable form `${expr}`
//! becomes the equivalent `{${expr}}`.

use php_parser::ast::{
    Arena, ExprArrayDimFetch, ExprVariable, Identifier, IntoNode, Node, ScalarEncapsedStringBrackets,
    ScalarEncapsedStringVar,
};
use php_parser::token::{Token, TokenId};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::tokens::{Trivia, char_token, token, with_trivia};

/// Converts every `${name}` interpolation to `{$name}`.
#[derive(Default)]
pub struct DollarCurlyToCurlyDollar;

impl DollarCurlyToCurlyDollar {
    pub fn new() -> Self {
        DollarCurlyToCurlyDollar
    }
}

impl Rule for DollarCurlyToCurlyDollar {
    fn name(&self) -> &'static str {
        "dollar-curly-to-curly-dollar"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let parts = match node {
                Node::ScalarEncapsed(string) => &mut string.parts,
                Node::ScalarHeredoc(heredoc) => &mut heredoc.parts,
                _ => return true,
            };
            for part in parts.iter_mut().flatten() {
                if let Node::ScalarEncapsedStringVar(string_var) = part
                    && let Some(braces) = as_braces(arena, string_var)
                {
                    *part = braces;
                    changed = true;
                }
            }
            true
        });
        changed
    }
}

/// Builds the `{$name}` node standing for a `${name}` one, or none for a shape
/// it cannot represent. The closing brace and the subscript carry over.
fn as_braces<'a>(arena: &'a Arena, string_var: &mut ScalarEncapsedStringVar<'a>) -> Option<Node<'a>> {
    let dollar_open = string_var.dollar_open_curly_bracket_tkn?;
    let Some(Node::Identifier(name)) = &string_var.name else {
        return variable_variable_braces(arena, string_var);
    };
    let name = name.value.filter(|value| !value.is_empty())?;

    // `${name}` names the variable without its sigil, so `{$name}` puts it back
    let variable_name = format!("${}", String::from_utf8_lossy(name));
    let identifier_token = token(arena, TokenId::T_VARIABLE, &variable_name);
    let mut variable = ExprVariable {
        name: Some(
            Identifier {
                identifier_tkn: Some(identifier_token),
                value: identifier_token.value,
                ..Default::default()
            }
            .node(arena),
        ),
        ..Default::default()
    }
    .node(arena);

    if string_var.dim.is_some() {
        variable = ExprArrayDimFetch {
            var: Some(variable),
            open_bracket_tkn: string_var.open_square_bracket_tkn,
            dim: string_var.dim.take(),
            close_bracket_tkn: string_var.close_square_bracket_tkn,
            ..Default::default()
        }
        .node(arena);
    }

    Some(
        ScalarEncapsedStringBrackets {
            open_curly_bracket_tkn: Some(curly_open(arena, dollar_open.free_floating)),
            var: Some(variable),
            close_curly_bracket_tkn: string_var.close_curly_bracket_tkn,
            ..Default::default()
        }
        .node(arena),
    )
}

/// Builds `{${expr}}` for a `${expr}` part: the `${expr}` stays a variable
/// variable, only the outer braces are new.
fn variable_variable_braces<'a>(arena: &'a Arena, string_var: &mut ScalarEncapsedStringVar<'a>) -> Option<Node<'a>> {
    let dollar_open = string_var.dollar_open_curly_bracket_tkn?;
    if string_var.name.is_none() || string_var.dim.is_some() {
        return None;
    }
    Some(
        ScalarEncapsedStringBrackets {
            open_curly_bracket_tkn: Some(curly_open(arena, dollar_open.free_floating)),
            var: Some(
                ExprVariable {
                    dollar_tkn: Some(char_token(arena, b'$')),
                    open_curly_bracket_tkn: Some(char_token(arena, b'{')),
                    name: string_var.name.take(),
                    close_curly_bracket_tkn: string_var.close_curly_bracket_tkn,
                    ..Default::default()
                }
                .node(arena),
            ),
            close_curly_bracket_tkn: Some(char_token(arena, b'}')),
            ..Default::default()
        }
        .node(arena),
    )
}

fn curly_open<'a>(arena: &'a Arena, trivia: Trivia<'a>) -> &'a Token<'a> {
    with_trivia(arena, token(arena, TokenId::T_CURLY_OPEN, "{"), trivia)
}

#[cfg(test)]
mod tests {
    use super::DollarCurlyToCurlyDollar;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&DollarCurlyToCurlyDollar::new(), source, expected);
    }

    #[test]
    fn converts_a_plain_variable() {
        check(
            r#"<?php $greeting = "Hello ${name}";"#,
            r#"<?php $greeting = "Hello {$name}";"#,
        );
    }

    #[test]
    fn converts_a_subscripted_variable() {
        check(
            r#"<?php $greeting = "Hello ${row['name']}";"#,
            r#"<?php $greeting = "Hello {$row['name']}";"#,
        );
    }

    #[test]
    fn converts_several_parts_of_one_string() {
        check(
            r#"<?php $line = "${first} and ${second}";"#,
            r#"<?php $line = "{$first} and {$second}";"#,
        );
    }

    #[test]
    fn converts_inside_a_heredoc() {
        check(
            "<?php $text = <<<TXT\nHello ${name}\nTXT;\n",
            "<?php $text = <<<TXT\nHello {$name}\nTXT;\n",
        );
    }

    #[test]
    fn wraps_a_call_naming_the_variable() {
        check(
            r#"<?php $greeting = "Hello ${name()}";"#,
            r#"<?php $greeting = "Hello {${name()}}";"#,
        );
    }

    #[test]
    fn wraps_a_variable_naming_the_variable() {
        check(
            r#"<?php $greeting = "Hello ${$name}";"#,
            r#"<?php $greeting = "Hello {${$name}}";"#,
        );
    }

    #[test]
    fn leaves_the_brace_variable_variable_form_untouched() {
        check(
            r#"<?php $greeting = "Hello {${$name}}";"#,
            r#"<?php $greeting = "Hello {${$name}}";"#,
        );
    }

    #[test]
    fn leaves_the_brace_form_untouched() {
        check(
            r#"<?php $greeting = "Hello {$name}";"#,
            r#"<?php $greeting = "Hello {$name}";"#,
        );
    }

    #[test]
    fn leaves_the_simple_form_untouched() {
        check(
            r#"<?php $greeting = "Hello $name";"#,
            r#"<?php $greeting = "Hello $name";"#,
        );
    }

    #[test]
    fn leaves_a_single_quoted_string_untouched() {
        check(
            "<?php $greeting = 'Hello ${name}';",
            "<?php $greeting = 'Hello ${name}';",
        );
    }

    #[test]
    fn keeps_the_surrounding_text() {
        check(
            r#"<?php $path = "/var/${dir}/log";"#,
            r#"<?php $path = "/var/{$dir}/log";"#,
        );
    }
}
