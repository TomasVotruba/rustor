//! Rewrites a closure whose body is a single `return` of an expression into the arrow function PHP 7.4
//! added, dropping the by-value `use` clause the arrow form captures automatically. Comments above the
//! `return` move in front of the arrow function.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Arena, ExprArrowFunction, ExprClosure, IntoNode, Node};
use php_parser::token::{Token, TokenId};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk;
use rustor_base::rule::internal::precedence;
use rustor_base::rule::internal::snippet;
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
        convert(self.php_version, root, context, None)
    }
}

/// Replaces single-return closures with arrow functions; with a max length, only those whose arrow
/// function fits on one line of at most that many characters.
pub(crate) fn convert<'a>(
    php_version: Option<Version>,
    root: &mut Node<'a>,
    context: &FileContext<'a>,
    max_length: Option<usize>,
) -> bool {
    if php_version.is_some_and(|version| version.less(&Version::new(7, 4))) {
        return false;
    }
    // an arrow function is not a constant expression, so a closure there has to stay a closure
    let constant_closures = constant_expression_closures(root);
    let arena = context.arena;
    // the walk reaches an outer closure before its inner one, so repeat it until nothing changes
    let mut any_changed = false;
    let mut changed = true;
    while changed {
        changed = false;
        let assigned = assigned_closures(root);
        let surroundings = if max_length.is_some() {
            surrounding_lengths(root)
        } else {
            HashMap::new()
        };
        nodewalk::replace(root, &mut |node| {
            let Node::ExprClosure(closure) = node else {
                return None;
            };
            let closure_address = address(closure);
            if constant_closures.contains(&closure_address) {
                return None;
            }
            // the parentheses around an assigned arrow function count too
            let surrounding = surroundings
                .get(&closure_address)
                .map(|length| length + if assigned.contains(&closure_address) { 2 } else { 0 });
            if let Some(max_length) = max_length
                && !fits_on_one_line(closure, surrounding, max_length)
            {
                return None;
            }
            let arrow_function = as_arrow_function(arena, closure)?;
            changed = true;
            // like Rector, an arrow function assigned to a variable reads as one value in parentheses
            if assigned.contains(&closure_address) {
                return Some(precedence::wrap(arena, arrow_function));
            }
            Some(arrow_function)
        });
        any_changed |= changed;
    }
    any_changed
}

/// Whether the line the closure collapses to, from its first non-space character, is at most max_length
/// characters; surrounding is the length of the rest of that line.
fn fits_on_one_line(closure: &ExprClosure<'_>, surrounding: Option<usize>, max_length: usize) -> bool {
    let Some(surrounding) = surrounding else {
        return false;
    };
    let Some([Node::StmtReturn(return_stmt)]) = closure.stmts.as_deref() else {
        return false;
    };
    let Some(returned) = return_stmt.expr.as_ref() else {
        return false;
    };
    let params: std::vec::Vec<String> = closure.params.iter().flatten().map(snippet::print).collect();
    let static_marker = if closure.static_tkn.is_some() { "static " } else { "" };
    let by_reference = if closure.ampersand_tkn.is_some() { "&" } else { "" };
    let mut arrow_function = format!("{static_marker}fn{by_reference} ({})", params.join(", "));
    if let Some(return_type) = closure.return_type.as_ref() {
        arrow_function.push_str(": ");
        arrow_function.push_str(&snippet::print(return_type));
    }
    arrow_function.push_str(" => ");
    arrow_function.push_str(&snippet::print(returned));
    !arrow_function.contains('\n') && surrounding + arrow_function.chars().count() <= max_length
}

/// For each closure, the length of the text sharing a line with it: before its start, from the line's first
/// non-space character, and after its closing brace.
fn surrounding_lengths(root: &Node<'_>) -> HashMap<usize, usize> {
    let mut bounds: std::vec::Vec<(usize, *const Token<'_>, *const Token<'_>)> = std::vec::Vec::new();
    nodewalk::inspect(root, &mut |node| {
        if let Node::ExprClosure(closure) = node
            && let Some(first) = closure.static_tkn.or(closure.function_tkn)
            && let Some(close) = closure.close_curly_bracket_tkn
        {
            bounds.push((address(closure), std::ptr::from_ref(first), std::ptr::from_ref(close)));
        }
        true
    });
    let mut source = std::vec::Vec::new();
    let mut starts: HashMap<*const Token<'_>, usize> = HashMap::new();
    let mut ends: HashMap<*const Token<'_>, usize> = HashMap::new();
    nodewalk::for_each_token(root, &mut |token| {
        for trivia in token.free_floating.unwrap_or_default() {
            source.extend_from_slice(trivia.bytes());
        }
        starts.insert(std::ptr::from_ref(token), source.len());
        source.extend_from_slice(token.bytes());
        ends.insert(std::ptr::from_ref(token), source.len());
    });
    let source = String::from_utf8_lossy(&source);
    bounds
        .into_iter()
        .filter_map(|(closure, first, close)| {
            let start = *starts.get(&first)?;
            let end = *ends.get(&close)?;
            let before = &source.get(..start)?;
            let before = before.rfind('\n').map_or(*before, |newline| &before[newline + 1..]);
            let after = source.get(end..)?;
            let after = after.find('\n').map_or(after, |newline| &after[..newline]);
            Some((
                closure,
                before.trim_start().chars().count() + after.trim_end().chars().count(),
            ))
        })
        .collect()
}

fn address(closure: &ExprClosure<'_>) -> usize {
    std::ptr::from_ref(closure) as usize
}

/// The closures assigned to a variable.
fn assigned_closures(root: &Node<'_>) -> HashSet<usize> {
    let mut closures = HashSet::new();
    nodewalk::inspect(root, &mut |node| {
        if let Node::ExprAssign(assign) = node
            && let Some(Node::ExprClosure(closure)) = assign.expr.as_ref()
        {
            closures.insert(address(closure));
        }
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
        let source = "<?php $double = fn($item) => $item * 2;";
        check(source, source);
    }

    #[test]
    fn skips_before_php_74() {
        let source = "<?php $double = function ($item) { return $item * 2; };";
        assert_rule(&ClosureToArrowFunction::new(Some(Version::new(7, 3))), source, source);
    }
}
