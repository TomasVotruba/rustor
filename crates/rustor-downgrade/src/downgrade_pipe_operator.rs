//! Unrolls the pipe operator `|>`, which PHP 8.5 added, into one statement per stage.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Arena, Argument, IntoNode, Node, Vec};
use php_parser::visitor::walk::for_each_child;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::is_first_class_callable;
use rustor_base::rule::internal::downgrade::{
    counted_name, node_id, reindented_source, safe_scope, scopes, statements_replacing, variable, variable_names,
};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{
    clone, comment_text, indentation, leading_token, rewrite_statements, token_comments,
};
use rustor_base::rule::internal::variablescope::count_variable;

/// Stands in for a stage's input while its call is printed.
const PLACEHOLDER: &str = "$__recoPipeInput";

/// Replaces `$result = $value |> trim(...) |> strtoupper(...);` with
/// `$result = trim($value); $result = strtoupper($result);`.
#[derive(Default)]
pub struct DowngradePipeOperator;

impl Rule for DowngradePipeOperator {
    fn name(&self) -> &'static str {
        "downgrade-pipe-operator"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["|>"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut codes = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let scopes = scopes(tree);
            // the intermediate variables earlier rewrites add to each scope, by node id
            let mut added: HashMap<usize, HashSet<String>> = HashMap::new();
            plan(arena, tree, &scopes, &mut added, &mut codes);
        }
        if codes.is_empty() {
            return false;
        }
        let mut changed = false;
        rewrite_statements(root, &mut |statements| {
            if !statements
                .iter()
                .any(|statement| codes.contains_key(&node_id(statement)))
            {
                return;
            }
            let original = std::mem::replace(statements, Vec::new_in(arena));
            for statement in original {
                let replacement = codes
                    .get(&node_id(&statement))
                    .and_then(|code| statements_replacing(arena, code, &statement));
                match replacement {
                    Some(replacement) => {
                        statements.extend(replacement);
                        changed = true;
                    }
                    None => statements.push(statement),
                }
            }
        });
        changed
    }
}

/// Visits the statement lists in the order the rewrite does, recording the code each pipe statement becomes.
fn plan<'t, 'a>(
    arena: &'a Arena,
    node: &'t Node<'a>,
    scopes: &HashMap<usize, &'t Node<'a>>,
    added: &mut HashMap<usize, HashSet<String>>,
    codes: &mut HashMap<usize, String>,
) {
    // a list is swapped in whole, so its own statements do not see the names it adds
    let mut introduced = std::vec::Vec::new();
    for statement in statements(node).unwrap_or_default() {
        let Some(scope) = scopes.get(&node_id(statement)) else {
            continue;
        };
        let taken = added.entry(node_id(scope)).or_default();
        if let Some((code, intermediate)) = unroll(arena, statement, scope, taken) {
            codes.insert(node_id(statement), code);
            if let Some(intermediate) = intermediate {
                introduced.push((node_id(scope), intermediate));
            }
        }
    }
    for (scope, name) in introduced {
        added.entry(scope).or_default().insert(name);
    }
    for_each_child(node, &mut |child| plan(arena, child, scopes, added, codes));
}

fn statements<'t, 'a>(node: &'t Node<'a>) -> Option<&'t [Node<'a>]> {
    let statements = match node {
        Node::Root(n) => &n.stmts,
        Node::StmtCase(n) => &n.stmts,
        Node::StmtCatch(n) => &n.stmts,
        Node::StmtClass(n) => &n.stmts,
        Node::StmtDefault(n) => &n.stmts,
        Node::StmtFinally(n) => &n.stmts,
        Node::StmtFunction(n) => &n.stmts,
        Node::StmtEnum(n) => &n.stmts,
        Node::StmtInterface(n) => &n.stmts,
        Node::StmtNamespace(n) => &n.stmts,
        Node::StmtStmtList(n) => &n.stmts,
        Node::StmtTrait(n) => &n.stmts,
        Node::StmtTry(n) => &n.stmts,
        Node::ExprClosure(n) => &n.stmts,
        _ => return None,
    };
    statements.as_deref()
}

