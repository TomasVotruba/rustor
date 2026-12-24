//! Replaces withConsecutive(), removed in PHPUnit 10, with a
//! willReturnCallback() closure asserting the parameters of each call.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Arena, Argument, ExprMethodCall, IntoNode, Node, Vec};
use php_parser::token::{Token, TokenId};
use php_parser::version::Version;
use php_parser::visitor::printer::{Printer, PrinterState};
use php_parser::{Config, parse};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nativetype::{Kind, LazyResolver};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{
    comment_text, indentation, inspect, inspect_mut, leading_token, rewrite_statements, set_leading_trivia,
    token_comments,
};
use rustor_base::rule::internal::phpunit::{
    CallSet, TestClasses, call_name, call_positional_arguments, join_call_to_chain, rewrite_call_in_place,
};
use rustor_base::rule::internal::tokens::{self, Trivia};

/// The TestCase methods, lowercased, that build a constraint; withConsecutive()
/// evaluates such an item rather than comparing it for equality.
const CONSTRAINT_FACTORIES: &[&str] = &[
    "anything",
    "arrayhaskey",
    "callback",
    "containsequal",
    "containsidentical",
    "containsonly",
    "containsonlyinstancesof",
    "countof",
    "directoryexists",
    "equalto",
    "equaltocanonicalizing",
    "equaltoignoringcase",
    "equaltowithdelta",
    "fileexists",
    "greaterthan",
    "greaterthanorequal",
    "identicalto",
    "isempty",
    "isfalse",
    "isfinite",
    "isinfinite",
    "isinstanceof",
    "isjson",
    "islist",
    "isnan",
    "isnull",
    "isreadable",
    "istrue",
    "istype",
    "iswritable",
    "lessthan",
    "lessthanorequal",
    "logicaland",
    "logicalnot",
    "logicalor",
    "logicalxor",
    "matches",
    "matchesregularexpression",
    "objectequals",
    "stringcontains",
    "stringendswith",
    "stringstartswith",
];

const LINE_MARKER: &str = "/*reco-line-marker*/";

/// Rewrites
///
/// ```php
/// $mock->expects($this->exactly(2))
///     ->method('run')
///     ->withConsecutive([1, $value], [2, $value])
///     ->willReturnOnConsecutiveCalls('a', 'b');
/// ```
///
/// to a `$matcher = $this->exactly(2);` statement and a willReturnCallback()
/// closure with one `if ($matcher->numberOfInvocations() === N)` block per
/// call, asserting each parameter and returning that call's value.
///
/// Only a chain of expects(), method(), withConsecutive() of array literals and
/// at most one of willReturn(), willReturnOnConsecutiveCalls() with a value per
/// call, willReturnSelf(), willReturnArgument() and willThrowException()
/// changes. A scalar literal, or a variable provably holding a scalar, is
/// compared with assertSame(); a constraint factory call is evaluated with
/// assertThat(); any other variable, property, constant, array, object or
/// closure is compared with assertEquals(). A call to another method may build
/// a constraint, so it leaves the statement alone, and so does a method
/// already using `$matcher` or `$parameters`.
#[derive(Default)]
pub struct WithConsecutive {
    class_registry: Option<Arc<Registry>>,
}

impl WithConsecutive {
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for WithConsecutive {
    fn name(&self) -> &'static str {
        "with-consecutive"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let calls = test_classes.calls(root);
        if calls.is_empty() {
            return false;
        }
        let scalars = scalar_variables(root, context);
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            if !test_classes.is_test_case(class) {
                return true;
            }
            for statement in class.stmts.iter_mut().flatten() {
                if !matches!(statement, Node::StmtClassMethod(_)) {
                    continue;
                }
                // a method with its own `$matcher` can only take the checks into a callback it already has
                let merge = match reserved_variable(statement) {
                    Reserved::None => false,
                    Reserved::Matcher => true,
                    Reserved::Other => continue,
                };
                rewrite_statements(statement, &mut |statements| {
                    changed |= rewrite(arena, statements, merge, &calls, &scalars)
                });
            }
            true
        });
        changed
    }
}

/// The variables, by address, among withConsecutive() items that provably hold
/// a scalar. The resolver borrows the tree, so it is asked up front.
fn scalar_variables<'a>(root: &Node<'a>, context: &FileContext<'a>) -> HashSet<usize> {
    let resolver = LazyResolver::cached(root, context);
    let mut scalars = HashSet::new();
    inspect(root, &mut |node| {
        if !matches!(node, Node::ExprMethodCall(_))
            || !call_name(node).is_some_and(|name| name.eq_ignore_ascii_case("withConsecutive"))
        {
            return true;
        }
        for argument in call_positional_arguments(node).unwrap_or_default() {
            let Some(Node::ExprArray(array)) = &argument.expr else {
                continue;
            };
            for item in array.items.iter().flatten() {
                if let Node::ExprArrayItem(item) = item
                    && let Some(value @ Node::ExprVariable(variable)) = &item.val
                    && matches!(
                        resolver.kind(value),
                        Kind::Int | Kind::Float | Kind::String | Kind::Bool
                    )
                {
                    scalars.insert(&**variable as *const _ as usize);
                }
            }
        }
        true
    });
    scalars
}

