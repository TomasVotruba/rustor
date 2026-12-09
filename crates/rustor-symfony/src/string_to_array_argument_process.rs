//! Turns the string command a Symfony Process or ProcessHelper receives into an array of arguments - port of
//! Rector's StringToArrayArgumentProcessRector.
//!
//! Rector acts when PHPStan reads the argument as a plain string. Here a string literal and a sprintf() with a
//! literal format are read as such, and a concatenation only when every part is a constant, the case PHPStan types
//! as a constant string; split forms the parser cannot mirror exactly are declined.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Arena, ExprArrayItem, ExprFunctionCall, IntoNode, Node, ScalarString};
use php_parser::token::TokenId;
use php_parser::visitor::leading::leading_token;
use php_parser::visitor::walk_mut::for_each_child_mut;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::string_value;
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::funccall::single_name_part;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{clone, set_leading_trivia};
use rustor_base::rule::internal::objecttype::{self, Resolver, Scope};
use rustor_base::rule::internal::phpstring;
use rustor_base::rule::internal::symfony::{is_instance_of_across_assignments, local_assigned_values, new_short_array};
use rustor_base::rule::internal::tokens;

mod split;

use split::{split_by_space, tokenize};

const PROCESS: &str = "Symfony\\Component\\Process\\Process";
const PROCESS_HELPER: &str = "Symfony\\Component\\Console\\Helper\\ProcessHelper";

/// Methods taking a plain string, not a command.
const EXCLUDED_METHODS: &[&str] = &["setWorkingDirectory", "addOutput", "addErrorOutput", "setInput"];

/// Turns `new Process('ls -l')` into `new Process(['ls', '-l'])`.
#[derive(Default)]
pub struct StringToArrayArgumentProcess {
    class_registry: Option<Arc<Registry>>,
}

impl StringToArrayArgumentProcess {
    /// Proves Process subclasses declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        StringToArrayArgumentProcess {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for StringToArrayArgumentProcess {
    fn name(&self) -> &'static str {
        "symfony-string-to-array-argument-process"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        // every command is read before any is rewritten: each argument to rewrite, with its array items
        let mut rewrites: HashMap<usize, Vec<Item>> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let (object, arguments) = match node {
                    Node::ExprNew(typed) => (node, typed.args.as_deref()),
                    Node::ExprMethodCall(typed) => {
                        let Some(name) = identifier_name(typed.method.as_ref()) else {
                            return;
                        };
                        if is_excluded(name) {
                            return;
                        }
                        let Some(var) = typed.var.as_ref() else {
                            return;
                        };
                        (var, typed.args.as_deref())
                    }
                    _ => return,
                };
                let position = if is_instance_of_across_assignments(&resolver, object, scope, &[PROCESS]) {
                    0
                } else if is_instance_of_across_assignments(&resolver, object, scope, &[PROCESS_HELPER]) {
                    1
                } else {
                    return;
                };
                let Some(argument_node) = arguments.unwrap_or_default().get(position) else {
                    return;
                };
                let Node::Argument(argument) = argument_node else {
                    return;
                };
                if argument.variadic_tkn.is_some() {
                    return;
                }
                let Some(expr) = argument.expr.as_ref() else {
                    return;
                };
                if let Some(items) = command_items(expr, scope)
                    && !items.is_empty()
                {
                    rewrites.insert(node_address(argument_node), items);
                }
            });
        }
        if rewrites.is_empty() {
            return false;
        }
        rewrite(arena, root, &rewrites);
        true
    }
}

/// Rewrites the arguments innermost first, so a command nested in another one is rewritten before it is copied.
fn rewrite<'a>(arena: &'a Arena, node: &mut Node<'a>, rewrites: &HashMap<usize, Vec<Item>>) {
    for_each_child_mut(node, &mut |child| rewrite(arena, child, rewrites));
    let Some(items) = rewrites.get(&node_address(node)) else {
        return;
    };
    let Node::Argument(argument) = node else {
        return;
    };
    let Some(expr) = argument.expr.as_ref() else {
        return;
    };
    let trivia = leading_token(expr).and_then(|leading| leading.free_floating);
    let Some(values) = item_values(arena, expr, items) else {
        return;
    };
    let items = values
        .into_iter()
        .map(|value| {
            ExprArrayItem {
                val: Some(value),
                ..Default::default()
            }
            .node(arena)
        })
        .collect();
    let mut array = new_short_array(arena, items);
    set_leading_trivia(arena, &mut array, trivia);
    argument.expr = Some(array);
}

/// One array item of a split command.
enum Item {
    /// A string literal.
    Literal(Vec<u8>),
    /// A copy of the command part at this index: a concatenation leaf, or a sprintf() argument.
    Part(usize),
}

/// The array item values the items read from the command expression.
fn item_values<'a>(arena: &'a Arena, expr: &Node<'a>, items: &[Item]) -> Option<Vec<Node<'a>>> {
    let parts = command_parts(expr);
    items
        .iter()
        .map(|item| match item {
            Item::Literal(value) => Some(string_literal(arena, value)),
            Item::Part(index) => parts.get(*index).map(|part| clone(arena, unwrap_brackets(part))),
        })
        .collect()
}

