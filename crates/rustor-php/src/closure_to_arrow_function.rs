//! Rewrites a closure whose body is a single `return` of an expression into the arrow function PHP 7.4
//! added, dropping the by-value `use` clause the arrow form captures automatically. Comments above the
//! `return` move in front of the arrow function. As the operand of an operator, an assignment or an arrow
//! function it gets parentheses, as Rector prints it.

use std::collections::HashSet;

use php_parser::ast::{Arena, ExprArrowFunction, ExprClosure, IntoNode, Node};
use php_parser::token::{Token, TokenId};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk;
use rustor_base::rule::internal::precedence;
use rustor_base::rule::internal::tokens::{self, Trivia};

/// Readable in any scope without being captured.
const SUPERGLOBALS: [&str; 9] = [
    "$GLOBALS",
    "$_SERVER",
    "$_GET",
    "$_POST",
    "$_FILES",
    "$_COOKIE",
    "$_SESSION",
    "$_REQUEST",
    "$_ENV",
];

/// Read or write variables by name at run time, which an arrow function does not capture.
const DYNAMIC_SCOPE_FUNCTIONS: [&str; 6] = [
    "compact",
    "extract",
    "get_defined_vars",
    "func_get_args",
    "func_get_arg",
    "func_num_args",
];

/// Replaces a single-return closure with an arrow function.
#[derive(Default)]
pub struct ClosureToArrowFunction {
    pub php_version: Option<Version>,
}

impl ClosureToArrowFunction {
    pub fn new(php_version: Option<Version>) -> Self {
        ClosureToArrowFunction { php_version }
    }
}

impl Rule for ClosureToArrowFunction {
    fn name(&self) -> &'static str {
        "closure-to-arrow-function"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 4)))
        {
            return false;
        }
        // an arrow function is not a constant expression, so a closure there has to stay a closure
        let constant_closures = constant_expression_closures(root);
        let operands = operand_closures(root);
        let arena = context.arena;
        // the walk reaches an outer closure before its inner one, so repeat it until nothing changes
        let mut any_changed = false;
        let mut changed = true;
        while changed {
            changed = false;
            nodewalk::replace(root, &mut |node| {
                let Node::ExprClosure(closure) = node else {
                    return None;
                };
                let closure_address = address(closure);
                if constant_closures.contains(&closure_address) {
                    return None;
                }
                let arrow_function = as_arrow_function(arena, closure)?;
                changed = true;
                if operands.contains(&closure_address) {
                    return Some(precedence::wrap(arena, arrow_function));
                }
                Some(arrow_function)
            });
            any_changed |= changed;
        }
        any_changed
    }
}

fn address(closure: &ExprClosure<'_>) -> usize {
    std::ptr::from_ref(closure) as usize
}

/// The closures standing as an operand of an operator, an assignment or an arrow function: the arrow
/// function replacing one binds looser, so Rector's printer parenthesizes it there.
fn operand_closures(root: &Node<'_>) -> HashSet<usize> {
    let mut closures = HashSet::new();
    nodewalk::inspect(root, &mut |node| {
        let level = precedence::level(node);
        if level == precedence::PRIMARY || level == precedence::THROW {
            return true;
        }
        // between `?` and `:` nothing can reach into it
        let delimited = match node {
            Node::ExprTernary(ternary) => ternary.if_true.as_ref(),
            _ => None,
        };
        let mut is_operator = true;
        nodewalk::inspect(node, &mut |child| {
            if std::mem::take(&mut is_operator) {
                return true;
            }
            if let Node::ExprClosure(closure) = child
                && !delimited.is_some_and(|delimited| std::ptr::eq(delimited, child))
            {
                closures.insert(address(closure));
            }
            false
        });
        true
    });
    closures
}

/// The outermost closures inside an attribute, a constant, a property or parameter default or a static
/// variable initializer. A closure's own body is ordinary code, so one nested in it may still go.
fn constant_expression_closures(root: &Node<'_>) -> HashSet<usize> {
    let mut closures = HashSet::new();
    nodewalk::inspect(root, &mut |node| {
        let constant_expression = match node {
            Node::Attribute(_) => Some(node),
            Node::StmtConstant(constant) => constant.expr.as_ref(),
            Node::StmtProperty(property) => property.expr.as_ref(),
            Node::Parameter(parameter) => parameter.default_value.as_ref(),
            Node::StmtStaticVar(static_var) => static_var.expr.as_ref(),
            _ => None,
        };
        if let Some(expression) = constant_expression {
            nodewalk::inspect(expression, &mut |child| {
                let Node::ExprClosure(closure) = child else {
                    return true;
                };
                closures.insert(address(closure));
                false
            });
        }
        true
    });
    closures
}