/// Whether any statement was rewritten.
fn rewrite<'a>(
    arena: &'a Arena,
    statements: &mut Vec<'a, Node<'a>>,
    merge: bool,
    calls: &CallSet,
    scalars: &HashSet<usize>,
) -> bool {
    let mut changed = false;
    if merge {
        for statement in statements.iter_mut() {
            changed |= merge_into_callback(arena, statement, calls, scalars).is_some();
        }
        return changed;
    }
    let all = std::mem::replace(statements, Vec::new_in(arena));
    for (index, mut statement) in all.into_iter().enumerate() {
        if matches!(statement, Node::StmtExpression(_))
            && let Some(matcher_assign) = refactor(arena, &mut statement, index == 0, calls, scalars)
        {
            statements.push(matcher_assign);
            changed = true;
        }
        statements.push(statement);
    }
    changed
}

fn has_single_argument(call: &Node<'_>) -> bool {
    matches!(call, Node::ExprMethodCall(call) if call.args.as_ref().is_some_and(|arguments| arguments.len() == 1))
}

/// Moves the checks of `->withConsecutive()` into the `->willReturnCallback(function () use ($matcher) { ... })`
/// of the same chain and adds the `->expects($matcher)` the chain lacks.
///
/// Rector merges into any closure without parameters; here it must import `$matcher` and every variable the
/// checks read, and hold a statement on its own line, so the result runs.
fn merge_into_callback<'a>(
    arena: &'a Arena,
    statement: &mut Node<'a>,
    calls: &CallSet,
    scalars: &HashSet<usize>,
) -> Option<()> {
    let Node::StmtExpression(expression) = &*statement else {
        return None;
    };
    let chain_root = expression.expr.as_ref()?;
    let mut consecutive = None;
    let mut callback = None;
    let mut method = false;
    let mut depth = 0;
    let mut expr = chain_root;
    while let Node::ExprMethodCall(call) = expr {
        match call_name(expr)?.to_lowercase().as_str() {
            "method" if !method => method = true,
            "withconsecutive" if consecutive.is_none() => consecutive = Some(depth),
            "willreturncallback" if callback.is_none() => callback = Some(depth),
            _ => return None,
        }
        expr = call.var.as_ref()?;
        depth += 1;
    }
    if !method || !matches!(expr, Node::ExprVariable(_) | Node::ExprPropertyFetch(_)) {
        return None;
    }
    let (consecutive, callback) = (consecutive?, callback?);

    let mut used = UsedVariables::default();
    let parameters_match = ParametersMatch::read(chain_call(chain_root, consecutive)?, calls, scalars, &mut used)?;
    let callback_arguments = call_positional_arguments(chain_call(chain_root, callback)?)?;
    let [callback_argument] = callback_arguments.as_slice() else {
        return None;
    };
    let Some(Node::ExprClosure(closure)) = &callback_argument.expr else {
        return None;
    };
    if closure.static_tkn.is_some() || closure.params.as_ref().is_some_and(|params| !params.is_empty()) {
        return None;
    }
    let imported: HashSet<&str> = closure
        .uses
        .iter()
        .flatten()
        .filter_map(|closure_use| match closure_use {
            Node::ExprClosureUse(closure_use) => closure_use.var.as_ref().and_then(variable_name),
            _ => None,
        })
        .collect();
    if !imported.contains("$matcher") || used.names.iter().any(|name| !imported.contains(name.as_str())) {
        return None;
    }
    let first = closure.stmts.as_ref()?.first()?;
    if !token_comments(leading_token(first)).is_empty() || !starts_line(first) {
        return None;
    }
    let indent = indentation(first);
    let code = format!(
        "function (...$parameters) {{\n{}}}; $base->expects($matcher);",
        parameters_match.code(&indent, &[])
    );
    let mut parsed = parse_statements(arena, &code)?;
    let [Node::StmtExpression(checks), Node::StmtExpression(expects)] = parsed.as_mut_slice() else {
        return None;
    };
    let Some(Node::ExprClosure(checks)) = checks.expr.as_mut() else {
        return None;
    };
    let (params, mut stmts) = (checks.params.take()?, checks.stmts.take()?);
    let mut expects = expects.expr.take()?;
    set_leading_trivia(arena, &mut expects, None);

    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let Some(Node::Argument(argument)) = chain_call_mut(expression.expr.as_mut()?, callback)?
        .args
        .as_mut()?
        .first_mut()
    else {
        return None;
    };
    let Some(Node::ExprClosure(closure)) = argument.expr.as_mut() else {
        return None;
    };
    closure.params = Some(params);
    stmts.extend(closure.stmts.take()?);
    closure.stmts = Some(stmts);

    remove_call(expression, consecutive);
    let mut innermost = expression.expr.as_mut()?;
    while let Node::ExprMethodCall(call) = innermost {
        if !matches!(call.var, Some(Node::ExprMethodCall(_))) {
            if let Node::ExprMethodCall(expects_call) = &mut expects {
                expects_call.var = call.var.take();
            }
            call.var = Some(expects);
            break;
        }
        innermost = call.var.as_mut()?;
    }
    Some(())
}

/// Whether a line break leads the node.
fn starts_line(node: &Node<'_>) -> bool {
    leading_token(node)
        .and_then(|token| token.free_floating)
        .unwrap_or_default()
        .iter()
        .any(|trivia| trivia.value.is_some_and(|value| value.contains(&b'\n')))
}

/// The parts of a mock builder statement, as depths into its chain of method
/// calls, the outermost call at depth 0.
struct Chain {
    expects: usize,
    consecutive: usize,
    will: Option<usize>,
}

