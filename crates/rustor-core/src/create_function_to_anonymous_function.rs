//! Turns `create_function()`, deprecated in PHP 7.2, into the closure it builds.
//!
//! The code is built the way Rector builds it: a spliced expression is written into the code as
//! itself, and a variable interpolated into a double-quoted code string is replaced by the literal
//! it was assigned. A variable of the call's code argument that the body reads is captured with
//! `use`. Code held elsewhere becomes `return eval(...)`. The body must be expression, return, echo
//! and if statements.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{
    Arena, ExprFunctionCall, IntoNode, Node, ScalarEncapsed, ScalarEncapsedStringBrackets, StmtIf, StmtNop, Vec,
};
use php_parser::token::{Token, TokenId};
use php_parser::version::Version;
use php_parser::visitor::leading::leading_token_mut;
use php_parser::visitor::printer::Printer;
use php_parser::{Config, parse};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{
    self, indentation, inspect, inspect_mut, leading_token, set_leading_trivia,
};
use rustor_base::rule::internal::tokens::{self, whitespace_only};
use rustor_base::rule::internal::{funccall, phpstring, snippet, variablescope};

/// The variables any function reads without bringing them in.
const SUPERGLOBALS: &[&str] = &[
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

/// Rewrites `create_function('$a', 'return $a;')` to `function ($a) { return $a; }`.
#[derive(Default)]
pub struct CreateFunctionToAnonymousFunction {
    php_version: Option<Version>,
}

impl CreateFunctionToAnonymousFunction {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_version(php_version: Version) -> Self {
        CreateFunctionToAnonymousFunction {
            php_version: Some(php_version),
        }
    }
}

/// The statements of the innermost function each call sits in, by call address.
type Scopes<'t, 'a> = HashMap<usize, &'t [Node<'a>]>;

impl Rule for CreateFunctionToAnonymousFunction {
    fn name(&self) -> &'static str {
        "create-function-to-anonymous-function"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["create_function"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 2)))
        {
            return false;
        }
        let arena = context.arena;
        let mut closures = HashMap::new();
        {
            let root: &Node<'a> = root;
            let scopes = enclosing_scopes(root);
            self.collect(arena, root, "", &scopes, &mut closures);
        }
        if closures.is_empty() {
            return false;
        }
        let mut changed = false;
        nodewalk::replace(root, &mut |node| match node {
            Node::ExprFunctionCall(call) => {
                let closure = closures.remove(&address(call));
                changed |= closure.is_some();
                closure
            }
            _ => None,
        });
        changed
    }
}

fn address(call: &ExprFunctionCall<'_>) -> usize {
    call as *const ExprFunctionCall<'_> as usize
}

impl CreateFunctionToAnonymousFunction {
    /// Builds the closure of each call under node, tracking the indentation of
    /// the innermost statement each sits in, which the closure is laid out from.
    fn collect<'t, 'a>(
        &self,
        arena: &'a Arena,
        node: &'t Node<'a>,
        indent: &str,
        scopes: &Scopes<'t, 'a>,
        closures: &mut HashMap<usize, Node<'a>>,
    ) {
        inspect(node, &mut |child| {
            if !std::ptr::eq(child, node) && child.kind().starts_with("Stmt") {
                let mut child_indent = indentation(child);
                if child_indent.is_empty() {
                    child_indent = indent.to_string();
                }
                self.collect(arena, child, &child_indent, scopes, closures);
                return false;
            }
            let Some(call) = funccall::named(child, "create_function", 2) else {
                return true;
            };
            let mut call_indent = indentation(child);
            if call_indent.is_empty() {
                call_indent = indent.to_string();
            }
            let scope = scopes.get(&address(call)).copied();
            let Some(mut closure) = self.closure(arena, call, scope, &call_indent) else {
                return true;
            };
            set_leading_trivia(
                arena,
                &mut closure,
                leading_token(child).and_then(|token| token.free_floating),
            );
            closures.insert(address(call), closure);
            false
        });
    }

    /// Parses the closure the call creates, laid out at indent.
    fn closure<'a>(
        &self,
        arena: &'a Arena,
        call: &ExprFunctionCall<'a>,
        scope: Option<&[Node<'a>]>,
        indent: &str,
    ) -> Option<Node<'a>> {
        let arguments = call.args.as_deref()?;
        let parameter_code = literal(argument_expr(arguments.first()?)?)?;
        let (parameters, parameter_names) = self.parameters(arena, &parameter_code)?;