/// The arrow function a closure collapses to, or none when it cannot.
fn as_arrow_function<'a>(arena: &'a Arena, closure: &mut ExprClosure<'a>) -> Option<Node<'a>> {
    let (return_tkn, return_indent) = {
        let Some([Node::StmtReturn(return_stmt)]) = closure.stmts.as_deref() else {
            return None;
        };
        let returned = return_stmt.expr.as_ref()?;
        if !captures_named_variables_only(closure)
            || dropped_tokens_carry_comments(closure)
            || !reads_only_bound_variables(closure, returned)
        {
            return None;
        }
        (
            return_stmt.return_tkn,
            nodewalk::indentation(&closure.stmts.as_deref()?[0]),
        )
    };
    let Some([Node::StmtReturn(return_stmt)]) = closure.stmts.as_deref_mut() else {
        return None;
    };
    let mut returned = return_stmt.expr.take()?;

    // `fn` stands where `function` stood and inherits its trivia
    let mut fn_tkn = tokens::token(arena, TokenId::T_FN, "fn");
    if let Some(function_tkn) = closure.function_tkn {
        fn_tkn = tokens::with_trivia(arena, fn_tkn, function_tkn.free_floating);
    }
    let mut static_tkn = closure.static_tkn;
    match static_tkn.as_mut() {
        Some(leading) => *leading = with_return_comments(arena, leading, return_tkn),
        None => fn_tkn = with_return_comments(arena, fn_tkn, return_tkn),
    }

    // the returned expression moves up to the closure's own line, so a line it spans past its first moves
    // out with it
    if let Some(closing_indent) = closing_brace_indentation(closure)
        && !return_indent.is_empty()
    {
        nodewalk::reindent(arena, &mut returned, &return_indent, &closing_indent);
    }

    // `function ($x)` is spaced, while Rector prints `fn($x)`
    let mut open_parenthesis_tkn = closure.open_parenthesis_tkn;
    if let Some(open) = open_parenthesis_tkn.as_mut()
        && tokens::whitespace_only(open.free_floating)
    {
        *open = tokens::with_trivia(arena, open, None);
    }

    let double_arrow = tokens::token(arena, TokenId::T_DOUBLE_ARROW, "=>");
    Some(
        ExprArrowFunction {
            static_tkn,
            fn_tkn: Some(fn_tkn),
            ampersand_tkn: closure.ampersand_tkn,
            open_parenthesis_tkn,
            params: closure.params.take(),
            separator_tkns: closure.separator_tkns.take(),
            close_parenthesis_tkn: closure.close_parenthesis_tkn,
            colon_tkn: closure.colon_tkn,
            return_type: closure.return_type.take(),
            double_arrow_tkn: Some(tokens::with_trivia(arena, double_arrow, tokens::whitespace(arena, " "))),
            expr: Some(returned),
            ..Default::default()
        }
        .node(arena),
    )
}

/// The indentation of the line the closure's body closes on.
fn closing_brace_indentation(closure: &ExprClosure<'_>) -> Option<String> {
    let close = closure.close_curly_bracket_tkn?;
    let mut bytes = std::vec::Vec::new();
    for trivia in close.free_floating.unwrap_or_default() {
        bytes.extend_from_slice(trivia.bytes());
    }
    let text = String::from_utf8_lossy(&bytes);
    let newline = text.rfind('\n')?;
    let indent = &text[newline + 1..];
    indent
        .trim_start_matches([' ', '\t'])
        .is_empty()
        .then(|| indent.to_string())
}

/// Whether every `use` entry captures a named variable.
fn captures_named_variables_only(closure: &ExprClosure<'_>) -> bool {
    closure.uses.iter().flatten().all(|use_node| {
        matches!(use_node, Node::ExprClosureUse(closure_use) if variable_name(closure_use.var.as_ref()).is_some())
    })
}