fn read_chain(mut expr: &Node<'_>, calls: &CallSet) -> Option<Chain> {
    let mut expects = None;
    let mut method = None;
    let mut consecutive = None;
    let mut will = None;
    let mut depth = 0;
    while let Node::ExprMethodCall(call) = expr {
        let name = call_name(expr)?;
        let lowercase = name.to_lowercase();
        let arguments = match call_positional_arguments(expr) {
            Some(arguments) => arguments,
            None if lowercase == "withconsecutive" && spread_argument(expr).is_some() => std::vec::Vec::new(),
            None => return None,
        };
        match lowercase.as_str() {
            "expects" => {
                if expects.is_some() || arguments.len() != 1 {
                    return None;
                }
                let argument = arguments[0].expr.as_ref()?;
                if !matches!(argument, Node::ExprMethodCall(_) | Node::ExprStaticCall(_)) || !calls.contains(argument) {
                    return None;
                }
                expects = Some(depth);
            }
            "method" => {
                if method.is_some() {
                    return None;
                }
                method = Some(depth);
            }
            "withconsecutive" => {
                if consecutive.is_some() || (arguments.is_empty() && spread_argument(expr).is_none()) {
                    return None;
                }
                consecutive = Some(depth);
            }
            "willreturn"
            | "willreturnonconsecutivecalls"
            | "willreturnself"
            | "willreturnargument"
            | "willreturnreference"
            | "willthrowexception" => {
                if will.is_some() {
                    return None;
                }
                will = Some(depth);
            }
            _ => return None,
        }
        expr = call.var.as_ref()?;
        depth += 1;
    }
    method?;
    if !matches!(expr, Node::ExprVariable(_) | Node::ExprPropertyFetch(_)) {
        return None;
    }
    Some(Chain {
        expects: expects?,
        consecutive: consecutive?,
        will,
    })
}

/// The array of `->withConsecutive(...$items)`, its only argument spread.
fn spread_argument<'t, 'a>(call: &'t Node<'a>) -> Option<&'t Node<'a>> {
    let Node::ExprMethodCall(call) = call else {
        return None;
    };
    match call.args.as_deref() {
        Some([Node::Argument(argument)])
            if argument.variadic_tkn.is_some() && argument.name.is_none() && argument.ampersand_tkn.is_none() =>
        {
            argument.expr.as_ref()
        }
        _ => None,
    }
}

/// The method call node at depth in the chain.
fn chain_call<'t, 'a>(mut expr: &'t Node<'a>, depth: usize) -> Option<&'t Node<'a>> {
    for _ in 0..depth {
        let Node::ExprMethodCall(call) = expr else {
            return None;
        };
        expr = call.var.as_ref()?;
    }
    Some(expr)
}

fn chain_node_mut<'t, 'a>(mut expr: &'t mut Node<'a>, depth: usize) -> Option<&'t mut Node<'a>> {
    for _ in 0..depth {
        let Node::ExprMethodCall(call) = expr else {
            return None;
        };
        expr = call.var.as_mut()?;
    }
    Some(expr)
}

fn chain_call_mut<'t, 'a>(expr: &'t mut Node<'a>, depth: usize) -> Option<&'t mut ExprMethodCall<'a>> {
    match chain_node_mut(expr, depth)? {
        Node::ExprMethodCall(call) => Some(call),
        _ => None,
    }
}

/// The nodes the rewrite puts in: the closure, the `$matcher = ...;`
/// statement and the `$matcher` variable.
struct Built<'a> {
    closure: Node<'a>,
    matcher_assign: Node<'a>,
    matcher_variable: Node<'a>,
}

/// Rewrites the statement, returning the `$matcher` assignment to put before it.
fn refactor<'a>(
    arena: &'a Arena,
    statement: &mut Node<'a>,
    first: bool,
    calls: &CallSet,
    scalars: &HashSet<usize>,
) -> Option<Node<'a>> {
    let Node::StmtExpression(expression) = &*statement else {
        return None;
    };
    let chain = read_chain(expression.expr.as_ref()?, calls)?;
    let single_argument = has_single_argument(chain_call(expression.expr.as_ref()?, chain.consecutive)?);
    let leading = leading_token(statement)?;
    if comment_text(statement) != token_comments(Some(leading)) {
        return None;
    }
    // the statement's own trivia moves to the new first statement, so the
    // printed parts start bare
    let indent = indentation(statement);
    let leading_trivia = leading.free_floating;
    set_leading_trivia(arena, statement, None);
    let built = build(arena, statement, &chain, &indent, calls, scalars);
    set_leading_trivia(arena, statement, leading_trivia);
    let Built {
        closure,
        mut matcher_assign,
        matcher_variable,
    } = built?;

    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let chain_root = expression.expr.as_mut()?;
    if let Some(expects) = chain_call_mut(chain_root, chain.expects)
        && let Some(Node::Argument(argument)) = expects.args.as_mut().and_then(|arguments| arguments.first_mut())
    {
        replace_expr(arena, argument, matcher_variable);
    }
    if let Some(consecutive) = chain_node_mut(chain_root, chain.consecutive) {
        let argument = Argument {
            expr: Some(closure),
            ..Default::default()
        };
        rewrite_call_in_place(arena, consecutive, "willReturnCallback", vec![argument.node(arena)]);
        if !single_argument {
            join_call_to_chain(arena, consecutive);
        }
    }
    if let Some(will) = chain.will {
        remove_call(expression, will);
    }

    // the new statement lands where Rector's printer inserts it: after the
    // leading whitespace of a first statement, else right after the one before
    let line_break = Token {
        id: TokenId::T_WHITESPACE,
        value: Some(arena.alloc_str(&format!("\n{indent}")).as_bytes()),
        position: None,
        free_floating: None,
    };
    if first {
        let trivia = leading_trivia.unwrap_or_default();
        let before_comments = trivia
            .iter()
            .position(|token| token.id != TokenId::T_WHITESPACE)
            .unwrap_or(trivia.len());
        set_leading_trivia(arena, &mut matcher_assign, Some(&trivia[..before_comments]));
        let mut statement_trivia = vec![line_break];
        statement_trivia.extend_from_slice(&trivia[before_comments..]);
        set_leading_trivia(arena, statement, Some(arena.alloc_slice_copy(&statement_trivia)));
    } else {
        set_leading_trivia(arena, &mut matcher_assign, Some(arena.alloc_slice_copy(&[line_break])));
    }
    Some(matcher_assign)
}

