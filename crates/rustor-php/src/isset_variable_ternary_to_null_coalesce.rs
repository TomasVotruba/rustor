//! Rewrites an `isset()` ternary over a variable, property or static property fetch into the
//! null coalescing operator `??` (requires PHP 7.0+). A ternary testing any
//! expression against null - `=== null`, `!== null` or is_null() - collapses
//! the same way, as Rector's TernaryToNullCoalescingRector does.

use std::collections::HashMap;

use php_parser::ast::{Arena, ExprBinaryCoalesce, ExprTernary, IntoNode, Node};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::node_id;
use rustor_base::rule::internal::tokens::{self, Trivia};
use rustor_base::rule::internal::{funccall, issetcoalesce, localcallee, nodewalk, reprint, sideeffect};

/// Replaces the variable or property `isset()` ternary with `??`.
#[derive(Default)]
pub struct IssetVariableTernaryToNullCoalesce {
    php_version: Option<Version>,
}

impl IssetVariableTernaryToNullCoalesce {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_version(php_version: Version) -> Self {
        IssetVariableTernaryToNullCoalesce {
            php_version: Some(php_version),
        }
    }
}

impl Rule for IssetVariableTernaryToNullCoalesce {
    fn name(&self) -> &'static str {
        "isset-variable-ternary-to-null-coalesce"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["isset", "null"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        let arena = context.arena;
        let statement_indents = ternary_statement_indents(root);
        let mut changed = false;
        nodewalk::replace(root, &mut |node| {
            let mut coalesce = issetcoalesce::convert(arena, node, &is_variable_or_property)
                .or_else(|| null_check_coalesce(arena, node, &statement_indents))?;
            reprint_operations(arena, &mut coalesce);
            changed = true;
            Some(coalesce)
        });
        changed
    }
}

/// The operand a ternary this rule collapses keeps on the left of `??`.
pub fn kept_operand<'n, 'a>(node: &'n Node<'a>) -> Option<&'n Node<'a>> {
    let Node::ExprTernary(ternary) = node else {
        return None;
    };
    if issetcoalesce::convertible(node, &is_variable_or_property) {
        return ternary.if_true.as_ref();
    }
    if collapsible(ternary)? {
        ternary.if_false.as_ref()
    } else {
        ternary.if_true.as_ref()
    }
}

/// Whether the ternary tests its operand with `is_null()` rather than a comparison or isset().
pub fn tests_with_is_null(node: &Node<'_>) -> bool {
    let Node::ExprTernary(ternary) = node else {
        return false;
    };
    match ternary.cond.as_ref().map(unwrap_brackets) {
        Some(Node::ExprBooleanNot(negation)) => negation.expr.as_ref().and_then(is_null_call).is_some(),
        Some(cond) => is_null_call(cond).is_some(),
        None => false,
    }
}

/// The `??` a ternary this rule collapses becomes, for a caller folding it further.
pub fn to_coalesce<'a>(arena: &'a Arena, node: &mut Node<'a>) -> Option<Node<'a>> {
    issetcoalesce::convert(arena, node, &is_variable_or_property)
        .or_else(|| null_check_coalesce(arena, node, &HashMap::new()))
}

/// Lays out the operations the new `??` takes as operands anew, as Rector's printer does, with the ones inside them.
fn reprint_operations<'a>(arena: &'a Arena, coalesce: &mut Node<'a>) {
    let Node::ExprBinaryCoalesce(coalesce) = coalesce else {
        return;
    };
    for operand in [&mut coalesce.left, &mut coalesce.right].into_iter().flatten() {
        reprint_operation(arena, operand);
    }
}

/// Lays out an operation anew, inside the parentheses around it, which stay.
fn reprint_operation<'a>(arena: &'a Arena, operand: &mut Node<'a>) {
    if let Node::ExprBrackets(brackets) = operand {
        if let Some(inner) = brackets.expr.as_mut() {
            reprint_operation(arena, inner);
        }
        return;
    }
    if reprint::binary_precedence(operand).is_none() {
        return;
    }
    let trivia = nodewalk::leading_token(operand).and_then(|token| token.free_floating);
    reprint::reprint_binary(arena, operand, reprint::MAX_PRECEDENCE);
    nodewalk::set_leading_trivia(arena, operand, trivia);
}

