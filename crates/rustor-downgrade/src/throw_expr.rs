//! Rewrites a `throw` used as an expression, which PHP 8.0 introduced, into a throw statement: `$value ?? throw ...`
//! and `$value ?: throw ...` become an `if` guard ahead of the statement, a bare `throw` assigned or returned becomes
//! the statement itself, and an arrow function throwing becomes a closure.
//!
//! A short ternary on anything but a variable is assigned first, then checked: returned, it lands in `$result` when
//! the file has no such variable. A coalesce on anything but a variable, property or array fetch is assigned first
//! too, then checked against null: into the assigned variable, into `$result` when returned, and anywhere else in
//! a statement into `$result`, `$result2`... - a name the function has not used so far - which takes its place. Such
//! a coalesce stays when a call, an assignment or the like runs ahead of it in the statement, as moving it up would
//! run them out of turn. Unlike Rector it also declines where the rewrite would evaluate a call twice: a coalesce on
//! a property or array fetch holding a call stays. Every throw after a coalesce that stays, stays too.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Arena, ExprAssign, ExprBinaryCoalesce, ExprTernary, Node, StmtExpression, Vec as ArenaVec};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::blankline;
use rustor_base::rule::internal::downgrade::{each_slot, line_indentation, use_variables, uses_variable};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{
    comment_text, indentation, inspect, leading_token, rewrite_statements, set_leading_trivia,
};
use rustor_base::rule::internal::sideeffect::free;
use rustor_base::rule::internal::snippet::{parse_expression, parse_statements, print};

/// The `$result...` variables a function mentions ahead of an expression statement, by the address of the statement.
type ResultNames<'a> = HashMap<usize, Vec<&'a str>>;

/// Turns throw expressions into throw statements.
pub struct ThrowExpr;

impl Rule for ThrowExpr {
    fn name(&self) -> &'static str {
        "downgrade-throw-expr"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["throw"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        convert_arrow_functions(arena, root, "", &mut changed);
        let arg_name_taken = uses_variable(root, "$arg");
        let result_name_taken = uses_variable(root, "$result");
        let mut result_names = ResultNames::new();
        collect_result_names(root, &mut result_names);
        rewrite_statements(root, &mut |statements| {
            let all = std::mem::replace(statements, ArenaVec::new_in(arena));
            let mut collapse_next = false;
            for (index, mut statement) in all.into_iter().enumerate() {
                if std::mem::take(&mut collapse_next) {
                    blankline::collapse_before(arena, &mut statement);
                }
                let mut reprinted = false;
                let names = (arg_name_taken, result_name_taken, &result_names);
                match downgrade_statement(arena, &mut statement, names, &mut reprinted, &mut changed) {
                    Some(mut replacement) => {
                        if reprinted && index == 0 {
                            collapse_next = true;
                        } else if reprinted && let Some(first) = replacement.first_mut() {
                            blankline::collapse_before(arena, first);
                        }
                        statements.extend(replacement);
                    }
                    None => statements.push(statement),
                }
            }
        });
        changed
    }
}

/// Turns every `fn (...) => throw ...` into a closure whose body throws.
fn convert_arrow_functions<'a>(arena: &'a Arena, node: &mut Node<'a>, line_indent: &str, changed: &mut bool) {
    each_slot(node, &mut |child| {
        let child_indent = line_indentation(child).unwrap_or_else(|| line_indent.to_string());
        convert_arrow_functions(arena, child, &child_indent, changed);
        let Node::ExprArrowFunction(arrow) = &*child else {
            return;
        };
        if !is_throw(arrow.expr.as_ref()) {
            return;
        }
        if let Some(closure) = closure_from_arrow(arena, child, &child_indent) {
            *child = closure;
            *changed = true;
        }
    });
}

fn closure_from_arrow<'a>(arena: &'a Arena, node: &Node<'a>, indent: &str) -> Option<Node<'a>> {
    let Node::ExprArrowFunction(arrow) = node else {
        return None;
    };
    if !comment_text(node).is_empty()
        || arrow.ampersand_tkn.is_some()
        || arrow.attr_groups.as_deref().is_some_and(|groups| !groups.is_empty())
    {
        return None;
    }
    let mut parameters = Vec::new();
    let mut excluded = HashSet::new();
    for parameter_node in arrow.params.iter().flatten() {
        let Node::Parameter(parameter) = parameter_node else {
            return None;
        };
        excluded.insert(print_opt(parameter.var.as_ref()));
        parameters.push(print(parameter_node));
    }
    let expr = arrow.expr.as_ref()?;
    let mut source = String::new();
    if arrow.static_tkn.is_some() {
        source.push_str("static ");
    }
    source.push_str(&format!("function ({})", parameters.join(", ")));
    if let Some(return_type) = &arrow.return_type {
        source.push_str(&format!(": {}", print(return_type)));
    }
    let uses = use_variables(&[expr], &excluded);
    if !uses.is_empty() {
        source.push_str(&format!(" use ({})", uses.join(", ")));
    }
    source.push_str(&format!(
        " {{\n{indent}{}{};\n{indent}}}",
        indent_unit(indent),
        print(expr)
    ));
    let mut closure = parse_expression(arena, &source)?;
    if let Some(from) = leading_token(node)
        && leading_token(&closure).is_some()
    {
        set_leading_trivia(arena, &mut closure, from.free_floating);
    }
    Some(closure)
}