/// Prints the closure and the matcher out of the bare statement.
fn build<'a>(
    arena: &'a Arena,
    statement: &mut Node<'a>,
    chain: &Chain,
    indent: &str,
    calls: &CallSet,
    scalars: &HashSet<usize>,
) -> Option<Built<'a>> {
    let Node::StmtExpression(expression) = &*statement else {
        return None;
    };
    let chain_root = expression.expr.as_ref()?;
    let consecutive = chain_call(chain_root, chain.consecutive)?;
    let mut used = UsedVariables::default();
    let parameters_match = ParametersMatch::read(consecutive, calls, scalars, &mut used)?;

    let mut per_call_returns = std::vec::Vec::new();
    let mut final_statement = String::new();
    let mut reference = None;
    if let Some(will_depth) = chain.will {
        let will = chain_call(chain_root, will_depth)?;
        let will_name = call_name(will)?.to_lowercase();
        let will_arguments = call_positional_arguments(will)?;
        let first_argument = || will_arguments.first().and_then(|argument| argument.expr.as_ref());
        match will_name.as_str() {
            "willreturn" | "willreturnreference" => {
                if will_arguments.len() != 1 {
                    return None;
                }
                let value = first_argument()?;
                final_statement = format!("return {};", source(value));
                used.collect(value);
                if will_name == "willreturnreference" {
                    reference = Some(variable_name(value).map(str::to_string));
                }
            }
            "willreturnonconsecutivecalls" => {
                if parameters_match.spread.is_some() || will_arguments.len() != parameters_match.sets.len() {
                    return None;
                }
                for argument in &will_arguments {
                    let value = argument.expr.as_ref()?;
                    per_call_returns.push(format!("return {};", source(value)));
                    used.collect(value);
                }
            }
            "willreturnself" => {
                if !will_arguments.is_empty() {
                    return None;
                }
                let base = chain_base(chain_root)?;
                final_statement = format!("return {};", source(base));
                used.collect(base);
            }
            "willreturnargument" => {
                if will_arguments.len() != 1 {
                    return None;
                }
                let value = first_argument()?;
                if !matches!(value, Node::ScalarLnumber(_)) {
                    return None;
                }
                final_statement = format!("return $parameters[{}];", source(value));
            }
            "willthrowexception" => {
                if will_arguments.len() != 1 {
                    return None;
                }
                let value = first_argument()?;
                final_statement = format!("throw {};", source(value));
                used.collect(value);
            }
            _ => {}
        }
    }
    let expects = chain_call(chain_root, chain.expects)?;
    let expects_argument = call_positional_arguments(expects)?.first()?.expr.as_ref()?;
    let matcher_code = format!("$matcher = {}; $matcher;", source(expects_argument));

    // the closure goes where withConsecutive()'s arguments were: a single
    // argument is replaced in place, keeping its layout and line's
    // indentation; several make Rector reprint the call, on the statement's
    let closure_indent = if has_single_argument(consecutive) {
        line_indentation(arena, statement, chain.consecutive)
    } else {
        indent.to_string()
    };

    // a reference returned points to the outer variable, not to a copy
    let referenced = reference.clone().flatten();
    let mut uses = vec!["$matcher".to_string()];
    uses.extend(used.names.into_iter().map(|name| match &referenced {
        Some(referenced) if *referenced == name => format!("&{name}"),
        _ => name,
    }));
    let by_reference = if reference.is_some() { "&" } else { "" };
    let mut code = format!("function {by_reference}(...$parameters) use ({}) {{\n", uses.join(", "));
    code.push_str(&parameters_match.code(&format!("{closure_indent}    "), &per_call_returns));
    if !final_statement.is_empty() {
        code.push_str(&format!("{closure_indent}    {final_statement}\n"));
    }
    code.push_str(&format!("{closure_indent}}};"));

    let mut parsed_closure = parse_statements(arena, &code)?;
    if parsed_closure.len() != 1 {
        return None;
    }
    let Node::StmtExpression(closure_statement) = &mut parsed_closure[0] else {
        return None;
    };
    let mut closure = closure_statement.expr.take()?;
    set_leading_trivia(arena, &mut closure, None);

    let mut parsed_matcher = parse_statements(arena, &matcher_code)?;
    if parsed_matcher.len() != 2 {
        return None;
    }
    let Node::StmtExpression(variable_statement) = &mut parsed_matcher[1] else {
        return None;
    };
    let matcher_variable = variable_statement.expr.take()?;
    let matcher_assign = parsed_matcher.swap_remove(0);
    Some(Built {
        closure,
        matcher_assign,
        matcher_variable,
    })
}

/// The checks of the parameters withConsecutive() expects, as lines of code.
struct ParametersMatch {
    /// the assert a lone callback constraint turns into
    direct: Option<String>,
    /// the spread array, each of its items the parameters of one call
    spread: Option<String>,
    /// the asserts of each call
    sets: std::vec::Vec<std::vec::Vec<String>>,
}

