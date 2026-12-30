//! Splits a chained assignment statement into one assignment per variable, so
//! `$one = $two = 1;` becomes `$one = 1; $two = 1;`.

use php_parser::ast::{Arena, ExprAssign, IntoNode, Node, StmtExpression, Vec};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk::{
    clone, comment_text, indentation, inspect, leading_token, rewrite_statements, set_leading_trivia, token_comments,
    token_text,
};
use rustor_base::rule::internal::sideeffect::has_side_effect;
use rustor_base::rule::internal::{blankline, tokens};

/// Splits chained assignments to variables and properties. The value is
/// repeated on each line until it holds a call or another side effect, or reads
/// the target just assigned: from there on, the next target copies that target.
/// An array offset target, or a target reading one assigned before it, is left alone.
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
                    Some(sources) => {
                        statements.extend(split_statement(arena, &mut statement, &sources));
                    }
                    None => statements.push(statement),
                }
            }
        });
        changed
    }
}

/// Whether a statement is a chained assignment this rule can split safely, and if so
/// what each target after the first is assigned: the value (`None`) or an earlier target.
fn splittable(statement: &Node<'_>) -> Option<std::vec::Vec<Option<usize>>> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let Some(Node::ExprAssign(first)) = &expression.expr else {
        return None;
    };
    let Some(Node::ExprAssign(_)) = &first.expr else {
        return None;
    };
    let mut targets = vec![first.var.as_ref()?];
    let mut value = &first.expr;
    while let Some(Node::ExprAssign(inner)) = value {
        targets.push(inner.var.as_ref()?);
        value = &inner.expr;
    }
    let value = value.as_ref()?;
    for (index, target) in targets.iter().enumerate() {
        if !is_target(Some(target)) {
            return None;
        }
        // the target would be resolved with the new value, e.g. `$last = $last->next = $item`
        if targets[..index].iter().any(|previous| reads(target, previous)) {
            return None;
        }
    }
    // only the leading comments are kept, on the first statement
    if comment_text(statement) != token_comments(leading_token(statement)) {
        return None;
    }
    let mut sources = std::vec::Vec::with_capacity(targets.len());
    let mut source = None;
    for (index, target) in targets.iter().enumerate() {
        sources.push(source);
        let assigned = source.map_or(value, |previous: usize| targets[previous]);
        if has_side_effect(assigned) || reads(assigned, target) {
            source = Some(index);
        }
    }
    sources.remove(0);
    Some(sources)
}

/// Whether `node` holds `target`: a variable of the same name, or the same written expression.
fn reads(node: &Node<'_>, target: &Node<'_>) -> bool {
    let name = match target {
        Node::ExprVariable(variable) => match &variable.name {
            Some(Node::Identifier(identifier)) => identifier.value,
            _ => None,
        },
        _ => None,
    };
    let text = name.is_none().then(|| token_text(target));
    let mut found = false;
    inspect(node, &mut |child| {
        found |= match (name, &text) {
            (Some(name), _) => matches!(
                child,
                Node::ExprVariable(variable)
                    if matches!(&variable.name, Some(Node::Identifier(identifier)) if identifier.value == Some(name))
            ),
            (None, Some(text)) => token_text(child) == *text,
            _ => false,
        };
        !found
    });
    found
}

/// The statements replacing one chained assignment statement.
fn split_statement<'a>(
    arena: &'a Arena,
    statement: &mut Node<'a>,
    sources: &[Option<usize>],
) -> std::vec::Vec<Node<'a>> {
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

    let copies: std::vec::Vec<_> = sources
        .iter()
        .map(|source| {
            let copied = match source {
                None => first.expr.as_ref(),
                Some(0) => first.var.as_ref(),
                Some(index) => match assigns.get(index - 1) {
                    Some(Some(Node::ExprAssign(inner))) => inner.var.as_ref(),
                    _ => None,
                },
            };
            copied.map(|node| clone(arena, node))
        })
        .collect();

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
    fn repeats_a_value_without_side_effect() {
        assert_rule(
            &SplitDoubleAssign,
            "<?php\n$one = $two = $three;\n$one = $two = $row['count'] + 1;\n",
            "<?php\n$one = $three;\n$two = $three;\n$one = $row['count'] + 1;\n$two = $row['count'] + 1;\n",
        );
    }

    #[test]
    fn copies_a_target_the_value_reads() {
        assert_rule(
            &SplitDoubleAssign,
            "<?php\nfunction run()\n{\n    $position = $copied = $position + $length;\n\n    $end = $length = $length + 1;\n    $this->total = $count = $this->total + $length;\n}\n",
            "<?php\nfunction run()\n{\n    $position = $position + $length;\n    $copied = $position;\n    $end = $length + 1;\n    $length = $length + 1;\n    $this->total = $this->total + $length;\n    $count = $this->total;\n}\n",
        );
    }

    #[test]
    fn skips_a_target_reading_an_earlier_target() {
        let source = "<?php\n$last = $last->next = $item;\n$last = $current = $last->next = $item;\n";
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
    fn creates_an_object_once() {
        assert_rule(
            &SplitDoubleAssign,
            "<?php\nfunction run()\n{\n    $this->access = $access = (object) ['allowed' => true];\n    $first = $second = [(object) []];\n    $third = $fourth = function () {};\n    $fifth = $sixth = fn () => 1;\n}\n",
            "<?php\nfunction run()\n{\n    $this->access = (object) ['allowed' => true];\n    $access = $this->access;\n    $first = [(object) []];\n    $second = $first;\n    $third = function () {};\n    $fourth = $third;\n    $fifth = fn () => 1;\n    $sixth = $fifth;\n}\n",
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
