//! Splits the `&&`-joined checks a `with($this->callback(...))` closure returns
//! into standalone PHPUnit asserts, which say which check failed and why.

use std::sync::Arc;

use php_parser::ast::{
    Arena, Argument, ExprArrowFunction, ExprClassConstFetch, ExprClosure, ExprClosureUse, ExprConstFetch, ExprIsset,
    ExprMethodCall, ExprStaticCall, ExprVariable, IntoNode, Node, StmtExpression, StmtReturn, Vec,
};
use php_parser::token::{Token, TokenId};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classscope::keyword;
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, identifier, name_part, text};
use rustor_base::rule::internal::nodewalk::{
    clone, comment_text, inspect, leading_token, line_indentations, set_leading_trivia,
};
use rustor_base::rule::internal::phpunit::{TestClasses, call_arguments, call_of, is_test_case_call};
use rustor_base::rule::internal::snippet;
use rustor_base::rule::internal::tokens::{self, Trivia};

/// Rewrites `$this->callback(fn ($args) => count($args) === 2 && $args[0] === 'a')`
/// into a closure running `$this->assertCount(2, $args);` and
/// `$this->assertSame('a', $args[0]);` inside a test case.
///
/// The closure ends with `return true;` and returns `bool`, as PHPUnit's callback constraint requires. An isset()
/// of array keys asserts each key and that its value is not null, unless another check proves it.
///
/// Unlike in Rector, a compared value read from outside the callback is the expected one on either side.
#[derive(Default)]
pub struct WithCallbackIdenticalToStandaloneAsserts {
    class_registry: Option<Arc<Registry>>,
}

impl WithCallbackIdenticalToStandaloneAsserts {
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for WithCallbackIdenticalToStandaloneAsserts {
    fn name(&self) -> &'static str {
        "with-callback-identical-to-standalone-asserts"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["callback"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        // the indentation of the line each arrow function starts on, read before any change
        let mut starts = std::collections::HashSet::new();
        inspect(root, &mut |node| {
            if let (Node::ExprArrowFunction(_) | Node::ExprClosure(_), Some(leading)) = (node, leading_token(node)) {
                starts.insert(std::ptr::from_ref(leading));
            }
            true
        });
        let indentations = line_indentations(root, &starts);

        let mut changed = false;
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        test_classes.inspect_bodies(root, &mut |node| {
            if !matches!(node, Node::ExprMethodCall(_)) || call_arguments(node, &["with"]).is_none() {
                return true;
            }
            let Some(parts) = call_of(node) else {
                return true;
            };
            for argument in parts.args.iter_mut().flatten() {
                let Node::Argument(argument) = argument else {
                    continue;
                };
                if argument.name.is_some() || argument.variadic_tkn.is_some() {
                    continue;
                }
                let Some(function) = callback_function(argument.expr.as_mut()) else {
                    continue;
                };
                let line_indentation = leading_token(function)
                    .and_then(|leading| indentations.get(&std::ptr::from_ref(leading)))
                    .cloned()
                    .unwrap_or_default();
                if matches!(function, Node::ExprClosure(_)) {
                    changed |= refactor_closure(arena, function, &line_indentation);
                    continue;
                }
                if let Some(closure) = arrow_to_closure(arena, function, &line_indentation) {
                    *function = closure;
                    changed = true;
                }
            }
            true
        });
        changed
    }
}

/// Matches `$this->callback($function)` and returns the function slot.
fn callback_function<'t, 'a>(expr: Option<&'t mut Node<'a>>) -> Option<&'t mut Node<'a>> {
    let expr = expr?;
    if !is_test_case_call(expr, true) {
        return None;
    }
    if call_arguments(expr, &["callback"])?.len() != 1 {
        return None;
    }
    let Some([Node::Argument(argument)]) = call_of(expr)?.args.as_deref_mut() else {
        return None;
    };
    if argument.name.is_some() || argument.variadic_tkn.is_some() {
        return None;
    }
    argument
        .expr
        .as_mut()
        .filter(|function| matches!(function, Node::ExprClosure(_) | Node::ExprArrowFunction(_)))
}

/// Swaps the closure's final return for the asserts and a `return true;`, indented one level past the line the
/// closure starts on, and makes it return `bool`. The return must be the closure's only one. Tells whether it did.
fn refactor_closure<'a>(arena: &'a Arena, node: &mut Node<'a>, line_indentation: &str) -> bool {
    if !comment_text(node).is_empty() {
        return false;
    }
    let Node::ExprClosure(closure) = node else {
        return false;
    };
    let is_static = closure.static_tkn.is_some();
    let Some(statements) = closure.stmts.as_mut() else {
        return false;
    };
    if statements.is_empty() || count_returns(statements) != 1 {
        return false;
    }
    let Some(Node::StmtReturn(typed)) = statements.last_mut() else {
        return false;
    };
    if !typed.expr.as_ref().is_some_and(|expr| plan(expr).is_some()) {
        return false;
    }
    let Some(expr) = typed.expr.take() else {
        return false;
    };
    let mut outer = vec!["$this".to_string()];
    for closure_use in closure.uses.iter().flatten() {
        if let Node::ExprClosureUse(closure_use) = closure_use
            && let Some(name) = closure_use.var.as_ref().and_then(variable_name)
        {
            outer.push(name.to_string());
        }
    }
    let indent = format!("{line_indentation}{}", indent_unit(line_indentation));
    statements.pop();
    statements.extend(create_asserts(arena, expr, &outer, is_static, &indent));
    statements.push(return_true(arena, &indent));
    return_bool(arena, &mut closure.colon_tkn, &mut closure.return_type);
    true
}

