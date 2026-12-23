//! Folds an `if (isset($x)) { return $x; }` followed by `return $fallback;`
//! into `return $x ?? $fallback;`, the null coalescing operator PHP 7.0
//! added. The checked expression must be free of side effects, since `??`
//! evaluates it once where the `if` evaluated it twice.

use php_parser::ast::{Arena, ExprBinaryCoalesce, ExprBrackets, IntoNode, Node, StmtIf, StmtReturn, Vec};
use php_parser::token::{Token, TokenId};
use php_parser::version::Version;
use php_parser::visitor::walk_mut::for_each_child_mut;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::{
    comment_text, leading_token, set_leading_trivia, token_comments, token_text,
};
use rustor_base::rule::internal::{sideeffect, tokens};

/// Folds an isset-guarded early return and the return after it into `??`.
#[derive(Default)]
pub struct IfIssetToCoalescing {
    pub php_version: Option<Version>,
}

impl IfIssetToCoalescing {
    pub fn new(php_version: Option<Version>) -> Self {
        IfIssetToCoalescing { php_version }
    }
}

impl Rule for IfIssetToCoalescing {
    fn name(&self) -> &'static str {
        "if-isset-to-coalescing"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["isset"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        walk(context.arena, root, false)
    }
}

/// Folds the statement list of every node holding one. A function returning
/// by reference returns `$x` as a reference, which `$x ?? $fallback` cannot,
/// so every list inside one is skipped. Reports whether it changed the tree.
fn walk<'a>(arena: &'a Arena, node: &mut Node<'a>, skipped: bool) -> bool {
    let skipped = skipped
        || match node {
            Node::StmtFunction(function) => function.ampersand_tkn.is_some(),
            Node::StmtClassMethod(method) => method.ampersand_tkn.is_some(),
            Node::ExprClosure(closure) => closure.ampersand_tkn.is_some(),
            _ => false,
        };
    let mut changed = false;
    if !skipped && let Some(statements) = statements_mut(node) {
        changed = fold(arena, statements);
    }
    for_each_child_mut(node, &mut |child| changed |= walk(arena, child, skipped));
    changed
}

fn statements_mut<'t, 'a>(node: &'t mut Node<'a>) -> Option<&'t mut Vec<'a, Node<'a>>> {
    match node {
        Node::Root(n) => n.stmts.as_mut(),
        Node::StmtNamespace(n) => n.stmts.as_mut(),
        Node::StmtStmtList(n) => n.stmts.as_mut(),
        Node::StmtCase(n) => n.stmts.as_mut(),
        Node::StmtDefault(n) => n.stmts.as_mut(),
        Node::StmtTry(n) => n.stmts.as_mut(),
        Node::StmtCatch(n) => n.stmts.as_mut(),
        Node::StmtFinally(n) => n.stmts.as_mut(),
        Node::StmtFunction(n) => n.stmts.as_mut(),
        Node::ExprClosure(n) => n.stmts.as_mut(),
        _ => None,
    }
}

/// Merges every eligible `if` into the return that follows it, reporting whether any was.
fn fold<'a>(arena: &'a Arena, statements: &mut Vec<'a, Node<'a>>) -> bool {
    let foldable = statements.windows(2).any(|pair| can_fold(&pair[0], &pair[1]));
    if !foldable {
        return false;
    }
    let all = std::mem::replace(statements, Vec::new_in(arena));
    let mut remaining = all.into_iter().peekable();
    while let Some(statement) = remaining.next() {
        if let Some(next) = remaining.peek_mut()
            && can_fold(&statement, next)
        {
            fold_into(arena, statement, next);
            continue;
        }
        statements.push(statement);
    }
    true
}

