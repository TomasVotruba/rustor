//! Folds `$x = <expr>; return $x;` into `return <expr>;` when dropping the
//! write to `$x` cannot be observed: the variable is not bound by reference,
//! a global, a static, a reference alias or captured by reference, and the
//! scope does not return by reference. A comment above the return stays,
//! unless it names the variable.

use std::collections::HashSet;

use php_parser::ast::{Arena, Node, StmtReturn, Vec};
use php_parser::token::TokenId;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{self, comment_text, leading_token, set_leading_trivia, token_comments};
use rustor_base::rule::internal::tokens;

/// Folds an assign-then-return pair into a single direct return.
#[derive(Default)]
pub struct DirectReturn;

impl DirectReturn {
    pub fn new() -> Self {
        DirectReturn
    }
}

impl Rule for DirectReturn {
    fn name(&self) -> &'static str {
        "direct-return"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            match node {
                Node::StmtClassMethod(method) if method.ampersand_tkn.is_none() => {
                    let params = method.params.as_deref().unwrap_or_default();
                    let Some(Node::StmtStmtList(body)) = &mut method.stmt else {
                        return true;
                    };
                    let unsafe_names = unsafe_vars(params, &[], body.stmts.as_deref().unwrap_or_default());
                    changed |= fold_tree(arena, &mut body.stmts, &unsafe_names);
                }
                Node::StmtFunction(function) if function.ampersand_tkn.is_none() => {
                    let unsafe_names = unsafe_vars(
                        function.params.as_deref().unwrap_or_default(),
                        &[],
                        function.stmts.as_deref().unwrap_or_default(),
                    );
                    changed |= fold_tree(arena, &mut function.stmts, &unsafe_names);
                }
                Node::ExprClosure(closure) if closure.ampersand_tkn.is_none() => {
                    let unsafe_names = unsafe_vars(
                        closure.params.as_deref().unwrap_or_default(),
                        closure.uses.as_deref().unwrap_or_default(),
                        closure.stmts.as_deref().unwrap_or_default(),
                    );
                    changed |= fold_tree(arena, &mut closure.stmts, &unsafe_names);
                }
                _ => {}
            }
            true
        });
        changed
    }
}

/// Folds one statement list, then every nested block of the same scope. It
/// stops at nested function-likes, which get their own scope.
fn fold_tree<'a>(arena: &'a Arena, statements: &mut Option<Vec<'a, Node<'a>>>, unsafe_names: &HashSet<String>) -> bool {
    let Some(statements) = statements.as_mut() else {
        return false;
    };
    let mut changed = fold_scope(arena, statements, unsafe_names);
    for statement in statements.iter_mut() {
        changed |= fold_nested(arena, statement, unsafe_names);
    }
    changed
}

/// Descends into the block bodies a control-flow statement holds.
fn fold_nested<'a>(arena: &'a Arena, statement: &mut Node<'a>, unsafe_names: &HashSet<String>) -> bool {
    match statement {
        Node::StmtIf(node) => {
            let mut changed = fold_block(arena, node.stmt.as_mut(), unsafe_names);
            for else_if in node.else_if.iter_mut().flatten() {
                changed |= fold_nested(arena, else_if, unsafe_names);
            }
            if let Some(r#else) = node.r#else.as_mut() {
                changed |= fold_nested(arena, r#else, unsafe_names);
            }
            changed
        }
        Node::StmtElseIf(node) => fold_block(arena, node.stmt.as_mut(), unsafe_names),
        Node::StmtElse(node) => fold_block(arena, node.stmt.as_mut(), unsafe_names),
        Node::StmtFor(node) => fold_block(arena, node.stmt.as_mut(), unsafe_names),
        Node::StmtForeach(node) => fold_block(arena, node.stmt.as_mut(), unsafe_names),
        Node::StmtWhile(node) => fold_block(arena, node.stmt.as_mut(), unsafe_names),
        Node::StmtDo(node) => fold_block(arena, node.stmt.as_mut(), unsafe_names),
        Node::StmtSwitch(node) => {
            let mut changed = false;
            for case in node.cases.iter_mut().flatten() {
                changed |= fold_nested(arena, case, unsafe_names);
            }
            changed
        }
        Node::StmtCase(node) => fold_tree(arena, &mut node.stmts, unsafe_names),
        Node::StmtDefault(node) => fold_tree(arena, &mut node.stmts, unsafe_names),
        Node::StmtTry(node) => {
            let mut changed = fold_tree(arena, &mut node.stmts, unsafe_names);
            for catch in node.catches.iter_mut().flatten() {
                changed |= fold_nested(arena, catch, unsafe_names);
            }
            if let Some(finally) = node.finally.as_mut() {
                changed |= fold_nested(arena, finally, unsafe_names);
            }
            changed
        }
        Node::StmtCatch(node) => fold_tree(arena, &mut node.stmts, unsafe_names),
        Node::StmtFinally(node) => fold_tree(arena, &mut node.stmts, unsafe_names),
        _ => false,
    }
}