        let body_expr = argument_expr(arguments.get(1)?)?;
        let body_indent = format!("{indent}    ");
        let (lines, captured) = if is_code(body_expr) {
            self.body(arena, body_expr, scope, call, &body_indent)?
        } else {
            eval_body(arena, body_expr, &body_indent)?
        };
        // a parameter named like a variable of the code argument would shadow it
        if outer_variable_names(body_expr)
            .iter()
            .any(|name| parameter_names.contains(name))
        {
            return None;
        }

        let mut source = format!("<?php function ({parameters})");
        if !captured.is_empty() {
            source.push_str(&format!(" use ({})", captured.join(", ")));
        }
        source.push_str(" {\n");
        for line in &lines {
            source.push_str(line);
            source.push('\n');
        }
        source.push_str(indent);
        source.push_str("};");
        let mut parsed = self.parse(arena, &source)?;
        let Node::StmtExpression(expression) = parsed.swap_remove(0) else {
            return None;
        };
        match expression.expr.take()? {
            closure @ Node::ExprClosure(_) => Some(closure),
            _ => None,
        }
    }

    /// Parses the code the body argument holds and lays its statements out at
    /// indent. A variable of the code argument the body reads is captured.
    fn body<'a>(
        &self,
        arena: &'a Arena,
        expr: &Node<'a>,
        scope: Option<&[Node<'a>]>,
        call: &ExprFunctionCall<'a>,
        indent: &str,
    ) -> Option<(std::vec::Vec<String>, std::vec::Vec<String>)> {
        let mut code = stringify(arena, expr, scope, call)?;
        if !ends_with_semicolon(&code) {
            code.push(';');
        }
        let mut statements = self.parse(arena, &format!("<?php {code}"))?;

        // call-time pass-by-reference is a compile error since PHP 5.4
        let mut by_reference = false;
        for statement in statements.iter() {
            inspect(statement, &mut |node| {
                if let Node::Argument(argument) = node
                    && argument.ampersand_tkn.is_some()
                {
                    by_reference = true;
                }
                !by_reference
            });
        }
        if by_reference {
            return None;
        }

        let outer: HashSet<String> = outer_variable_names(expr).into_iter().collect();
        let mut captured = std::vec::Vec::new();
        for statement in statements.iter() {
            inspect(statement, &mut |node| {
                if let Node::ExprVariable(variable) = node
                    && let Some(name) = identifier_name(variable.name.as_ref())
                    && outer.contains(name)
                    && !captured.iter().any(|seen: &String| seen == name)
                {
                    captured.push(name.to_string());
                }
                true
            });
        }

        let lines = lay_out_statements(arena, &mut statements, indent)?;
        Some((lines, captured))
    }

    /// Parses a parameter list and prints it the way Rector does, the
    /// parameters separated by `, `, with the names it declares.
    fn parameters(&self, arena: &Arena, code: &str) -> Option<(String, HashSet<String>)> {
        let parsed = self.parse(arena, &format!("<?php function ({code}) {{}};"))?;
        let Some(Node::StmtExpression(expression)) = parsed.first() else {
            return None;
        };
        let Some(Node::ExprClosure(closure)) = expression.expr.as_ref() else {
            return None;
        };
        let mut printed = std::vec::Vec::new();
        let mut names = HashSet::new();
        for parameter in closure.params.iter().flatten() {
            printed.push(print_node(parameter).trim().to_string());
            if let Node::Parameter(parameter) = parameter
                && let Some(Node::ExprVariable(variable)) = parameter.var.as_ref()
                && let Some(name) = identifier_name(variable.name.as_ref())
            {
                names.insert(name.to_string());
            }
        }
        Some((printed.join(", "), names))
    }

    /// Parses source and returns its statements, at least one.
    fn parse<'a>(&self, arena: &'a Arena, source: &str) -> Option<Vec<'a, Node<'a>>> {
        let source: &'a str = arena.alloc_str(source);
        let config = Config {
            version: Some(self.php_version.unwrap_or(Version::new(8, 4))),
        };
        let result = parse(arena, source.as_bytes(), config).ok()?;
        if !result.errors.is_empty() {
            return None;
        }
        let Some(Node::Root(root)) = result.root else {
            return None;
        };
        let statements = root.stmts.take()?;
        if statements.is_empty() {
            return None;
        }
        Some(statements)
    }
}