/// The statements replacing one holding a throw expression; marks `changed` once the statement may have been edited,
/// and `reprinted` when a short ternary is assigned first, which php-parser lays out losing a blank line.
fn downgrade_statement<'a>(
    arena: &'a Arena,
    statement: &mut Node<'a>,
    (arg_name_taken, result_name_taken, result_names): (bool, bool, &ResultNames<'_>),
    reprinted: &mut bool,
    changed: &mut bool,
) -> Option<ArenaVec<'a, Node<'a>>> {
    let indent = indentation(statement);
    let lines = match statement {
        Node::StmtReturn(_) => return_lines(statement, &indent, result_name_taken, reprinted),
        Node::StmtExpression(expression) => {
            let taken = result_names.get(&address(expression)).map_or(&[][..], Vec::as_slice);
            expression_lines(arena, statement, &indent, (arg_name_taken, taken), reprinted)
        }
        _ => None,
    }?;
    *changed = true;
    let mut source = String::new();
    for line in &lines {
        source.push('\n');
        source.push_str(&indent);
        source.push_str(line);
    }
    let mut statements = parse_statements(arena, &source)?;
    let first = statements.first_mut()?;
    if let Some(from) = leading_token(statement)
        && leading_token(first).is_some()
    {
        set_leading_trivia(arena, first, from.free_floating);
    }
    Some(statements)
}

/// Handles a returned throw, coalesce or ternary. A call on the left of a coalesce lands in `$result` first, so it
/// still runs once.
fn return_lines(
    statement: &Node<'_>,
    indent: &str,
    result_name_taken: bool,
    reprinted: &mut bool,
) -> Option<Vec<String>> {
    let Node::StmtReturn(statement) = statement else {
        return None;
    };
    match statement.expr.as_ref()? {
        throw @ Node::ExprThrow(_) => Some(vec![throw_line(throw)]),
        Node::ExprBinaryCoalesce(expr) => {
            let throw = expr
                .right
                .as_ref()
                .filter(|right| matches!(right, Node::ExprThrow(_)))?;
            let left = expr.left.as_ref()?;
            if is_call(left) && !result_name_taken {
                let mut lines = vec![format!("$result = {};", print(left))];
                lines.extend(guard("$result === null", throw, indent));
                lines.push("return $result;".to_string());
                return Some(lines);
            }
            if !free(left) {
                return None;
            }
            let condition = match left {
                Node::ExprVariable(_) | Node::ExprArrayDimFetch(_) | Node::ExprPropertyFetch(_) => {
                    format!("!isset({})", print(left))
                }
                _ => format!("{} === null", print(left)),
            };
            let mut lines = guard(&condition, throw, indent);
            lines.push(format!("return {};", print(left)));
            Some(lines)
        }
        Node::ExprTernary(expr) => {
            let (condition, throw, kept) = split_ternary(expr)?;
            if expr.if_true.is_none() && !is_variable(expr.cond.as_ref()) && !result_name_taken {
                let mut lines = vec![format!("$result = {};", print_opt(expr.cond.as_ref()))];
                lines.extend(guard("!$result", throw, indent));
                lines.push("return $result;".to_string());
                *reprinted = true;
                return Some(lines);
            }
            if expr.if_true.is_none() && !is_free(expr.cond.as_ref()) {
                return None;
            }
            let mut lines = guard(&condition, throw, indent);
            lines.push(format!("return {};", print_opt(kept)));
            Some(lines)
        }
        _ => None,
    }
}

fn expression_lines<'a>(
    arena: &'a Arena,
    statement: &mut Node<'a>,
    indent: &str,
    (arg_name_taken, taken): (bool, &[&str]),
    reprinted: &mut bool,
) -> Option<Vec<String>> {
    let Node::StmtExpression(expression) = &*statement else {
        return None;
    };
    match expression.expr.as_ref() {
        Some(Node::ExprThrow(_)) => return None,
        Some(Node::ExprAssign(assign)) => {
            if let Some(lines) = assign_lines(assign, indent, reprinted) {
                return lines;
            }
        }
        Some(Node::ExprBinaryCoalesce(coalesce)) => return coalesce_lines(coalesce, None, indent, reprinted).flatten(),
        Some(Node::ExprTernary(expr)) => {
            let (condition, throw, kept) = split_ternary(expr)?;
            if kept.is_some_and(|kept| expr.if_true.is_some() && !free(kept)) {
                return None;
            }
            return Some(guard(&condition, throw, indent));
        }
        _ => {}
    }
    if let Some(lines) = argument_lines(arena, statement, indent, arg_name_taken) {
        return Some(lines);
    }
    direct_coalesce_lines(arena, statement, indent, taken)
}