/// The code replacing a pipe statement, with the intermediate variable it introduces.
fn unroll<'a>(
    arena: &'a Arena,
    statement: &Node<'a>,
    scope: &Node<'a>,
    added: &HashSet<String>,
) -> Option<(String, Option<String>)> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let (target, pipe) = match expression.expr.as_ref()? {
        Node::ExprAssign(assign) => (assign.var.as_ref(), assign.expr.as_ref()?),
        other => (None, other),
    };
    if !matches!(pipe, Node::ExprBinaryPipe(_)) || comment_text(statement) != token_comments(leading_token(statement)) {
        return None;
    }

    let (input, stages) = chain(pipe);
    let indent = indentation(statement);
    let mut input_source = reindented_source(arena, input, &indent)?;
    let target_source = match target {
        Some(target) => Some(reindented_source(arena, target, &indent)?),
        None => None,
    };

    let mut intermediate = None;
    if stages.len() > 1 {
        let mut parts = vec![input];
        parts.extend(stages.iter().copied());
        intermediate = Some(intermediate_name(scope, target, &parts, added)?);
    }

    let mut code = String::new();
    for (index, stage) in stages.iter().enumerate() {
        let call = stage_call(arena, stage, &input_source, &indent)?;
        if index < stages.len() - 1 {
            let intermediate = intermediate.as_deref().unwrap_or_default();
            code.push_str(&format!("{intermediate} = {call};\n"));
            input_source = intermediate.to_string();
        } else if let Some(target_source) = &target_source {
            code.push_str(&format!("{target_source} = {call};\n"));
        } else {
            code.push_str(&format!("{call};\n"));
        }
    }
    Some((code, intermediate))
}

/// Splits `$a |> f(...) |> g(...)` into its input and stages, in order.
fn chain<'t, 'a>(pipe: &'t Node<'a>) -> (&'t Node<'a>, std::vec::Vec<&'t Node<'a>>) {
    let mut stages = std::vec::Vec::new();
    let mut current = pipe;
    while let Node::ExprBinaryPipe(inner) = current {
        let (Some(left), Some(right)) = (inner.left.as_ref(), inner.right.as_ref()) else {
            break;
        };
        stages.insert(0, right);
        current = left;
    }
    (current, stages)
}

/// Renders the call of one stage on its input. A function, method or static method stage must be a first class
/// callable, whose `(...)` takes the input; a variable or closure is invoked with it. Anything else, such as a
/// call returning a callable, is declined.
fn stage_call<'a>(arena: &'a Arena, stage: &Node<'a>, input: &str, indent: &str) -> Option<String> {
    match stage {
        Node::ExprFunctionCall(typed) if is_first_class_callable(typed.args.as_deref().unwrap_or_default()) => {
            let mut copy = clone(arena, stage);
            if let Node::ExprFunctionCall(call) = &mut copy {
                call.args = Some(placeholder_arguments(arena));
            }
            with_input(arena, &copy, input, indent)
        }
        Node::ExprMethodCall(typed) if is_first_class_callable(typed.args.as_deref().unwrap_or_default()) => {
            let mut copy = clone(arena, stage);
            if let Node::ExprMethodCall(call) = &mut copy {
                call.args = Some(placeholder_arguments(arena));
            }
            with_input(arena, &copy, input, indent)
        }
        Node::ExprStaticCall(typed) if is_first_class_callable(typed.args.as_deref().unwrap_or_default()) => {
            let mut copy = clone(arena, stage);
            if let Node::ExprStaticCall(call) = &mut copy {
                call.args = Some(placeholder_arguments(arena));
            }
            with_input(arena, &copy, input, indent)
        }
        Node::ExprVariable(_) => Some(format!("{}({input})", reindented_source(arena, stage, indent)?)),
        Node::ExprBrackets(brackets)
            if matches!(
                brackets.expr,
                Some(Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::ExprVariable(_))
            ) =>
        {
            Some(format!("{}({input})", reindented_source(arena, stage, indent)?))
        }
        Node::ExprClosure(_) | Node::ExprArrowFunction(_) => {
            Some(format!("({})({input})", reindented_source(arena, stage, indent)?))
        }
        // a call returning the callable
        Node::ExprFunctionCall(_) | Node::ExprMethodCall(_) | Node::ExprStaticCall(_) => {
            Some(format!("{}({input})", reindented_source(arena, stage, indent)?))
        }
        _ => None,
    }
}