/// The parts of a command an item may copy: the leaves of a concatenation, or the arguments of a sprintf().
fn command_parts<'t, 'a>(expr: &'t Node<'a>) -> Vec<&'t Node<'a>> {
    let mut parts = Vec::new();
    match expr {
        Node::ExprBinaryConcat(_) => concat_leaves(expr, &mut parts),
        Node::ExprFunctionCall(call) => {
            for argument in call.args.iter().flatten() {
                if let Node::Argument(argument) = argument
                    && let Some(value) = argument.expr.as_ref()
                {
                    parts.push(value);
                }
            }
        }
        _ => {}
    }
    parts
}

fn is_excluded(method_name: &str) -> bool {
    EXCLUDED_METHODS
        .iter()
        .any(|excluded| method_name.eq_ignore_ascii_case(excluded))
}

/// Splits a command into the array items Rector builds.
fn command_items(expr: &Node<'_>, scope: &Scope<'_, '_>) -> Option<Vec<Item>> {
    match expr {
        Node::ExprBinaryConcat(_) => {
            let mut leaves = Vec::new();
            concat_leaves(expr, &mut leaves);
            if !leaves.iter().all(|leaf| is_constant(leaf, scope)) {
                return None;
            }
            let mut items = Vec::new();
            for (index, leaf) in leaves.into_iter().enumerate() {
                let Some(value) = string_value(leaf) else {
                    items.push(Item::Part(index));
                    continue;
                };
                for part in split_by_space(&value)? {
                    let blank = std::str::from_utf8(&part).is_ok_and(|part| part.trim().is_empty());
                    if !blank {
                        items.push(Item::Literal(part));
                    }
                }
            }
            Some(items)
        }
        Node::ExprFunctionCall(call) => sprintf_items(call),
        Node::ScalarString(_) => {
            let value = string_value(expr)?;
            Some(tokenize(&value)?.into_iter().map(Item::Literal).collect())
        }
        _ => None,
    }
}

/// Reads `sprintf('"%s" -l', $file)` as `[$file, '-l']`: each `%x` part takes the next argument. A format whose
/// placeholders do not line up with the arguments is declined.
fn sprintf_items(call: &ExprFunctionCall<'_>) -> Option<Vec<Item>> {
    let part = single_name_part(call.function.as_ref())?;
    let arguments = call.args.as_deref().unwrap_or_default();
    if !text(part.value).eq_ignore_ascii_case("sprintf") || arguments.len() < 2 {
        return None;
    }
    let mut values = Vec::new();
    for argument in arguments {
        let Node::Argument(argument) = argument else {
            return None;
        };
        if argument.name.is_some() || argument.variadic_tkn.is_some() {
            return None;
        }
        values.push(argument.expr.as_ref()?);
    }
    let format = string_value(values[0])?;
    let parts = split_by_space(&format)?;
    let mut next = 1;
    let mut items = Vec::new();
    for part in parts {
        if is_placeholder(&part) {
            if next >= values.len() {
                return None;
            }
            items.push(Item::Part(next));
            next += 1;
            continue;
        }
        if part.contains(&b'%') {
            return None;
        }
        items.push(Item::Literal(part));
    }
    if next < values.len() {
        return None;
    }
    Some(items)
}

/// Whether the part is `%` and one word character, `^%\w$`.
fn is_placeholder(part: &[u8]) -> bool {
    matches!(part, [b'%', character] if character.is_ascii_alphanumeric() || *character == b'_')
}

fn concat_leaves<'t, 'a>(expr: &'t Node<'a>, leaves: &mut Vec<&'t Node<'a>>) {
    if let Node::ExprBinaryConcat(concat) = expr {
        if let Some(left) = concat.left.as_ref() {
            concat_leaves(left, leaves);
        }
        if let Some(right) = concat.right.as_ref() {
            concat_leaves(right, leaves);
        }
        return;
    }
    leaves.push(expr);
}

/// Whether the expression is a literal, arithmetic on literals, or a local variable whose only assignment is a
/// literal.
fn is_constant(expr: &Node<'_>, scope: &Scope<'_, '_>) -> bool {
    match expr {
        Node::ScalarString(_) => string_value(expr).is_some(),
        Node::ScalarLnumber(_) | Node::ScalarDnumber(_) => true,
        Node::ExprBrackets(typed) => typed.expr.as_ref().is_some_and(|inner| is_constant(inner, scope)),
        Node::ExprBinaryPlus(typed) => is_numeric(typed.left.as_ref()) && is_numeric(typed.right.as_ref()),
        Node::ExprBinaryMinus(typed) => is_numeric(typed.left.as_ref()) && is_numeric(typed.right.as_ref()),
        Node::ExprBinaryMul(typed) => is_numeric(typed.left.as_ref()) && is_numeric(typed.right.as_ref()),
        Node::ExprBinaryDiv(typed) => is_numeric(typed.left.as_ref()) && is_numeric(typed.right.as_ref()),
        Node::ExprVariable(variable) => is_literal_variable(identifier_name(variable.name.as_ref()), scope),
        _ => false,
    }
}