/// Makes a function return `bool`, keeping a `bool` it declares.
fn return_bool<'a>(arena: &'a Arena, colon: &mut Option<&'a Token<'a>>, return_type: &mut Option<Node<'a>>) {
    if let Some(Node::Identifier(declared)) = return_type
        && text(declared.value).eq_ignore_ascii_case("bool")
    {
        return;
    }
    if colon.is_none() || return_type.is_none() {
        *colon = Some(tokens::char_token(arena, b':'));
    }
    let mut bool_type = identifier(arena, TokenId::T_STRING, "bool");
    set_leading_trivia(arena, &mut bool_type, tokens::whitespace(arena, " "));
    *return_type = Some(bool_type);
}

/// Turns `fn ($args) => checks` into a closure running the asserts, capturing
/// by value the outer variables the arrow function read.
fn arrow_to_closure<'a>(arena: &'a Arena, node: &mut Node<'a>, indent: &str) -> Option<Node<'a>> {
    if !comment_text(node).is_empty() {
        return None;
    }
    let Node::ExprArrowFunction(arrow) = node else {
        return None;
    };
    let expr = arrow.expr.as_ref()?;
    if contains_function(expr) {
        return None;
    }
    plan(expr)?;
    let uses = outer_variables(arrow);
    let mut outer = uses.clone();
    outer.push("$this".to_string());
    let body_indentation = format!("{indent}{}", indent_unit(indent));
    let expr = arrow.expr.take()?;
    let mut statements = Vec::new_in(arena);
    statements.extend(create_asserts(
        arena,
        expr,
        &outer,
        arrow.static_tkn.is_some(),
        &body_indentation,
    ));
    statements.push(return_true(arena, &body_indentation));

    let function_trivia = arrow.fn_tkn.and_then(|token| token.free_floating);
    let mut closure = ExprClosure {
        attr_groups: arrow.attr_groups.take(),
        static_tkn: arrow.static_tkn,
        function_tkn: Some(with_trivia(arena, TokenId::T_FUNCTION, "function", function_trivia)),
        ampersand_tkn: arrow.ampersand_tkn,
        open_parenthesis_tkn: arrow.open_parenthesis_tkn,
        params: arrow.params.take(),
        separator_tkns: arrow.separator_tkns.take(),
        close_parenthesis_tkn: arrow.close_parenthesis_tkn,
        colon_tkn: arrow.colon_tkn,
        return_type: arrow.return_type.take(),
        open_curly_bracket_tkn: Some(with_trivia(
            arena,
            TokenId::char(b'{'),
            "{",
            tokens::whitespace(arena, " "),
        )),
        stmts: Some(statements),
        close_curly_bracket_tkn: Some(with_trivia(arena, TokenId::char(b'}'), "}", newline(arena, indent))),
        ..Default::default()
    };
    return_bool(arena, &mut closure.colon_tkn, &mut closure.return_type);
    if !uses.is_empty() {
        closure.use_tkn = Some(with_trivia(
            arena,
            TokenId::T_USE,
            "use",
            tokens::whitespace(arena, " "),
        ));
        closure.use_open_parenthesis_tkn = Some(with_trivia(
            arena,
            TokenId::char(b'('),
            "(",
            tokens::whitespace(arena, " "),
        ));
        let mut closure_uses = Vec::new_in(arena);
        let mut separators = Vec::new_in(arena);
        for (index, name) in uses.iter().enumerate() {
            let trivia = if index > 0 {
                tokens::whitespace(arena, " ")
            } else {
                None
            };
            if index > 0 {
                separators.push(tokens::char_token(arena, b','));
            }
            closure_uses.push(
                ExprClosureUse {
                    var: Some(variable(arena, name, trivia)),
                    ..Default::default()
                }
                .node(arena),
            );
        }
        closure.uses = Some(closure_uses);
        closure.use_separator_tkns = Some(separators);
        closure.use_close_parenthesis_tkn = Some(tokens::char_token(arena, b')'));
    }
    Some(closure.node(arena))
}

/// The `&&`-joined checks of expr, in order.
fn checks<'t, 'a>(mut expr: &'t Node<'a>) -> std::vec::Vec<&'t Node<'a>> {
    let mut checks = std::vec::Vec::new();
    while let Node::ExprBinaryBooleanAnd(and) = expr {
        let (Some(left), Some(right)) = (and.left.as_ref(), and.right.as_ref()) else {
            break;
        };
        checks.push(right);
        expr = left;
    }
    checks.push(expr);
    checks.reverse();
    checks
}