impl ParametersMatch {
    fn read(
        consecutive: &Node<'_>,
        calls: &CallSet,
        scalars: &HashSet<usize>,
        used: &mut UsedVariables,
    ) -> Option<Self> {
        let spread = spread_argument(consecutive);
        let consecutive_arguments = call_positional_arguments(consecutive).unwrap_or_default();
        let mut sets = std::vec::Vec::with_capacity(consecutive_arguments.len());
        if let Some(spread) = spread {
            used.collect(spread);
        }
        let spread = spread.map(source);
        // a lone `$this->callback(fn ($item) => $item === 5)` asserts the first parameter directly, as in Rector
        let lone_value = match consecutive_arguments.as_slice() {
            [argument] => argument.expr.as_ref(),
            _ => None,
        };
        let direct = lone_value
            .and_then(|value| callback_assert(value, "$parameters[0]"))
            .filter(|assert| assert.starts_with("$this->assertSame("));
        if let (Some(_), Some(value)) = (&direct, lone_value) {
            used.collect(value);
        }
        for argument in consecutive_arguments.iter().filter(|_| direct.is_none()) {
            let Some(Node::ExprArray(array)) = &argument.expr else {
                return None;
            };
            let items = array.items.as_deref().unwrap_or_default();
            let mut assertions = std::vec::Vec::new();
            for (index, item) in items.iter().enumerate() {
                let Node::ExprArrayItem(item) = item else {
                    return None;
                };
                let Some(value) = &item.val else {
                    // a trailing comma leaves an empty item
                    if item.key.is_none() && index == items.len() - 1 {
                        continue;
                    }
                    return None;
                };
                if item.key.is_some() || item.ellipsis_tkn.is_some() || item.ampersand_tkn.is_some() {
                    return None;
                }
                assertions.push(assert_item(value, index, calls, scalars)?);
                used.collect(value);
            }
            sets.push(assertions);
        }
        Some(Self { direct, spread, sets })
    }

    /// The statements at the indentation of the closure's body, each call's own return in its block.
    fn code(&self, indent: &str, per_call_returns: &[String]) -> String {
        let mut code = String::new();
        if let Some(direct) = &self.direct {
            code.push_str(&format!("{indent}{direct}\n"));
        }
        if let Some(spread) = &self.spread {
            code.push_str(&format!(
                "{indent}$this->assertSame({spread}[$matcher->numberOfInvocations() - 1], $parameters);\n"
            ));
        }
        for (index, assertions) in self.sets.iter().enumerate() {
            code.push_str(&format!(
                "{indent}if ($matcher->numberOfInvocations() === {}) {{\n",
                index + 1
            ));
            for assertion in assertions {
                code.push_str(&format!("{indent}    {assertion}\n"));
            }
            if let Some(per_call_return) = per_call_returns.get(index) {
                code.push_str(&format!("{indent}    {per_call_return}\n"));
            }
            code.push_str(&format!("{indent}}}\n"));
        }
        code
    }
}

/// The object the chain of method calls starts from.
fn chain_base<'t, 'a>(mut expr: &'t Node<'a>) -> Option<&'t Node<'a>> {
    while let Node::ExprMethodCall(call) = expr {
        expr = call.var.as_ref()?;
    }
    Some(expr)
}

/// Swaps an argument's expression, the new one taking over the trivia before
/// the old.
fn replace_expr<'a>(arena: &'a Arena, argument: &mut Argument<'a>, mut expr: Node<'a>) {
    let trivia = argument
        .expr
        .as_ref()
        .and_then(leading_token)
        .and_then(|token| token.free_floating);
    set_leading_trivia(arena, &mut expr, trivia);
    argument.expr = Some(expr);
}

/// Unlinks the method call at depth from the statement's chain.
fn remove_call<'a>(statement: &mut php_parser::ast::StmtExpression<'a>, depth: usize) {
    let Some(chain_root) = statement.expr.as_mut() else {
        return;
    };
    if depth == 0 {
        if let Node::ExprMethodCall(call) = chain_root
            && let Some(var) = call.var.take()
        {
            statement.expr = Some(var);
        }
        return;
    }
    let Some(parent) = chain_call_mut(chain_root, depth - 1) else {
        return;
    };
    if let Some(Node::ExprMethodCall(removed)) = parent.var.as_mut()
        && let Some(var) = removed.var.take()
    {
        parent.var = Some(var);
    }
}

/// The indentation of the line the single argument of the call at depth
/// starts on within the statement.
fn line_indentation<'a>(arena: &'a Arena, statement: &mut Node<'a>, depth: usize) -> String {
    let Node::StmtExpression(expression) = &mut *statement else {
        return String::new();
    };
    let Some(call) = expression.expr.as_mut().and_then(|root| chain_call_mut(root, depth)) else {
        return String::new();
    };
    let Some(argument) = call.args.as_mut().and_then(|arguments| arguments.first_mut()) else {
        return String::new();
    };
    let Some(original) = leading_token(argument).map(|token| token.free_floating) else {
        return String::new();
    };
    let mut marked = original.unwrap_or_default().to_vec();
    marked.push(*tokens::token(arena, TokenId::T_COMMENT, LINE_MARKER));
    set_leading_trivia(arena, argument, Some(arena.alloc_slice_copy(&marked)));
    let printed = source(statement);
    set_argument_trivia(arena, statement, depth, original);

    let Some(marker) = printed.find(LINE_MARKER) else {
        return String::new();
    };
    let before = &printed[..marker];
    let line = &before[before.rfind('\n').map_or(0, |newline| newline + 1)..];
    line[..line.len() - line.trim_start_matches([' ', '\t']).len()].to_string()
}