/// Handles `$x = ... ?? throw`, `$x = ... ?: throw` and `$x = throw ...`; the outer option tells whether the
/// assignment was one of them.
fn assign_lines(assign: &ExprAssign<'_>, indent: &str, reprinted: &mut bool) -> Option<Option<Vec<String>>> {
    match assign.expr.as_ref() {
        Some(throw @ Node::ExprThrow(_)) => Some(Some(vec![throw_line(throw)])),
        Some(Node::ExprBinaryCoalesce(coalesce)) => coalesce_lines(coalesce, Some(assign), indent, reprinted),
        Some(Node::ExprTernary(expr)) => {
            let (condition, throw, kept) = split_ternary(expr)?;
            if is_throw(expr.if_true.as_ref()) {
                return Some(None);
            }
            if expr.if_true.is_none() && !is_variable(expr.cond.as_ref()) && is_variable(assign.var.as_ref()) {
                let target = print_opt(assign.var.as_ref());
                let mut lines = vec![format!("{target} = {};", print_opt(expr.cond.as_ref()))];
                lines.extend(guard(&format!("!{target}"), throw, indent));
                *reprinted = true;
                return Some(Some(lines));
            }
            if expr.if_true.is_none() && !is_free(expr.cond.as_ref()) {
                return Some(None);
            }
            let mut lines = guard(&condition, throw, indent);
            lines.push(format!("{} = {};", print_opt(assign.var.as_ref()), print_opt(kept)));
            Some(Some(lines))
        }
        _ => None,
    }
}

/// Handles a coalesce ending in a throw, alone or assigned; the outer option tells whether it was one. A chain
/// `$a ?? $b ?? throw`, or a left side isset() cannot read, is assigned first, then checked, so it runs once.
fn coalesce_lines(
    coalesce: &ExprBinaryCoalesce<'_>,
    assign: Option<&ExprAssign<'_>>,
    indent: &str,
    reprinted: &mut bool,
) -> Option<Option<Vec<String>>> {
    let mut operands = vec![coalesce.left.as_ref()];
    let mut current = coalesce.right.as_ref();
    while let Some(Node::ExprBinaryCoalesce(link)) = current {
        operands.push(link.left.as_ref());
        current = link.right.as_ref();
    }
    let throw = current.filter(|current| matches!(current, Node::ExprThrow(_)))?;
    if operands.len() > 1 {
        let chain = operands
            .iter()
            .map(|operand| print_opt(*operand))
            .collect::<Vec<_>>()
            .join(" ?? ");
        let Some(assign) = assign else {
            return Some(Some(guard(&format!("({chain}) === null"), throw, indent)));
        };
        let target = print_opt(assign.var.as_ref());
        if !is_free(assign.var.as_ref()) {
            return Some(None);
        }
        let mut lines = vec![format!("{target} = {chain};")];
        lines.extend(guard(&format!("{target} === null"), throw, indent));
        *reprinted = is_variable(assign.var.as_ref());
        return Some(Some(lines));
    }
    let left = operands[0]?;
    if !matches!(
        left,
        Node::ExprVariable(_)
            | Node::ExprArrayDimFetch(_)
            | Node::ExprPropertyFetch(_)
            | Node::ExprStaticPropertyFetch(_)
    ) {
        let assign = assign.filter(|assign| is_variable(assign.var.as_ref()))?;
        let target = print_opt(assign.var.as_ref());
        let mut lines = vec![format!("{target} = {};", print(left))];
        lines.extend(guard(&format!("{target} === null"), throw, indent));
        *reprinted = true;
        return Some(Some(lines));
    }
    if !free(left) && !is_static_property_fetch(left) {
        return Some(None);
    }
    let condition = match left {
        Node::ExprVariable(_) | Node::ExprArrayDimFetch(_) => format!("!isset({})", print(left)),
        _ => format!("{} === null", print(left)),
    };
    let mut lines = guard(&condition, throw, indent);
    if let Some(assign) = assign {
        lines.push(format!("{} = {};", print_opt(assign.var.as_ref()), print(left)));
    }
    Some(Some(lines))
}

/// A call, whose value a coalesce reads as is, with no isset() leniency for an undefined variable, property or key
/// along the way.
fn is_call(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::ExprFunctionCall(_) | Node::ExprMethodCall(_) | Node::ExprNullsafeMethodCall(_) | Node::ExprStaticCall(_)
    )
}