fn placeholder_arguments<'a>(arena: &'a Arena) -> Vec<'a, Node<'a>> {
    let mut arguments = Vec::new_in(arena);
    arguments.push(
        Argument {
            expr: Some(variable(arena, PLACEHOLDER)),
            ..Default::default()
        }
        .node(arena),
    );
    arguments
}

fn with_input<'a>(arena: &'a Arena, call: &Node<'a>, input: &str, indent: &str) -> Option<String> {
    let source = reindented_source(arena, call, indent)?;
    if source.matches(PLACEHOLDER).count() != 1 {
        return None;
    }
    Some(source.replacen(PLACEHOLDER, input, 1))
}

/// Picks the variable carrying a value between stages: `$result`, numbered when the scope uses it, unless it is
/// the assigned variable itself, which the last stage overwrites anyway. No stage may read it, as each would see
/// the value of an earlier stage.
fn intermediate_name(
    scope: &Node<'_>,
    target: Option<&Node<'_>>,
    parts: &[&Node<'_>],
    added: &HashSet<String>,
) -> Option<String> {
    if !safe_scope(scope) {
        return None;
    }
    let mut taken = variable_names(scope);
    taken.extend(added.iter().cloned());
    if let Some(Node::ExprVariable(variable)) = target
        && let Some(name) = identifier_name(variable.name.as_ref())
    {
        taken.remove(name);
    }
    let name = counted_name("result", &taken);
    if parts
        .iter()
        .any(|part| count_variable(part, &name) > 0 || count_variable(part, PLACEHOLDER) > 0)
    {
        return None;
    }
    Some(name)
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradePipeOperator;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradePipeOperator, Version::new(8, 5), source, expected);
    }

    #[test]
    fn rewrites_a_single_stage() {
        check(
            "<?php
$result = strtoupper(\"Hello World\") |> trim(...);",
            "<?php
$result = trim(strtoupper(\"Hello World\"));",
        );
    }

    #[test]
    fn calls_the_callable_a_call_returns() {
        check(
            "<?php
$result = \"  hello  \" |> $processor->getCallback();
$result = \"  hello  \" |> Processor::getCallback();
$result = \"  hello  \" |> getCallback();",
            "<?php
$result = $processor->getCallback()(\"  hello  \");
$result = Processor::getCallback()(\"  hello  \");
$result = getCallback()(\"  hello  \");",
        );
    }

    #[test]
    fn rewrites_a_chain_through_the_assigned_variable() {
        check(
            "<?php
$value = \" test \";
$result = $value |> trim(...) |> strtoupper(...);",
            "<?php
$value = \" test \";
$result = trim($value);
$result = strtoupper($result);",
        );
    }

    #[test]
    fn rewrites_closures_methods_and_variables() {
        check(
            "<?php
function run($processor, $func)
{
    $processed = \"hello\"
        |> (fn($x) => strtoupper($x))
        |> $processor->process(...)
        |> $func;
}",
            "<?php
function run($processor, $func)
{
    $result = (fn($x) => strtoupper($x))(\"hello\");
    $result = $processor->process($result);
    $processed = $func($result);
}",
        );
    }

    #[test]
    fn rewrites_a_statement_without_assignment() {
        check(
            "<?php
$value |> Logger::log(...);",
            "<?php
Logger::log($value);",
        );
    }

    #[test]
    fn skips_a_stage_that_is_not_callable() {
        let source = "<?php
$result = \"hello\" |> \"not_callable\";";
        check(source, source);
    }

    #[test]
    fn skips_a_stage_reading_the_assigned_variable() {
        let source = "<?php
$result = $value |> trim(...) |> (fn($x) => $x . $result);";
        check(source, source);
    }
}