/// Like [`checks`], taking them out of expr.
fn take_checks<'a>(mut expr: Node<'a>) -> std::vec::Vec<Node<'a>> {
    let mut checks = std::vec::Vec::new();
    while let Node::ExprBinaryBooleanAnd(and) = &mut expr {
        if and.left.is_none() || and.right.is_none() {
            break;
        }
        let (Some(left), Some(right)) = (and.left.take(), and.right.take()) else {
            break;
        };
        checks.push(right);
        expr = left;
    }
    checks.push(expr);
    checks.reverse();
    checks
}

/// The assert method of every check, or none when any check has no assert.
fn plan(expr: &Node<'_>) -> Option<std::vec::Vec<&'static str>> {
    checks(expr).into_iter().map(assert_method).collect()
}

/// The array dim fetches an isset() checks, none when it checks anything else.
fn isset_dim_fetches<'t, 'a>(isset: &'t ExprIsset<'a>) -> Option<std::vec::Vec<&'t Node<'a>>> {
    isset
        .vars
        .iter()
        .flatten()
        .map(|var| match var {
            Node::ExprArrayDimFetch(fetch) if fetch.var.is_some() && fetch.dim.is_some() => Some(var),
            _ => None,
        })
        .collect()
}

/// The assert method that states one check.
fn assert_method(check: &Node<'_>) -> Option<&'static str> {
    match check {
        Node::ExprMethodCall(_) => Some("assertTrue"),
        Node::ExprIsset(isset) => isset_dim_fetches(isset).map(|_| "assertArrayHasKey"),
        Node::ExprFunctionCall(_) => funccall::named(check, "array_key_exists", 2).map(|_| "assertArrayHasKey"),
        Node::ExprInstanceOf(typed) => match typed.class.as_ref()? {
            Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_) | Node::ExprVariable(_) => {
                typed.expr.as_ref().map(|_| "assertInstanceOf")
            }
            _ => None,
        },
        Node::ExprBinaryIdentical(typed) => compare_method("assertSame", typed.left.as_ref()?, typed.right.as_ref()?),
        Node::ExprBinaryEqual(typed) => compare_method("assertEquals", typed.left.as_ref()?, typed.right.as_ref()?),
        _ => None,
    }
}

/// Asserts `count($items) === 5` with assertCount() and any other comparison
/// with the given assert.
fn compare_method(method: &'static str, left: &Node<'_>, right: &Node<'_>) -> Option<&'static str> {
    let Some(arguments) = count_arguments(left) else {
        return Some(method);
    };
    if !matches!(right, Node::ScalarLnumber(_)) {
        return None;
    }
    let [argument] = arguments else {
        return None;
    };
    plain_argument(argument).map(|_| "assertCount")
}

/// The arguments of a `count()` call.
fn count_arguments<'t, 'a>(expr: &'t Node<'a>) -> Option<&'t [Node<'a>]> {
    let Node::ExprFunctionCall(call) = expr else {
        return None;
    };
    let name = funccall::single_name_part(call.function.as_ref())?;
    text(name.value)
        .eq_ignore_ascii_case("count")
        .then(|| call.args.as_deref().unwrap_or_default())
}

fn plain_argument<'t, 'a>(argument: &'t Node<'a>) -> Option<&'t Node<'a>> {
    let Node::Argument(argument) = argument else {
        return None;
    };
    if argument.name.is_some() || argument.variadic_tkn.is_some() {
        return None;
    }
    argument.expr.as_ref()
}

fn take_plain_argument<'a>(argument: Node<'a>) -> Option<Node<'a>> {
    match argument {
        Node::Argument(argument) => argument.expr.take(),
        _ => None,
    }
}

/// Turns the checks of an expr [`plan`] accepted into assert statements.
/// The outer variables are those the callback reads from the test method.
fn create_asserts<'a>(
    arena: &'a Arena,
    expr: Node<'a>,
    outer: &[String],
    is_static: bool,
    indent: &str,
) -> std::vec::Vec<Node<'a>> {
    let not_null: std::vec::Vec<String> = checks(&expr).into_iter().filter_map(proven_not_null).collect();
    take_checks(expr)
        .into_iter()
        .flat_map(|check| match check {
            Node::ExprIsset(isset) => isset_asserts(arena, isset, &not_null),
            check => assert_for(arena, check, outer).into_iter().collect(),
        })
        .map(|(method, arguments)| assert_statement(arena, is_static, method, arguments, indent))
        .collect()
}

/// The source of the value a check proves to be not null: an instance of a class, or identical to a literal.
fn proven_not_null(check: &Node<'_>) -> Option<String> {
    let value = match check {
        Node::ExprInstanceOf(typed) => typed.expr.as_ref()?,
        Node::ExprBinaryIdentical(typed) => match (typed.left.as_ref()?, typed.right.as_ref()?) {
            (value, literal) if is_not_null_literal(literal) => value,
            (literal, value) if is_not_null_literal(literal) => value,
            _ => return None,
        },
        _ => return None,
    };
    Some(snippet::print(value).trim().to_string())
}