fn is_static_property_fetch(node: &Node<'_>) -> bool {
    let Node::ExprStaticPropertyFetch(fetch) = node else {
        return false;
    };
    matches!(
        fetch.class,
        Some(Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_) | Node::Identifier(_))
    ) && matches!(fetch.prop, Some(Node::ExprVariable(_)))
}

/// Handles a call whose argument is `$value ?: throw ...`: the value lands in `$arg` first, is checked, then passed.
fn argument_lines<'a>(
    arena: &'a Arena,
    statement: &mut Node<'a>,
    indent: &str,
    arg_name_taken: bool,
) -> Option<Vec<String>> {
    if arg_name_taken {
        return None;
    }
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let arguments = match expression.expr.as_mut()? {
        Node::ExprFunctionCall(call) => &mut call.args,
        Node::ExprMethodCall(call) => &mut call.args,
        Node::ExprNullsafeMethodCall(call) => &mut call.args,
        Node::ExprStaticCall(call) => &mut call.args,
        Node::ExprNew(call) => &mut call.args,
        _ => return None,
    };
    let mut lines = None;
    for argument in arguments.as_deref_mut().unwrap_or_default() {
        let Node::Argument(argument) = argument else {
            continue;
        };
        let Some(Node::ExprTernary(ternary)) = &argument.expr else {
            continue;
        };
        if ternary.if_true.is_some() {
            continue;
        }
        let Some(throw @ Node::ExprThrow(_)) = &ternary.if_false else {
            continue;
        };
        let mut found = vec![format!("$arg = {};", print_opt(ternary.cond.as_ref()))];
        found.extend(guard("!$arg", throw, indent));
        argument.expr = Some(parse_expression(arena, "$arg")?);
        lines = Some(found);
        break;
    }
    let mut lines = lines?;
    lines.push(print(statement));
    Some(lines)
}

/// Records, for every expression statement, the `$result...` variables its function mentions ahead of it.
fn collect_result_names<'a>(scope: &Node<'a>, result_names: &mut ResultNames<'a>) {
    let mut seen = Vec::new();
    let mut entered = false;
    inspect(scope, &mut |node| {
        let nested = std::mem::replace(&mut entered, true);
        match node {
            Node::StmtFunction(_) | Node::StmtClassMethod(_) | Node::ExprClosure(_) if nested => {
                collect_result_names(node, result_names);
                return false;
            }
            Node::StmtExpression(expression) if !seen.is_empty() => {
                result_names.insert(address(expression), seen.clone());
            }
            Node::ExprVariable(variable) => {
                if let Some(name) = identifier_name(variable.name.as_ref())
                    && name.starts_with("$result")
                {
                    seen.push(name);
                }
            }
            _ => {}
        }
        true
    });
}

/// Where the parser keeps the statement, which stays put while the tree around it changes.
fn address(expression: &StmtExpression<'_>) -> usize {
    std::ptr::from_ref(expression) as usize
}

/// What the walk over one statement gathers.
struct DirectCoalesces<'a, 's> {
    arena: &'a Arena,
    indent: &'s str,
    /// The `$result...` variables the function mentions ahead of the statement.
    taken: &'s [&'s str],
    /// The variables of the statement, the added ones included.
    used: Vec<String>,
    lines: Vec<String>,
    /// Whether a call, an assignment or the like ran ahead of where the walk stands.
    side_effect_before: bool,
    stopped: bool,
}

/// Handles `... ($value ?? throw ...) ...` anywhere the statement always evaluates it: the checks move ahead, each
/// coalesce leaves its left side, or the variable now holding it, in place.
fn direct_coalesce_lines<'a>(
    arena: &'a Arena,
    statement: &mut Node<'a>,
    indent: &str,
    taken: &[&str],
) -> Option<Vec<String>> {
    let mut used = Vec::new();
    inspect(statement, &mut |node| {
        if let Node::ExprVariable(variable) = node
            && let Some(name) = identifier_name(variable.name.as_ref())
        {
            used.push(name.to_string());
        }
        true
    });
    let mut found = DirectCoalesces {
        arena,
        indent,
        taken,
        used,
        lines: Vec::new(),
        side_effect_before: false,
        stopped: false,
    };
    find_direct_coalesces(statement, &mut found);
    if found.lines.is_empty() {
        return None;
    }
    let mut lines = found.lines;
    lines.push(print(statement));
    Some(lines)
}