fn is_numeric(expr: Option<&Node<'_>>) -> bool {
    matches!(expr, Some(Node::ScalarLnumber(_) | Node::ScalarDnumber(_)))
}

fn is_literal_variable(name: Option<&str>, scope: &Scope<'_, '_>) -> bool {
    let Some(name) = name else {
        return false;
    };
    if name == "$this" {
        return false;
    }
    let Some(values) = local_assigned_values(None, scope.function, name) else {
        return false;
    };
    matches!(
        values.as_slice(),
        [Node::ScalarString(_) | Node::ScalarLnumber(_) | Node::ScalarDnumber(_)]
    )
}

fn unwrap_brackets<'t, 'a>(mut expr: &'t Node<'a>) -> &'t Node<'a> {
    while let Node::ExprBrackets(brackets) = expr {
        let Some(inner) = brackets.expr.as_ref() else {
            return expr;
        };
        expr = inner;
    }
    expr
}

fn string_literal<'a>(arena: &'a Arena, value: &[u8]) -> Node<'a> {
    let raw = phpstring::encode(value, b'\'');
    let token = tokens::token(
        arena,
        TokenId::T_CONSTANT_ENCAPSED_STRING,
        &String::from_utf8_lossy(&raw),
    );
    ScalarString {
        string_tkn: Some(token),
        value: token.value,
        ..Default::default()
    }
    .node(arena)
}

#[cfg(test)]
mod tests {
    use super::StringToArrayArgumentProcess;
    use rustor_base::testing::assert_rule;

    #[test]
    fn splits_literal_and_constant_concatenated_commands() {
        assert_rule(
            &StringToArrayArgumentProcess::default(),
            r#"<?php
use Symfony\Component\Process\Process;
function run()
{
    $process = new Process('ls  -l');
    $commitHash = 'abc';
    $process = new Process('sleep ' . (5 / 1000));
    $process = new Process('git describe --contains ' . $commitHash);
    $process = new Process(['ls', '-l']);
}"#,
            r#"<?php
use Symfony\Component\Process\Process;
function run()
{
    $process = new Process(['ls', '-l']);
    $commitHash = 'abc';
    $process = new Process(['sleep', 5 / 1000]);
    $process = new Process(['git', 'describe', '--contains', $commitHash]);
    $process = new Process(['ls', '-l']);
}"#,
        );
    }

    #[test]
    fn reads_quoted_parts_like_string_input() {
        assert_rule(
            &StringToArrayArgumentProcess::default(),
            r#"<?php
use Symfony\Component\Process\Process;
function run()
{
    $process = new Process('git log --pretty="format:%ai %d"');
    $process->setWorkingDirectory('/some/other/path');
}"#,
            r#"<?php
use Symfony\Component\Process\Process;
function run()
{
    $process = new Process(['git', 'log', '--pretty=format:%ai %d']);
    $process->setWorkingDirectory('/some/other/path');
}"#,
        );
    }

    #[test]
    fn splits_sprintf_placeholders_into_arguments() {
        assert_rule(
            &StringToArrayArgumentProcess::default(),
            r#"<?php
use Symfony\Component\Process\Process;
class WithSprintf
{
    public function run($path)
    {
        $process = new Process(sprintf('"%s" -l "%s"', $this->executable, $path));
    }
}"#,
            r#"<?php
use Symfony\Component\Process\Process;
class WithSprintf
{
    public function run($path)
    {
        $process = new Process([$this->executable, '-l', $path]);
    }
}"#,
        );
    }

    #[test]
    fn splits_the_second_argument_of_process_helper() {
        assert_rule(
            &StringToArrayArgumentProcess::default(),
            r#"<?php
use Symfony\Component\Console\Helper\ProcessHelper;
function run($output)
{
    $processHelper = new ProcessHelper();
    $processHelper->run($output, 'ls -l');
    $binary = 'ls';
    $processHelper->run($output, $binary . ' -l');
}"#,
            r#"<?php
use Symfony\Component\Console\Helper\ProcessHelper;
function run($output)
{
    $processHelper = new ProcessHelper();
    $processHelper->run($output, ['ls', '-l']);
    $binary = 'ls';
    $processHelper->run($output, [$binary, '-l']);
}"#,
        );
    }

    #[test]
    fn leaves_a_variable_command_and_a_concatenation_of_unknowns_untouched() {
        assert_rule(
            &StringToArrayArgumentProcess::default(),
            r#"<?php
use Symfony\Component\Process\Process;
function run($command, $hash)
{
    $process = new Process($command);
    $process = new Process('git show ' . $hash);
}"#,
            r#"<?php
use Symfony\Component\Process\Process;
function run($command, $hash)
{
    $process = new Process($command);
    $process = new Process('git show ' . $hash);
}"#,
        );
    }

    #[test]
    fn leaves_another_class_untouched() {
        assert_rule(
            &StringToArrayArgumentProcess::default(),
            r#"<?php
function run($object)
{
    $object->someMethod('some string that should remain a string');
}"#,
            r#"<?php
function run($object)
{
    $object->someMethod('some string that should remain a string');
}"#,
        );
    }
}