fn is_not_null_literal(expr: &Node<'_>) -> bool {
    match expr {
        Node::ScalarString(_) | Node::ScalarLnumber(_) | Node::ScalarDnumber(_) | Node::ExprArray(_) => true,
        Node::ExprConstFetch(fetch) => funccall::single_name_part(fetch.r#const.as_ref()).is_some_and(|name| {
            ["true", "false"]
                .iter()
                .any(|bool| text(name.value).eq_ignore_ascii_case(bool))
        }),
        _ => false,
    }
}

/// `assertArrayHasKey()` and `assertNotNull()` for each key an isset() checks, as isset() is false for a null value.
/// A value another check proves to be not null needs no `assertNotNull()`.
fn isset_asserts<'a>(
    arena: &'a Arena,
    isset: &mut ExprIsset<'a>,
    not_null: &[String],
) -> std::vec::Vec<(&'static str, std::vec::Vec<Node<'a>>)> {
    let mut asserts = std::vec::Vec::new();
    for var in isset.vars.take().into_iter().flatten() {
        let Node::ExprArrayDimFetch(fetch) = &var else {
            continue;
        };
        let (Some(array), Some(key)) = (fetch.var.as_ref(), fetch.dim.as_ref()) else {
            continue;
        };
        let (array, key) = (clone(arena, array), clone(arena, key));
        asserts.push(("assertArrayHasKey", vec![key, array]));
        if !not_null.iter().any(|value| value == snippet::print(&var).trim()) {
            asserts.push(("assertNotNull", vec![var]));
        }
    }
    asserts
}

/// The assert method and arguments that state one check.
fn assert_for<'a>(
    arena: &'a Arena,
    mut check: Node<'a>,
    outer: &[String],
) -> Option<(&'static str, std::vec::Vec<Node<'a>>)> {
    let method = assert_method(&check)?;
    let arguments = match &mut check {
        Node::ExprMethodCall(_) => return Some((method, vec![check])),
        Node::ExprFunctionCall(call) => {
            let mut arguments = call.args.take()?.into_iter();
            vec![
                take_plain_argument(arguments.next()?)?,
                take_plain_argument(arguments.next()?)?,
            ]
        }
        Node::ExprInstanceOf(typed) => {
            let class = typed.class.take()?;
            let class = match resolved_name(&class) {
                _ if matches!(class, Node::ExprVariable(_)) => class,
                Some(name) if !is_special_class_name(name) => {
                    class_constant(arena, fully_qualified_name(arena, name, None))
                }
                _ => class_constant(arena, class),
            };
            vec![class, typed.expr.take()?]
        }
        Node::ExprBinaryIdentical(typed) => compare_arguments(method, typed.left.take()?, typed.right.take()?, outer)?,
        Node::ExprBinaryEqual(typed) => compare_arguments(method, typed.left.take()?, typed.right.take()?, outer)?,
        _ => return None,
    };
    Some((method, arguments))
}

/// The expected value goes first: the right side, or a yoda-style left side.
fn compare_arguments<'a>(
    method: &str,
    left: Node<'a>,
    right: Node<'a>,
    outer: &[String],
) -> Option<std::vec::Vec<Node<'a>>> {
    if method != "assertCount" {
        let left_is_expected = is_expected_like(&left) || reads_only(&left, outer);
        if left_is_expected && !is_expected_like(&right) && !reads_only(&right, outer) {
            return Some(vec![left, right]);
        }
        return Some(vec![right, left]);
    }
    let Node::ExprFunctionCall(call) = left else {
        return None;
    };
    let counted = take_plain_argument(call.args.take()?.into_iter().next()?)?;
    Some(vec![right, counted])
}

/// Tells whether expr reads variables, all of them outer ones.
fn reads_only(expr: &Node<'_>, outer: &[String]) -> bool {
    let (mut reads, mut only_outer) = (false, true);
    inspect(expr, &mut |node| {
        if matches!(node, Node::ExprVariable(_)) {
            reads = true;
            only_outer &= variable_name(node).is_some_and(|name| outer.iter().any(|known| known == name));
        }
        only_outer
    });
    reads && only_outer
}

/// A literal, a constant or an array of them, as an expected value is written.
fn is_expected_like(expr: &Node<'_>) -> bool {
    match expr {
        Node::ScalarString(_) | Node::ScalarLnumber(_) | Node::ScalarDnumber(_) | Node::ExprConstFetch(_) => true,
        Node::ExprClassConstFetch(fetch) => {
            matches!(fetch.r#const, Some(Node::Identifier(_)))
                && match fetch.class.as_ref() {
                    Some(Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_)) => true,
                    Some(Node::Identifier(identifier)) => !text(identifier.value).eq_ignore_ascii_case("static"),
                    _ => false,
                }
        }
        Node::ExprUnaryMinus(unary) => unary.expr.as_ref().is_some_and(is_expected_like),
        Node::ExprUnaryPlus(unary) => unary.expr.as_ref().is_some_and(is_expected_like),
        Node::ExprArray(array) => array.items.iter().flatten().all(|item| match item {
            Node::ExprArrayItem(item) => {
                item.ellipsis_tkn.is_none()
                    && item.ampersand_tkn.is_none()
                    && matches!(item.key, None | Some(Node::ScalarString(_) | Node::ScalarLnumber(_)))
                    && item.val.as_ref().is_some_and(is_expected_like)
            }
            _ => false,
        }),
        _ => false,
    }
}

