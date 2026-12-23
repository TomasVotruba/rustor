//! Folds `$x = <expr>; return $x;` into `return <expr>;` when dropping the
//! write to `$x` cannot be observed: the variable is not bound by reference,
//! a global, a static, a reference alias or captured by reference, and the
//! scope does not return by reference. A comment above the return stays,
//! unless it names the variable. A try keeps the variable its finally may read. One trailing the assignment moves above the
//! return.

use std::collections::HashSet;

use php_parser::ast::{Arena, Node, StmtReturn, Vec};
use php_parser::token::TokenId;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{self, comment_text, leading_token, set_leading_trivia, token_comments};
use rustor_base::rule::internal::{tokens, variablescope};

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
        if let Node::Root(file) = root {
            let unsafe_names = unsafe_vars(&[], &[], file.stmts.as_deref().unwrap_or_default());
            changed |= fold_tree(arena, &mut file.stmts, &unsafe_names);
        }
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
/// stops at nested function-likes, which get their own scope. The file's
/// top-level statements are a scope too, as Rector's file node is.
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

/// Folds the pairs of one statement list only, not those of its nested blocks.
fn fold_scope_list<'a>(
    arena: &'a Arena,
    statements: &mut Option<Vec<'a, Node<'a>>>,
    unsafe_names: &HashSet<String>,
) -> bool {
    statements
        .as_mut()
        .is_some_and(|statements| fold_scope(arena, statements, unsafe_names))
}

/// The variable the first `return $x;` of a list returns.
fn returned_name<'a>(statements: &Option<Vec<'a, Node<'a>>>) -> Option<&'a str> {
    statements.iter().flatten().find_map(|statement| match statement {
        Node::StmtReturn(return_statement) => return_statement.expr.as_ref().and_then(variable_name),
        _ => None,
    })
}