/// The indentation of the innermost statement holding each ternary, by
/// address: the level Rector reprints a moved operand at.
fn ternary_statement_indents(root: &Node<'_>) -> HashMap<usize, String> {
    let mut indents = HashMap::new();
    nodewalk::inspect(root, &mut |node| {
        if matches!(node, Node::ExprTernary(_)) || !is_statement(node) {
            return true;
        }
        let indent = nodewalk::indentation(node);
        if indent.is_empty() {
            return true;
        }
        nodewalk::inspect(node, &mut |child| {
            if matches!(child, Node::ExprTernary(_)) {
                indents.insert(node_id(child), indent.clone());
            }
            true
        });
        true
    });
    indents
}

fn is_statement(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::StmtExpression(_)
            | Node::StmtReturn(_)
            | Node::StmtEcho(_)
            | Node::StmtIf(_)
            | Node::StmtElseIf(_)
            | Node::StmtWhile(_)
            | Node::StmtFor(_)
            | Node::StmtForeach(_)
            | Node::StmtSwitch(_)
            | Node::StmtCase(_)
            | Node::StmtThrow(_)
            | Node::StmtGlobal(_)
            | Node::StmtStatic(_)
            | Node::StmtUnset(_)
            | Node::StmtPropertyList(_)
            | Node::StmtClassConstList(_)
            | Node::StmtConstList(_)
    )
}

/// Whether the tested expression is outermost a variable, a property or a static property fetch. `isset($this)` is false
/// in a closure called without an object, where `$this ?? ...` throws an Error.
fn is_variable_or_property(tested: &Node<'_>) -> bool {
    matches!(
        tested,
        Node::ExprVariable(_) | Node::ExprPropertyFetch(_) | Node::ExprStaticPropertyFetch(_)
    ) && !localcallee::is_this(Some(tested))
}

/// The `$x ?? fallback` a null-check ternary collapses to: `$x === null ?
/// fallback : $x`, `$x !== null ? $x : fallback`, either with null written
/// first, and `is_null($x) ? fallback : $x` or `!is_null($x) ? $x : fallback`.
fn null_check_coalesce<'a>(
    arena: &'a Arena,
    node: &mut Node<'a>,
    statement_indents: &HashMap<usize, String>,
) -> Option<Node<'a>> {
    let statement_indent = statement_indents.get(&node_id(node));
    let Node::ExprTernary(ternary) = node else {
        return None;
    };
    let is_null = collapsible(ternary)?;
    let cond = ternary.cond.take()?;
    let (mut kept, fallback) = if is_null {
        (ternary.if_false.take()?, ternary.if_true.take()?)
    } else {
        (ternary.if_true.take()?, ternary.if_false.take()?)
    };

    // a kept operand written on a line of its own moves up to the ternary's
    // line, so its further lines shift by the difference, as Rector reprints it
    let mut kept_line_indent = nodewalk::indentation(&kept);
    if kept_line_indent.is_empty() {
        let separator = if is_null {
            ternary.colon_tkn
        } else {
            ternary.question_tkn
        };
        kept_line_indent = trivia_indentation(separator.and_then(|separator| separator.free_floating));
    }
    if let Some(statement_indent) = statement_indent
        && !kept_line_indent.is_empty()
    {
        nodewalk::reindent(arena, &mut kept, &kept_line_indent, statement_indent);
    }

    // the ternary's leading trivia hangs on the dropped condition
    funccall::adopt_leading_trivia(arena, &mut kept, &cond);

    // Rector prints the new operator on the line of its left operand
    let mut operator_trivia = ternary.question_tkn.and_then(|question| question.free_floating);
    if tokens::whitespace_only(operator_trivia) {
        operator_trivia = tokens::whitespace(arena, " ");
    }
    let operator = tokens::with_trivia(arena, tokens::token(arena, TokenId::T_COALESCE, "??"), operator_trivia);

    Some(
        ExprBinaryCoalesce {
            left: Some(kept),
            op_tkn: Some(operator),
            right: Some(fallback),
            ..Default::default()
        }
        .node(arena),
    )
}

