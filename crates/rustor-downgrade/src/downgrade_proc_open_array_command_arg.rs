//! Turns an array command passed to `proc_open()`, which PHP 7.4 allows, into an escaped string.

use std::collections::HashSet;

use php_parser::ast::{Arena, ExprTernary, IntoNode, Node, ScalarString};
use php_parser::token::TokenId;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::node_id;
use rustor_base::rule::internal::flow::{Type, TypeMap};
use rustor_base::rule::internal::funccall::{self, named, single_name_part};
use rustor_base::rule::internal::localvalue::sole_definition;
use rustor_base::rule::internal::nodeutil::{identifier_name, name_text, text};
use rustor_base::rule::internal::nodewalk::{clone, inspect_mut, leading_token, set_leading_trivia};
use rustor_base::rule::internal::scope::{self, Scope};
use rustor_base::rule::internal::sideeffect;
use rustor_base::rule::internal::tokens;

/// Wraps the command of `proc_open()` in an `is_array()` ternary.
#[derive(Default)]
pub struct DowngradeProcOpenArrayCommandArg;

impl Rule for DowngradeProcOpenArrayCommandArg {
    fn name(&self) -> &'static str {
        "downgrade-proc-open-array-command-arg"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["proc_open"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut commands = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let types = context.file_types_alone(tree);
            scope::walk(tree, &mut |node, scope| {
                if let Some(command) = command_to_wrap(node, tree, scope, &types) {
                    commands.insert(node_id(command));
                }
            });
        }
        if commands.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::Argument(argument) = node else {
                return true;
            };
            if argument
                .expr
                .as_ref()
                .is_some_and(|expr| commands.contains(&node_id(expr)))
                && let Some(command) = argument.expr.take()
            {
                argument.expr = Some(wrap(arena, command));
                changed = true;
            }
            true
        });
        changed
    }
}

/// The first argument of a `proc_open()` call that may be an array.
fn command_to_wrap<'t, 'a>(
    node: &'t Node<'a>,
    root: &'t Node<'a>,
    scope: &Scope<'t, 'a>,
    types: &TypeMap,
) -> Option<&'t Node<'a>> {
    let Node::ExprFunctionCall(call) = node else {
        return None;
    };
    let first = call.args.as_deref()?.first()?;
    if !single_name_part(call.function.as_ref()).is_some_and(|part| text(part.value).eq_ignore_ascii_case("proc_open"))
    {
        return None;
    }
    let Node::Argument(argument) = first else {
        return None;
    };
    if argument.name.is_some() || argument.variadic_tkn.is_some() {
        return None;
    }
    let command = argument.expr.as_ref()?;
    if is_wrapped(command)
        || !sideeffect::pure(Some(command))
        || is_string(command, root, scope)
        || is_documented_string(command, types)
    {
        return None;
    }
    Some(command)
}

/// Builds `is_array($command) ? implode(' ', array_map('escapeshellarg', $command)) : $command`, the ternary
/// taking over the command's leading trivia.
fn wrap<'a>(arena: &'a Arena, mut command: Node<'a>) -> Node<'a> {
    let leading_trivia = leading_token(&command).and_then(|leading| leading.free_floating);

    let mut is_array_argument = clone(arena, &command);
    if leading_token(&is_array_argument).is_some() {
        set_leading_trivia(arena, &mut is_array_argument, None);
    }
    let mut is_array_call = funccall::new(arena, "is_array", vec![is_array_argument]);
    let map_call = funccall::new(
        arena,
        "array_map",
        vec![string_literal(arena, "escapeshellarg"), clone(arena, &command)],
    );
    let mut implode_call = funccall::new(arena, "implode", vec![string_literal(arena, " "), map_call]);
    set_leading_trivia(arena, &mut is_array_call, leading_trivia);
    set_leading_trivia(arena, &mut implode_call, tokens::whitespace(arena, " "));
    if leading_token(&command).is_some() {
        set_leading_trivia(arena, &mut command, tokens::whitespace(arena, " "));
    }

    ExprTernary {
        cond: Some(is_array_call),
        question_tkn: Some(spaced(arena, b'?')),
        if_true: Some(implode_call),
        colon_tkn: Some(spaced(arena, b':')),
        if_false: Some(command),
        ..Default::default()
    }
    .node(arena)
}