/// Whether the subtree mentions the variable, or may reach it by a computed name.
fn may_read(node: &Node<'_>, name: &str) -> bool {
    variablescope::count_variable(node, name) != 0 || variablescope::has_hidden_access(node)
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
            // finally runs after the return expression, and can still read the variable
            let read_in_finally = node
                .finally
                .as_ref()
                .and_then(|finally| returned_name(&node.stmts).filter(|name| may_read(finally, name)));
            let mut changed = match read_in_finally {
                Some(name) => {
                    let mut kept = unsafe_names.clone();
                    kept.insert(name.to_string());
                    let mut changed = fold_scope_list(arena, &mut node.stmts, &kept);
                    for statement in node.stmts.iter_mut().flatten() {
                        changed |= fold_nested(arena, statement, unsafe_names);
                    }
                    changed
                }
                None => fold_tree(arena, &mut node.stmts, unsafe_names),
            };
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
        Node::StmtNamespace(node) => fold_tree(arena, &mut node.stmts, unsafe_names),
        Node::StmtDeclare(node) => fold_block(arena, node.stmt.as_mut(), unsafe_names),
        Node::StmtStmtList(node) => fold_tree(arena, &mut node.stmts, unsafe_names),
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
        if index == 0 || opens_with_trailing_comment(return_statement) {
            // the return moves up to open the body, or a comment trailing the
            // assignment would slide behind the statement before it, so the
            // return takes the assignment's leading whitespace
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

/// Whether the first comment before the return sits on the line the
/// assignment ends at.
fn opens_with_trailing_comment(return_statement: &StmtReturn<'_>) -> bool {
    let trivia = return_statement
        .return_tkn
        .and_then(|token| token.free_floating)
        .unwrap_or_default();
    trivia
        .iter()
        .find(|trivia| trivia.id != TokenId::T_WHITESPACE || trivia.bytes().contains(&b'\n'))
        .is_some_and(|trivia| trivia.id != TokenId::T_WHITESPACE)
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
                // named functions and classes have their own variables
                Node::StmtFunction(_)
                | Node::StmtClass(_)
                | Node::StmtInterface(_)
                | Node::StmtTrait(_)
                | Node::StmtEnum(_) => return false,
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
    fn moves_a_comment_trailing_the_assignment_above_the_return() {
        check(
            "<?php\nfunction run($value)\n{\n    log($value);\n\n    $result = compute($value); // keep me\n    return $result;\n}",
            "<?php\nfunction run($value)\n{\n    log($value);\n\n    // keep me\n    return compute($value);\n}",
        );
    }

    #[test]
    fn moves_a_comment_trailing_an_assignment_that_opens_the_body_above_the_return() {
        check(
            "<?php\nfunction run($value)\n{\n    $result = compute($value); // keep me\n    return $result;\n}",
            "<?php\nfunction run($value)\n{\n    // keep me\n    return compute($value);\n}",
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

    #[test]
    fn rector_fixture_closure_use_not_by_reference() {
        check(
            r#"<?php

namespace Rector\Tests\CodeQuality\Rector\FunctionLike\SimplifyUselessVariableRector\Fixture;

function ClosureUseNOTByReference()
{
    $isChanged = false;
    (function ($x) use ($isChanged) {
        $isChanged = true;
        return $isChanged;
    })('x');

    if ($isChanged) {
        return true;
    }

    return false;
}

?>
"#,
            r#"<?php

namespace Rector\Tests\CodeQuality\Rector\FunctionLike\SimplifyUselessVariableRector\Fixture;

function ClosureUseNOTByReference()
{
    $isChanged = false;
    (function ($x) use ($isChanged) {
        return true;
    })('x');

    if ($isChanged) {
        return true;
    }

    return false;
}

?>
"#,
        );
    }

    #[test]
    fn rector_fixture_fixture() {
        check(
            r#"<?php

namespace Rector\Tests\CodeQuality\Rector\FunctionLike\SimplifyUselessVariableRector\Fixture;

function () {
    $a = true;
    return $a;
};

function sameVariableInDifferentScope()
{
    $n = array_map(function () {
        return $n + 1;
    }, []);

    return $n;
}

function moreVariableOneWithoutAssignment() {
    $o++;
    $o = 10;

    return $o;
}

function assignmentAsFunctionParameter() {
    doSomething($p = 0);
    return $p;
}

function assignmentAfterAssignment() {
    doSomething($qq = $q = 0);
    return $q;
}

function () {
    $a = 1;
    $b = 1;
    $c = [
        $b-- => $a++,
        --$b => ++$a,
    ];
    return $c;
};

?>
"#,
            r#"<?php

namespace Rector\Tests\CodeQuality\Rector\FunctionLike\SimplifyUselessVariableRector\Fixture;

function () {
    return true;
};

function sameVariableInDifferentScope()
{
    return array_map(function () {
        return $n + 1;
    }, []);
}

function moreVariableOneWithoutAssignment() {
    $o++;

    return 10;
}

function assignmentAsFunctionParameter() {
    doSomething($p = 0);
    return $p;
}

function assignmentAfterAssignment() {
    doSomething($qq = $q = 0);
    return $q;
}

function () {
    $a = 1;
    $b = 1;
    return [
        $b-- => $a++,
        --$b => ++$a,
    ];
};

?>
"#,
        );
    }

    #[test]
    fn rector_fixture_fixture3() {
        check(
            r#"<?php

namespace Rector\Tests\CodeQuality\Rector\FunctionLike\SimplifyUselessVariableRector\Fixture;

function simplifyUselessVariable3()
{
    $fixerConfigurationResolver = new FixerConfigurationResolver($fixerOptions);







    // keep




    return $fixerConfigurationResolver;
}

?>
"#,
            r#"<?php

namespace Rector\Tests\CodeQuality\Rector\FunctionLike\SimplifyUselessVariableRector\Fixture;

function simplifyUselessVariable3()
{
    // keep




    return new FixerConfigurationResolver($fixerOptions);
}

?>
"#,
        );
    }

    #[test]
    fn rector_fixture_in_a_function() {
        check(
            r#"<?php

namespace Rector\Tests\CodeQuality\Rector\FunctionLike\SimplifyUselessVariableRector\Fixture;

function simplifyUselessVariable4()
{
    $fixerConfigurationResolver = new FixerConfigurationResolver($fixerOptions);





    return $fixerConfigurationResolver;
}

?>
"#,
            r#"<?php

namespace Rector\Tests\CodeQuality\Rector\FunctionLike\SimplifyUselessVariableRector\Fixture;

function simplifyUselessVariable4()
{
    return new FixerConfigurationResolver($fixerOptions);
}

?>
"#,
        );
    }

    #[test]
    fn rector_fixture_keep_var_doc() {
        let source = r#"<?php

namespace Rector\Tests\CodeQuality\Rector\FunctionLike\SimplifyUselessVariableRector\Fixture;

class KeepVarDoc
{
    public function run()
    {
        $name = $this->getValue();

        /** @var string $name */
        return $name;
    }

    private function getValue()
    {
        return 'name';
    }
}
"#;
        check(source, source);
    }

    #[test]
    fn rector_fixture_on_else() {
        check(
            r#"<?php

namespace Rector\Tests\CodeQuality\Rector\FunctionLike\SimplifyUselessVariableRector\Fixture;

function ($a) {
    if ($a) {
    } else {
        $a = 'a';
        return $a;
    }
};

?>
"#,
            r#"<?php

namespace Rector\Tests\CodeQuality\Rector\FunctionLike\SimplifyUselessVariableRector\Fixture;

function ($a) {
    if ($a) {
    } else {
        return 'a';
    }
};

?>
"#,
        );
    }

    #[test]
    fn rector_fixture_skip_assign_ops() {
        let source = r#"<?php

namespace Rector\Tests\CodeQuality\Rector\FunctionLike\SimplifyUselessVariableRector\Fixture;

function () {
    $b += 1;
    return $b;
};

function () {
    $e /= 1;
    return $e;
};

function () {
    $f **= 1;
    return $f;
};

function () {
    $m .= 1;
    return $m;
};
"#;
        check(source, source);
    }

    #[test]
    fn rector_fixture_skip_closure_use_by_reference() {
        let source = r#"<?php

namespace Rector\Tests\CodeQuality\Rector\FunctionLike\SimplifyUselessVariableRector\Fixture;

function SkipClosureUseByReference()
{
    $isChanged = false;
    (function ($x) use (&$isChanged) {
        $isChanged = true;
        return $isChanged;
    })('x');

    if ($isChanged) {
        return true;
    }

    return false;
}
"#;
        check(source, source);
    }

    #[test]
    fn rector_fixture_skip_commented_code_between() {
        let source = r#"<?php

namespace Rector\Tests\CodeQuality\Rector\FunctionLike\SimplifyUselessVariableRector\Fixture;

class SkipCommentedCodeBetween
{
    public function run($ch)
    {
        $pdf = curl_exec($ch);

        // $url = "https://example.com" . "?id=" . $id;
        // curl_setopt($ch, CURLOPT_URL, $url);
        // $pdf = curl_exec($ch);
        // curl_close($ch);

        return $pdf;
    }
}
"#;
        check(source, source);
    }

    #[test]
    fn rector_fixture_skip_fixture2() {
        let source = r#"<?php

namespace Rector\Tests\CodeQuality\Rector\FunctionLike\SimplifyUselessVariableRector\Fixture;

class SkipFixture2
{
    private $noError = 'noError';

    private static $static;

    public function __construct($parameter)
    {
        self::$static = 'static';
        $this->$parameter = 'this';
    }

}

$noErrorToo = null;
function ($noError = 'noError') use ($noErrorToo) {

};

$used = true;

function foo($foo) {
    return preg_replace_callback('~~', function ($matches) {
        return $matches[0];
    }, $foo);
}

return $used;

function ($values) {
    $foo = '';

    foreach ($values as $value) {
        echo $foo . $value;
    }
};

function () {
    for ($i = 0; $i < 10; $i++) {
    }
};

function ($values) {
    foreach ($values as $value) {
        $foo = 'foo' . $value;
    }
    echo $foo;
};

function ($values) {
    list($a, $b) = $values;
    return $a + $b;
};

function ($values) {
    [$c, $d] = $values;
    return $c * $d;
};

function ($values) {
    $current = 'current';
    $next = 'next';

    while ($next) {
        if ($current) {

        }

        $current = false;

        if (true) {
            foreach ($values as $value) {
                $next = $value;
            }
        }

        do {
            $previous = 'previous';
        } while ($previous);
    }
};

function (&$parameter) {
    $parameter = 'value-by-reference';
};

function () use (&$inheritedVariable) {
    $inheritedVariable = 'value-by-reference';
};

function ($interval) {
    $j = 0;
    for ($i = $j; $i < 10; $i += $interval) {
    }
};

function () {
    static $static = false;
    if ($static) {
        return;
    }

    $static = true;
};

function () {
    $a = 'a';
    $b = 'b';

    $this->compact;

    return compact('a', "b");
};

function () {
    $a = '';
    echo "$a";
};

function () {
    $a = '';
    echo "${a}";
};

function () {
    $a = '';
    echo "$a()";
};

function () {
    $a = '';
    echo <<<TEXT
	$a
TEXT;
};

function () {
    $a = '';
    echo <<<TEXT
	${a}
TEXT;
};

function () {
    $a = 10;
    max(1, $a += 10);
};

class Whatever
{

    public function listFunction($a, $b) {
        list($this->a, $this->b) = [$a, $b];
    }

}

function () {
    $i = 0;
    while ($i++ <= 10) {
    }
};

function () {
    $i = 0;
    do {
    } while (++$i <= 10);
};

function () {
    $i = 10;
    while ($i-- > 0) {
    }
};

function () {
    $i = 10;
    do {
    } while (--$i > 0);
};

function ($data) {
    $i = 0;
    $c = '';
    foreach ($data as $c) {
        $c = $i++;
    }
    echo $c;
};

function ($values) {
    $expectedKey = 0;

    foreach ($values as $key => $value) {
        if ($key !== $expectedKey++) {
            return $value;
        }
    }

    return null;
};
"#;
        check(source, source);
    }

    #[test]
    fn rector_fixture_skip_global_variable() {
        let source = r#"<?php

namespace Rector\Tests\CodeQuality\Rector\FunctionLike\SimplifyUselessVariableRector\Fixture;

$conn = new \stdClass;

class SkipGlobalVariable
{
    public function clear()
    {
        global $conn;

        $conn = null;

        return $conn;
    }
}
"#;
        check(source, source);
    }

    #[test]
    fn rector_fixture_skip_recursive_closure_by_reference() {
        let source = r#"<?php

namespace Rector\Tests\CodeQuality\Rector\FunctionLike\SimplifyUselessVariableRector\Fixture;

final class SkipRecursiveClosureByReference
{
    public function run(): \Closure
    {
        $walk = function (array $items) use (&$walk): int {
            return count($items) + $walk([]);
        };

        return $walk;
    }
}
"#;
        check(source, source);
    }

    #[test]
    fn rector_fixture_skip_return_by_ref() {
        let source = r#"<?php

namespace Rector\Tests\CodeQuality\Rector\FunctionLike\SimplifyUselessVariableRector\Fixture;

class Foobar {
    function & test()
    {
        $var = 9000;
        return $var;
    }
}


function & () {
    $var = 26;
    return $var;
};

function & notAnonymous()
{
    for ($i = 0; $i < 4; $i++) {
        $var = 42;
        return $var;
    }
}

function & notAnonymous2()
{
    for ($i = 0; $i < 4; $i++) {
        switch ($i) {
            case 1:
                $var = 42;
                return $var;
        }
    }
}
"#;
        check(source, source);
    }

    #[test]
    fn rector_fixture_skip_static_variable() {
        let source = r#"<?php

namespace Rector\Tests\CodeQuality\Rector\FunctionLike\SimplifyUselessVariableRector\Fixture;

class SkipStaticVariable
{
    public function run()
    {
        static $content;

        $content .= 'test';

        return $content;
    }
}
"#;
        check(source, source);
    }

    #[test]
    fn rector_fixture_skip_variable_used_with_date_time_immutable() {
        let source = r#"<?php

namespace Rector\Tests\CodeQuality\Rector\FunctionLike\SimplifyUselessVariableRector\Fixture;

use DateTimeImmutable;

final class SkipVariableUsedWithDateTimeImmutable
{
    public function run()
    {
        $dateTime = new DateTimeImmutable();
        $dateTime = $dateTime->setTime(14, 0, 0);

        return $dateTime;
    }
}
"#;
        check(source, source);
    }

    #[test]
    fn rector_fixture_special_class_name_with_anonymous_class() {
        check(
            r#"<?php

namespace Rector\Tests\CodeQuality\Rector\FunctionLike\SimplifyUselessVariableRector\Fixture;

use Exception;

final class SpecialClassNameWithAnonymousClass
{
    public function weird() : void
    {
        $exception = new class() extends Exception {
            public static function create() : self
            {
                $exception = new self();

                return $exception;
            }
        };

        throw $exception;
    }
}
?>
"#,
            r#"<?php

namespace Rector\Tests\CodeQuality\Rector\FunctionLike\SimplifyUselessVariableRector\Fixture;

use Exception;

final class SpecialClassNameWithAnonymousClass
{
    public function weird() : void
    {
        $exception = new class() extends Exception {
            public static function create() : self
            {
                return new self();
            }
        };

        throw $exception;
    }
}
?>
"#,
        );
    }

    #[test]
    fn folds_at_the_top_level_of_a_file() {
        check(
            "<?php\n\n$file = __DIR__ . '/vendor/autoload.php';\nif (!\\file_exists($file)) {\n    throw new RuntimeException('Install dependencies.');\n}\n\n$loader = require $file;\n\nreturn $loader;\n",
            "<?php\n\n$file = __DIR__ . '/vendor/autoload.php';\nif (!\\file_exists($file)) {\n    throw new RuntimeException('Install dependencies.');\n}\n\nreturn require $file;\n",
        );
    }

    #[test]
    fn folds_a_new_instance_assign_then_return() {
        check(
            "<?php\nclass Configuration\n{\n    public function getConfigTreeBuilder(): TreeBuilder\n    {\n        $treeBuilder = new TreeBuilder('example_test');\n\n        return $treeBuilder;\n    }\n}",
            "<?php\nclass Configuration\n{\n    public function getConfigTreeBuilder(): TreeBuilder\n    {\n        return new TreeBuilder('example_test');\n    }\n}",
        );
    }

    #[test]
    fn folds_inside_a_braced_namespace() {
        check(
            "<?php\nnamespace App {\n    log();\n    $loader = load();\n    return $loader;\n}",
            "<?php\nnamespace App {\n    log();\n    return load();\n}",
        );
    }

    #[test]
    fn folds_inside_a_bare_block() {
        check(
            "<?php\nfunction run()\n{\n    {\n        log();\n        $result = compute();\n        return $result;\n    }\n}",
            "<?php\nfunction run()\n{\n    {\n        log();\n        return compute();\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_top_level_global_of_its_own_scope_only() {
        check(
            "<?php\nfunction run()\n{\n    global $loader;\n}\n$loader = load();\nreturn $loader;\n",
            "<?php\nfunction run()\n{\n    global $loader;\n}\nreturn load();\n",
        );
    }

    #[test]
    fn keeps_a_top_level_variable_aliased_by_reference() {
        let source = "<?php\n$loader = &$other;\n$loader = load();\nreturn $loader;\n";
        check(source, source);
    }

    #[test]
    fn keeps_a_variable_the_finally_reads() {
        let source = "<?php\nfunction run($next)\n{\n    $response = null;\n\n    try {\n        $response = $next();\n        return $response;\n    } finally {\n        log($response);\n    }\n}";
        check(source, source);
    }

    #[test]
    fn folds_in_a_try_whose_finally_reads_another_variable() {
        check(
            "<?php\nfunction run($next)\n{\n    try {\n        $response = $next();\n        return $response;\n    } finally {\n        log($next);\n    }\n}",
            "<?php\nfunction run($next)\n{\n    try {\n        return $next();\n    } finally {\n        log($next);\n    }\n}",
        );
    }
}
