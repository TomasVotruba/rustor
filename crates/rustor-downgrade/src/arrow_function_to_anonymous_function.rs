//! Turns an arrow function, which PHP 7.4 added, into a closure returning its
//! expression, binding by value the outer variables the arrow function
//! captured implicitly.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{ExprArrowFunction, Node};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::{self, node_id};
use rustor_base::rule::internal::funccall::single_name_part;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{inspect, leading_token, line_indentations, token_text};
use rustor_base::rule::internal::snippet::print;

/// Superglobals are always in scope and cannot be bound with use.
const SUPERGLOBALS: [&str; 9] = [
    "GLOBALS", "_SERVER", "_GET", "_POST", "_FILES", "_COOKIE", "_SESSION", "_REQUEST", "_ENV",
];

/// Functions reaching variables by a name the code does not spell out.
const DYNAMIC_SCOPE_FUNCTIONS: [&str; 3] = ["compact", "extract", "get_defined_vars"];

/// Converts arrow functions to closures.
pub struct ArrowFunctionToAnonymousFunction;

/// Where an arrow function and its expression start in the source.
struct Layout {
    indent: String,
    expr_indent: String,
}

impl Rule for ArrowFunctionToAnonymousFunction {
    fn name(&self) -> &'static str {
        "arrow-function-to-anonymous-function"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["fn"]
    }

    /// Rewrites root in place, innermost arrow functions first. An arrow
    /// function that reaches variables dynamically, holds an anonymous class
    /// or a multiline string, is left alone, and so is every arrow function
    /// around it.
    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let layouts = layouts(root);
        if layouts.is_empty() {
            return false;
        }
        let mut changed_any = false;
        loop {
            let mut changed = false;
            downgrade::replace_with_parent(root, &mut |node, parent| {
                let Node::ExprArrowFunction(arrow) = &*node else {
                    return None;
                };
                if arrow.expr.as_ref().is_none_or(contains_arrow_function) {
                    return None;
                }
                let layout = layouts.get(&node_id(node))?;
                let code = convert(arrow, layout)?;
                let replacement = downgrade::replace_expression(context.arena, &code, node, parent)?;
                changed = true;
                Some(replacement)
            });
            if !changed {
                return changed_any;
            }
            changed_any = true;
        }
    }
}

/// The layout of every parsed arrow function, by [`node_id`], read from the
/// printed tree before any change.
fn layouts(root: &Node<'_>) -> HashMap<usize, Layout> {
    let mut arrows = Vec::new();
    let mut starts = HashSet::new();
    inspect(root, &mut |node| {
        if let Node::ExprArrowFunction(arrow) = node
            && arrow.position.is_some()
            && let Some(expr) = arrow.expr.as_ref()
            && expr.position().is_some()
            && let (Some(arrow_leading), Some(expr_leading)) = (leading_token(node), leading_token(expr))
        {
            let arrow_start = std::ptr::from_ref(arrow_leading);
            let expr_start = std::ptr::from_ref(expr_leading);
            starts.insert(arrow_start);
            starts.insert(expr_start);
            arrows.push((node_id(node), arrow_start, expr_start));
        }
        true
    });
    let indentations = line_indentations(root, &starts);
    arrows
        .into_iter()
        .map(|(id, arrow_start, expr_start)| {
            let layout = Layout {
                indent: indentations.get(&arrow_start).cloned().unwrap_or_default(),
                expr_indent: indentations.get(&expr_start).cloned().unwrap_or_default(),
            };
            (id, layout)
        })
        .collect()
}

