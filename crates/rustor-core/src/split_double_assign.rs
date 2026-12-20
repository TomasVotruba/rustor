//! Splits a chained assignment statement into one assignment per variable, so
//! `$one = $two = 1;` becomes `$one = 1; $two = 1;`.

use php_parser::ast::{Arena, ExprAssign, IntoNode, Node, StmtExpression, Vec};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::{
    clone, comment_text, indentation, inspect, leading_token, rewrite_statements, set_leading_trivia, token_comments,
};
use rustor_base::rule::internal::{blankline, tokens};

/// Splits chained assignments to variables and properties. A literal value is
/// repeated on each line; a value holding a call or another side effect runs
/// once into the first target and the rest copy that target. Any other value,
/// or an array offset target, is left alone.
pub struct SplitDoubleAssign;

impl Rule for SplitDoubleAssign {
    fn name(&self) -> &'static str {
        "split-double-assign"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        rewrite_statements(root, &mut |statements| {
            if !statements.iter().any(|statement| splittable(statement).is_some()) {
                return;
            }
            changed = true;
            let all = std::mem::replace(statements, Vec::new_in(arena));
            // Rector prints the split assigns on the next line after the statement before. A split that opens
            // the list keeps its gap, the statement after it loses its own.
            let mut opening = true;
            for (index, mut statement) in all.into_iter().enumerate() {
                let split = splittable(&statement);
                if index > 0 && (opening || split.is_some()) {
                    blankline::collapse_before(arena, &mut statement);
                }
                opening &= split.is_some();
                match split {
                    Some(has_side_effect) => {
                        statements.extend(split_statement(arena, &mut statement, has_side_effect));
                    }
                    None => statements.push(statement),
                }
            }
        });
        changed
    }
}

/// Whether a statement is a chained assignment this rule can split safely,
/// and if so whether its value has a side effect.
fn splittable(statement: &Node<'_>) -> Option<bool> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let Some(Node::ExprAssign(first)) = &expression.expr else {
        return None;
    };
    let Some(Node::ExprAssign(_)) = &first.expr else {
        return None;
    };
    let mut value = &first.expr;
    if !is_target(first.var.as_ref()) {
        return None;
    }
    while let Some(Node::ExprAssign(inner)) = value {
        if !is_target(inner.var.as_ref()) {
            return None;
        }
        value = &inner.expr;
    }
    let value = value.as_ref()?;
    let has_side_effect = has_side_effect(value);
    if !has_side_effect && !is_literal(value) {
        return None;
    }
    // only the leading comments are kept, on the first statement
    if comment_text(statement) != token_comments(leading_token(statement)) {
        return None;
    }
    Some(has_side_effect)
}

/// The statements replacing one chained assignment statement.
fn split_statement<'a>(arena: &'a Arena, statement: &mut Node<'a>, has_side_effect: bool) -> std::vec::Vec<Node<'a>> {
    let line_start = format!("\n{}", indentation(statement));
    let Node::StmtExpression(expression) = statement else {
        return std::vec::Vec::new();
    };
    let original_semicolon = expression.semi_colon_tkn;
    let Some(Node::ExprAssign(first)) = &mut expression.expr else {
        return std::vec::Vec::new();
    };

    let mut assigns = std::vec::Vec::new();
    let mut value = first.expr.take();
    while let Some(Node::ExprAssign(inner)) = &mut value {
        let rest = inner.expr.take();
        assigns.push(value.take());
        value = rest;
    }
    first.expr = value;
    space_operator(arena, first);

    let mut copies = std::vec::Vec::with_capacity(assigns.len());
    for _ in &assigns {
        let copy = if has_side_effect {
            first.var.as_ref().map(|variable| {
                let mut copied = clone(arena, variable);
                set_leading_trivia(arena, &mut copied, tokens::whitespace(arena, " "));
                copied
            })
        } else {
            first.expr.as_ref().map(|value| clone(arena, value))
        };
        copies.push(copy);
    }

    expression.semi_colon_tkn = Some(tokens::char_token(arena, b';'));
    let mut split = std::vec::Vec::with_capacity(assigns.len() + 1);
    let original = std::mem::replace(statement, StmtExpression::default().node(arena));
    split.push(original);
    for (mut assign, copy) in assigns.into_iter().flatten().zip(copies) {
        if let Node::ExprAssign(inner) = &mut assign {
            if let Some(variable) = inner.var.as_mut() {
                set_leading_trivia(arena, variable, tokens::whitespace(arena, &line_start));
            }
            inner.expr = copy;
            space_operator(arena, inner);
        }
        split.push(
            StmtExpression {
                expr: Some(assign),
                semi_colon_tkn: Some(tokens::char_token(arena, b';')),
                ..Default::default()
            }
            .node(arena),
        );
    }
    if let Some(Node::StmtExpression(last)) = split.last_mut() {
        last.semi_colon_tkn = original_semicolon;
    }
    split
}