/// Finds the coalesces ending in a throw the statement always evaluates and writes the check of each. A variable,
/// property or array fetch takes the place of its coalesce; any other left side is assigned to a variable first,
/// which does. It stops at the first whose fetch is not free to read twice, or whose left side would move ahead of
/// a side effect.
fn find_direct_coalesces<'a>(node: &mut Node<'a>, found: &mut DirectCoalesces<'a, '_>) {
    each_slot(node, &mut |child| {
        if found.stopped {
            return;
        }
        if let Node::ExprBinaryCoalesce(coalesce) = child
            && let Some(throw @ Node::ExprThrow(_)) = &coalesce.right
        {
            let throw = throw_line(throw);
            let checked = if matches!(
                coalesce.left,
                Some(
                    Node::ExprVariable(_)
                        | Node::ExprArrayDimFetch(_)
                        | Node::ExprPropertyFetch(_)
                        | Node::ExprStaticPropertyFetch(_)
                )
            ) {
                if !is_free(coalesce.left.as_ref()) {
                    found.stopped = true;
                    return;
                }
                if let Some(left) = coalesce.left.take() {
                    *child = left;
                }
                print(child)
            } else {
                if found.side_effect_before {
                    found.stopped = true;
                    return;
                }
                let name = result_name(found.taken, &found.used);
                let assignment = format!("{name} = {};", print_opt(coalesce.left.as_ref()));
                let Some(mut variable) = parse_expression(found.arena, &name) else {
                    found.stopped = true;
                    return;
                };
                if let Some(from) = leading_token(child) {
                    set_leading_trivia(found.arena, &mut variable, from.free_floating);
                }
                found.lines.push(assignment);
                *child = variable;
                found.used.push(name.clone());
                name
            };
            found.lines.push(format!("if ({checked} === null) {{"));
            found.lines.push(format!("{}{throw}", indent_unit(found.indent)));
            found.lines.push("}".to_string());
            return;
        }
        if may_not_run(child) {
            found.side_effect_before |= has_side_effect(child);
            return;
        }
        find_direct_coalesces(child, found);
        found.side_effect_before |= is_side_effect(child);
    });
}

/// Names the variable as Rector does: `$result`, then `$result2`, `$result3`... while the statement uses the name,
/// each counted up first while the function mentions it ahead of the statement.
fn result_name(taken: &[&str], used: &[String]) -> String {
    let mut count = 1;
    loop {
        let base = if count == 1 {
            "$result".to_string()
        } else {
            format!("$result{count}")
        };
        let mut name = base.clone();
        let mut suffix = 2;
        while taken.contains(&name.as_str()) {
            name = format!("{base}{suffix}");
            suffix += 1;
        }
        if !used.contains(&name) {
            return name;
        }
        count += 1;
    }
}

fn has_side_effect(node: &Node<'_>) -> bool {
    let mut found = false;
    inspect(node, &mut |child| {
        found = found || is_side_effect(child);
        !found
    });
    found
}

/// A node that does more than compute a value, so another expression cannot move ahead of it.
fn is_side_effect(node: &Node<'_>) -> bool {
    is_call(node)
        || matches!(
            node,
            Node::ExprNew(_)
                | Node::ExprAssign(_)
                | Node::ExprAssignReference(_)
                | Node::ExprAssignBitwiseAnd(_)
                | Node::ExprAssignBitwiseOr(_)
                | Node::ExprAssignBitwiseXor(_)
                | Node::ExprAssignCoalesce(_)
                | Node::ExprAssignConcat(_)
                | Node::ExprAssignDiv(_)
                | Node::ExprAssignMinus(_)
                | Node::ExprAssignMod(_)
                | Node::ExprAssignMul(_)
                | Node::ExprAssignPlus(_)
                | Node::ExprAssignPow(_)
                | Node::ExprAssignShiftLeft(_)
                | Node::ExprAssignShiftRight(_)
                | Node::ExprPreInc(_)
                | Node::ExprPreDec(_)
                | Node::ExprPostInc(_)
                | Node::ExprPostDec(_)
                | Node::ExprInclude(_)
                | Node::ExprIncludeOnce(_)
                | Node::ExprRequire(_)
                | Node::ExprRequireOnce(_)
                | Node::ExprYield(_)
                | Node::ExprYieldFrom(_)
                | Node::ExprEval(_)
                | Node::ExprPrint(_)
                | Node::ExprShellExec(_)
                | Node::ExprExit(_)
        )
}

/// A node whose operands PHP may skip, or that runs in a scope of its own.
fn may_not_run(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::ExprTernary(_)
            | Node::ExprBinaryBooleanAnd(_)
            | Node::ExprBinaryBooleanOr(_)
            | Node::ExprBinaryLogicalAnd(_)
            | Node::ExprBinaryLogicalOr(_)
            | Node::ExprBinaryCoalesce(_)
            | Node::ExprMatch(_)
            | Node::ExprClosure(_)
            | Node::ExprArrowFunction(_)
            | Node::StmtClass(_)
            | Node::ExprIsset(_)
            | Node::ExprEmpty(_)
    )
}