/// Folds a braced block's statement list, or recurses into an unbraced single
/// statement in case it is itself nested control flow.
fn fold_block<'a>(arena: &'a Arena, statement: Option<&mut Node<'a>>, unsafe_names: &HashSet<String>) -> bool {
    match statement {
        Some(Node::StmtStmtList(list)) => fold_tree(arena, &mut list.stmts, unsafe_names),
        Some(statement) => fold_nested(arena, statement, unsafe_names),
        None => false,
    }
}

/// Folds every `$x = <expr>; return $x;` pair in one body, dropping the
/// assignment and returning its expression directly.
fn fold_scope<'a>(arena: &'a Arena, statements: &mut Vec<'a, Node<'a>>, unsafe_names: &HashSet<String>) -> bool {
    let mut dropped = HashSet::new();
    for index in 0..statements.len().saturating_sub(1) {
        if !foldable(&statements[index], &statements[index + 1], unsafe_names) {
            continue;
        }
        let (head, tail) = statements.split_at_mut(index + 1);
        let assignment = &mut head[index];
        let Node::StmtReturn(return_statement) = &mut tail[0] else {
            continue;
        };
        let Node::StmtExpression(expression) = assignment else {
            continue;
        };
        let Some(Node::ExprAssign(assign)) = &mut expression.expr else {
            continue;
        };
        let Some(expr) = assign.expr.take() else {
            continue;
        };
        move_expr_into_return(arena, return_statement, expr);
        if index == 0 {
            // the return moves up to open the body, so it takes the
            // assignment's leading whitespace rather than keep the gap after it
            take_leading_whitespace(arena, return_statement, &head[index]);
        }
        dropped.insert(index);
    }
    if dropped.is_empty() {
        return false;
    }
    let all = std::mem::replace(statements, Vec::new_in(arena));
    for (index, statement) in all.into_iter().enumerate() {
        if !dropped.contains(&index) {
            statements.push(statement);
        }
    }
    true
}

/// Whether an assignment and the statement after it form a pair to fold.
fn foldable(assignment: &Node<'_>, next: &Node<'_>, unsafe_names: &HashSet<String>) -> bool {
    let Some((name, expr)) = plain_assign(assignment) else {
        return false;
    };
    if unsafe_names.contains(name) || calls_on_variable(expr, name) {
        return false;
    }
    let Node::StmtReturn(return_statement) = next else {
        return false;
    };
    if return_statement.expr.as_ref().and_then(variable_name) != Some(name) {
        return false;
    }
    // a comment on the assignment, or inside the return, documents code about
    // to be merged away. A comment above the return stays above it, unless it
    // names the variable.
    let return_comments = comment_text(next);
    if !comment_text(assignment).is_empty() || return_comments != token_comments(return_statement.return_tkn) {
        return false;
    }
    !return_comments.contains(name) && !return_comments.contains("@var")
}

/// Replaces the returned variable with the assigned expression, carrying the
/// variable's leading whitespace onto it.
fn move_expr_into_return<'a>(arena: &'a Arena, return_statement: &mut StmtReturn<'a>, mut expr: Node<'a>) {
    let returned_leading = return_statement.expr.as_ref().and_then(leading_token);
    if let Some(returned_leading) = returned_leading
        && leading_token(&expr).is_some()
    {
        set_leading_trivia(arena, &mut expr, returned_leading.free_floating);
    }
    return_statement.expr = Some(expr);
}