/// Whether the ternary is a null check collapsing to `??`, with whether its
/// condition holds when the value is null.
fn collapsible(ternary: &ExprTernary<'_>) -> Option<bool> {
    let (if_true, if_false) = (ternary.if_true.as_ref()?, ternary.if_false.as_ref()?);
    let cond = ternary.cond.as_ref()?;
    let (tested, is_null) = null_check(unwrap_brackets(cond))?;
    let (kept, fallback) = if is_null {
        (if_false, if_true)
    } else {
        (if_true, if_false)
    };
    if !same_as_tested(kept, tested) || !binds_as_coalesce_operand(fallback) || changes_on_each_run(kept) {
        return None;
    }
    if !nodewalk::comment_text(cond).is_empty()
        || !nodewalk::comment_text(kept).is_empty()
        || !nodewalk::token_comments(ternary.question_tkn).is_empty()
        || !nodewalk::token_comments(ternary.colon_tkn).is_empty()
    {
        return None;
    }
    Some(is_null)
}

/// Whether the expression holds `++`, `--` or a compound assignment: the ternary runs it twice, `??` only once.
fn changes_on_each_run(expr: &Node<'_>) -> bool {
    let mut found = false;
    nodewalk::inspect(expr, &mut |node| {
        found |= sideeffect::is_write(node) && !matches!(node, Node::ExprAssign(_) | Node::ExprAssignReference(_));
        !found
    });
    found
}

/// The expression a condition tests against null, with whether it holds when
/// the value is null.
fn null_check<'t, 'a>(cond: &'t Node<'a>) -> Option<(&'t Node<'a>, bool)> {
    match cond {
        Node::ExprBinaryIdentical(comparison) => Some((
            compared_with_null(comparison.left.as_ref()?, comparison.right.as_ref()?)?,
            true,
        )),
        Node::ExprBinaryNotIdentical(comparison) => Some((
            compared_with_null(comparison.left.as_ref()?, comparison.right.as_ref()?)?,
            false,
        )),
        Node::ExprBooleanNot(negation) => Some((is_null_call(negation.expr.as_ref()?)?, false)),
        _ => Some((is_null_call(cond)?, true)),
    }
}

fn compared_with_null<'t, 'a>(left: &'t Node<'a>, right: &'t Node<'a>) -> Option<&'t Node<'a>> {
    let (left, right) = if funccall::is_constant(left, "null") {
        (right, left)
    } else {
        (left, right)
    };
    funccall::is_constant(right, "null").then_some(left)
}

fn is_null_call<'t, 'a>(expr: &'t Node<'a>) -> Option<&'t Node<'a>> {
    let call = funccall::named(expr, "is_null", 1)?;
    match call.args.as_deref()?.first()? {
        Node::Argument(argument) => argument.expr.as_ref(),
        _ => None,
    }
}

/// Whether the kept branch is the tested value written again; one binding
/// looser than `??` has to sit in parentheses.
fn same_as_tested(kept: &Node<'_>, tested: &Node<'_>) -> bool {
    let tested_text = nodewalk::token_text(unwrap_brackets(tested));
    if let Node::ExprBrackets(brackets) = kept {
        return brackets
            .expr
            .as_ref()
            .is_some_and(|inner| nodewalk::token_text(inner) == tested_text);
    }
    binds_as_coalesce_operand(kept) && nodewalk::token_text(kept) == tested_text
}

/// The indentation after the last line break of the trivia, or "" when it holds none.
fn trivia_indentation(trivia: Trivia<'_>) -> String {
    let mut bytes = Vec::new();
    for each in trivia.unwrap_or_default() {
        bytes.extend_from_slice(each.bytes());
    }
    let Some(newline) = bytes.iter().rposition(|&byte| byte == b'\n') else {
        return String::new();
    };
    let indent = &bytes[newline + 1..];
    if !indent.iter().all(|&byte| byte == b' ' || byte == b'\t') {
        return String::new();
    }
    String::from_utf8_lossy(indent).into_owned()
}