/// The closure code standing in for the arrow function.
fn convert(arrow: &ExprArrowFunction<'_>, layout: &Layout) -> Option<String> {
    let uses = captured_variables(arrow)?;
    let mut head = String::new();
    for group in arrow.attr_groups.iter().flatten() {
        head.push_str(&print(group));
        head.push(' ');
    }
    if arrow.static_tkn.is_some() {
        head.push_str("static ");
    }
    head.push_str("function ");
    if arrow.ampersand_tkn.is_some() {
        head.push('&');
    }
    let params: Vec<String> = arrow.params.iter().flatten().map(print).collect();
    head.push_str(&format!("({})", params.join(", ")));
    if !uses.is_empty() {
        head.push_str(&format!(" use (${})", uses.join(", $")));
    }
    if let Some(return_type) = &arrow.return_type {
        head.push_str(&format!(": {}", print(return_type)));
    }

    let mut expr = arrow.expr.as_ref()?;
    while let Node::ExprBrackets(brackets) = expr {
        expr = brackets.expr.as_ref()?;
    }
    let statement = match expr {
        Node::ExprThrow(throw) => format!("throw {}", throw.expr.as_ref().map(print).unwrap_or_default()),
        _ => format!("return {}", print(expr)),
    };
    let body_indent = format!("{}    ", layout.indent);
    let delta = body_indent.len() as isize - layout.expr_indent.len() as isize;
    let statement = shift_lines(&statement, delta);
    Some(format!("{head} {{\n{body_indent}{statement};\n{}}}", layout.indent))
}

/// The outer variables the arrow function reads, in order of first use: every
/// variable named in it but its parameters, `$this` and the superglobals, and
/// the use list of a closure nested in it. A variable first written by a
/// plain assignment that does not read it is local. None when the arrow
/// function cannot be converted.
fn captured_variables(arrow: &ExprArrowFunction<'_>) -> Option<Vec<String>> {
    let mut excluded: HashSet<&str> = HashSet::from(["this"]);
    for param in arrow.params.iter().flatten() {
        if let Node::Parameter(param) = param
            && let Some(name) = variable_name(param.var.as_ref())
        {
            excluded.insert(name);
        }
    }
    let mut captured = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut supported = true;
    let mut add = |node: Option<&Node<'_>>, seen: &mut HashSet<String>, supported: &mut bool| {
        let Some(name) = variable_name(node) else {
            *supported = false;
            return;
        };
        if seen.contains(name) || excluded.contains(name) || SUPERGLOBALS.contains(&name) {
            return;
        }
        seen.insert(name.to_string());
        captured.push(name.to_string());
    };
    let expr = arrow.expr.as_ref()?;
    inspect(expr, &mut |node| {
        if !supported {
            return false;
        }
        match node {
            Node::ExprVariable(_) => add(Some(node), &mut seen, &mut supported),
            Node::ExprClosure(closure) => {
                for closure_use in closure.uses.iter().flatten() {
                    if let Node::ExprClosureUse(closure_use) = closure_use {
                        add(closure_use.var.as_ref(), &mut seen, &mut supported);
                    }
                }
                return false;
            }
            Node::StmtFunction(_)
            | Node::StmtClass(_)
            | Node::ScalarHeredoc(_)
            | Node::ExprEval(_)
            | Node::ExprInclude(_)
            | Node::ExprIncludeOnce(_)
            | Node::ExprRequire(_)
            | Node::ExprRequireOnce(_) => supported = false,
            Node::ScalarString(_) | Node::ScalarEncapsed(_) => {
                if token_text(node).contains('\n') {
                    supported = false;
                }
            }
            Node::ExprFunctionCall(call) => {
                if let Some(part) = single_name_part(call.function.as_ref())
                    && DYNAMIC_SCOPE_FUNCTIONS.contains(&text(part.value).to_lowercase().as_str())
                {
                    supported = false;
                }
            }
            Node::ExprAssign(assign) => {
                if let Some(name) = variable_name(assign.var.as_ref())
                    && !seen.contains(name)
                    && !assign.expr.as_ref().is_some_and(|expr| reads_variable(expr, name))
                {
                    seen.insert(name.to_string());
                }
            }
            _ => {}
        }
        supported
    });
    supported.then_some(captured)
}

fn reads_variable(expr: &Node<'_>, name: &str) -> bool {
    let mut found = false;
    inspect(expr, &mut |node| {
        if variable_name(Some(node)) == Some(name) {
            found = true;
        }
        !found
    });
    found
}

fn contains_arrow_function(expr: &Node<'_>) -> bool {
    let mut found = false;
    inspect(expr, &mut |node| {
        if matches!(node, Node::ExprArrowFunction(_)) {
            found = true;
        }
        !found
    });
    found
}

/// A variable's name without `$`, none for a variable variable.
fn variable_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::ExprVariable(variable)) = node else {
        return None;
    };
    let name = identifier_name(variable.name.as_ref())?;
    Some(name.strip_prefix('$').unwrap_or(name))
}

