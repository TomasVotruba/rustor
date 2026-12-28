//! Folds a run of `if ($x !== null) { return $x; }` guards closing a statement list into one `return $x ??
//! $y ...;`. The statement after the run becomes the last operand: `return null;` is dropped, `return
//! $fallback;` adds `?? $fallback` and, from PHP 8.0, `throw $e;` adds `?? throw $e`. Every guarded
//! expression must be free of side effects, since `??` evaluates it once where the `if` evaluated it twice.

use std::collections::HashSet;

use php_parser::ast::{Arena, ExprBinaryCoalesce, ExprThrow, IntoNode, Node, StmtReturn, Vec};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::keptcomments;
use rustor_base::rule::internal::nodewalk;
use rustor_base::rule::internal::notnullreturn;
use rustor_base::rule::internal::precedence;
use rustor_base::rule::internal::tokens;

/// Folds consecutive not-null guarded returns into a `??` chain.
#[derive(Default)]
pub struct ConsecutiveNullCompareReturnsToCoalesce {
    pub php_version: Option<Version>,
}

/// The expression the closing statement adds to the chain.
enum Fallback {
    /// `return null;`
    None,
    /// `return $fallback;`
    Returned,
    /// `throw $e;`
    ThrowStatement,
    /// a `throw $e;` expression statement
    ThrowExpression,
}

impl ConsecutiveNullCompareReturnsToCoalesce {
    pub fn new(php_version: Option<Version>) -> Self {
        ConsecutiveNullCompareReturnsToCoalesce { php_version }
    }

    fn before(&self, major: u64) -> bool {
        self.php_version
            .is_some_and(|version| version.less(&Version::new(major, 0)))
    }

    /// Replaces the guards closing a statement list and the statement after them with one coalescing return.
    fn fold<'a>(&self, arena: &'a Arena, statements: &mut Vec<'a, Node<'a>>, by_reference: &HashSet<usize>) -> bool {
        let Some(last) = statements.len().checked_sub(1) else {
            return false;
        };
        let mut start = last;
        while start > 0 && notnullreturn::match_guard(&statements[start - 1]).is_some() {
            start -= 1;
        }
        if last - start < 2 {
            return false;
        }
        let Node::StmtIf(first_if) = &statements[start] else {
            return false;
        };
        if by_reference.contains(&notnullreturn::address(first_if)) {
            return false;
        }
        let removed: std::vec::Vec<&Node<'a>> = statements[start..].iter().collect();
        let mut merged = std::vec::Vec::new();
        for statement in &statements[start..last] {
            merged.push(statement);
            merged.extend(guarded_return(statement));
        }
        merged.push(&statements[last]);
        if !keptcomments::all_lead(&removed, &merged) {
            return false;
        }
        let comments = keptcomments::leading(arena, &merged[1..], &nodewalk::indentation(&statements[start]));
        let Some(kind) = self.fallback(&statements[last]) else {
            return false;
        };
        let return_trivia = first_if.if_tkn.and_then(|token| token.free_floating);

        let mut removed = statements.drain(start..).collect::<std::vec::Vec<_>>();
        let Some(closing) = removed.pop() else {
            return true;
        };
        let operands: std::vec::Vec<Node<'_>> = removed.into_iter().filter_map(guarded_expr).collect();
        let fallback = match (kind, closing) {
            (Fallback::None, _) => None,
            (Fallback::Returned, Node::StmtReturn(return_stmt)) => return_stmt.expr.take(),
            (Fallback::ThrowStatement, Node::StmtThrow(throw)) => Some(
                ExprThrow {
                    throw_tkn: throw.throw_tkn,
                    expr: throw.expr.take(),
                    ..Default::default()
                }
                .node(arena),
            ),
            (Fallback::ThrowExpression, Node::StmtExpression(statement)) => statement.expr.take(),
            _ => None,
        };
        let Some(coalesce) = chain(arena, operands, fallback) else {
            return true;
        };
        let return_tkn = tokens::with_trivia(arena, tokens::token(arena, TokenId::T_RETURN, "return"), return_trivia);
        let mut statement = StmtReturn {
            return_tkn: Some(return_tkn),
            expr: Some(coalesce),
            semi_colon_tkn: Some(tokens::char_token(arena, b';')),
            ..Default::default()
        }
        .node(arena);
        keptcomments::append(arena, &mut statement, &comments);
        statements.push(statement);
        true
    }

    /// What the closing statement adds to the chain; none when it does not fold.
    fn fallback(&self, statement: &Node<'_>) -> Option<Fallback> {
        if notnullreturn::is_return_null(statement) {
            return Some(Fallback::None);
        }
        match statement {
            Node::StmtReturn(return_stmt) => return_stmt.expr.as_ref().map(|_| Fallback::Returned),
            Node::StmtThrow(_) => (!self.before(8)).then_some(Fallback::ThrowStatement),
            Node::StmtExpression(statement) => (matches!(statement.expr, Some(Node::ExprThrow(_))) && !self.before(8))
                .then_some(Fallback::ThrowExpression),
            _ => None,
        }
    }
}