/// Builds `$this->method(arguments);`, or `self::method(...)` in a static
/// function, on a line of its own.
fn assert_statement<'a>(
    arena: &'a Arena,
    is_static: bool,
    method: &str,
    arguments: std::vec::Vec<Node<'a>>,
    indent: &str,
) -> Node<'a> {
    let mut call_arguments = Vec::new_in(arena);
    let mut separators = Vec::new_in(arena);
    for (index, mut argument) in arguments.into_iter().enumerate() {
        let trivia = if index > 0 {
            tokens::whitespace(arena, " ")
        } else {
            None
        };
        set_leading_trivia(arena, &mut argument, trivia);
        if index > 0 {
            separators.push(tokens::char_token(arena, b','));
        }
        call_arguments.push(
            Argument {
                expr: Some(argument),
                ..Default::default()
            }
            .node(arena),
        );
    }
    let method_name = identifier(arena, TokenId::T_STRING, method);
    let open_parenthesis = Some(tokens::char_token(arena, b'('));
    let close_parenthesis = Some(tokens::char_token(arena, b')'));
    let call = if is_static {
        ExprStaticCall {
            class: Some(keyword(arena, "self", newline(arena, indent))),
            double_colon_tkn: Some(tokens::token(arena, TokenId::T_PAAMAYIM_NEKUDOTAYIM, "::")),
            call: Some(method_name),
            open_parenthesis_tkn: open_parenthesis,
            args: Some(call_arguments),
            separator_tkns: Some(separators),
            close_parenthesis_tkn: close_parenthesis,
            ..Default::default()
        }
        .node(arena)
    } else {
        ExprMethodCall {
            var: Some(variable(arena, "$this", newline(arena, indent))),
            object_operator_tkn: Some(tokens::token(arena, TokenId::T_OBJECT_OPERATOR, "->")),
            method: Some(method_name),
            open_parenthesis_tkn: open_parenthesis,
            args: Some(call_arguments),
            separator_tkns: Some(separators),
            close_parenthesis_tkn: close_parenthesis,
            ..Default::default()
        }
        .node(arena)
    };
    StmtExpression {
        expr: Some(call),
        semi_colon_tkn: Some(tokens::char_token(arena, b';')),
        ..Default::default()
    }
    .node(arena)
}

fn return_true<'a>(arena: &'a Arena, indent: &str) -> Node<'a> {
    let mut parts = Vec::new_in(arena);
    parts.push(name_part(arena, "true", tokens::whitespace(arena, " ")));
    StmtReturn {
        return_tkn: Some(with_trivia(arena, TokenId::T_RETURN, "return", newline(arena, indent))),
        expr: Some(
            ExprConstFetch {
                r#const: Some(
                    php_parser::ast::Name {
                        parts: Some(parts),
                        ..Default::default()
                    }
                    .node(arena),
                ),
                ..Default::default()
            }
            .node(arena),
        ),
        semi_colon_tkn: Some(tokens::char_token(arena, b';')),
        ..Default::default()
    }
    .node(arena)
}

fn is_special_class_name(name: &str) -> bool {
    ["self", "static", "parent"]
        .iter()
        .any(|special| name.eq_ignore_ascii_case(special))
}

/// Builds `Name::class` from a class name node.
fn class_constant<'a>(arena: &'a Arena, name: Node<'a>) -> Node<'a> {
    ExprClassConstFetch {
        class: Some(name),
        double_colon_tkn: Some(tokens::token(arena, TokenId::T_PAAMAYIM_NEKUDOTAYIM, "::")),
        r#const: Some(identifier(arena, TokenId::T_CLASS, "class")),
        ..Default::default()
    }
    .node(arena)
}

fn variable<'a>(arena: &'a Arena, name: &str, trivia: Trivia<'a>) -> Node<'a> {
    let mut name = identifier(arena, TokenId::T_VARIABLE, name);
    set_leading_trivia(arena, &mut name, trivia);
    ExprVariable {
        name: Some(name),
        ..Default::default()
    }
    .node(arena)
}

/// Counts the returns of a function body, nested functions aside.
fn count_returns(statements: &[Node<'_>]) -> usize {
    let mut count = 0;
    for statement in statements {
        inspect(statement, &mut |node| match node {
            Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => false,
            Node::StmtReturn(_) => {
                count += 1;
                true
            }
            _ => true,
        });
    }
    count
}

fn contains_function(node: &Node<'_>) -> bool {
    let mut found = false;
    inspect(node, &mut |child| {
        found |= matches!(
            child,
            Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtClass(_)
        );
        !found
    });
    found
}

/// The variables, in first-use order, an arrow function reads from its parent
/// scope: every variable but its parameters and $this.
fn outer_variables(arrow: &ExprArrowFunction<'_>) -> std::vec::Vec<String> {
    let mut parameters = vec!["$this".to_string()];
    for parameter in arrow.params.iter().flatten() {
        if let Node::Parameter(parameter) = parameter
            && let Some(name) = parameter.var.as_ref().and_then(variable_name)
        {
            parameters.push(name.to_string());
        }
    }
    let mut names: std::vec::Vec<String> = std::vec::Vec::new();
    if let Some(expr) = arrow.expr.as_ref() {
        inspect(expr, &mut |node| {
            if let Some(name) = variable_name(node)
                && !parameters.iter().any(|parameter| parameter == name)
                && !names.iter().any(|seen| seen == name)
            {
                names.push(name.to_string());
            }
            true
        });
    }
    names
}

fn variable_name<'a>(node: &Node<'a>) -> Option<&'a str> {
    let Node::ExprVariable(variable) = node else {
        return None;
    };
    match &variable.name {
        Some(Node::Identifier(identifier)) => Some(text(identifier.value)),
        _ => None,
    }
}