/// The statements of the innermost function, method or closure each call sits in.
fn enclosing_scopes<'t, 'a>(root: &'t Node<'a>) -> Scopes<'t, 'a> {
    let mut scopes = HashMap::new();
    inspect(root, &mut |node| {
        let statements: Option<&'t [Node<'a>]> = match node {
            Node::StmtFunction(function) => function.stmts.as_deref(),
            Node::StmtClassMethod(method) => match method.stmt.as_ref() {
                Some(Node::StmtStmtList(list)) => list.stmts.as_deref(),
                _ => None,
            },
            Node::ExprClosure(closure) => closure.stmts.as_deref(),
            _ => return true,
        };
        let Some(statements) = statements else {
            return true;
        };
        for statement in statements {
            inspect(statement, &mut |child| {
                if let Some(call) = funccall::named(child, "create_function", 2) {
                    scopes.insert(address(call), statements);
                }
                true
            });
        }
        true
    });
    scopes
}

fn argument_expr<'t, 'a>(argument: &'t Node<'a>) -> Option<&'t Node<'a>> {
    match argument {
        Node::Argument(argument) => argument.expr.as_ref(),
        _ => None,
    }
}

/// Whether the body is written out as code: a string literal, or a
/// concatenation, which [`stringify`] reads.
fn is_code(expr: &Node<'_>) -> bool {
    matches!(
        expr,
        Node::ScalarString(_) | Node::ScalarEncapsed(_) | Node::ExprBinaryConcat(_)
    )
}

/// Hands code held in a variable, property, offset or constant to `return
/// eval(...)`, as Rector does: the variables the expression reads are
/// captured. An expression that calls or writes stays, as the closure would
/// run it again on every call.
fn eval_body<'a>(
    arena: &'a Arena,
    expr: &Node<'a>,
    indent: &str,
) -> Option<(std::vec::Vec<String>, std::vec::Vec<String>)> {
    let mut captured: std::vec::Vec<String> = std::vec::Vec::new();
    let mut ok = true;
    inspect(expr, &mut |node| {
        match node {
            Node::ExprPropertyFetch(_)
            | Node::ExprArrayDimFetch(_)
            | Node::ExprStaticPropertyFetch(_)
            | Node::ExprConstFetch(_)
            | Node::ExprClassConstFetch(_)
            | Node::Identifier(_)
            | Node::Name(_)
            | Node::NameFullyQualified(_)
            | Node::NameRelative(_)
            | Node::NamePart(_)
            | Node::ScalarString(_)
            | Node::ScalarLnumber(_) => {}
            Node::ExprVariable(variable) => match identifier_name(variable.name.as_ref()) {
                None => ok = false,
                Some(name) => {
                    if name != "$this" && !SUPERGLOBALS.contains(&name) && !captured.iter().any(|seen| seen == name) {
                        captured.push(name.to_string());
                    }
                }
            },
            // a call or a write would run again on every call of the closure
            _ => ok = false,
        }
        ok
    });
    if !ok {
        return None;
    }
    let mut evaluated = nodewalk::clone(arena, expr);
    lay_out(arena, &mut evaluated);
    let text = print_node(&evaluated).trim().to_string();
    if text.contains('\n') {
        return None;
    }
    Some((vec![format!("{indent}return eval({text});")], captured))
}

/// The variables the code argument reads from the caller, `$this` and
/// superglobals left out.
fn outer_variable_names(expr: &Node<'_>) -> std::vec::Vec<String> {
    let mut names: std::vec::Vec<String> = std::vec::Vec::new();
    inspect(expr, &mut |node| {
        if let Node::ExprVariable(variable) = node
            && let Some(name) = identifier_name(variable.name.as_ref())
            && name != "$this"
            && !SUPERGLOBALS.contains(&name)
            && !names.iter().any(|seen| seen == name)
        {
            names.push(name.to_string());
        }
        true
    });
    names
}