/// Gives the return the leading whitespace of the dropped assignment in place
/// of the whitespace it opened with. A comment above the return stays.
fn take_leading_whitespace<'a>(arena: &'a Arena, return_statement: &mut StmtReturn<'a>, assignment: &Node<'a>) {
    let Some(assignment_leading) = leading_token(assignment) else {
        return;
    };
    let Some(return_tkn) = return_statement.return_tkn.as_mut() else {
        return;
    };
    let own_trivia = return_tkn.free_floating.unwrap_or_default();
    let skip = own_trivia
        .iter()
        .take_while(|trivia| trivia.id == TokenId::T_WHITESPACE)
        .count();
    let mut trivia = assignment_leading.free_floating.unwrap_or_default().to_vec();
    trivia.extend_from_slice(&own_trivia[skip..]);
    let trivia: tokens::Trivia<'a> = (!trivia.is_empty()).then(|| &*arena.alloc_slice_copy(&trivia));
    *return_tkn = tokens::with_trivia(arena, return_tkn, trivia);
}

/// The variable name and assigned expression of a plain `$var = <expr>;`.
fn plain_assign<'t, 'a>(statement: &'t Node<'a>) -> Option<(&'a str, &'t Node<'a>)> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let Some(Node::ExprAssign(assign)) = &expression.expr else {
        return None;
    };
    let name = variable_name(assign.var.as_ref()?)?;
    Some((name, assign.expr.as_ref()?))
}

/// Whether the expression is a method call or property fetch chain rooted at
/// the variable itself, as in `$date = $date->setTime(...)`.
fn calls_on_variable(expr: &Node<'_>, name: &str) -> bool {
    let mut expr = expr;
    loop {
        let next = match expr {
            Node::ExprMethodCall(node) => node.var.as_ref(),
            Node::ExprNullsafeMethodCall(node) => node.var.as_ref(),
            Node::ExprPropertyFetch(node) => node.var.as_ref(),
            Node::ExprNullsafePropertyFetch(node) => node.var.as_ref(),
            _ => return false,
        };
        let Some(next) = next else {
            return false;
        };
        if let Some(receiver_name) = variable_name(next) {
            return receiver_name == name;
        }
        expr = next;
    }
}

/// The variable names whose write is observable outside the assignment: a
/// by-reference parameter or closure use, a global, a static, the target of
/// a reference alias, or a by-reference use of a nested closure in the body.
fn unsafe_vars(params: &[Node<'_>], uses: &[Node<'_>], statements: &[Node<'_>]) -> HashSet<String> {
    let mut names = HashSet::new();
    for param in params {
        if let Node::Parameter(parameter) = param
            && parameter.ampersand_tkn.is_some()
            && let Some(name) = parameter.var.as_ref().and_then(variable_name)
        {
            names.insert(name.to_string());
        }
    }
    for closure_use in uses {
        if let Node::ExprClosureUse(closure_use) = closure_use
            && closure_use.ampersand_tkn.is_some()
            && let Some(name) = closure_use.var.as_ref().and_then(variable_name)
        {
            names.insert(name.to_string());
        }
    }
    for statement in statements {
        nodewalk::inspect(statement, &mut |node| {
            match node {
                Node::StmtGlobal(global) => {
                    names.extend(
                        global
                            .vars
                            .iter()
                            .flatten()
                            .filter_map(variable_name)
                            .map(str::to_string),
                    );
                }
                Node::StmtStaticVar(static_var) => {
                    names.extend(static_var.var.as_ref().and_then(variable_name).map(str::to_string));
                }
                Node::ExprAssignReference(assign) => {
                    names.extend(assign.var.as_ref().and_then(variable_name).map(str::to_string));
                }
                Node::ExprClosureUse(closure_use) if closure_use.ampersand_tkn.is_some() => {
                    names.extend(closure_use.var.as_ref().and_then(variable_name).map(str::to_string));
                }
                _ => {}
            }
            true
        });
    }
    names
}

/// The name a variable node is written with, including the leading `$`.
fn variable_name<'a>(node: &Node<'a>) -> Option<&'a str> {
    let Node::ExprVariable(variable) = node else {
        return None;
    };
    identifier_name(variable.name.as_ref())
}