fn indent_unit(indent: &str) -> &'static str {
    if indent.starts_with('\t') { "\t" } else { "    " }
}

fn with_trivia<'a>(arena: &'a Arena, id: TokenId, value: &str, trivia: Trivia<'a>) -> &'a Token<'a> {
    tokens::with_trivia(arena, tokens::token(arena, id, value), trivia)
}

fn newline<'a>(arena: &'a Arena, indent: &str) -> Trivia<'a> {
    tokens::whitespace(arena, &format!("\n{indent}"))
}

#[cfg(test)]
mod tests {
    use php_parser::visitor::printer::Printer;

    use super::WithCallbackIdenticalToStandaloneAsserts;
    use crate::bare_create_mock_assign_to_direct_use::BareCreateMockAssignToDirectUse;
    use rustor_base::rector::{FileContext, Rule};
    use rustor_base::testing::{assert_rule, with_root};

    #[test]
    fn splits_a_closure_return_into_asserts() {
        let source = "<?php\nfinal class WithCallbackAssert extends TestCase\n{\n    public function test()\n    {\n        $someMock->expects($this->any())\n            ->method('trans')\n            ->with($this->callback(function ($args): bool {\n                $item = 100;\n                return count($args) === 5 && $args[0] === 'some_value' && $args[1] instanceof \\stdClass;\n            }));\n    }\n}";
        let expected = "<?php\nfinal class WithCallbackAssert extends TestCase\n{\n    public function test()\n    {\n        $someMock->expects($this->any())\n            ->method('trans')\n            ->with($this->callback(function ($args): bool {\n                $item = 100;\n                $this->assertCount(5, $args);\n                $this->assertSame('some_value', $args[0]);\n                $this->assertInstanceOf(\\stdClass::class, $args[1]);\n                return true;\n            }));\n    }\n}";
        assert_rule(&WithCallbackIdenticalToStandaloneAsserts::default(), source, expected);
    }

    #[test]
    fn uses_self_in_a_static_closure() {
        let source = "<?php\nfinal class OnStaticClosure extends TestCase\n{\n    public function test()\n    {\n        $someMock->with($this->callback(static function (array $args): bool {\n            return count($args) === 2 && $args[0] == 'correct';\n        }));\n    }\n}";
        let expected = "<?php\nfinal class OnStaticClosure extends TestCase\n{\n    public function test()\n    {\n        $someMock->with($this->callback(static function (array $args): bool {\n            self::assertCount(2, $args);\n            self::assertEquals('correct', $args[0]);\n            return true;\n        }));\n    }\n}";
        assert_rule(&WithCallbackIdenticalToStandaloneAsserts::default(), source, expected);
    }

    #[test]
    fn turns_an_arrow_function_into_a_closure_capturing_its_outer_variables() {
        let source = "<?php\nfinal class UseVariable extends TestCase\n{\n    public function test()\n    {\n        $someMock->expects($this->any())\n            ->with($this->callback(fn ($item): bool => $item instanceof $type && array_key_exists(5, $item->all()) && $item->isReady()));\n    }\n}";
        let expected = "<?php\nfinal class UseVariable extends TestCase\n{\n    public function test()\n    {\n        $someMock->expects($this->any())\n            ->with($this->callback(function ($item) use ($type): bool {\n                $this->assertInstanceOf($type, $item);\n                $this->assertArrayHasKey(5, $item->all());\n                $this->assertTrue($item->isReady());\n                return true;\n            }));\n    }\n}";
        assert_rule(&WithCallbackIdenticalToStandaloneAsserts::default(), source, expected);
    }

    #[test]
    fn turns_a_multi_line_arrow_function_into_a_closure() {
        let source = "<?php\nfinal class HandleSoloCompare extends TestCase\n{\n    public function test()\n    {\n        $someMock->with(\n            $this->callback(\n                fn ($args): bool => count($args) === 5\n            )\n        );\n    }\n}";
        let expected = "<?php\nfinal class HandleSoloCompare extends TestCase\n{\n    public function test()\n    {\n        $someMock->with(\n            $this->callback(\n                function ($args): bool {\n                    $this->assertCount(5, $args);\n                    return true;\n                }\n            )\n        );\n    }\n}";
        assert_rule(&WithCallbackIdenticalToStandaloneAsserts::default(), source, expected);
    }