fn unwrap_brackets<'t, 'a>(expr: &'t Node<'a>) -> &'t Node<'a> {
    match expr {
        Node::ExprBrackets(brackets) => brackets.expr.as_ref().unwrap_or(expr),
        _ => expr,
    }
}

/// Whether the expression reads the same as an operand of `??`: a ternary, an
/// assignment or a keyword operator binds looser and would need parentheses.
fn binds_as_coalesce_operand(expr: &Node<'_>) -> bool {
    !matches!(
        expr,
        Node::ExprTernary(_)
            | Node::ExprYield(_)
            | Node::ExprYieldFrom(_)
            | Node::ExprPrint(_)
            | Node::ExprBinaryLogicalAnd(_)
            | Node::ExprBinaryLogicalOr(_)
            | Node::ExprBinaryLogicalXor(_)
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
    )
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::IssetVariableTernaryToNullCoalesce;
    use rustor_base::testing::assert_rule;

    fn assert(source: &str, expected: &str) {
        assert_rule(&IssetVariableTernaryToNullCoalesce::new(), source, expected);
    }

    #[test]
    fn rewrites_a_variable_ternary() {
        assert(
            r#"<?php $value = isset($input) ? $input : 'default';"#,
            r#"<?php $value = $input ?? 'default';"#,
        );
    }

    #[test]
    fn rewrites_a_property_fetch_ternary() {
        assert(
            r#"<?php $value = isset($this->config) ? $this->config : [];"#,
            r#"<?php $value = $this->config ?? [];"#,
        );
    }

    #[test]
    fn reprints_an_operation_taken_as_fallback() {
        let cases = [
            ("isset($plural) ? $plural : $key.'s'", "$plural ?? $key . 's'"),
            ("is_null($plural) ? $key.'s' : $plural", "$plural ?? $key . 's'"),
            ("null === $plural ? $key.'s' : $plural", "$plural ?? $key . 's'"),
            ("$plural !== null ? $plural : $key.'s'", "$plural ?? $key . 's'"),
            (
                "null === $plural ? $key.'s'.'t' : $plural",
                "$plural ?? $key . 's' . 't'",
            ),
            ("null === $plural ? ($key.'s') : $plural", "$plural ?? ($key . 's')"),
            ("isset($plural) ? $plural : ($key.'s')", "$plural ?? ($key . 's')"),
            (
                "isset($plural) ? $plural : (isset($b) ? $b : $key.'s')",
                "$plural ?? $b ?? $key . 's'",
            ),
            ("null === $plural ? $key.(1+2) : $plural", "$plural ?? $key . (1 + 2)"),
            (
                "null === $plural ? $key.foo(1+2) : $plural",
                "$plural ?? $key . foo(1+2)",
            ),
            (
                "null === $plural\n    ? $key.'s'\n    : $plural",
                "$plural ?? $key . 's'",
            ),
            (
                "null === $plural ? ($x ? 1 : 2).'s' : $plural",
                "$plural ?? ($x ? 1 : 2) . 's'",
            ),
            ("null === $plural ? foo( $key ) : $plural", "$plural ?? foo( $key )"),
        ];
        for (ternary, coalesce) in cases {
            assert(&format!("<?php $a = {ternary};"), &format!("<?php $a = {coalesce};"));
        }
    }

    #[test]
    fn flattens_a_chained_variable_ternary() {
        assert(
            r#"<?php $value = isset($first) ? $first : (isset($second) ? $second : null);"#,
            r#"<?php $value = $first ?? $second ?? null;"#,
        );
    }

    #[test]
    fn flattens_a_chained_property_fetch_ternary() {
        assert(
            r#"<?php $value = isset($this->a) ? $this->a : (isset($this->b) ? $this->b : null);"#,
            r#"<?php $value = $this->a ?? $this->b ?? null;"#,
        );
    }

    #[test]
    fn rewrites_a_nested_property_fetch_ternary() {
        assert(
            r#"<?php $value = isset($this->config->host) ? $this->config->host : 'localhost';"#,
            r#"<?php $value = $this->config->host ?? 'localhost';"#,
        );
    }

    #[test]
    fn rewrites_a_dynamic_property_fetch_ternary() {
        assert(
            "<?php return isset($params->{$name}) ? $params->{$name} : $defaultValue;",
            "<?php return $params->{$name} ?? $defaultValue;",
        );
        assert(
            "<?php return isset($params->$name) ? $params->$name : $defaultValue;",
            "<?php return $params->$name ?? $defaultValue;",
        );
        let source = "<?php return isset($params->{next_name()}) ? $params->{next_name()} : 1;";
        assert(source, source);
    }

    #[test]
    fn rewrites_a_static_property_fetch_ternary() {
        assert(
            "<?php return isset(static::$params) ? static::$params : [];",
            "<?php return static::$params ?? [];",
        );
        assert(
            "<?php return isset(self::$params) ? self::$params : [];",
            "<?php return self::$params ?? [];",
        );
    }

    #[test]
    fn rewrites_inside_an_argument() {
        assert(
            r#"<?php run(isset($value) ? $value : 'fallback');"#,
            r#"<?php run($value ?? 'fallback');"#,
        );
    }

    #[test]
    fn leaves_an_isset_this_ternary_untouched() {
        assert(
            r#"<?php $fn = function () { return isset($this) ? $this : new self(); };"#,
            r#"<?php $fn = function () { return isset($this) ? $this : new self(); };"#,
        );
        assert(
            r#"<?php $fn = function () { return isset($this) ? ($this) : new self(); };"#,
            r#"<?php $fn = function () { return isset($this) ? ($this) : new self(); };"#,
        );
    }

    #[test]
    fn leaves_an_array_subscript_ternary_untouched() {
        assert(
            r#"<?php $name = isset($row['name']) ? $row['name'] : 'anonymous';"#,
            r#"<?php $name = isset($row['name']) ? $row['name'] : 'anonymous';"#,
        );
    }

    #[test]
    fn leaves_a_property_subscript_ternary_untouched() {
        assert(
            r#"<?php $value = isset($this->config['db']) ? $this->config['db'] : [];"#,
            r#"<?php $value = isset($this->config['db']) ? $this->config['db'] : [];"#,
        );
    }

    #[test]
    fn leaves_a_differing_returned_expression_untouched() {
        assert(
            r#"<?php $value = isset($first) ? $second : 'default';"#,
            r#"<?php $value = isset($first) ? $second : 'default';"#,
        );
    }

    #[test]
    fn leaves_a_multi_variable_isset_untouched() {
        assert(
            r#"<?php $value = isset($a, $b) ? $a : 'default';"#,
            r#"<?php $value = isset($a, $b) ? $a : 'default';"#,
        );
    }

    #[test]
    fn leaves_a_negated_isset_untouched() {
        assert(
            r#"<?php $value = ! isset($input) ? 'default' : $input;"#,
            r#"<?php $value = ! isset($input) ? 'default' : $input;"#,
        );
    }

    #[test]
    fn leaves_a_short_ternary_untouched() {
        assert(
            r#"<?php $value = $input ?: 'default';"#,
            r#"<?php $value = $input ?: 'default';"#,
        );
    }

    #[test]
    fn leaves_an_empty_check_untouched() {
        assert(
            r#"<?php $value = empty($input) ? 'default' : $input;"#,
            r#"<?php $value = empty($input) ? 'default' : $input;"#,
        );
    }

    #[test]
    fn rewrites_an_identical_to_null_ternary() {
        assert(
            r#"<?php $value = $input === null ? 'default' : $input;"#,
            r#"<?php $value = $input ?? 'default';"#,
        );
    }

    #[test]
    fn rewrites_a_yoda_not_identical_to_null_ternary() {
        assert(
            r#"<?php $value = null !== $input ? $input : 'default';"#,
            r#"<?php $value = $input ?? 'default';"#,
        );
    }

    #[test]
    fn rewrites_a_parenthesized_condition() {
        assert(
            r#"<?php $value = ($input !== null) ? $input : ($flag ? 'yes' : 'no');"#,
            r#"<?php $value = $input ?? ($flag ? 'yes' : 'no');"#,
        );
    }

    #[test]
    fn rewrites_an_is_null_ternary() {
        assert(
            r#"<?php $value = is_null($input) ? 'default' : $input;"#,
            r#"<?php $value = $input ?? 'default';"#,
        );
    }

    #[test]
    fn rewrites_a_negated_is_null_ternary() {
        assert(
            r#"<?php $value = !is_null($input) ? $input : 'default';"#,
            r#"<?php $value = $input ?? 'default';"#,
        );
    }

    #[test]
    fn rewrites_a_parenthesized_copy_into_a_variable() {
        assert(
            r#"<?php $value = is_null($copy = $input) ? 'default' : ($copy = $input);"#,
            r#"<?php $value = ($copy = $input) ?? 'default';"#,
        );
    }

    #[test]
    fn leaves_an_unparenthesized_copy_into_a_variable_untouched() {
        assert(
            r#"<?php $value = !is_null($copy = $input) ? $copy = $input : 'default';"#,
            r#"<?php $value = !is_null($copy = $input) ? $copy = $input : 'default';"#,
        );
    }

    #[test]
    fn rewrites_a_null_checked_property_fetch() {
        assert(
            r#"<?php $value = $this->input === null ? 'default' : $this->input;"#,
            r#"<?php $value = $this->input ?? 'default';"#,
        );
    }

    #[test]
    fn rewrites_a_null_checked_call() {
        assert(
            r#"<?php $value = input() === null ? 'default' : input();"#,
            r#"<?php $value = input() ?? 'default';"#,
        );
    }

    #[test]
    fn leaves_a_value_changed_on_each_run_untouched() {
        for source in [
            "<?php $value = isset($items[$index++]) ? $items[$index++] : null;",
            "<?php $value = $items[++$index] === null ? 'default' : $items[++$index];",
            "<?php $value = $items[$index--] !== null ? $items[$index--] : 'default';",
            "<?php $value = is_null($items[$index += 2]) ? 'default' : $items[$index += 2];",
        ] {
            assert(source, source);
        }
    }

    #[test]
    fn leaves_a_loose_null_comparison_untouched() {
        assert(
            r#"<?php $value = $input == null ? 'default' : $input;"#,
            r#"<?php $value = $input == null ? 'default' : $input;"#,
        );
    }

    #[test]
    fn leaves_a_null_check_returning_the_variable_on_null_untouched() {
        assert(
            r#"<?php $value = $input === null ? $input : 'default';"#,
            r#"<?php $value = $input === null ? $input : 'default';"#,
        );
    }

    #[test]
    fn leaves_an_unparenthesized_ternary_fallback_untouched() {
        assert(
            r#"<?php $value = $input === null ? $flag ? 'yes' : 'no' : $input;"#,
            r#"<?php $value = $input === null ? $flag ? 'yes' : 'no' : $input;"#,
        );
    }

    #[test]
    fn leaves_a_namespaced_is_null_untouched() {
        assert(
            r#"<?php $value = Some\is_null($input) ? 'default' : $input;"#,
            r#"<?php $value = Some\is_null($input) ? 'default' : $input;"#,
        );
    }

    #[test]
    fn leaves_a_null_check_carrying_a_comment_untouched() {
        assert(
            r#"<?php $value = $input /* maybe */ === null ? 'default' : $input;"#,
            r#"<?php $value = $input /* maybe */ === null ? 'default' : $input;"#,
        );
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php $value = isset($input) ? $input : 'default';";
        assert_rule(
            &IssetVariableTernaryToNullCoalesce::with_version(Version::new(5, 6)),
            source,
            source,
        );
    }
}