/// The code an expression of the code argument stands for, the way Rector's
/// `InlineCodeParser::stringify()` builds it: a string literal gives its
/// value, any other expression is written as itself.
fn stringify<'a>(
    arena: &'a Arena,
    expr: &Node<'a>,
    scope: Option<&[Node<'a>]>,
    call: &ExprFunctionCall<'a>,
) -> Option<String> {
    match expr {
        Node::ScalarString(literal) => {
            if literal.minus_tkn.is_some() {
                return None;
            }
            decode(literal.value, true)
        }
        Node::ScalarEncapsed(encapsed) => stringify_encapsed(encapsed, scope, call),
        Node::ExprBinaryConcat(concat) => {
            let (left_expr, right_expr) = (concat.left.as_ref()?, concat.right.as_ref()?);
            let left = stringify(arena, left_expr, scope, call)?;
            let mut right = stringify(arena, right_expr, scope, call)?;
            if matches!(right_expr, Node::ScalarString(_)) {
                if matches!(left_expr, Node::ExprBinaryConcat(_)) && right.starts_with('$') {
                    right = format!(".{right}");
                }
                if right.starts_with("($") {
                    right.push('.');
                }
            }
            Some(unwrap_quoted_variables(&format!("{left}{right}")))
        }
        _ => {
            let mut written = nodewalk::clone(arena, expr);
            lay_out(arena, &mut written);
            let text = print_node(&written).trim().to_string();
            (!text.contains('\n')).then_some(text)
        }
    }
}

/// The code a double-quoted code string holds: an interpolated variable
/// becomes the literal it was assigned, or stays a braced interpolation of the
/// code when it has none.
fn stringify_encapsed<'a>(
    encapsed: &ScalarEncapsed<'a>,
    scope: Option<&[Node<'a>]>,
    call: &ExprFunctionCall<'a>,
) -> Option<String> {
    let mut code = String::new();
    for part in encapsed.parts.iter().flatten() {
        match part {
            Node::ScalarEncapsedStringPart(piece) => {
                let quoted = [b"\"", piece.value.unwrap_or_default(), b"\""].concat();
                code.push_str(&decode(Some(&quoted), true)?);
            }
            Node::ScalarEncapsedStringBrackets(piece) => {
                let name = variable_name(piece.var.as_ref()?)?;
                code.push_str(&format!("{{{name}}}"));
            }
            _ => {
                let name = variable_name(part)?;
                match assigned_literal(scope, call, name) {
                    Some(value) => code.push_str(&value),
                    None => code.push_str(&format!("{{{name}}}")),
                }
            }
        }
    }
    Some(unwrap_quoted_curly_variables(&code))
}

fn variable_name<'a>(node: &Node<'a>) -> Option<&'a str> {
    match node {
        Node::ExprVariable(variable) => identifier_name(variable.name.as_ref()),
        _ => None,
    }
}