    #[test]
    fn skips_an_or_a_non_key_isset_and_a_count_compared_to_a_variable() {
        let source = "<?php\nfinal class SkipOr extends TestCase\n{\n    public function test()\n    {\n        $someMock->with($this->callback(function ($args): bool {\n            return count($args) === 5 || $args[0] === 'some_value';\n        }), $this->callback(fn ($args) => isset($args)), $this->callback(fn ($args) => count($args) === $expected));\n    }\n}";
        let expected = "<?php\nfinal class SkipOr extends TestCase\n{\n    public function test()\n    {\n        $someMock->with($this->callback(function ($args): bool {\n            return count($args) === 5 || $args[0] === 'some_value';\n        }), $this->callback(fn ($args) => isset($args)), $this->callback(fn ($args) => count($args) === $expected));\n    }\n}";
        assert_rule(&WithCallbackIdenticalToStandaloneAsserts::default(), source, expected);
    }

    #[test]
    fn keeps_the_layout_of_a_declined_closure() {
        let source = "<?php\nfinal class IssetArrayKeys extends TestCase\n{\n    public function test()\n    {\n        $someMock->with($this->callback(function ($args): bool {\n            return count( $args) ===5 && $args[0] !== null && $args[0] === 'some_value';\n        }));\n    }\n}";
        let expected = "<?php\nfinal class IssetArrayKeys extends TestCase\n{\n    public function test()\n    {\n        $someMock->with($this->callback(function ($args): bool {\n            return count( $args) ===5 && $args[0] !== null && $args[0] === 'some_value';\n        }));\n    }\n}";
        assert_rule(&WithCallbackIdenticalToStandaloneAsserts::default(), source, expected);
    }

    #[test]
    fn asserts_each_key_an_isset_checks() {
        let source = "<?php\nfinal class IssetMultipleKeys extends TestCase\n{\n    public function test()\n    {\n        $someMock->with($this->callback(fn ($args) => isset($args['first'], $args['second']) && $args['first'] === 'some_value'));\n    }\n}";
        let expected = "<?php\nfinal class IssetMultipleKeys extends TestCase\n{\n    public function test()\n    {\n        $someMock->with($this->callback(function ($args): bool {\n            $this->assertArrayHasKey('first', $args);\n            $this->assertArrayHasKey('second', $args);\n            $this->assertNotNull($args['second']);\n            $this->assertSame('some_value', $args['first']);\n            return true;\n        }));\n    }\n}";
        assert_rule(&WithCallbackIdenticalToStandaloneAsserts::default(), source, expected);
    }

    #[test]
    fn fully_qualifies_the_class_an_instanceof_checks() {
        let source = "<?php\nnamespace App;\nuse App\\Model\\Item;\nfinal class InstanceOfTest extends TestCase\n{\n    public function test()\n    {\n        $someMock->with($this->callback(fn ($arg) => $arg instanceof Item && $arg instanceof self));\n    }\n}";
        let expected = "<?php\nnamespace App;\nuse App\\Model\\Item;\nfinal class InstanceOfTest extends TestCase\n{\n    public function test()\n    {\n        $someMock->with($this->callback(function ($arg): bool {\n            $this->assertInstanceOf(\\App\\Model\\Item::class, $arg);\n            $this->assertInstanceOf(self::class, $arg);\n            return true;\n        }));\n    }\n}";
        assert_rule(&WithCallbackIdenticalToStandaloneAsserts::default(), source, expected);
    }

    #[test]
    fn keeps_a_yoda_expected_value_first() {
        let source = "<?php\nfinal class YodaCompare extends TestCase\n{\n    public function test()\n    {\n        $someMock->with($this->callback(function ($c): bool {\n            return 'example.com' === $c->getHost() && 'x' === $c->getName();\n        }), $this->callback(fn ($item): bool => self::URL === $item->getUrl()), $this->callback(fn ($m): bool => ['a' => 1] === json_decode($m, true)));\n    }\n}";
        let expected = "<?php\nfinal class YodaCompare extends TestCase\n{\n    public function test()\n    {\n        $someMock->with($this->callback(function ($c): bool {\n            $this->assertSame('example.com', $c->getHost());\n            $this->assertSame('x', $c->getName());\n            return true;\n        }), $this->callback(function ($item): bool {\n            $this->assertSame(self::URL, $item->getUrl());\n            return true;\n        }), $this->callback(function ($m): bool {\n            $this->assertSame(['a' => 1], json_decode($m, true));\n            return true;\n        }));\n    }\n}";
        assert_rule(&WithCallbackIdenticalToStandaloneAsserts::default(), source, expected);
    }

    #[test]
    fn keeps_a_value_from_outside_the_callback_first() {
        let source = "<?php\nfinal class OuterCompare extends TestCase\n{\n    public function test()\n    {\n        $someMock->with($this->callback(static fn (array $context): bool => $operation === $context['operation'] && $context['item'] === $item), $this->callback(function ($arg) use ($expected): bool {\n            $name = $arg->getName();\n            return $expected->name === $name && $this->id === $arg->getId() && $name === $arg->name;\n        }));\n    }\n}";
        let expected = "<?php\nfinal class OuterCompare extends TestCase\n{\n    public function test()\n    {\n        $someMock->with($this->callback(static function (array $context) use ($operation, $item): bool {\n            self::assertSame($operation, $context['operation']);\n            self::assertSame($item, $context['item']);\n            return true;\n        }), $this->callback(function ($arg) use ($expected): bool {\n            $name = $arg->getName();\n            $this->assertSame($expected->name, $name);\n            $this->assertSame($this->id, $arg->getId());\n            $this->assertSame($arg->name, $name);\n            return true;\n        }));\n    }\n}";
        assert_rule(&WithCallbackIdenticalToStandaloneAsserts::default(), source, expected);
    }