#[cfg(test)]
mod tests {
    use super::DirectReturn;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&DirectReturn::new(), source, expected);
    }

    #[test]
    fn folds_a_method_call_assign_then_return() {
        check(
            "<?php\nclass A\n{\n    function run($altcha, $options)\n    {\n        $challenge = $altcha->createChallenge($options);\n        return $challenge;\n    }\n}",
            "<?php\nclass A\n{\n    function run($altcha, $options)\n    {\n        return $altcha->createChallenge($options);\n    }\n}",
        );
    }

    #[test]
    fn folds_inside_a_free_function() {
        check(
            "<?php\nfunction run($value)\n{\n    $result = compute($value);\n    return $result;\n}",
            "<?php\nfunction run($value)\n{\n    return compute($value);\n}",
        );
    }

    #[test]
    fn folds_inside_a_closure() {
        check(
            "<?php\n$callback = function ($value) {\n    $result = compute($value);\n    return $result;\n};",
            "<?php\n$callback = function ($value) {\n    return compute($value);\n};",
        );
    }

    #[test]
    fn folds_a_tight_spaced_assignment() {
        check(
            "<?php\nfunction run($value)\n{\n    $result=compute($value);\n    return $result;\n}",
            "<?php\nfunction run($value)\n{\n    return compute($value);\n}",
        );
    }

    #[test]
    fn drops_the_blank_line_after_an_assignment_that_opens_the_body() {
        check(
            "<?php\nfunction run($value)\n{\n    $result = compute($value);\n\n    return $result;\n}",
            "<?php\nfunction run($value)\n{\n    return compute($value);\n}",
        );
    }

    #[test]
    fn keeps_the_blank_line_before_the_return_after_an_earlier_statement() {
        check(
            "<?php\nfunction run($value)\n{\n    log($value);\n    $result = compute($value);\n\n    return $result;\n}",
            "<?php\nfunction run($value)\n{\n    log($value);\n\n    return compute($value);\n}",
        );
    }

    #[test]
    fn keeps_a_variable_used_between_assign_and_return() {
        let source =
            "<?php\nfunction run($value)\n{\n    $result = compute($value);\n    log($result);\n    return $result;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_return_of_a_different_variable() {
        let source = "<?php\nfunction run($value)\n{\n    $result = compute($value);\n    return $other;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_by_reference_parameter() {
        let source = "<?php\nfunction run(&$result)\n{\n    $result = compute();\n    return $result;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_by_reference_closure_use() {
        let source =
            "<?php\n$callback = function () use (&$result) {\n    $result = compute();\n    return $result;\n};";
        check(source, source);
    }

    #[test]
    fn keeps_a_variable_captured_by_reference_in_a_nested_closure() {
        let source = "<?php\nfunction run()\n{\n    $recurse = function ($value) use (&$recurse) {\n        return $recurse($value);\n    };\n\n    return $recurse;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_global_variable() {
        let source = "<?php\nfunction run()\n{\n    global $result;\n    $result = compute();\n    return $result;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_static_variable() {
        let source = "<?php\nfunction run()\n{\n    static $result;\n    $result = compute();\n    return $result;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_variable_aliased_by_reference() {
        let source = "<?php\nfunction run(&$source)\n{\n    $result = &$source;\n    $result = compute();\n    return $result;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_by_reference_returning_function() {
        let source = "<?php\nfunction &run()\n{\n    $result = compute();\n    return $result;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_compound_assignment() {
        let source = "<?php\nfunction run($value)\n{\n    $result = 0;\n    $result += $value;\n    return $result;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_reassignment_from_a_method_call_on_the_same_variable() {
        let source = "<?php\nfunction run()\n{\n    $date = new DateTimeImmutable();\n    $date = $date->setTime(14, 0, 0);\n    return $date;\n}";
        check(source, source);
    }

    #[test]
    fn folds_a_reassignment_that_reads_the_same_variable_without_a_call_on_it() {
        check(
            "<?php\nfunction run($count)\n{\n    $count = $count + 1;\n    return $count;\n}",
            "<?php\nfunction run($count)\n{\n    return $count + 1;\n}",
        );
    }

    #[test]
    fn keeps_a_reference_assign_right_hand_side() {
        let source = "<?php\nfunction run(&$source)\n{\n    $result = &$source;\n    return $result;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_property_target_assignment() {
        let source = "<?php\nclass A\n{\n    function run($value)\n    {\n        $this->result = compute($value);\n        return $this->result;\n    }\n}";
        check(source, source);
    }

    #[test]
    fn folds_inside_an_if_block() {
        check(
            "<?php\nclass A\n{\n    function run($invoice, $template_id)\n    {\n        if ($do_create_document) {\n            $response = $this->saveInvoicePdf($invoice, ['template_id' => $template_id]);\n            return $response;\n        }\n        return [];\n    }\n}",
            "<?php\nclass A\n{\n    function run($invoice, $template_id)\n    {\n        if ($do_create_document) {\n            return $this->saveInvoicePdf($invoice, ['template_id' => $template_id]);\n        }\n        return [];\n    }\n}",
        );
    }

    #[test]
    fn folds_inside_a_foreach_block() {
        check(
            "<?php\nfunction run($items)\n{\n    foreach ($items as $item) {\n        $result = compute($item);\n        return $result;\n    }\n}",
            "<?php\nfunction run($items)\n{\n    foreach ($items as $item) {\n        return compute($item);\n    }\n}",
        );
    }

    #[test]
    fn folds_inside_an_else_block() {
        check(
            "<?php\nfunction run($value)\n{\n    if ($value) {\n        return 1;\n    } else {\n        $result = compute($value);\n        return $result;\n    }\n}",
            "<?php\nfunction run($value)\n{\n    if ($value) {\n        return 1;\n    } else {\n        return compute($value);\n    }\n}",
        );
    }

    #[test]
    fn folds_inside_a_try_block() {
        check(
            "<?php\nfunction run($value)\n{\n    try {\n        $result = compute($value);\n        return $result;\n    } catch (\\Throwable $throwable) {\n        return null;\n    }\n}",
            "<?php\nfunction run($value)\n{\n    try {\n        return compute($value);\n    } catch (\\Throwable $throwable) {\n        return null;\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_by_reference_parameter_folded_nowhere_even_in_a_block() {
        let source = "<?php\nfunction run(&$result)\n{\n    if ($result) {\n        $result = compute();\n        return $result;\n    }\n}";
        check(source, source);
    }

    #[test]
    fn folds_a_pair_whose_return_carries_a_comment_above_it() {
        check(
            "<?php\nfunction run($value)\n{\n    $result = compute($value);\n\n\n    // keep me\n\n    return $result;\n}",
            "<?php\nfunction run($value)\n{\n    // keep me\n\n    return compute($value);\n}",
        );
    }

    #[test]
    fn keeps_the_comment_above_the_return_after_an_earlier_statement() {
        check(
            "<?php\nfunction run($value)\n{\n    log($value);\n    $result = compute($value);\n    // keep me\n    return $result;\n}",
            "<?php\nfunction run($value)\n{\n    log($value);\n    // keep me\n    return compute($value);\n}",
        );
    }

    #[test]
    fn keeps_a_pair_whose_comment_above_the_return_names_the_variable() {
        let source = "<?php\nfunction run($value)\n{\n    $result = compute($value);\n    // $result = legacy($value);\n    return $result;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_pair_whose_return_carries_a_var_tag() {
        let source = "<?php\nfunction run($value)\n{\n    $result = compute($value);\n    /** @var string */\n    return $result;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_pair_whose_return_carries_a_comment_inside() {
        let source =
            "<?php\nfunction run($value)\n{\n    $result = compute($value);\n    return /* keep me */ $result;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_pair_carrying_a_comment() {
        let source =
            "<?php\nfunction run($value)\n{\n    // keep me\n    $result = compute($value);\n    return $result;\n}";
        check(source, source);
    }
}
