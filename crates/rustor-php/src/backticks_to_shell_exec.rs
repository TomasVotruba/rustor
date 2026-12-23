//! Rewrites the backtick operator, deprecated in PHP 8.5, into the
//! `shell_exec()` call it stands for. Interpolated variables become a
//! concatenation. A part holding a backslash is declined rather than
//! re-escaped; other text is copied verbatim into a single-quoted string.

use php_parser::ast::{Arena, Argument, ExprBinaryConcat, ExprFunctionCall, IntoNode, Name, Node, ScalarString, Vec};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{name_part, text};
use rustor_base::rule::internal::nodewalk::{replace, set_leading_trivia};
use rustor_base::rule::internal::tokens;

/// Replaces `` `ls -al` `` with `shell_exec('ls -al')`.
#[derive(Default)]
pub struct BackticksToShellExec {
    pub php_version: Option<Version>,
}

impl BackticksToShellExec {
    pub fn new(php_version: Option<Version>) -> Self {
        BackticksToShellExec { php_version }
    }
}

impl Rule for BackticksToShellExec {
    fn name(&self) -> &'static str {
        "backticks-to-shell-exec"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["`"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 5)))
        {
            return false;
        }
        let mut changed = false;
        replace(root, &mut |node| {
            let call = as_shell_exec_call(context.arena, node);
            changed |= call.is_some();
            call
        });
        changed
    }
}

/// What a backtick part turns into.
enum Operand {
    Literal(String),
    /// The part itself, a variable or a property fetch.
    Itself,
    /// The expression inside a `{$expression}` block.
    Bracketed,
}

/// The `shell_exec()` call a backtick expression becomes.
fn as_shell_exec_call<'a>(arena: &'a Arena, node: &mut Node<'a>) -> Option<Node<'a>> {
    let Node::ExprShellExec(shell_exec) = node else {
        return None;
    };
    let parts = shell_exec.parts.as_ref().filter(|parts| !parts.is_empty())?;
    let mut kinds = std::vec::Vec::with_capacity(parts.len());
    for part in parts.iter() {
        kinds.push(operand_of(part)?);
    }
    // a lone variable is converted to string by the backticks; shell_exec()
    // would take it as is, which strict_types may reject
    let has_literal = kinds.iter().any(|kind| matches!(kind, Operand::Literal(_)));
    if !has_literal && kinds.len() == 1 {
        return None;
    }

    let parts = shell_exec.parts.take()?;
    let mut operands = std::vec::Vec::with_capacity(kinds.len());
    for (part, kind) in parts.into_iter().zip(kinds) {
        let operand = match (kind, part) {
            (Operand::Literal(quoted), _) => {
                let token = tokens::token(arena, TokenId::T_CONSTANT_ENCAPSED_STRING, &quoted);
                ScalarString {
                    string_tkn: Some(token),
                    value: token.value,
                    ..Default::default()
                }
                .node(arena)
            }
            (Operand::Bracketed, Node::ScalarEncapsedStringBrackets(brackets)) => brackets.var.take()?,
            (_, part) => part,
        };
        operands.push(operand);
    }

    let mut operands = operands.into_iter();
    let mut argument = operands.next()?;
    set_leading_trivia(arena, &mut argument, None);
    for mut operand in operands {
        set_leading_trivia(arena, &mut operand, tokens::whitespace(arena, " "));
        let dot = tokens::with_trivia(arena, tokens::char_token(arena, b'.'), tokens::whitespace(arena, " "));
        argument = ExprBinaryConcat {
            left: Some(argument),
            op_tkn: Some(dot),
            right: Some(operand),
            ..Default::default()
        }
        .node(arena);
    }

    let leading = shell_exec.open_backtick_tkn.and_then(|token| token.free_floating);
    let mut name_parts = Vec::new_in(arena);
    name_parts.push(name_part(arena, "shell_exec", leading));
    let mut args = Vec::new_in(arena);
    args.push(
        Argument {
            expr: Some(argument),
            ..Default::default()
        }
        .node(arena),
    );
    Some(
        ExprFunctionCall {
            function: Some(
                Name {
                    parts: Some(name_parts),
                    ..Default::default()
                }
                .node(arena),
            ),
            open_parenthesis_tkn: Some(tokens::char_token(arena, b'(')),
            args: Some(args),
            close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
            ..Default::default()
        }
        .node(arena),
    )
}