/// Whether statement is the guarding `if` the return after it can absorb.
/// The return takes over the leading trivia of the `if` and keeps its own
/// comments; a comment inside the `if` would be lost, so such a pair is left alone.
fn can_fold(statement: &Node<'_>, next: &Node<'_>) -> bool {
    let Node::StmtIf(if_statement) = statement else {
        return false;
    };
    if if_statement.if_tkn.is_none()
        || if_statement.colon_tkn.is_some()
        || if_statement
            .else_if
            .as_ref()
            .is_some_and(|else_ifs| !else_ifs.is_empty())
        || if_statement.r#else.is_some()
    {
        return false;
    }
    let Node::StmtReturn(fallback) = next else {
        return false;
    };
    let Some(fallback_expr) = &fallback.expr else {
        return false;
    };
    if fallback.return_tkn.is_none() {
        return false;
    }
    let Some(Node::ExprIsset(isset)) = &if_statement.cond else {
        return false;
    };
    let [checked] = isset.vars.as_deref().unwrap_or_default() else {
        return false;
    };
    if !sideeffect::free(checked) {
        return false;
    }
    let Some(guarded) = only_return(if_statement).and_then(|guarded| guarded.expr.as_ref()) else {
        return false;
    };
    if token_text(guarded) != token_text(checked) {
        return false;
    }
    if let Node::ExprAssign(assign) = fallback_expr
        && assign
            .var
            .as_ref()
            .is_some_and(|var| token_text(var) == token_text(checked))
    {
        return false;
    }
    comment_text(statement) == token_comments(if_statement.if_tkn)
}

/// The single return statement an `if` body consists of, braced or not.
fn only_return<'t, 'a>(if_statement: &'t StmtIf<'a>) -> Option<&'t StmtReturn<'a>> {
    let mut body = if_statement.stmt.as_ref()?;
    if let Node::StmtStmtList(list) = body {
        let [only] = list.stmts.as_deref().unwrap_or_default() else {
            return None;
        };
        body = only;
    }
    match body {
        Node::StmtReturn(statement) => Some(statement),
        _ => None,
    }
}

fn only_return_mut<'t, 'a>(if_statement: &'t mut StmtIf<'a>) -> Option<&'t mut StmtReturn<'a>> {
    let mut body = if_statement.stmt.as_mut()?;
    if let Node::StmtStmtList(list) = body {
        body = list.stmts.as_deref_mut()?.first_mut()?;
    }
    match body {
        Node::StmtReturn(statement) => Some(statement),
        _ => None,
    }
}

/// Rewrites next into `return $x ?? $fallback`, dropping the `if`.
fn fold_into<'a>(arena: &'a Arena, mut statement: Node<'a>, next: &mut Node<'a>) {
    let Node::StmtIf(if_statement) = &mut statement else {
        return;
    };
    let if_trivia = if_statement.if_tkn.and_then(|token| token.free_floating);
    let Some(guarded) = only_return_mut(if_statement).and_then(|guarded| guarded.expr.take()) else {
        return;
    };
    let Node::StmtReturn(fallback) = next else {
        return;
    };
    let Some(mut right) = fallback.expr.take() else {
        return;
    };
    if !binds_tighter_than_coalesce(&right) {
        right = wrap_in_brackets(arena, right);
    }
    let operator = tokens::with_trivia(
        arena,
        tokens::token(arena, TokenId::T_COALESCE, "??"),
        tokens::whitespace(arena, " "),
    );
    fallback.expr = Some(
        ExprBinaryCoalesce {
            left: Some(guarded),
            op_tkn: Some(operator),
            right: Some(right),
            ..Default::default()
        }
        .node(arena),
    );
    if let Some(return_token) = fallback.return_tkn {
        let trivia = if token_comments(Some(return_token)).is_empty() {
            if_trivia
        } else {
            let mut own = return_token.free_floating.unwrap_or_default();
            if own.first().is_some_and(|first| first.id == TokenId::T_WHITESPACE) {
                own = &own[1..];
            }
            let mut combined = if_trivia.unwrap_or_default().to_vec();
            combined.extend_from_slice(own);
            let combined: &'a [Token<'a>] = arena.alloc_slice_copy(&combined);
            Some(combined)
        };
        fallback.return_tkn = Some(tokens::with_trivia(arena, return_token, trivia));
    }
}