/// Reads a ternary with a throw on one side: the condition under which it throws, the throw, and the value it
/// yields otherwise.
fn split_ternary<'t, 'a>(ternary: &'t ExprTernary<'a>) -> Option<(String, &'t Node<'a>, Option<&'t Node<'a>>)> {
    if let Some(throw @ Node::ExprThrow(_)) = &ternary.if_true {
        return Some((print_opt(ternary.cond.as_ref()), throw, ternary.if_false.as_ref()));
    }
    let throw = ternary
        .if_false
        .as_ref()
        .filter(|if_false| matches!(if_false, Node::ExprThrow(_)))?;
    let kept = ternary.if_true.as_ref().or(ternary.cond.as_ref());
    Some((negate(ternary.cond.as_ref()), throw, kept))
}

/// Writes the condition's inverse, as Rector's BinaryOpManipulator does.
fn negate(condition: Option<&Node<'_>>) -> String {
    let inverse = match condition {
        Some(Node::ExprBinaryIdentical(binary)) => Some(("!==", &binary.left, &binary.right)),
        Some(Node::ExprBinaryNotIdentical(binary)) => Some(("===", &binary.left, &binary.right)),
        Some(Node::ExprBinaryEqual(binary)) => Some(("!=", &binary.left, &binary.right)),
        Some(Node::ExprBinaryNotEqual(binary)) => Some(("==", &binary.left, &binary.right)),
        Some(Node::ExprBinaryGreater(binary)) => Some(("<=", &binary.left, &binary.right)),
        Some(Node::ExprBinarySmaller(binary)) => Some((">=", &binary.left, &binary.right)),
        Some(Node::ExprBinaryGreaterOrEqual(binary)) => Some(("<", &binary.left, &binary.right)),
        Some(Node::ExprBinarySmallerOrEqual(binary)) => Some((">", &binary.left, &binary.right)),
        _ => None,
    };
    if let Some((operator, left, right)) = inverse {
        return format!("{} {operator} {}", print_opt(left.as_ref()), print_opt(right.as_ref()));
    }
    match condition {
        Some(Node::ExprBooleanNot(not)) => print_opt(not.expr.as_ref()),
        Some(
            node @ (Node::ExprVariable(_)
            | Node::ExprPropertyFetch(_)
            | Node::ExprArrayDimFetch(_)
            | Node::ExprStaticPropertyFetch(_)
            | Node::ExprFunctionCall(_)
            | Node::ExprMethodCall(_)
            | Node::ExprStaticCall(_)
            | Node::ExprConstFetch(_)
            | Node::ExprClassConstFetch(_)
            | Node::ExprBrackets(_)),
        ) => format!("!{}", print(node)),
        _ => format!("!({})", print_opt(condition)),
    }
}

/// Writes `if (condition) { throw ...; }`.
fn guard(condition: &str, throw: &Node<'_>, indent: &str) -> Vec<String> {
    vec![
        format!("if ({condition}) {{"),
        format!("{}{}", indent_unit(indent), throw_line(throw)),
        "}".to_string(),
    ]
}

fn throw_line(throw: &Node<'_>) -> String {
    format!("{};", print(throw))
}

fn indent_unit(indent: &str) -> &'static str {
    if indent.starts_with('\t') { "\t" } else { "    " }
}

fn is_throw(node: Option<&Node<'_>>) -> bool {
    matches!(node, Some(Node::ExprThrow(_)))
}

fn is_variable(node: Option<&Node<'_>>) -> bool {
    matches!(node, Some(Node::ExprVariable(_)))
}

fn is_free(node: Option<&Node<'_>>) -> bool {
    node.is_some_and(free)
}