/// Whether every variable the body reads is one the closure already binds.
fn reads_only_bound_variables(closure: &ExprClosure<'_>, body: &Node<'_>) -> bool {
    let mut bound: HashSet<String> = HashSet::from(["$this".to_string()]);
    for param in closure.params.iter().flatten() {
        let Node::Parameter(param) = param else {
            return false;
        };
        let Some(name) = variable_name(param.var.as_ref()) else {
            return false;
        };
        bound.insert(name.to_string());
    }
    for use_node in closure.uses.iter().flatten() {
        let Node::ExprClosureUse(closure_use) = use_node else {
            return false;
        };
        let Some(name) = variable_name(closure_use.var.as_ref()) else {
            return false;
        };
        if closure_use.ampersand_tkn.is_none() {
            bound.insert(name.to_string());
        }
    }
    reads_only(body, &bound)
}

/// Whether every variable body reads is in bound. A nested arrow function adds its own parameters for its
/// body and an anonymous class body reads nothing of the closure; a nested closure, a variable variable or
/// a call reading variables by name fails the check.
fn reads_only(body: &Node<'_>, bound: &HashSet<String>) -> bool {
    let mut ok = true;
    nodewalk::inspect(body, &mut |node| {
        if !ok {
            return false;
        }
        match node {
            Node::ExprVariable(_) => {
                let readable =
                    variable_name(Some(node)).is_some_and(|name| bound.contains(name) || SUPERGLOBALS.contains(&name));
                if !readable {
                    ok = false;
                }
            }
            Node::ExprFunctionCall(call) => {
                if let Some(part) = funccall::single_name_part(call.function.as_ref())
                    && DYNAMIC_SCOPE_FUNCTIONS.contains(&text(part.value).to_lowercase().as_str())
                {
                    ok = false;
                }
            }
            Node::ExprClosure(_) => ok = false,
            Node::StmtClass(class) => {
                // only the constructor arguments of an anonymous class run in the closure's scope
                for argument in class.args.iter().flatten() {
                    if !reads_only(argument, bound) {
                        ok = false;
                    }
                }
                return false;
            }
            Node::ExprArrowFunction(arrow_function) => {
                ok = reads_only_in_arrow_function(arrow_function, bound);
                return false;
            }
            _ => {}
        }
        ok
    });
    ok
}

fn reads_only_in_arrow_function(arrow_function: &ExprArrowFunction<'_>, bound: &HashSet<String>) -> bool {
    let mut inner_bound = bound.clone();
    for param in arrow_function.params.iter().flatten() {
        let Node::Parameter(param) = param else {
            return false;
        };
        let Some(name) = variable_name(param.var.as_ref()) else {
            return false;
        };
        inner_bound.insert(name.to_string());
    }
    arrow_function
        .expr
        .as_ref()
        .is_none_or(|expr| reads_only(expr, &inner_bound))
}

/// The name a variable is written with, `$` included; none for a variable variable.
fn variable_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    match node {
        Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()),
        _ => None,
    }
}

/// Whether a comment hangs off any of the tokens the rewrite discards. The comments above the `return`
/// move in front of the arrow function, unless one is an `@var` narrowing a variable the body sees.
fn dropped_tokens_carry_comments(closure: &ExprClosure<'_>) -> bool {
    let mut dropped: std::vec::Vec<Option<&Token<'_>>> = vec![
        closure.use_tkn,
        closure.use_open_parenthesis_tkn,
        closure.use_close_parenthesis_tkn,
        closure.open_curly_bracket_tkn,
        closure.close_curly_bracket_tkn,
    ];
    dropped.extend(closure.use_separator_tkns.iter().flatten().map(|token| Some(*token)));
    if let Some([Node::StmtReturn(return_stmt)]) = closure.stmts.as_deref() {
        dropped.push(return_stmt.semi_colon_tkn);
        if narrows_variable(return_stmt.return_tkn) {
            return true;
        }
    }
    for use_node in closure.uses.iter().flatten() {
        dropped.push(nodewalk::leading_token(use_node));
    }
    dropped.into_iter().any(carries_comment)
}

fn narrows_variable(return_tkn: Option<&Token<'_>>) -> bool {
    return_tkn
        .and_then(|token| token.free_floating)
        .unwrap_or_default()
        .iter()
        .any(|trivia| trivia.id == TokenId::T_DOC_COMMENT && text(trivia.value).contains("@var"))
}

fn carries_comment(token: Option<&Token<'_>>) -> bool {
    token
        .and_then(|token| token.free_floating)
        .unwrap_or_default()
        .iter()
        .any(|trivia| trivia.id == TokenId::T_COMMENT || trivia.id == TokenId::T_DOC_COMMENT)
}