/// Whether an expression can stand right of `??` without parentheses: an
/// operand, a unary operator, a binary operator of higher precedence, or
/// another `??`, which is right associative.
fn binds_tighter_than_coalesce(expr: &Node<'_>) -> bool {
    matches!(
        expr,
        Node::ExprVariable(_)
            | Node::ExprArrayDimFetch(_)
            | Node::ExprPropertyFetch(_)
            | Node::ExprNullsafePropertyFetch(_)
            | Node::ExprStaticPropertyFetch(_)
            | Node::ExprFunctionCall(_)
            | Node::ExprMethodCall(_)
            | Node::ExprNullsafeMethodCall(_)
            | Node::ExprStaticCall(_)
            | Node::ExprConstFetch(_)
            | Node::ExprClassConstFetch(_)
            | Node::ExprBrackets(_)
            | Node::ExprArray(_)
            | Node::ExprNew(_)
            | Node::ExprClosure(_)
            | Node::ExprIsset(_)
            | Node::ExprEmpty(_)
            | Node::ExprMatch(_)
            | Node::ScalarLnumber(_)
            | Node::ScalarDnumber(_)
            | Node::ScalarString(_)
            | Node::ScalarMagicConstant(_)
            | Node::ScalarEncapsed(_)
            | Node::ScalarHeredoc(_)
            | Node::ExprBooleanNot(_)
            | Node::ExprBitwiseNot(_)
            | Node::ExprUnaryMinus(_)
            | Node::ExprUnaryPlus(_)
            | Node::ExprCastArray(_)
            | Node::ExprCastBool(_)
            | Node::ExprCastDouble(_)
            | Node::ExprCastInt(_)
            | Node::ExprCastObject(_)
            | Node::ExprCastString(_)
            | Node::ExprInstanceOf(_)
            | Node::ExprBinaryCoalesce(_)
            | Node::ExprBinaryBooleanOr(_)
            | Node::ExprBinaryBooleanAnd(_)
            | Node::ExprBinaryBitwiseOr(_)
            | Node::ExprBinaryBitwiseXor(_)
            | Node::ExprBinaryBitwiseAnd(_)
            | Node::ExprBinaryEqual(_)
            | Node::ExprBinaryNotEqual(_)
            | Node::ExprBinaryIdentical(_)
            | Node::ExprBinaryNotIdentical(_)
            | Node::ExprBinarySpaceship(_)
            | Node::ExprBinarySmaller(_)
            | Node::ExprBinarySmallerOrEqual(_)
            | Node::ExprBinaryGreater(_)
            | Node::ExprBinaryGreaterOrEqual(_)
            | Node::ExprBinaryShiftLeft(_)
            | Node::ExprBinaryShiftRight(_)
            | Node::ExprBinaryConcat(_)
            | Node::ExprBinaryPlus(_)
            | Node::ExprBinaryMinus(_)
            | Node::ExprBinaryMul(_)
            | Node::ExprBinaryDiv(_)
            | Node::ExprBinaryMod(_)
            | Node::ExprBinaryPow(_)
    )
}