fn print_opt(node: Option<&Node<'_>>) -> String {
    node.map(print).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::ThrowExpr;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&ThrowExpr, Version::new(8, 0), source, expected);
    }

    #[test]
    fn guards_an_assigned_coalesce() {
        check(
            "<?php\nfunction run()\n{\n    $id = $value ?? throw new RuntimeException();\n}",
            "<?php\nfunction run()\n{\n    if (!isset($value)) {\n        throw new RuntimeException();\n    }\n    $id = $value;\n}",
        );
    }

    #[test]
    fn assigns_a_coalesce_chain_before_checking_it() {
        check(
            "<?php\nfunction run($content)\n{\n    $id = $content->first() ?? $content->second() ?? throw new LogicException('missing');\n}",
            "<?php\nfunction run($content)\n{\n    $id = $content->first() ?? $content->second();\n    if ($id === null) {\n        throw new LogicException('missing');\n    }\n}",
        );
    }

    #[test]
    fn guards_a_returned_short_ternary_and_coalesce() {
        check(
            "<?php\nfunction run($variable, $items, $name)\n{\n    if ($name) {\n        return $variable ?: throw new InvalidArgumentException();\n    }\n    return $items[$name] ?? throw new InvalidArgumentException();\n}",
            "<?php\nfunction run($variable, $items, $name)\n{\n    if ($name) {\n        if (!$variable) {\n            throw new InvalidArgumentException();\n        }\n        return $variable;\n    }\n    if (!isset($items[$name])) {\n        throw new InvalidArgumentException();\n    }\n    return $items[$name];\n}",
        );
    }

    #[test]
    fn assigns_a_short_ternary_call_once_before_checking_it() {
        check(
            "<?php\nfunction run()\n{\n    $id = resolve_id() ?: throw new RuntimeException();\n\n    return $id;\n}\nfunction go()\n{\n    return resolve_id() ?: throw new RuntimeException();\n}",
            "<?php\nfunction run()\n{\n    $id = resolve_id();\n    if (!$id) {\n        throw new RuntimeException();\n    }\n    return $id;\n}\nfunction go()\n{\n    $result = resolve_id();\n    if (!$result) {\n        throw new RuntimeException();\n    }\n    return $result;\n}",
        );
    }

    #[test]
    fn drops_the_blank_line_ahead_of_a_short_ternary_assigned_after_a_statement() {
        check(
            "<?php\nfunction run()\n{\n    $x = 1;\n\n    $id = resolve_id() ?: throw new RuntimeException();\n\n    return $id;\n}",
            "<?php\nfunction run()\n{\n    $x = 1;\n    $id = resolve_id();\n    if (!$id) {\n        throw new RuntimeException();\n    }\n\n    return $id;\n}",
        );
    }

    #[test]
    fn inverts_the_condition_of_a_ternary_throwing_on_its_else_side() {
        check(
            "<?php\nfunction run($res)\n{\n    $id = $res === false ? 'value' : throw new RuntimeException();\n}",
            "<?php\nfunction run($res)\n{\n    if ($res !== false) {\n        throw new RuntimeException();\n    }\n    $id = 'value';\n}",
        );
    }

    #[test]
    fn checks_a_short_ternary_argument_through_a_variable() {
        check(
            "<?php\nfunction run()\n{\n    process(create() ?: throw new RuntimeException());\n}",
            "<?php\nfunction run()\n{\n    $arg = create();\n    if (!$arg) {\n        throw new RuntimeException();\n    }\n    process($arg);\n}",
        );
    }

    #[test]
    fn turns_a_throwing_arrow_function_into_a_closure() {
        check(
            "<?php\nfunction run($file)\n{\n    $line = invoke('fgets', fn($error) => throw new IOException($file . $error));\n}",
            "<?php\nfunction run($file)\n{\n    $line = invoke('fgets', function ($error) use ($file) {\n        throw new IOException($file . $error);\n    });\n}",
        );
    }

    #[test]
    fn unwraps_a_returned_and_assigned_throw() {
        check(
            "<?php\nfunction run()\n{\n    $id = throw new RuntimeException();\n    return throw new RuntimeException();\n}",
            "<?php\nfunction run()\n{\n    throw new RuntimeException();\n    throw new RuntimeException();\n}",
        );
    }

    #[test]
    fn returns_a_call_checked_through_a_variable() {
        check(
            "<?php\nfunction run($enum, $value)\n{\n    return $enum::tryFrom($value) ?? throw new RuntimeException();\n}",
            "<?php\nfunction run($enum, $value)\n{\n    $result = $enum::tryFrom($value);\n    if ($result === null) {\n        throw new RuntimeException();\n    }\n    return $result;\n}",
        );
    }

    #[test]
    fn keeps_a_returned_call_when_the_file_already_uses_result() {
        check(
            "<?php\nfunction run($enum, $result)\n{\n    return $enum::tryFrom($result) ?? throw new RuntimeException();\n}",
            "<?php\nfunction run($enum, $result)\n{\n    return $enum::tryFrom($result) ?? throw new RuntimeException();\n}",
        );
    }

    #[test]
    fn assigns_a_coalesce_call_once_before_checking_it() {
        check(
            "<?php\nfunction run($enum, $value)\n{\n    $id = $enum::tryFrom($value) ?? throw new RuntimeException();\n}",
            "<?php\nfunction run($enum, $value)\n{\n    $id = $enum::tryFrom($value);\n    if ($id === null) {\n        throw new RuntimeException();\n    }\n}",
        );
    }

    #[test]
    fn guards_every_coalesce_of_an_array() {
        check(
            "<?php\nfunction run($a, $b, $c)\n{\n    $items = [$a ?? throw new LogicException(), $c ?? 'default', $b ?? throw new RuntimeException()];\n}",
            "<?php\nfunction run($a, $b, $c)\n{\n    if ($a === null) {\n        throw new LogicException();\n    }\n    if ($b === null) {\n        throw new RuntimeException();\n    }\n    $items = [$a, $c ?? 'default', $b];\n}",
        );
    }

    #[test]
    fn checks_a_call_of_an_array_through_a_variable_between_the_other_guards() {
        check(
            "<?php\nfunction run($a, $b)\n{\n    $items = [$a ?? throw new LogicException(), create() ?? throw new LogicException(), $b ?? throw new RuntimeException()];\n}",
            "<?php\nfunction run($a, $b)\n{\n    if ($a === null) {\n        throw new LogicException();\n    }\n    $result = create();\n    if ($result === null) {\n        throw new LogicException();\n    }\n    if ($b === null) {\n        throw new RuntimeException();\n    }\n    $items = [$a, $result, $b];\n}",
        );
    }

    #[test]
    fn stops_guarding_an_array_at_a_fetch_holding_a_call() {
        check(
            "<?php\nfunction run($a, $b)\n{\n    $items = [$a ?? throw new LogicException(), create()->id ?? throw new LogicException(), $b ?? throw new RuntimeException()];\n}",
            "<?php\nfunction run($a, $b)\n{\n    if ($a === null) {\n        throw new LogicException();\n    }\n    $items = [$a, create()->id ?? throw new LogicException(), $b ?? throw new RuntimeException()];\n}",
        );
    }

    #[test]
    fn assigns_a_call_once_ahead_of_a_property_an_array_item_and_a_static_property() {
        check(
            "<?php\nclass Some\n{\n    public function run($key)\n    {\n        $this->id = $this->resolveId() ?? throw new RuntimeException();\n        $this->items[$key] = $this->resolveId() ?? throw new RuntimeException();\n        self::$id = $this->resolveId() ?? throw new RuntimeException();\n    }\n}",
            "<?php\nclass Some\n{\n    public function run($key)\n    {\n        $result = $this->resolveId();\n        if ($result === null) {\n            throw new RuntimeException();\n        }\n        $this->id = $result;\n        $result = $this->resolveId();\n        if ($result === null) {\n            throw new RuntimeException();\n        }\n        $this->items[$key] = $result;\n        $result = $this->resolveId();\n        if ($result === null) {\n            throw new RuntimeException();\n        }\n        self::$id = $result;\n    }\n}",
        );
    }

    #[test]
    fn assigns_a_nested_call_once_ahead_of_the_statement() {
        check(
            "<?php\nfunction run($a)\n{\n    save(resolve_id() ?? throw new RuntimeException());\n    save($a ?? throw new RuntimeException());\n    $name = 'some ' . (resolve_id() ?? throw new RuntimeException());\n}",
            "<?php\nfunction run($a)\n{\n    $result = resolve_id();\n    if ($result === null) {\n        throw new RuntimeException();\n    }\n    save($result);\n    if ($a === null) {\n        throw new RuntimeException();\n    }\n    save($a);\n    $result = resolve_id();\n    if ($result === null) {\n        throw new RuntimeException();\n    }\n    $name = 'some ' . ($result);\n}",
        );
    }

    #[test]
    fn counts_the_result_variable_up_past_the_names_in_use() {
        check(
            "<?php\nfunction run()\n{\n    $items = [first() ?? throw new LogicException(), second() ?? throw new RuntimeException()];\n    $result = [first() ?? throw new LogicException()];\n    $last = [first() ?? throw new LogicException()];\n}",
            "<?php\nfunction run()\n{\n    $result = first();\n    if ($result === null) {\n        throw new LogicException();\n    }\n    $result2 = second();\n    if ($result2 === null) {\n        throw new RuntimeException();\n    }\n    $items = [$result, $result2];\n    $result2 = first();\n    if ($result2 === null) {\n        throw new LogicException();\n    }\n    $result = [$result2];\n    $result2 = first();\n    if ($result2 === null) {\n        throw new LogicException();\n    }\n    $last = [$result2];\n}",
        );
    }

    #[test]
    fn reuses_the_result_variable_another_function_mentions() {
        check(
            "<?php\nfunction first($result)\n{\n}\nfunction run()\n{\n    save(resolve_id() ?? throw new RuntimeException());\n}",
            "<?php\nfunction first($result)\n{\n}\nfunction run()\n{\n    $result = resolve_id();\n    if ($result === null) {\n        throw new RuntimeException();\n    }\n    save($result);\n}",
        );
    }

    #[test]
    fn keeps_a_call_coalesce_behind_a_side_effect_and_one_that_is_the_statement() {
        let source = "<?php\nfunction run($key)\n{\n    save(first(), resolve_id() ?? throw new RuntimeException());\n    $this->items[first()] = resolve_id() ?? throw new RuntimeException();\n    first()->save(resolve_id() ?? throw new RuntimeException());\n    $items = [$key++, resolve_id() ?? throw new RuntimeException()];\n    $items = [$key ? first() : 1, resolve_id() ?? throw new RuntimeException()];\n    resolve_id() ?? throw new RuntimeException();\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_throw_behind_and() {
        check(
            "<?php\nfunction run($value, $ready)\n{\n    $second = $ready && ($value ?? throw new RuntimeException());\n}",
            "<?php\nfunction run($value, $ready)\n{\n    $second = $ready && ($value ?? throw new RuntimeException());\n}",
        );
    }
}