/// Puts one space on both sides of the `=`, also when the chain was written over several lines.
fn space_operator<'a>(arena: &'a Arena, assign: &mut ExprAssign<'a>) {
    let space = tokens::whitespace(arena, " ");
    assign.equal_tkn = assign.equal_tkn.map(|equal| tokens::with_trivia(arena, equal, space));
    if let Some(value) = assign.expr.as_mut() {
        set_leading_trivia(arena, value, space);
    }
}

/// Accepts `$name` and property fetches, rejecting `$this`, variable
/// variables and array offsets.
fn is_target(node: Option<&Node<'_>>) -> bool {
    match node {
        Some(Node::ExprVariable(variable)) => {
            matches!(&variable.name, Some(Node::Identifier(identifier)) if identifier.value != Some(b"$this"))
        }
        Some(Node::ExprPropertyFetch(_) | Node::ExprStaticPropertyFetch(_)) => true,
        _ => false,
    }
}

/// Whether the value holds, at any depth, a call, a write or a construct that must not run twice.
pub(crate) fn has_side_effect(node: &Node<'_>) -> bool {
    let mut found = false;
    inspect(node, &mut |child| {
        found |= matches!(
            child,
            Node::ExprFunctionCall(_)
                | Node::ExprMethodCall(_)
                | Node::ExprNullsafeMethodCall(_)
                | Node::ExprStaticCall(_)
                | Node::ExprNew(_)
                | Node::ExprClone(_)
                | Node::ExprAssign(_)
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
                | Node::ExprAssignReference(_)
                | Node::ExprAssignShiftLeft(_)
                | Node::ExprAssignShiftRight(_)
                | Node::ExprPreInc(_)
                | Node::ExprPreDec(_)
                | Node::ExprPostInc(_)
                | Node::ExprPostDec(_)
                | Node::ExprYield(_)
                | Node::ExprYieldFrom(_)
                | Node::ExprInclude(_)
                | Node::ExprIncludeOnce(_)
                | Node::ExprRequire(_)
                | Node::ExprRequireOnce(_)
                | Node::ExprEval(_)
                | Node::ExprPrint(_)
                | Node::ExprShellExec(_)
        );
        !found
    });
    found
}

/// Accepts values that read no variable and evaluate the same each time.
/// `__LINE__` and the other magic constants are left out, as their value
/// depends on where they sit.
fn is_literal(node: &Node<'_>) -> bool {
    match node {
        Node::ScalarLnumber(_) | Node::ScalarDnumber(_) | Node::ScalarString(_) | Node::ExprConstFetch(_) => true,
        Node::ExprClassConstFetch(fetch) => is_name(fetch.class.as_ref()),
        Node::ExprUnaryMinus(unary) => unary.expr.as_ref().is_some_and(is_literal),
        Node::ExprUnaryPlus(unary) => unary.expr.as_ref().is_some_and(is_literal),
        Node::ExprArray(array) => array.items.iter().flatten().all(|item| {
            let Node::ExprArrayItem(item) = item else {
                return false;
            };
            item.ampersand_tkn.is_none()
                && item.ellipsis_tkn.is_none()
                && item.key.as_ref().is_none_or(is_literal)
                && item.val.as_ref().is_none_or(is_literal)
        }),
        _ => false,
    }
}