fn set_argument_trivia<'a>(arena: &'a Arena, statement: &mut Node<'a>, depth: usize, trivia: Trivia<'a>) {
    if let Node::StmtExpression(expression) = statement
        && let Some(call) = expression.expr.as_mut().and_then(|root| chain_call_mut(root, depth))
        && let Some(argument) = call.args.as_mut().and_then(|arguments| arguments.first_mut())
    {
        set_leading_trivia(arena, argument, trivia);
    }
}

/// The direct assert of `$this->callback(fn ($item) => $item === 5)`, a comparison of the parameter or an
/// `empty()` check of it, as Rector unwraps it.
fn callback_assert(value: &Node<'_>, parameter: &str) -> Option<String> {
    let Node::ExprMethodCall(call) = value else {
        return None;
    };
    if !is_this_variable(call.var.as_ref()) || !call_name(value)?.eq_ignore_ascii_case("callback") {
        return None;
    }
    let arguments = call_positional_arguments(value)?;
    let [argument] = arguments.as_slice() else {
        return None;
    };
    let Some(Node::ExprArrowFunction(arrow)) = &argument.expr else {
        return None;
    };
    let [Node::Parameter(item)] = arrow.params.as_deref().unwrap_or_default() else {
        return None;
    };
    let item_name = item.var.as_ref().and_then(variable_name)?;
    let is_item = |expr: Option<&Node<'_>>| expr.and_then(variable_name) == Some(item_name);
    match arrow.expr.as_ref()? {
        Node::ExprBinaryIdentical(identical) => {
            let compared = if is_item(identical.left.as_ref()) {
                identical.right.as_ref()?
            } else if is_item(identical.right.as_ref()) {
                identical.left.as_ref()?
            } else {
                return None;
            };
            let mut mentions_item = false;
            inspect(compared, &mut |node| {
                mentions_item |= variable_name(node) == Some(item_name);
                !mentions_item
            });
            (!mentions_item).then(|| format!("$this->assertSame({}, {parameter});", source(compared)))
        }
        Node::ExprBooleanNot(not) => match not.expr.as_ref()? {
            Node::ExprEmpty(empty) if is_item(empty.expr.as_ref()) => {
                Some(format!("$this->assertNotEmpty({parameter});"))
            }
            _ => None,
        },
        Node::ExprEmpty(empty) if is_item(empty.expr.as_ref()) => Some(format!("$this->assertEmpty({parameter});")),
        _ => None,
    }
}

fn is_this_variable(expr: Option<&Node<'_>>) -> bool {
    expr.and_then(variable_name) == Some("$this")
}

/// The assertion for the parameter at index.
fn assert_item(value: &Node<'_>, index: usize, calls: &CallSet, scalars: &HashSet<usize>) -> Option<String> {
    let parameter = format!("$parameters[{index}]");
    let same = || Some(format!("$this->assertSame({}, {parameter});", source(value)));
    let equals = || Some(format!("$this->assertEquals({}, {parameter});", source(value)));
    match value {
        Node::ExprMethodCall(_) | Node::ExprStaticCall(_) => {
            let name = call_name(value)?;
            if !calls.contains(value) || !CONSTRAINT_FACTORIES.contains(&name.to_lowercase().as_str()) {
                return None;
            }
            if let Some(assert) = callback_assert(value, &parameter) {
                return Some(assert);
            }
            if let Some(arguments) = call_positional_arguments(value)
                && name.eq_ignore_ascii_case("equalTo")
                && arguments.len() == 1
                && let Some(expected) = &arguments[0].expr
            {
                return Some(format!("$this->assertEquals({}, {parameter});", source(expected)));
            }
            Some(format!("$this->assertThat({parameter}, {});", source(value)))
        }
        Node::ScalarLnumber(_) | Node::ScalarDnumber(_) | Node::ScalarString(_) => same(),
        Node::ExprConstFetch(_) => {
            if ["true", "false", "null"]
                .iter()
                .any(|name| funccall::is_constant(value, name))
            {
                same()
            } else {
                None
            }
        }
        Node::ExprVariable(variable) => {
            if scalars.contains(&(&**variable as *const _ as usize)) {
                same()
            } else {
                equals()
            }
        }
        Node::ExprArray(_)
        | Node::ExprNew(_)
        | Node::ExprClosure(_)
        | Node::ExprArrowFunction(_)
        | Node::ExprPropertyFetch(_)
        | Node::ExprClassConstFetch(_) => equals(),
        _ => None,
    }
}

/// Collects, in order, the variables a closure must import: those read outside
/// any nested closure body, and a nested closure's own imports.
#[derive(Default)]
struct UsedVariables {
    names: std::vec::Vec<String>,
    seen: HashSet<String>,
}

impl UsedVariables {
    fn collect(&mut self, node: &Node<'_>) {
        inspect(node, &mut |child| {
            match child {
                Node::ExprClosure(closure) => {
                    for closure_use in closure.uses.iter().flatten() {
                        self.collect(closure_use);
                    }
                    return false;
                }
                Node::ExprArrowFunction(function) => {
                    let parameters: HashSet<&str> = function
                        .params
                        .iter()
                        .flatten()
                        .filter_map(|parameter| match parameter {
                            Node::Parameter(parameter) => parameter.var.as_ref().and_then(variable_name),
                            _ => None,
                        })
                        .collect();
                    let mut inner = UsedVariables::default();
                    if let Some(expr) = &function.expr {
                        inner.collect(expr);
                    }
                    for name in inner.names {
                        if !parameters.contains(name.as_str()) {
                            self.add(&name);
                        }
                    }
                    return false;
                }
                Node::ExprVariable(_) => {
                    if let Some(name) = variable_name(child)
                        && name != "$this"
                    {
                        self.add(name);
                    }
                }
                _ => {}
            }
            true
        });
    }