/// Indents every line after the first by delta spaces, or outdents it when
/// delta is negative, as Rector's printer moves a reused expression.
fn shift_lines(text: &str, delta: isize) -> String {
    if delta == 0 {
        return text.to_string();
    }
    let mut lines: Vec<String> = text.split('\n').map(str::to_string).collect();
    for line in lines.iter_mut().skip(1) {
        if delta > 0 {
            if !line.is_empty() {
                *line = format!("{}{line}", " ".repeat(delta.unsigned_abs()));
            }
            continue;
        }
        let spaces = line.len() - line.trim_start_matches(' ').len();
        let removable = spaces.min(delta.unsigned_abs());
        *line = line[removable..].to_string();
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use php_parser::ast::{Arena, Node};
    use php_parser::version::Version;
    use php_parser::{Config, parse};

    use super::ArrowFunctionToAnonymousFunction;
    use rustor_base::rector::{FileContext, Rule};
    use rustor_base::rule::internal::nodewalk::remove_statements;
    use rustor_base::testing::{assert_rule_as, print};

    #[test]
    fn applies() {
        let cases = [
            // binds the captured variables
            (
                r#"<?php
function run()
{
    $delimiter = ",";
    $callable = fn($matches) => $delimiter . strtolower($matches[1]);
}"#,
                r#"<?php
function run()
{
    $delimiter = ",";
    $callable = function ($matches) use ($delimiter) {
        return $delimiter . strtolower($matches[1]);
    };
}"#,
            ),
            // keeps static, the return type and the parameters
            (
                r#"<?php
$callable = static fn(int $number): ?int => $number * 2;"#,
                r#"<?php
$callable = static function (int $number): ?int {
    return $number * 2;
};"#,
            ),
            // turns a thrown expression into a statement
            (
                r#"<?php
return fn () => throw new \LogicException('No initializer.');"#,
                r#"<?php
return function () {
    throw new \LogicException('No initializer.');
};"#,
            ),
            // converts nested arrow functions
            (
                r#"<?php
function run()
{
    return fn ($foo) => fn ($bar) => [$foo, $bar];
}"#,
                r#"<?php
function run()
{
    return function ($foo) {
        return function ($bar) use ($foo) {
            return [$foo, $bar];
        };
    };
}"#,
            ),
            // skips superglobals, $this and locals
            (
                r#"<?php
$callable = fn ($model) => $this->save($_SERVER['x'], $local = $model);"#,
                r#"<?php
$callable = function ($model) {
    return $this->save($_SERVER['x'], $local = $model);
};"#,
            ),
            // leaves an arrow function using compact() alone
            (
                r#"<?php
$callable = fn () => compact('name');"#,
                r#"<?php
$callable = fn () => compact('name');"#,
            ),
        ];
        for (source, expected) in cases {
            assert_rule_as(&ArrowFunctionToAnonymousFunction, Version::new(8, 4), source, expected);
        }
    }

    #[test]
    fn applies_after_lines_removed() {
        let source = r#"<?php
function run()
{
    $removed = [
        1,
        2,
    ];
    $callable = fn($number) => $number * 2;
}"#;
        let arena = Arena::new();
        let config = Config {
            version: Some(Version::new(8, 4)),
        };
        let result = parse(&arena, source.as_bytes(), config).expect("supported version");
        assert!(result.errors.is_empty(), "parse errors: {:?}", result.errors);
        let mut root = result.root.expect("root node");
        // an earlier rule removes the first statement, so parse positions no longer match the printed tree
        let Node::Root(file) = &mut root else {
            panic!("root node");
        };
        let Some(Node::StmtFunction(function)) = file.stmts.as_mut().and_then(|stmts| stmts.first_mut()) else {
            panic!("function");
        };
        let statements = function.stmts.as_mut().expect("statements");
        let mut index = 0;
        remove_statements(&arena, statements, &mut |_| {
            index += 1;
            index == 1
        });

        let context = FileContext::new(&arena, &mut root);
        assert!(ArrowFunctionToAnonymousFunction.apply(&mut root, &context));

        let expected = r#"<?php
function run()
{
    $callable = function ($number) {
        return $number * 2;
    };
}"#;
        assert_eq!(print(&root), expected);
    }
}