fn is_name(node: Option<&Node<'_>>) -> bool {
    matches!(
        node,
        Some(Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_))
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn repeats_a_literal_on_each_line() {
        assert_rule(
            &SplitDoubleAssign,
            "<?php\nfunction run()\n{\n    $one = $two = 1;\n}\n",
            "<?php\nfunction run()\n{\n    $one = 1;\n    $two = 1;\n}\n",
        );
    }

    #[test]
    fn drops_the_blank_line_before_the_split() {
        assert_rule(
            &SplitDoubleAssign,
            "<?php\nfunction run()\n{\n    echo 1;\n\n    $one = $two = 1;\n\n    echo 2;\n}\n",
            "<?php\nfunction run()\n{\n    echo 1;\n    $one = 1;\n    $two = 1;\n\n    echo 2;\n}\n",
        );
    }

    #[test]
    fn drops_the_blank_line_after_a_split_opening_the_list() {
        assert_rule(
            &SplitDoubleAssign,
            "<?php\nfunction run()\n{\n    $one = $two = 1;\n\n    echo 2;\n\n    echo 3;\n}\n",
            "<?php\nfunction run()\n{\n    $one = 1;\n    $two = 1;\n    echo 2;\n\n    echo 3;\n}\n",
        );
    }

    #[test]
    fn joins_a_chain_written_over_several_lines() {
        assert_rule(
            &SplitDoubleAssign,
            "<?php\n$one\n    = $two\n    = null;\n",
            "<?php\n$one = null;\n$two = null;\n",
        );
    }

    #[test]
    fn splits_a_longer_chain() {
        assert_rule(
            &SplitDoubleAssign,
            "<?php\n$foo = $bar = $hello = $world = '';\n",
            "<?php\n$foo = '';\n$bar = '';\n$hello = '';\n$world = '';\n",
        );
    }

    #[test]
    fn calls_once_and_copies_the_first_variable() {
        assert_rule(
            &SplitDoubleAssign,
            "<?php\nfunction run()\n{\n    $one = $two = $three = $this->execute();\n    $anotherOne = $anotherTwo = new \\stdClass;\n}\n",
            "<?php\nfunction run()\n{\n    $one = $this->execute();\n    $two = $one;\n    $three = $one;\n    $anotherOne = new \\stdClass;\n    $anotherTwo = $anotherOne;\n}\n",
        );
    }

    #[test]
    fn keeps_the_leading_comment_on_the_first_statement() {
        assert_rule(
            &SplitDoubleAssign,
            "<?php\nfunction run()\n{\n\t// some comment\n\t$one = $two = [1, 'a' => null];\n}\n",
            "<?php\nfunction run()\n{\n\t// some comment\n\t$one = [1, 'a' => null];\n\t$two = [1, 'a' => null];\n}\n",
        );
    }

    #[test]
    fn keeps_the_closing_tag_on_the_last_statement() {
        assert_rule(
            &SplitDoubleAssign,
            "<?php\n$one = $two = 1;\n?>\n",
            "<?php\n$one = 1;\n$two = 1;\n?>\n",
        );
    }

    #[test]
    fn skips_an_array_dim_fetch_target() {
        let source = "<?php\n$vouchers[] = $voucher = new stdClass;\n";
        assert_rule(&SplitDoubleAssign, source, source);
    }

    #[test]
    fn splits_a_property_target() {
        assert_rule(
            &SplitDoubleAssign,
            "<?php\nfunction run(array $input)\n{\n    $this->input = $input = new GraphInput($input);\n    self::$one = $two = 1;\n}\n",
            "<?php\nfunction run(array $input)\n{\n    $this->input = new GraphInput($input);\n    $input = $this->input;\n    self::$one = 1;\n    $two = 1;\n}\n",
        );
    }

    #[test]
    fn skips_a_value_that_is_not_a_literal_or_a_call() {
        let source = "<?php\n$one = $two = $one + 1;\n$one = $two = $three;\n$one = $two = __LINE__;\n";
        assert_rule(&SplitDoubleAssign, source, source);
    }

    #[test]
    fn runs_a_value_holding_a_side_effect_once() {
        assert_rule(
            &SplitDoubleAssign,
            "<?php\nfunction run()\n{\n    $src = $file = $dir . uniqid() . '.png';\n    $declared = $mapped = $isObject ? $target : $class->newInstance();\n    $first = $second = $i++;\n    $cloned = $same = clone $target;\n}\n",
            "<?php\nfunction run()\n{\n    $src = $dir . uniqid() . '.png';\n    $file = $src;\n    $declared = $isObject ? $target : $class->newInstance();\n    $mapped = $declared;\n    $first = $i++;\n    $second = $first;\n    $cloned = clone $target;\n    $same = $cloned;\n}\n",
        );
    }

    #[test]
    fn skips_destructuring() {
        let source = "<?php\n[$a, $b] = $direct = explode(',', $value);\nlist($c, $d) = $listed = $condition ? explode(',', $value) : [];\n$first = [$e, $f] = explode(',', $value);\n";
        assert_rule(&SplitDoubleAssign, source, source);
    }

    #[test]
    fn skips_an_assignment_that_is_not_a_statement() {
        let source = "<?php\nif ($one = $two = 1) {\n}\n";
        assert_rule(&SplitDoubleAssign, source, source);
    }

    #[test]
    fn skips_a_comment_inside_the_chain() {
        let source = "<?php\n$one = /* keep */ $two = 1;\n";
        assert_rule(&SplitDoubleAssign, source, source);
    }
}