    fn add(&mut self, name: &str) {
        if self.seen.insert(name.to_string()) {
            self.names.push(name.to_string());
        }
    }
}

fn variable_name<'a>(node: &Node<'a>) -> Option<&'a str> {
    match node {
        Node::ExprVariable(variable) => identifier_name(variable.name.as_ref()),
        _ => None,
    }
}

/// What a method already reads or writes of the variables the rewrite introduces.
enum Reserved {
    None,
    /// `$matcher` alone
    Matcher,
    /// `$parameters`, or a variable-variable that might be either
    Other,
}

fn reserved_variable(method: &Node<'_>) -> Reserved {
    let mut reserved = Reserved::None;
    inspect(method, &mut |node| {
        if matches!(node, Node::ExprVariable(_)) {
            match variable_name(node) {
                Some("$matcher") => reserved = Reserved::Matcher,
                None | Some("$parameters") => reserved = Reserved::Other,
                Some(_) => {}
            }
        }
        !matches!(reserved, Reserved::Other)
    });
    reserved
}

fn source(node: &Node<'_>) -> String {
    let mut printer = Printer::new(std::vec::Vec::new()).with_state(PrinterState::Php);
    if printer.print(node).is_err() {
        return String::new();
    }
    String::from_utf8_lossy(&printer.into_inner()).trim().to_string()
}