    #[test]
    fn asserts_not_null_only_where_no_other_check_proves_it() {
        let source = "<?php\nfinal class IssetProven extends TestCase\n{\n    public function test()\n    {\n        $someMock->with($this->callback(fn ($c) => isset($c['a']) && $c['a'] === ['x'] && isset($c['b']) && false === $c['b'] && isset($c['c']) && $c['c'] instanceof $type && isset($c['d']) && $c['d'] === $c['e'] && isset($c['f']) && $c['f'] == 'x'));\n    }\n}";
        let expected = "<?php\nfinal class IssetProven extends TestCase\n{\n    public function test()\n    {\n        $someMock->with($this->callback(function ($c) use ($type): bool {\n            $this->assertArrayHasKey('a', $c);\n            $this->assertSame(['x'], $c['a']);\n            $this->assertArrayHasKey('b', $c);\n            $this->assertSame(false, $c['b']);\n            $this->assertArrayHasKey('c', $c);\n            $this->assertInstanceOf($type, $c['c']);\n            $this->assertArrayHasKey('d', $c);\n            $this->assertNotNull($c['d']);\n            $this->assertSame($c['e'], $c['d']);\n            $this->assertArrayHasKey('f', $c);\n            $this->assertNotNull($c['f']);\n            $this->assertEquals('x', $c['f']);\n            return true;\n        }));\n    }\n}";
        assert_rule(&WithCallbackIdenticalToStandaloneAsserts::default(), source, expected);
    }

    #[test]
    fn keeps_the_right_side_first_when_neither_side_is_a_literal() {
        let source = "<?php\nfinal class BothDynamic extends TestCase\n{\n    public function test()\n    {\n        $someMock->with($this->callback(function ($a): bool {\n            return $a === $b && static::URL === $a->getUrl();\n        }));\n    }\n}";
        let expected = "<?php\nfinal class BothDynamic extends TestCase\n{\n    public function test()\n    {\n        $someMock->with($this->callback(function ($a): bool {\n            $this->assertSame($b, $a);\n            $this->assertSame($a->getUrl(), static::URL);\n            return true;\n        }));\n    }\n}";
        assert_rule(&WithCallbackIdenticalToStandaloneAsserts::default(), source, expected);
    }

    #[test]
    fn indents_the_closure_after_an_earlier_rule_removed_lines() {
        // inlining the mocks removes lines, so parse positions no longer match the printed tree
        let source = "<?php\nfinal class SomeTest extends TestCase\n{\n    public function test()\n    {\n        $repository = $this->createMock(Repository::class);\n        $versions = $this->createMock(VersionService::class);\n        $logger = $this->createMock(LoggerInterface::class);\n\n        $service = new Service($repository, $versions, $logger);\n        $someMock->with(\n            $this->callback(fn ($data): bool => $data['url'] === 'http://example.com')\n        );\n    }\n}";
        let expected = "<?php\nfinal class SomeTest extends TestCase\n{\n    public function test()\n    {\n        $service = new Service($this->createMock(Repository::class), $this->createMock(VersionService::class), $this->createMock(LoggerInterface::class));\n        $someMock->with(\n            $this->callback(function ($data): bool {\n                $this->assertSame('http://example.com', $data['url']);\n                return true;\n            })\n        );\n    }\n}";
        let actual = with_root(source, |arena, root| {
            let context = FileContext::new(arena, root);
            for rule in [
                &BareCreateMockAssignToDirectUse::default() as &dyn Rule,
                &WithCallbackIdenticalToStandaloneAsserts::default(),
            ] {
                let before = print(root);
                let changed = rule.apply(root, &context);
                assert!(
                    changed || print(root) == before,
                    "{} changed the tree but returned false",
                    rule.name()
                );
            }
            print(root)
        });
        assert_eq!(actual, expected, "\nexpected:\n{expected}\n\ngot:\n{actual}");
    }

    fn print(root: &php_parser::ast::Node<'_>) -> String {
        let mut printer = Printer::new(std::vec::Vec::new());
        printer.print(root).expect("print");
        String::from_utf8(printer.into_inner()).expect("utf-8")
    }

    #[test]
    fn splits_a_static_callback_call() {
        assert_rule(
            &WithCallbackIdenticalToStandaloneAsserts::default(),
            r"<?php
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $mock->with(self::callback(function (array $args): bool {
            return count($args) === 2 && $args[0] === 'correct';
        }));
    }
}
",
            r"<?php
final class SomeTest extends \PHPUnit\Framework\TestCase
{
    public function test()
    {
        $mock->with(self::callback(function (array $args): bool {
            $this->assertCount(2, $args);
            $this->assertSame('correct', $args[0]);
            return true;
        }));
    }
}
",
        );
    }
}