/// The string literal a variable provably holds at the call: assigned once,
/// by a statement of the scope before the call, and named nowhere else in the
/// scope but the call.
fn assigned_literal(scope: Option<&[Node<'_>]>, call: &ExprFunctionCall<'_>, name: &str) -> Option<String> {
    let scope = scope?;
    if scope.iter().any(variablescope::has_hidden_access)
        || scope
            .iter()
            .map(|statement| variablescope::count_variable(statement, name))
            .sum::<usize>()
            != 2
    {
        return None;
    }
    for statement in scope {
        let Node::StmtExpression(expression) = statement else {
            continue;
        };
        let Some(Node::ExprAssign(assign)) = expression.expr.as_ref() else {
            continue;
        };
        if assign.var.as_ref().and_then(variable_name) != Some(name) {
            continue;
        }
        let Some(Node::ScalarString(literal)) = assign.expr.as_ref() else {
            return None;
        };
        let (Some(assign_position), Some(call_position)) = (assign.position, call.position) else {
            return None;
        };
        if literal.minus_tkn.is_some() || assign_position.start_pos >= call_position.start_pos {
            return None;
        }
        return decode(literal.value, false);
    }
    None
}

/// The value of an argument written as a plain string literal.
fn literal(expr: &Node<'_>) -> Option<String> {
    match expr {
        Node::ScalarString(scalar) if scalar.minus_tkn.is_none() => decode(scalar.value, true),
        _ => None,
    }
}

fn decode(raw: Option<&[u8]>, allow_dollar: bool) -> Option<String> {
    let raw = raw.unwrap_or_default();
    let (value, _) = if allow_dollar {
        phpstring::decode_allowing_dollar(raw)?
    } else {
        phpstring::decode(raw)?
    };
    String::from_utf8(value).ok()
}

/// Whether the code ends with a semicolon, trailing whitespace aside.
fn ends_with_semicolon(code: &str) -> bool {
    code.trim_end_matches([' ', '\t', '\n', '\r', '\x0c']).ends_with(';')
}

/// Unwraps a variable written as a whole single-quoted string, `'$name'`, to
/// the variable itself, as Rector does.
fn unwrap_quoted_variables(code: &str) -> String {
    unwrap_quoted(code, "'$", "'")
}

/// Unwraps a braced variable written as a whole single-quoted string,
/// `'{$name}'`, to the variable itself, as Rector does.
fn unwrap_quoted_curly_variables(code: &str) -> String {
    unwrap_quoted(code, "'{$", "}'")
}

/// Replaces each `open` .. `close` span on one line with what sits between,
/// the `$` of open kept, taking the shortest span from the left.
fn unwrap_quoted(code: &str, open: &str, close: &str) -> String {
    let mut result = String::with_capacity(code.len());
    let mut rest = code;
    while let Some(start) = rest.find(open) {
        let inner_start = start + open.len() - 1;
        let after = &rest[inner_start + 1..];
        let line_end = after.find('\n').unwrap_or(after.len());
        match after[..line_end].find(close) {
            Some(end) => {
                result.push_str(&rest[..start]);
                result.push_str(&rest[inner_start..inner_start + 1 + end]);
                rest = &after[end + close.len()..];
            }
            None => {
                result.push_str(&rest[..start + 1]);
                rest = &rest[start + 1..];
            }
        }
    }
    result.push_str(rest);
    result
}

/// Prints the body the way Rector does, a statement per line at indent:
/// expression, return and echo statements, and if statements whose branches
/// hold those, braced; empty ones drop out.
fn lay_out_statements<'a>(
    arena: &'a Arena,
    statements: &mut [Node<'a>],
    indent: &str,
) -> Option<std::vec::Vec<String>> {
    let mut lines = std::vec::Vec::new();
    for statement in statements {
        match statement {
            Node::StmtNop(_) => {}
            Node::StmtExpression(_) | Node::StmtReturn(_) | Node::StmtEcho(_) => {
                lay_out(arena, statement);
                let text = print_node(statement).trim().to_string();
                if text.contains('\n') || text.contains("?>") {
                    return None;
                }
                lines.push(format!("{indent}{text}"));
            }
            Node::StmtIf(if_stmt) => lines.extend(lay_out_if(arena, if_stmt, indent)?),
            _ => return None,
        }
    }
    Some(lines)
}

fn lay_out_if<'a>(arena: &'a Arena, statement: &mut StmtIf<'a>, indent: &str) -> Option<std::vec::Vec<String>> {
    if statement.colon_tkn.is_some() {
        return None;
    }
    let branch_indent = format!("{indent}    ");
    let condition = lay_out_condition(arena, statement.cond.as_mut()?)?;
    let mut lines = vec![format!("{indent}if ({condition}) {{")];
    lines.extend(lay_out_statements(
        arena,
        block_statements(statement.stmt.as_mut()?),
        &branch_indent,
    )?);
    for else_if in statement.else_if.iter_mut().flatten() {
        let Node::StmtElseIf(else_if) = else_if else {
            return None;
        };
        if else_if.colon_tkn.is_some() {
            return None;
        }
        let condition = lay_out_condition(arena, else_if.cond.as_mut()?)?;
        let branch = lay_out_statements(arena, block_statements(else_if.stmt.as_mut()?), &branch_indent)?;
        lines.push(format!("{indent}}} elseif ({condition}) {{"));
        lines.extend(branch);
    }
    if let Some(else_node) = statement.r#else.as_mut() {
        let Node::StmtElse(else_stmt) = else_node else {
            return None;
        };
        if else_stmt.colon_tkn.is_some() || matches!(else_stmt.stmt, Some(Node::StmtIf(_))) {
            return None;
        }
        let branch = lay_out_statements(arena, block_statements(else_stmt.stmt.as_mut()?), &branch_indent)?;
        lines.push(format!("{indent}}} else {{"));
        lines.extend(branch);
    }
    lines.push(format!("{indent}}}"));
    Some(lines)
}