impl Rule for ConsecutiveNullCompareReturnsToCoalesce {
    fn name(&self) -> &'static str {
        "consecutive-null-compare-returns-to-coalesce"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self.before(7) {
            return false;
        }
        let by_reference = notnullreturn::by_reference_ifs(root);
        let mut changed = false;
        nodewalk::rewrite_statements(root, &mut |statements| {
            changed |= self.fold(context.arena, statements, &by_reference);
        });
        changed
    }
}

/// The return inside the guard of an `if`.
fn guarded_return<'t, 'a>(if_node: &'t Node<'a>) -> Option<&'t Node<'a>> {
    let Node::StmtIf(if_stmt) = if_node else {
        return None;
    };
    match if_stmt.stmt.as_ref()? {
        Node::StmtStmtList(list) => list.stmts.as_deref()?.first(),
        body => Some(body),
    }
}

/// Takes the expression the guard of an `if` returns.
fn guarded_expr(if_node: Node<'_>) -> Option<Node<'_>> {
    let Node::StmtIf(if_stmt) = if_node else {
        return None;
    };
    let mut body = if_stmt.stmt.take()?;
    if let Node::StmtStmtList(list) = &mut body {
        body = list.stmts.as_mut()?.pop()?;
    }
    match body {
        Node::StmtReturn(return_stmt) => return_stmt.expr.take(),
        _ => None,
    }
}

/// Builds `($a ?? $b) ?? $c`, bracketing the left operand the way Rector prints it; the fallback joins last.
fn chain<'a>(arena: &'a Arena, operands: std::vec::Vec<Node<'a>>, fallback: Option<Node<'a>>) -> Option<Node<'a>> {
    let mut operands = operands.into_iter().map(|mut operand| {
        single_space(arena, &mut operand);
        operand
    });
    let mut result = operands.next()?;
    for operand in operands {
        result = coalesce(arena, result, operand);
    }
    let Some(mut fallback) = fallback else {
        return Some(result);
    };
    single_space(arena, &mut fallback);
    if !matches!(fallback, Node::ExprThrow(_)) && !precedence::binds_tighter(&fallback, precedence::COALESCE) {
        fallback = precedence::wrap(arena, fallback);
    }
    Some(coalesce(arena, result, fallback))
}

fn coalesce<'a>(arena: &'a Arena, mut left: Node<'a>, right: Node<'a>) -> Node<'a> {
    if matches!(left, Node::ExprBinaryCoalesce(_)) {
        left = precedence::wrap(arena, left);
    }
    let operator = tokens::token(arena, TokenId::T_COALESCE, "??");
    ExprBinaryCoalesce {
        left: Some(left),
        op_tkn: Some(tokens::with_trivia(arena, operator, tokens::whitespace(arena, " "))),
        right: Some(right),
        ..Default::default()
    }
    .node(arena)
}