/// Puts parentheses around an expression, the opening one taking over its
/// leading trivia.
fn wrap_in_brackets<'a>(arena: &'a Arena, mut expr: Node<'a>) -> Node<'a> {
    let trivia = leading_token(&expr).and_then(|leading| leading.free_floating);
    set_leading_trivia(arena, &mut expr, None);
    ExprBrackets {
        open_parenthesis_tkn: Some(tokens::with_trivia(arena, tokens::char_token(arena, b'('), trivia)),
        expr: Some(expr),
        close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
        ..Default::default()
    }
    .node(arena)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&IfIssetToCoalescing::default(), source, expected);
    }

    fn unchanged(source: &str) {
        check(source, source);
    }

    #[test]
    fn folds_an_isset_guarded_return() {
        check(
            "<?php\nfunction resolve(array $items, $key)\n{\n    if (isset($items[$key])) {\n        return $items[$key];\n    }\n\n    return 'fallback';\n}",
            "<?php\nfunction resolve(array $items, $key)\n{\n    return $items[$key] ?? 'fallback';\n}",
        );
    }

    #[test]
    fn folds_an_unbraced_if_and_keeps_its_leading_comment() {
        check(
            "<?php\nfunction resolve($value)\n{\n    // cached\n    if (isset($this->cache)) return $this->cache;\n    return null;\n}",
            "<?php\nfunction resolve($value)\n{\n    // cached\n    return $this->cache ?? null;\n}",
        );
    }

    #[test]
    fn keeps_the_comments_of_the_if_and_of_the_fallback() {
        check(
            "<?php\nfunction resolve($value)\n{\n    // loaded\n    if (isset($this->cache)) {\n        return $this->cache;\n    }\n\n    // not loaded\n    return $this->load();\n}",
            "<?php\nfunction resolve($value)\n{\n    // loaded\n    // not loaded\n    return $this->cache ?? $this->load();\n}",
        );
    }

    #[test]
    fn wraps_a_ternary_fallback() {
        check(
            "<?php\nfunction resolve($key)\n{\n    if (isset($this->values[$key])) {\n        return $this->values[$key];\n    }\n    return $this->nullable ? null : false;\n}",
            "<?php\nfunction resolve($key)\n{\n    return $this->values[$key] ?? ($this->nullable ? null : false);\n}",
        );
    }

    #[test]
    fn keeps_a_concatenated_fallback_bare() {
        check(
            "<?php\nfunction resolve($key)\n{\n    if (isset($this->values[$key])) {\n        return $this->values[$key];\n    }\n    return 'missing ' . $key;\n}",
            "<?php\nfunction resolve($key)\n{\n    return $this->values[$key] ?? 'missing ' . $key;\n}",
        );
    }

    #[test]
    fn folds_inside_a_method() {
        check(
            "<?php\nclass Resolver\n{\n    public function resolve($key)\n    {\n        if (isset($this->items[$key])) {\n            return $this->items[$key];\n        }\n        return 'fallback';\n    }\n}",
            "<?php\nclass Resolver\n{\n    public function resolve($key)\n    {\n        return $this->items[$key] ?? 'fallback';\n    }\n}",
        );
    }

    #[test]
    fn leaves_a_memoizing_fallback_untouched() {
        unchanged(
            "<?php\nfunction resolve($key)\n{\n    if (isset($this->items[$key])) {\n        return $this->items[$key];\n    }\n    return $this->items[$key] = 'fallback';\n}",
        );
    }

    #[test]
    fn leaves_a_different_returned_expression_untouched() {
        unchanged(
            "<?php\nfunction resolve($key)\n{\n    if (isset($this->items[$key])) {\n        return $this->other[$key];\n    }\n    return null;\n}",
        );
    }

    #[test]
    fn leaves_a_checked_call_untouched() {
        unchanged(
            "<?php\nfunction resolve($key)\n{\n    if (isset($this->load()[$key])) {\n        return $this->load()[$key];\n    }\n    return null;\n}",
        );
    }

    #[test]
    fn leaves_an_if_with_an_else_untouched() {
        unchanged(
            "<?php\nfunction resolve($value)\n{\n    if (isset($value)) {\n        return $value;\n    } else {\n        log('missing');\n    }\n    return null;\n}",
        );
    }

    #[test]
    fn leaves_an_if_with_more_statements_untouched() {
        unchanged(
            "<?php\nfunction resolve($value)\n{\n    if (isset($value)) {\n        log('found');\n        return $value;\n    }\n    return null;\n}",
        );
    }

    #[test]
    fn leaves_a_multi_variable_isset_untouched() {
        unchanged(
            "<?php\nfunction resolve($first, $second)\n{\n    if (isset($first, $second)) {\n        return $first;\n    }\n    return null;\n}",
        );
    }

    #[test]
    fn leaves_an_if_with_an_inner_comment_untouched() {
        unchanged(
            "<?php\nfunction resolve($value)\n{\n    if (isset($value)) {\n        // found\n        return $value;\n    }\n    return null;\n}",
        );
    }

    #[test]
    fn leaves_a_function_returning_by_reference_untouched() {
        unchanged(
            "<?php\nfunction &resolve(array &$items, $key)\n{\n    if (isset($items[$key])) {\n        return $items[$key];\n    }\n    return $items;\n}",
        );
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php\nfunction resolve($value)\n{\n    if (isset($value)) {\n        return $value;\n    }\n    return null;\n}";
        assert_rule(&IfIssetToCoalescing::new(Some(Version::new(5, 6))), source, source);
    }
}