/// The leading token with the comments above the dropped `return` put in front of it. On a line of its own
/// the arrow function keeps its indentation under them; inline, the comments keep the layout they had
/// above the `return`.
fn with_return_comments<'a>(arena: &'a Arena, leading: &Token<'a>, return_tkn: Option<&Token<'a>>) -> &'a Token<'a> {
    let Some(return_tkn) = return_tkn.filter(|token| carries_comment(Some(token))) else {
        return arena.alloc(*leading);
    };
    let leading_trivia = leading.free_floating.unwrap_or_default();
    let return_trivia = return_tkn.free_floating.unwrap_or_default();
    let mut bytes = std::vec::Vec::new();
    for trivia in leading_trivia {
        bytes.extend_from_slice(trivia.bytes());
    }
    let leading_text = String::from_utf8_lossy(&bytes);
    let mut moved: std::vec::Vec<Token<'a>> = leading_trivia.to_vec();
    match leading_text.rfind('\n') {
        None => moved.extend_from_slice(return_trivia),
        Some(newline) => {
            let indentation = &leading_text[newline + 1..];
            for trivia in return_trivia {
                if trivia.id != TokenId::T_COMMENT && trivia.id != TokenId::T_DOC_COMMENT {
                    continue;
                }
                let separator = if trivia.bytes().ends_with(b"\n") {
                    indentation.to_string()
                } else {
                    format!("\n{indentation}")
                };
                moved.push(*trivia);
                if let Some([space]) = tokens::whitespace(arena, &separator) {
                    moved.push(*space);
                }
            }
        }
    }
    let trivia: Trivia<'a> = Some(arena.alloc_slice_copy(&moved));
    tokens::with_trivia(arena, leading, trivia)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&ClosureToArrowFunction::default(), source, expected);
    }

    #[test]
    fn converts_a_one_line_closure() {
        check(
            "<?php $double = function ($item) { return $item * 2; };",
            "<?php $double = (fn($item) => $item * 2);",
        );
    }

    #[test]
    fn drops_a_by_value_use_clause() {
        check(
            "<?php $scale = function ($item) use ($rate) { return $item * $rate; };",
            "<?php $scale = (fn($item) => $item * $rate);",
        );
    }

    #[test]
    fn converts_a_closure_with_no_parameters() {
        check(
            "<?php $now = function () { return time(); };",
            "<?php $now = (fn() => time());",
        );
    }

    #[test]
    fn keeps_a_parameter_type_and_default() {
        check(
            "<?php $pad = function (string $text, int $width = 10) { return str_pad($text, $width); };",
            "<?php $pad = (fn(string $text, int $width = 10) => str_pad($text, $width));",
        );
    }

    #[test]
    fn keeps_a_return_type() {
        check(
            "<?php $double = function ($item): int { return $item * 2; };",
            "<?php $double = (fn($item): int => $item * 2);",
        );
    }

    #[test]
    fn keeps_the_static_marker() {
        check(
            "<?php $double = static function ($item) { return $item * 2; };",
            "<?php $double = (static fn($item) => $item * 2);",
        );
    }

    #[test]
    fn converts_a_closure_reading_this() {
        check(
            "<?php $rate = function ($item) { return $item * $this->rate; };",
            "<?php $rate = (fn($item) => $item * $this->rate);",
        );
    }

    #[test]
    fn converts_a_closure_reading_a_superglobal() {
        check(
            "<?php $host = function () { return $_SERVER['HTTP_HOST']; };",
            "<?php $host = (fn() => $_SERVER['HTTP_HOST']);",
        );
    }

    #[test]
    fn converts_a_closure_written_over_several_lines() {
        check(
            "<?php $double = function ($item) {\n    return $item * 2;\n};",
            "<?php $double = (fn($item) => $item * 2);",
        );
    }

    #[test]
    fn converts_a_closure_passed_as_an_argument() {
        check(
            "<?php $prices = array_map(function ($item) { return $item->price; }, $items);",
            "<?php $prices = array_map(fn($item) => $item->price, $items);",
        );
    }

    #[test]
    fn parenthesizes_a_multi_line_assigned_closure() {
        check(
            "<?php\nfunction run($b) {\n    $sum = function ($a) use ($b) {\n        return $a\n            + $b;\n    };\n}",
            "<?php\nfunction run($b) {\n    $sum = (fn($a) => $a\n        + $b);\n}",
        );
    }

    #[test]
    fn parenthesizes_an_assigned_closure_but_not_one_passed_as_an_argument() {
        check(
            "<?php $filter = function (array $items) { return array_filter($items, function ($item) { return $item > 1; }); };",
            "<?php $filter = (fn(array $items) => array_filter($items, fn($item) => $item > 1));",
        );
    }

    #[test]
    fn keeps_an_immediately_invoked_closure_in_its_parentheses() {
        check(
            "<?php $one = (function () { return 1; })();",
            "<?php $one = (fn() => 1)();",
        );
    }

    #[test]
    fn parenthesizes_a_closure_right_of_an_operator_or_inside_an_arrow_function() {
        check(
            "<?php $callback = $given ?? function () { return 1; };",
            "<?php $callback = $given ?? (fn() => 1);",
        );
        check(
            "<?php return fn($a) => function () use ($a) { return $a; };",
            "<?php return fn($a) => (fn() => $a);",
        );
    }

    #[test]
    fn keeps_a_closure_delimited_by_its_parent_without_parentheses() {
        check(
            "<?php return $a ? function () { return 1; } : null;",
            "<?php return $a ? fn() => 1 : null;",
        );
        check("<?php return [function () { return 1; }];", "<?php return [fn() => 1];");
    }

    #[test]
    fn wraps_a_closure_an_operator_follows() {
        check(
            "<?php $same = function ($a) { return $a; } === $other;",
            "<?php $same = (fn($a) => $a) === $other;",
        );
    }

    #[test]
    fn wraps_a_closure_in_a_ternary_condition() {
        check(
            "<?php $value = function () { return 1; } ? 'yes' : 'no';",
            "<?php $value = (fn() => 1) ? 'yes' : 'no';",
        );
    }

    #[test]
    fn moves_a_comment_above_the_return_in_front_of_an_argument_like_rector() {
        check(
            "<?php\n$issues = array_filter($issues, function ($issue) {\n    // Exclude pull requests\n    return ! isset($issue['pull_request']);\n});",
            "<?php\n$issues = array_filter($issues, \n    // Exclude pull requests\n    fn($issue) => ! isset($issue['pull_request']));",
        );
    }

    #[test]
    fn leaves_a_by_reference_use_clause() {
        let source = "<?php $add = function ($item) use (&$total) { return $total += $item; };";
        check(source, source);
    }

    #[test]
    fn leaves_a_body_of_several_statements() {
        let source = "<?php $double = function ($item) { $result = $item * 2; return $result; };";
        check(source, source);
    }

    #[test]
    fn leaves_a_body_that_returns_nothing() {
        let source = "<?php $log = function ($item) { echo $item; };";
        check(source, source);
    }

    #[test]
    fn leaves_a_bare_return() {
        let source = "<?php $nothing = function () { return; };";
        check(source, source);
    }

    #[test]
    fn leaves_an_empty_body() {
        let source = "<?php $noop = function () {};";
        check(source, source);
    }

    #[test]
    fn leaves_a_variable_that_is_neither_a_parameter_nor_captured() {
        let source = "<?php $scale = function ($item) { return $item * $rate; };";
        check(source, source);
    }

    #[test]
    fn converts_a_nested_pair_of_closures() {
        check(
            "<?php $wrap = function ($item) { return function () use ($item) { return $item; }; };",
            "<?php $wrap = (fn($item) => fn() => $item);",
        );
    }

    #[test]
    fn converts_a_chain_of_nested_closures() {
        check(
            "<?php $wrap = function ($foo) { return function ($bar) use ($foo) { return function () use ($foo, $bar) { return [$foo, $bar]; }; }; };",
            "<?php $wrap = (fn($foo) => fn($bar) => fn() => [$foo, $bar]);",
        );
    }

    #[test]
    fn leaves_the_outer_closure_when_an_inner_arrow_function_reads_an_unbound_variable() {
        check(
            "<?php $wrap = function ($item) { return function () use ($item, $rate) { return $item * $rate; }; };",
            "<?php $wrap = function ($item) { return fn() => $item * $rate; };",
        );
    }

    #[test]
    fn leaves_the_outer_closure_when_it_reads_a_name_only_an_inner_arrow_function_binds() {
        let source = "<?php $wrap = function () { return [fn($item) => $item, $item]; };";
        check(source, source);
    }

    #[test]
    fn drops_a_by_reference_capture_the_body_never_reads() {
        check(
            "<?php $wrap = function () use (&$total) { return 1; };",
            "<?php $wrap = (fn() => 1);",
        );
    }

    #[test]
    fn leaves_a_by_reference_capture_an_inner_arrow_function_reads() {
        let source = "<?php $wrap = function () use (&$total) { return fn() => $total; };";
        check(source, source);
    }

    #[test]
    fn converts_a_closure_returning_an_anonymous_class_whose_body_names_its_own_variables() {
        check(
            "<?php $make = function ($item) use (&$total) { return new class { public function __construct($total) {} }; };",
            "<?php $make = (fn($item) => new class { public function __construct($total) {} });",
        );
    }

    #[test]
    fn leaves_an_anonymous_class_constructed_with_an_unbound_variable() {
        let source =
            "<?php $make = function () { return new class($rate) { public function __construct($rate) {} }; };";
        check(source, source);
    }

    #[test]
    fn leaves_a_variable_variable() {
        let source = "<?php $read = function ($name) { return $$name; };";
        check(source, source);
    }

    #[test]
    fn leaves_a_closure_that_reads_its_captures_through_compact() {
        let source = "<?php $pack = function () use ($test) { return compact('test'); };";
        check(source, source);
    }

    #[test]
    fn leaves_a_closure_calling_a_fully_qualified_get_defined_vars() {
        let source = "<?php $scope = function () use ($test) { return \\get_defined_vars(); };";
        check(source, source);
    }

    #[test]
    fn leaves_a_closure_inside_an_attribute_argument() {
        let source = "<?php class Handler { #[Idempotency(key: static function ($command) { return $command->key; })] public function run() {} }";
        check(source, source);
    }

    #[test]
    fn leaves_closures_inside_constant_expressions() {
        let source = "<?php const A = static function ($x) { return $x; }; class C { public const B = [static function ($x) { return $x; }]; public $p = static function ($x) { return $x; }; public function run($c = static function ($x) { return $x; }) { static $d = static function ($x) { return $x; }; } }";
        check(source, source);
    }

    #[test]
    fn collapses_a_closure_nested_in_the_body_of_a_constant_expression_closure() {
        check(
            "<?php class C { public const D = static function (array $items): array { $result = array_map(function ($item) { return $item * 2; }, $items); return $result; }; }",
            "<?php class C { public const D = static function (array $items): array { $result = array_map(fn($item) => $item * 2, $items); return $result; }; }",
        );
    }

    #[test]
    fn moves_a_comment_above_the_return_in_front_of_an_inline_arrow_function() {
        check(
            "<?php $double = function ($item) {\n    // twice\n    return $item * 2;\n};",
            "<?php $double = \n    // twice\n    (fn($item) => $item * 2);",
        );
    }

    #[test]
    fn moves_the_comments_above_the_return_over_an_arrow_function_on_its_own_line() {
        check(
            "<?php\nfunction run() {\n    function () {\n        // first\n        /** @psalm-suppress UndefinedFunction */\n        return ff();\n    };\n}",
            "<?php\nfunction run() {\n    // first\n    /** @psalm-suppress UndefinedFunction */\n    fn() => ff();\n}",
        );
    }

    #[test]
    fn moves_a_comment_above_the_return_of_a_static_closure_in_front_of_static() {
        check(
            "<?php\nstatic function () {\n    /** @psalm-pure */\n    return 1;\n};",
            "<?php\n/** @psalm-pure */\nstatic fn() => 1;",
        );
    }

    #[test]
    fn leaves_an_var_docblock_above_the_return() {
        let source = "<?php $count = function (object $query) {\n    /** @var \\ArrayObject $query */\n    return $query->count();\n};";
        check(source, source);
    }

    #[test]
    fn leaves_a_comment_after_the_returned_expression() {
        let source = "<?php $double = function ($item) {\n    return $item * 2; // twice\n};";
        check(source, source);
    }

    #[test]
    fn leaves_an_arrow_function_alone() {
        let source = "<?php $double = (fn($item) => $item * 2);";
        check(source, source);
    }

    #[test]
    fn skips_before_php_74() {
        let source = "<?php $double = function ($item) { return $item * 2; };";
        assert_rule(&ClosureToArrowFunction::new(Some(Version::new(7, 3))), source, source);
    }
}