fn parse_statements<'a>(arena: &'a Arena, code: &str) -> Option<Vec<'a, Node<'a>>> {
    let code: &'a str = arena.alloc_str(&format!("<?php {code}"));
    let config = Config {
        version: Some(Version::new(8, 4)),
    };
    let result = parse(arena, code.as_bytes(), config).ok()?;
    if !result.errors.is_empty() {
        return None;
    }
    match result.root? {
        Node::Root(root) => root.stmts.take(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::WithConsecutive;

    fn check(source: &str, expected: &str) {
        rustor_base::testing::assert_rule(&WithConsecutive::default(), source, expected);
    }

    #[test]
    fn replaces_withconsecutive_with_a_callback_returning_per_call() {
        check(
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $title = new \stdClass();

        $this->manager->expects($this->exactly(2))
            ->method('getFieldDefinitions')
            ->withConsecutive(['first'], ['second', $title])
            ->willReturnOnConsecutiveCalls(['title' => $title], []);
    }
}"#,
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $title = new \stdClass();
        $matcher = $this->exactly(2);

        $this->manager->expects($matcher)
            ->method('getFieldDefinitions')->willReturnCallback(function (...$parameters) use ($matcher, $title) {
            if ($matcher->numberOfInvocations() === 1) {
                $this->assertSame('first', $parameters[0]);
                return ['title' => $title];
            }
            if ($matcher->numberOfInvocations() === 2) {
                $this->assertSame('second', $parameters[0]);
                $this->assertEquals($title, $parameters[1]);
                return [];
            }
        });
    }
}"#,
        );
    }

    #[test]
    fn merges_into_an_existing_callback_importing_the_matcher() {
        check(
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $matcher = self::exactly(2);
        $this->userServiceMock->method('prepare')
            ->withConsecutive(
                [1, 2],
                [3, 4],
            )
            ->willReturnCallback(function () use ($matcher) {
                return $matcher->numberOfInvocations() + 4;
            });
    }
}"#,
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $matcher = self::exactly(2);
        $this->userServiceMock->expects($matcher)->method('prepare')
            ->willReturnCallback(function (...$parameters) use ($matcher) {
                if ($matcher->numberOfInvocations() === 1) {
                    $this->assertSame(1, $parameters[0]);
                    $this->assertSame(2, $parameters[1]);
                }
                if ($matcher->numberOfInvocations() === 2) {
                    $this->assertSame(3, $parameters[0]);
                    $this->assertSame(4, $parameters[1]);
                }
                return $matcher->numberOfInvocations() + 4;
            });
    }
}"#,
        );
    }

    #[test]
    fn skips_a_callback_the_checks_would_not_run_in() {
        for callback in [
            // the checks read a variable the closure does not import
            "function () use ($matcher) {\n                return 5;\n            }",
            // parameters of its own would shift
            "function ($first) use ($matcher, $value) {\n                return 5;\n            }",
            "static function () use ($matcher, $value) {\n                return 5;\n            }",
            "fn () => $matcher->numberOfInvocations()",
        ] {
            let source = format!(
                "<?php\nclass SomeTest extends \\PHPUnit\\Framework\\TestCase\n{{\n    public function test($value)\n    {{\n        $matcher = self::exactly(2);\n        $this->userServiceMock->method('prepare')\n            ->withConsecutive([1, $value], [3, 4])\n            ->willReturnCallback({callback});\n    }}\n}}"
            );
            check(&source, &source);
        }
    }

    #[test]
    fn moves_willreturnself_and_constraints_into_the_callback() {
        check(
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($mock)
    {
        $mock->expects(self::once())->method('publish')->withConsecutive(
            [$this->equalTo('one'), $this->callback(fn ($item): bool => $item > 1)],
        )->willReturnSelf();
    }
}"#,
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($mock)
    {
        $matcher = self::once();
        $mock->expects($matcher)->method('publish')->willReturnCallback(
            function (...$parameters) use ($matcher, $mock) {
                if ($matcher->numberOfInvocations() === 1) {
                    $this->assertEquals('one', $parameters[0]);
                    $this->assertThat($parameters[1], $this->callback(fn ($item): bool => $item > 1));
                }
                return $mock;
            },
        );
    }
}"#,
        );
    }

    #[test]
    fn moves_a_thrown_exception_into_the_callback() {
        check(
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $this->mock->expects($this->exactly(1))
            ->method('run')
            ->withConsecutive([1])
            ->willThrowException(new \RuntimeException());
    }
}"#,
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $matcher = $this->exactly(1);
        $this->mock->expects($matcher)
            ->method('run')
            ->willReturnCallback(function (...$parameters) use ($matcher) {
                if ($matcher->numberOfInvocations() === 1) {
                    $this->assertSame(1, $parameters[0]);
                }
                throw new \RuntimeException();
            });
    }
}"#,
        );
    }

    #[test]
    fn compares_a_variable_holding_an_int_literal_with_assertsame() {
        check(
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $value = 1000;

        $this->someMock->expects($this->exactly(1))
            ->method('prepare')
            ->withConsecutive([1, $value]);
    }
}"#,
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $value = 1000;
        $matcher = $this->exactly(1);

        $this->someMock->expects($matcher)
            ->method('prepare')
            ->willReturnCallback(function (...$parameters) use ($matcher, $value) {
                if ($matcher->numberOfInvocations() === 1) {
                    $this->assertSame(1, $parameters[0]);
                    $this->assertSame($value, $parameters[1]);
                }
            });
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_chain_without_expects_untouched() {
        let source = r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $this->mock->method('run')->withConsecutive([1], [2]);
    }
}"#;
        check(source, source);
    }

    #[test]
    fn leaves_will_and_willreturnmap_untouched() {
        let source = r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($items)
    {
        $this->mock->expects($this->exactly(2))->method('run')->withConsecutive([1], [2])->will($this->returnValue(5));
        $this->mock->expects($this->exactly(2))->method('run')->withConsecutive([1], [2])->willReturnMap([[1, 5]]);
    }
}"#;
        check(source, source);
    }

    #[test]
    fn asserts_the_parameters_of_each_call_from_a_spread_array() {
        check(
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($items)
    {
        $this->personServiceMock->method('prepare')
            ->expects($this->exactly(count($items)))
            ->withConsecutive(
                ...$items
            );
    }
}"#,
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test($items)
    {
        $matcher = $this->exactly(count($items));
        $this->personServiceMock->method('prepare')
            ->expects($matcher)
            ->willReturnCallback(
                function (...$parameters) use ($matcher, $items) {
                    $this->assertSame($items[$matcher->numberOfInvocations() - 1], $parameters);
                }
            );
    }
}"#,
        );
    }

    #[test]
    fn unwraps_callbacks_comparing_the_parameter() {
        check(
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $this->someMock->expects($this->exactly(2))
            ->method('prepare')
            ->withConsecutive(
                [
                    $this->callback(fn ($item): bool => $item === 5),
                    $this->callback(fn ($item): bool => 5 === $item),
                    $this->callback(fn ($item): bool => ! empty($item)),
                    $this->callback(fn ($item): bool => empty($item))
                ]
            );
        $this->otherMock->expects($this->exactly(2))
            ->method('prepare')
            ->withConsecutive(
                $this->callback(fn ($item): bool => $item === 5),
            );
    }
}"#,
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $matcher = $this->exactly(2);
        $this->someMock->expects($matcher)
            ->method('prepare')
            ->willReturnCallback(
                function (...$parameters) use ($matcher) {
                    if ($matcher->numberOfInvocations() === 1) {
                        $this->assertSame(5, $parameters[0]);
                        $this->assertSame(5, $parameters[1]);
                        $this->assertNotEmpty($parameters[2]);
                        $this->assertEmpty($parameters[3]);
                    }
                }
            );
        $matcher = $this->exactly(2);
        $this->otherMock->expects($matcher)
            ->method('prepare')
            ->willReturnCallback(
                function (...$parameters) use ($matcher) {
                    $this->assertSame(5, $parameters[0]);
                },
            );
    }
}"#,
        );
    }

    #[test]
    fn returns_a_reference_from_the_callback() {
        check(
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $value = 42;
        $this->userServiceMock->expects(self::exactly(2))
            ->method('prepare')
            ->withConsecutive(
                [1],
            )
            ->willReturnReference($value);
    }
}"#,
            r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $value = 42;
        $matcher = self::exactly(2);
        $this->userServiceMock->expects($matcher)
            ->method('prepare')
            ->willReturnCallback(
                function &(...$parameters) use ($matcher, &$value) {
                    if ($matcher->numberOfInvocations() === 1) {
                        $this->assertSame(1, $parameters[0]);
                    }
                    return $value;
                },
            );
    }
}"#,
        );
    }

    #[test]
    fn leaves_an_item_that_may_be_a_constraint_untouched() {
        let source = r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $this->mock->expects($this->exactly(1))->method('run')->withConsecutive([$this->buildConstraint()]);
    }
}"#;
        check(source, source);
    }

    #[test]
    fn leaves_a_method_already_using_matcher_untouched() {
        let source = r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $matcher = 1;
        $this->mock->expects($this->exactly(1))->method('run')->withConsecutive([1]);
    }
}"#;
        check(source, source);
    }

    #[test]
    fn leaves_a_return_count_that_differs_from_the_calls_untouched() {
        let source = r#"<?php
class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $this->mock->expects($this->exactly(2))->method('run')->withConsecutive([1], [2])->willReturnOnConsecutiveCalls(1, 2, 3);
    }
}"#;
        check(source, source);
    }
}