fn lay_out_condition<'a>(arena: &'a Arena, condition: &mut Node<'a>) -> Option<String> {
    lay_out(arena, condition);
    let text = print_node(condition).trim().to_string();
    (!text.contains('\n') && !text.contains("?>")).then_some(text)
}

/// The statements of a braced block, or the single statement an unbraced
/// branch holds.
fn block_statements<'t, 'a>(statement: &'t mut Node<'a>) -> &'t mut [Node<'a>] {
    if let Node::StmtStmtList(list) = statement {
        return list.stmts.as_deref_mut().unwrap_or_default();
    }
    std::slice::from_mut(statement)
}

/// Spaces the operators under node, drops the whitespace inside the
/// parentheses of a call or a bracketed expression and the brackets of an
/// offset, and braces each variable interpolated into a string, the way
/// Rector's printer writes them.
fn lay_out<'a>(arena: &'a Arena, node: &mut Node<'a>) {
    snippet::space_operators(arena, node);
    inspect_mut(node, &mut |child| {
        match child {
            Node::ExprFunctionCall(n) => tighten(
                arena,
                &mut n.open_parenthesis_tkn,
                first_mut(&mut n.args),
                &mut n.close_parenthesis_tkn,
            ),
            Node::ExprMethodCall(n) => tighten(
                arena,
                &mut n.open_parenthesis_tkn,
                first_mut(&mut n.args),
                &mut n.close_parenthesis_tkn,
            ),
            Node::ExprNullsafeMethodCall(n) => tighten(
                arena,
                &mut n.open_parenthesis_tkn,
                first_mut(&mut n.args),
                &mut n.close_parenthesis_tkn,
            ),
            Node::ExprStaticCall(n) => tighten(
                arena,
                &mut n.open_parenthesis_tkn,
                first_mut(&mut n.args),
                &mut n.close_parenthesis_tkn,
            ),
            // the space before `(` belongs to the operator in front
            Node::ExprBrackets(n) => tighten(arena, &mut None, n.expr.as_mut(), &mut n.close_parenthesis_tkn),
            Node::ExprArrayDimFetch(n) => {
                if n.dim.is_some() {
                    tighten(arena, &mut n.open_bracket_tkn, n.dim.as_mut(), &mut n.close_bracket_tkn);
                }
            }
            Node::ScalarEncapsed(n) => brace_interpolations(arena, n.parts.as_mut()),
            Node::ScalarHeredoc(n) => brace_interpolations(arena, n.parts.as_mut()),
            _ => {}
        }
        true
    });
}

fn first_mut<'t, 'a>(list: &'t mut Option<Vec<'a, Node<'a>>>) -> Option<&'t mut Node<'a>> {
    list.as_mut().and_then(|list| list.first_mut())
}

fn tighten<'a>(
    arena: &'a Arena,
    open: &mut Option<&'a Token<'a>>,
    first_inside: Option<&mut Node<'a>>,
    close: &mut Option<&'a Token<'a>>,
) {
    drop_whitespace(arena, open.as_mut());
    drop_whitespace(arena, first_inside.and_then(|node| leading_token_mut(node)));
    drop_whitespace(arena, close.as_mut());
}

fn drop_whitespace<'a>(arena: &'a Arena, slot: Option<&mut &'a Token<'a>>) {
    if let Some(slot) = slot
        && whitespace_only(slot.free_floating)
    {
        *slot = tokens::with_trivia(arena, slot, None);
    }
}

/// Writes `$name`, `$name[0]` and `$name->property` in a string as `{$name}`,
/// `{$name[0]}` and `{$name->property}`, quoting an unquoted key, which braces
/// would read as a constant.
fn brace_interpolations<'a>(arena: &'a Arena, parts: Option<&mut Vec<'a, Node<'a>>>) {
    for part in parts.into_iter().flatten() {
        match part {
            Node::ExprVariable(_) | Node::ExprPropertyFetch(_) => {}
            Node::ExprArrayDimFetch(fetch) => {
                if let Some(Node::ScalarString(key)) = fetch.dim.as_mut()
                    && !text(key.value).starts_with('\'')
                {
                    let quoted = format!("'{}'", text(key.value));
                    key.value = Some(arena.alloc_str(&quoted).as_bytes());
                    if let Some(string_tkn) = key.string_tkn {
                        key.string_tkn = Some(tokens::with_value(arena, string_tkn, &quoted));
                    }
                }
            }
            _ => continue,
        }
        let variable = std::mem::replace(part, StmtNop::default().node(arena));
        *part = ScalarEncapsedStringBrackets {
            open_curly_bracket_tkn: Some(tokens::token(arena, TokenId::T_CURLY_OPEN, "{")),
            var: Some(variable),
            close_curly_bracket_tkn: Some(tokens::char_token(arena, b'}')),
            ..Default::default()
        }
        .node(arena);
    }
}