/// Maps one backtick part onto a concatenation operand. Only parts that
/// print the same outside the backticks are accepted: literal text without
/// escapes, a plain variable, a `$object->property` fetch and a
/// `{$expression}` block.
fn operand_of(part: &Node<'_>) -> Option<Operand> {
    match part {
        Node::ScalarEncapsedStringPart(part) => {
            let value = text(part.value);
            if value.contains('\\') {
                return None;
            }
            Some(Operand::Literal(format!("'{}'", value.replace('\'', "\\'"))))
        }
        Node::ExprVariable(variable) => matches!(variable.name, Some(Node::Identifier(_))).then_some(Operand::Itself),
        Node::ExprPropertyFetch(fetch) => {
            let Some(Node::ExprVariable(variable)) = &fetch.var else {
                return None;
            };
            (matches!(variable.name, Some(Node::Identifier(_))) && matches!(fetch.prop, Some(Node::Identifier(_))))
                .then_some(Operand::Itself)
        }
        Node::ScalarEncapsedStringBrackets(brackets) => brackets.var.is_some().then_some(Operand::Bracketed),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn rewrites_a_plain_command() {
        assert_rule(
            &BackticksToShellExec::default(),
            "<?php $output = `ls -al`;",
            "<?php $output = shell_exec('ls -al');",
        );
    }

    #[test]
    fn concatenates_a_trailing_variable() {
        assert_rule(
            &BackticksToShellExec::default(),
            "<?php $output = `ls $dir`;",
            "<?php $output = shell_exec('ls ' . $dir);",
        );
    }

    #[test]
    fn concatenates_a_variable_between_double_quotes() {
        assert_rule(
            &BackticksToShellExec::default(),
            "<?php $output = `echo \"value: $var\"`;",
            "<?php $output = shell_exec('echo \"value: ' . $var . '\"');",
        );
    }

    #[test]
    fn escapes_single_quotes() {
        assert_rule(
            &BackticksToShellExec::default(),
            "<?php $output = `echo $a ' and ' $b`;",
            "<?php $output = shell_exec('echo ' . $a . ' \\' and \\' ' . $b);",
        );
    }

    #[test]
    fn concatenates_several_variables() {
        assert_rule(
            &BackticksToShellExec::default(),
            "<?php $output = `echo $a and $b`;",
            "<?php $output = shell_exec('echo ' . $a . ' and ' . $b);",
        );
    }

    #[test]
    fn concatenates_a_leading_variable() {
        assert_rule(
            &BackticksToShellExec::default(),
            "<?php $output = `$binary --version`;",
            "<?php $output = shell_exec($binary . ' --version');",
        );
    }

    #[test]
    fn concatenates_a_property_fetch() {
        assert_rule(
            &BackticksToShellExec::default(),
            "<?php $output = `ls $this->dir`;",
            "<?php $output = shell_exec('ls ' . $this->dir);",
        );
    }

    #[test]
    fn concatenates_a_curly_expression() {
        assert_rule(
            &BackticksToShellExec::default(),
            "<?php $output = `ls {$paths['root']}`;",
            "<?php $output = shell_exec('ls ' . $paths['root']);",
        );
    }

    #[test]
    fn keeps_the_statement_indentation_and_comment() {
        assert_rule(
            &BackticksToShellExec::default(),
            "<?php\nif ($ok) {\n    // list\n    `ls`;\n}",
            "<?php\nif ($ok) {\n    // list\n    shell_exec('ls');\n}",
        );
    }

    #[test]
    fn leaves_empty_backticks_untouched() {
        assert_rule(&BackticksToShellExec::default(), "<?php ``;", "<?php ``;");
    }

    #[test]
    fn leaves_a_lone_variable_untouched() {
        assert_rule(
            &BackticksToShellExec::default(),
            "<?php $output = `$command`;",
            "<?php $output = `$command`;",
        );
    }

    #[test]
    fn leaves_an_escape_sequence_untouched() {
        assert_rule(
            &BackticksToShellExec::default(),
            "<?php $output = `printf 'a\\n'`;",
            "<?php $output = `printf 'a\\n'`;",
        );
    }

    #[test]
    fn leaves_an_array_subscript_untouched() {
        assert_rule(
            &BackticksToShellExec::default(),
            "<?php $output = `ls $paths[root]`;",
            "<?php $output = `ls $paths[root]`;",
        );
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php $output = `ls -al`;";
        assert_rule(&BackticksToShellExec::new(Some(Version::new(8, 4))), source, source);
    }
}