fn spaced<'a>(arena: &'a Arena, character: u8) -> &'a php_parser::token::Token<'a> {
    tokens::with_trivia(
        arena,
        tokens::char_token(arena, character),
        tokens::whitespace(arena, " "),
    )
}

/// A command this rule already wrapped.
fn is_wrapped(command: &Node<'_>) -> bool {
    let Node::ExprTernary(ternary) = command else {
        return false;
    };
    ternary
        .cond
        .as_ref()
        .is_some_and(|cond| named(cond, "is_array", 1).is_some())
}

/// Whether the command is proven to be a string: a string literal, a concatenation, or a local variable whose
/// only definition is a `string` parameter or a string literal.
fn is_string<'t, 'a>(command: &Node<'_>, root: &'t Node<'a>, scope: &Scope<'t, 'a>) -> bool {
    match command {
        Node::ExprVariable(variable) => {
            let Some(name) = identifier_name(variable.name.as_ref()) else {
                return false;
            };
            if scope.function.is_none() {
                return false;
            }
            let Some((value, parameter)) = sole_definition(root, name, scope) else {
                return false;
            };
            if let Some(parameter) = parameter {
                let Node::Parameter(parameter) = parameter else {
                    return false;
                };
                return matches!(&parameter.r#type, Some(type_node @ Node::Name(_))
                    if name_text(type_node).eq_ignore_ascii_case("string"));
            }
            value.is_some_and(is_string_value)
        }
        _ => is_string_value(command),
    }
}

/// Whether the command is a property fetch whose type, by its `@var` too, is a string, as Rector reads it.
fn is_documented_string(command: &Node<'_>, types: &TypeMap) -> bool {
    matches!(command, Node::ExprPropertyFetch(_) | Node::ExprStaticPropertyFetch(_))
        && types.documented(command).is_some_and(Type::is_string)
}

fn is_string_value(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::ScalarString(_) | Node::ScalarEncapsed(_) | Node::ScalarHeredoc(_) | Node::ExprBinaryConcat(_)
    )
}

fn string_literal<'a>(arena: &'a Arena, value: &str) -> Node<'a> {
    let token = tokens::token(arena, TokenId::T_CONSTANT_ENCAPSED_STRING, &format!("'{value}'"));
    ScalarString {
        string_tkn: Some(token),
        value: token.value,
        ..Default::default()
    }
    .node(arena)
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeProcOpenArrayCommandArg;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradeProcOpenArrayCommandArg, Version::new(8, 4), source, expected);
    }

    #[test]
    fn wraps_an_array_or_string_parameter() {
        check(
            "<?php function run(array|string $command) { return proc_open($command, $spec, $pipes); }",
            "<?php function run(array|string $command) { return proc_open(is_array($command) ? implode(' ', array_map('escapeshellarg', $command)) : $command, $spec, $pipes); }",
        );
    }

    #[test]
    fn wraps_an_array_literal() {
        check(
            "<?php proc_open(['rm', '-r', 'my dir'], $spec, $pipes);",
            "<?php proc_open(is_array(['rm', '-r', 'my dir']) ? implode(' ', array_map('escapeshellarg', ['rm', '-r', 'my dir'])) : ['rm', '-r', 'my dir'], $spec, $pipes);",
        );
    }

    #[test]
    fn leaves_a_string_parameter_untouched() {
        let source = "<?php function run(string $command) { return proc_open($command, $spec, $pipes); }";
        check(source, source);
    }

    #[test]
    fn leaves_a_string_literal_untouched() {
        let source = "<?php proc_open('ls -al', $spec, $pipes);";
        check(source, source);
    }

    #[test]
    fn leaves_a_call_untouched_as_it_would_run_three_times() {
        let source = "<?php proc_open(command(), $spec, $pipes);";
        check(source, source);
    }

    #[test]
    fn leaves_an_already_wrapped_command_untouched() {
        let source = "<?php proc_open(is_array($command) ? implode(' ', array_map('escapeshellarg', $command)) : $command, $spec, $pipes);";
        check(source, source);
    }

    #[test]
    fn leaves_a_property_documented_as_a_string_alone() {
        let source = "<?php\nclass SomeClass\n{\n    /** @var string */\n    private $command = 'ls';\n\n    public function run()\n    {\n        return proc_open($this->command, $spec, $pipes);\n    }\n}";
        check(source, source);
    }
}