/// Prints a node parsed on its own, without the open tag the printer puts in
/// front of it.
fn print_node(node: &Node<'_>) -> String {
    let mut printer = Printer::new(std::vec::Vec::new());
    if printer.print(node).is_err() {
        return String::new();
    }
    let printed = String::from_utf8_lossy(&printer.into_inner()).into_owned();
    let trimmed = printed.trim();
    trimmed.strip_prefix("<?php").unwrap_or(trimmed).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&CreateFunctionToAnonymousFunction::new(), source, expected);
    }

    #[test]
    fn converts_a_one_statement_body() {
        check(
            "<?php\nfunction run($posts)\n{\n    return array_map(create_function('$o', 'return $o->ID;'), $posts);\n}",
            "<?php\nfunction run($posts)\n{\n    return array_map(function ($o) {\n        return $o->ID;\n    }, $posts);\n}",
        );
    }

    #[test]
    fn separates_the_parameters_and_splits_the_statements() {
        check(
            "<?php\n$callback = create_function('$p,$n', '$xd = \"xmlns\"; return $xd . $n;');",
            "<?php\n$callback = function ($p, $n) {\n    $xd = \"xmlns\";\n    return $xd . $n;\n};",
        );
    }

    #[test]
    fn converts_a_call_on_its_own_line_at_its_indentation() {
        check(
            "<?php\nadd_action(\n    'init',\n    create_function('', 'return register();')\n);",
            "<?php\nadd_action(\n    'init',\n    function () {\n        return register();\n    }\n);",
        );
    }

    #[test]
    fn drops_an_empty_statement_and_keeps_a_reference_parameter() {
        check(
            "<?php\n$callback = create_function('&$v,$k', '; $v = $v . \"mango\";');",
            "<?php\n$callback = function (&$v, $k) {\n    $v = $v . \"mango\";\n};",
        );
    }

    #[test]
    fn leaves_a_variable_written_in_the_code_a_local_of_the_closure() {
        check(
            "<?php\n$callback = create_function('$x', \"return \\$prefix.\\$x;\");",
            "<?php\n$callback = function ($x) {\n    return $prefix . $x;\n};",
        );
    }

    #[test]
    fn captures_a_variable_interpolated_as_a_whole_single_quoted_string() {
        check(
            "<?php\n$callback = create_function('$x', \"return '$prefix' . $x;\");",
            "<?php\n$callback = create_function('$x', \"return '$prefix' . $x;\");",
        );
    }

    #[test]
    fn captures_a_variable_spliced_as_a_whole_single_quoted_string() {
        check(
            "<?php\n$callback = create_function('$x', \"return '$prefix' . \\$x;\");",
            "<?php\n$callback = function ($x) use ($prefix) {\n    return $prefix . $x;\n};",
        );
    }

    #[test]
    fn keeps_a_call_whose_parameter_is_named_like_a_spliced_variable() {
        check(
            "<?php\n$callback = create_function('$prefix', \"return '$prefix';\");",
            "<?php\n$callback = create_function('$prefix', \"return '$prefix';\");",
        );
    }

    #[test]
    fn captures_a_variable_concatenated_into_a_double_quoted_string() {
        check(
            "<?php\n$fn = create_function('$skin', 'delete_option(\"skin_' . $code . '\");');",
            "<?php\n$fn = function ($skin) use ($code) {\n    delete_option(\"skin_{$code}\");\n};",
        );
    }

    #[test]
    fn writes_a_variable_concatenated_into_code_or_a_single_quoted_string_as_is() {
        check(
            "<?php\n$a = create_function('$v', 'return '.$f.'(1, $v);');\n$b = create_function('$v', 'return \\'x' . $code . '\\';');",
            "<?php\n$a = function ($v) use ($f) {\n    return $f(1, $v);\n};\n$b = function ($v) {\n    return 'x$code';\n};",
        );
    }

    #[test]
    fn keeps_a_call_rector_cannot_parse_either() {
        check(
            "<?php\n$a = create_function('$v', 'return '.$f.'($v);');",
            "<?php\n$a = create_function('$v', 'return '.$f.'($v);');",
        );
    }

    #[test]
    fn evaluates_a_body_held_elsewhere() {
        check(
            "<?php\n$callback = create_function('&$x', $code);\n$other = create_function('$x', $this->code[ 'a' ]);",
            "<?php\n$callback = function (&$x) use ($code) {\n    return eval($code);\n};\n$other = function ($x) {\n    return eval($this->code['a']);\n};",
        );
    }

    #[test]
    fn lays_out_if_statements_and_braces_interpolations() {
        check(
            "<?php\n$callback = create_function('$a,$n', 'if($a>=0) {return \"x $a\";} elseif ($a) return \"$n[0] $n[k] $a->b\"; else { return f( $a ); }');",
            "<?php\n$callback = function ($a, $n) {\n    if ($a >= 0) {\n        return \"x {$a}\";\n    } elseif ($a) {\n        return \"{$n[0]} {$n['k']} {$a->b}\";\n    } else {\n        return f($a);\n    }\n};",
        );
    }

    #[test]
    fn keeps_a_body_with_another_block_statement() {
        check(
            "<?php\n$callback = create_function('$a', 'foreach ($a as $b) { echo $b; }');",
            "<?php\n$callback = create_function('$a', 'foreach ($a as $b) { echo $b; }');",
        );
    }

    #[test]
    fn keeps_a_body_passing_an_argument_by_reference_at_call_time() {
        check(
            "<?php\n$callback = create_function('$a,$b', 'return f($a, &$b) . (\"x\");');",
            "<?php\n$callback = create_function('$a,$b', 'return f($a, &$b) . (\"x\");');",
        );
    }

    #[test]
    fn keeps_the_space_before_a_bracketed_operand() {
        check(
            "<?php\n$callback = create_function('$a', 'return \"x\".( $a + 1 );');",
            "<?php\n$callback = function ($a) {\n    return \"x\" . ($a + 1);\n};",
        );
    }

    #[test]
    fn keeps_a_body_produced_by_a_call() {
        check(
            "<?php\n$callback = create_function('$x', build($x));",
            "<?php\n$callback = create_function('$x', build($x));",
        );
    }

    #[test]
    fn adds_the_missing_semicolon() {
        check(
            "<?php\n$callback = create_function('$a', 'return $a');",
            "<?php\n$callback = function ($a) {\n    return $a;\n};",
        );
    }

    #[test]
    fn keeps_a_body_that_does_not_parse() {
        check(
            "<?php\n$callback = create_function('$a', 'return $a +');",
            "<?php\n$callback = create_function('$a', 'return $a +');",
        );
    }

    #[test]
    fn converts_a_body_reading_this() {
        check(
            "<?php\n$callback = create_function('$a', 'return $this->a;');",
            "<?php\n$callback = function ($a) {\n    return $this->a;\n};",
        );
    }

    #[test]
    fn writes_a_spliced_expression_into_the_code() {
        check(
            "<?php\n$callback = create_function('$v', 'return f($v, '.++$this->count.');');",
            "<?php\n$callback = function ($v) {\n    return f($v, ++$this->count);\n};",
        );
    }

    #[test]
    fn replaces_an_interpolated_variable_by_the_literal_it_was_assigned() {
        check(
            "<?php\nfunction run()\n{\n    $f = '>';\n    return create_function('$a, $b', \"return \\$a $f \\$b;\");\n}",
            "<?php\nfunction run()\n{\n    $f = '>';\n    return function ($a, $b) {\n        return $a > $b;\n    };\n}",
        );
    }

    #[test]
    fn keeps_an_interpolated_variable_assigned_twice() {
        let source = "<?php\nfunction run($x)\n{\n    $f = '>';\n    if ($x) {\n        $f = '<';\n    }\n    return create_function('$a, $b', \"return \\$a $f \\$b;\");\n}";
        check(source, source);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php\n$callback = create_function('$o', 'return $o->ID;');";
        assert_rule(
            &CreateFunctionToAnonymousFunction::with_version(Version::new(7, 1)),
            source,
            source,
        );
    }
}