fn single_space<'a>(arena: &'a Arena, expr: &mut Node<'a>) {
    nodewalk::set_leading_trivia(arena, expr, tokens::whitespace(arena, " "));
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    const TWO_GUARDS: &str = "    if ($this->first !== null) {\n        return $this->first;\n    }\n    if ($this->second !== null) {\n        return $this->second;\n    }\n";

    fn check_with(php_version: Version, source: &str, expected: &str) {
        assert_rule(
            &ConsecutiveNullCompareReturnsToCoalesce::new(Some(php_version)),
            source,
            expected,
        );
    }

    fn check(source: &str, expected: &str) {
        check_with(Version::new(8, 0), source, expected);
    }

    #[test]
    fn folds_two_guards_and_return_null() {
        check(
            &format!("<?php\nfunction run()\n{{\n{TWO_GUARDS}    return null;\n}}"),
            "<?php\nfunction run()\n{\n    return $this->first ?? $this->second;\n}",
        );
    }

    #[test]
    fn brackets_the_left_of_a_longer_chain() {
        check(
            &format!(
                "<?php\nfunction run($third)\n{{\n{TWO_GUARDS}    if ($third !== null) {{\n        return $third;\n    }}\n    return null;\n}}"
            ),
            "<?php\nfunction run($third)\n{\n    return ($this->first ?? $this->second) ?? $third;\n}",
        );
    }

    #[test]
    fn appends_the_returned_fallback() {
        check(
            &format!("<?php\nfunction run()\n{{\n    echo 1;\n{TWO_GUARDS}    return new Item();\n}}"),
            "<?php\nfunction run()\n{\n    echo 1;\n    return ($this->first ?? $this->second) ?? new Item();\n}",
        );
    }

    #[test]
    fn brackets_a_loose_fallback() {
        check(
            &format!("<?php\nfunction run($flag)\n{{\n{TWO_GUARDS}    return $flag ? 1 : 2;\n}}"),
            "<?php\nfunction run($flag)\n{\n    return ($this->first ?? $this->second) ?? ($flag ? 1 : 2);\n}",
        );
    }

    #[test]
    fn appends_a_throw_on_php_80() {
        check(
            &format!("<?php\nfunction run()\n{{\n{TWO_GUARDS}    throw new Exception();\n}}"),
            "<?php\nfunction run()\n{\n    return ($this->first ?? $this->second) ?? throw new Exception();\n}",
        );
    }

    #[test]
    fn skips_a_throw_before_php_80() {
        let source = format!("<?php\nfunction run()\n{{\n{TWO_GUARDS}    throw new Exception();\n}}");
        check_with(Version::new(7, 4), &source, &source);
    }

    #[test]
    fn skips_before_php_70() {
        let source = format!("<?php\nfunction run()\n{{\n{TWO_GUARDS}    return null;\n}}");
        check_with(Version::new(5, 6), &source, &source);
    }

    #[test]
    fn skips_a_single_guard() {
        let source = "<?php\nfunction run($value)\n{\n    if ($value !== null) {\n        return $value;\n    }\n    return null;\n}";
        check(source, source);
    }

    #[test]
    fn skips_guards_the_body_falls_out_of() {
        let source = format!("<?php\nfunction run()\n{{\n{TWO_GUARDS}}}");
        check(&source, &source);
    }

    #[test]
    fn skips_a_statement_between_the_guards_and_the_return() {
        let source = format!("<?php\nfunction run()\n{{\n{TWO_GUARDS}    echo 1;\n    return null;\n}}");
        check(&source, &source);
    }

    #[test]
    fn skips_a_guarded_call_evaluated_twice() {
        let source = "<?php\nfunction run($value)\n{\n    if (find() !== null) {\n        return find();\n    }\n    if ($value !== null) {\n        return $value;\n    }\n    return null;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_the_comments_of_the_guards_and_the_return() {
        check(
            "<?php\nfunction run()\n{\n    // first\n    if ($this->first !== null) {\n        return $this->first;\n    }\n    // second\n    if ($this->second !== null) {\n        // it is set\n        return $this->second;\n    }\n    // nothing\n    return null;\n}",
            "<?php\nfunction run()\n{\n    // first\n    // second\n    // it is set\n    // nothing\n    return $this->first ?? $this->second;\n}",
        );
    }

    #[test]
    fn skips_a_comment_inside_a_condition() {
        let source = "<?php\nfunction run()\n{\n    if ($this->first !== /* unset */ null) {\n        return $this->first;\n    }\n    if ($this->second !== null) {\n        return $this->second;\n    }\n    return null;\n}";
        check(source, source);
    }

    #[test]
    fn skips_a_function_returning_by_reference() {
        let source = format!("<?php\nfunction &run()\n{{\n{TWO_GUARDS}    return null;\n}}");
        check(&source, &source);
    }
}
