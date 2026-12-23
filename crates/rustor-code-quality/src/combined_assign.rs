//! Folds an assignment that applies a binary operator to its own target into
//! the combined operator: `$value = $value + 5` becomes `$value += 5`. The
//! target must be side-effect free and written token for token the same on
//! both sides, so dropping its second evaluation is sound.

use php_parser::ast::{
    Arena, ExprAssignBitwiseAnd, ExprAssignBitwiseOr, ExprAssignBitwiseXor, ExprAssignConcat, ExprAssignDiv,
    ExprAssignMinus, ExprAssignMod, ExprAssignMul, ExprAssignPlus, ExprAssignPow, ExprAssignShiftLeft,
    ExprAssignShiftRight, IntoNode, Node,
};
use php_parser::token::{Token, TokenId};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::flow::{Atom, TypeMap};
use rustor_base::rule::internal::nodewalk::{
    comment_text, inspect, leading_token, replace, set_leading_trivia, token_text,
};
use rustor_base::rule::internal::sideeffect;
use rustor_base::rule::internal::tokens::{self, Trivia};

/// Folds `$x = $x <op> $y` into `$x <op>= $y`.
#[derive(Default)]
pub struct CombinedAssign;

impl CombinedAssign {
    pub fn new() -> Self {
        CombinedAssign
    }
}

impl Rule for CombinedAssign {
    fn name(&self) -> &'static str {
        "combined-assign"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        // only an offset target asks for types, which read the signatures the file declares
        let types = has_offset_target(root).then(|| context.file_types_alone(root));
        let mut changed = false;
        replace(root, &mut |node| {
            let combined = combine(context.arena, node, types.as_deref());
            changed |= combined.is_some();
            combined
        });
        changed
    }
}

/// Whether the file assigns to an array offset, the one target whose type matters.
fn has_offset_target(root: &Node<'_>) -> bool {
    let mut found = false;
    inspect(root, &mut |node| {
        found |= matches!(node, Node::ExprAssign(assign) if matches!(assign.var, Some(Node::ExprArrayDimFetch(_))));
        !found
    });
    found
}

/// Splits a binary operator that has a combined-assign form into its operands
/// and operator token.
macro_rules! binary_operands {
    ($expr:expr, $($variant:ident),*) => {
        match $expr {
            $(Node::$variant(binary) => Some((binary.left.as_ref(), binary.right.as_ref(), binary.op_tkn)),)*
            _ => None,
        }
    };
}

/// Builds the combined-assign node matching the binary operator, taking the
/// binary's right operand as the value.
macro_rules! combined_assign {
    ($arena:expr, $binary:expr, $target:expr, $equal:expr, $value:expr,
     $($variant:ident => $assign:ident, $id:ident;)*) => {
        match $binary {
            $(Node::$variant(binary) => Some(
                $assign {
                    var: Some($target),
                    equal_tkn: Some(tokens::with_value($arena, &Token { id: TokenId::$id, ..*$equal }, $value)),
                    expr: binary.right.take(),
                    ..Default::default()
                }
                .node($arena),
            ),)*
            _ => None,
        }
    };
}

fn operands<'t, 'a>(expr: &'t Node<'a>) -> Option<(Option<&'t Node<'a>>, Option<&'t Node<'a>>, Option<&'a Token<'a>>)> {
    binary_operands!(
        expr,
        ExprBinaryPlus,
        ExprBinaryMinus,
        ExprBinaryMul,
        ExprBinaryDiv,
        ExprBinaryMod,
        ExprBinaryPow,
        ExprBinaryConcat,
        ExprBinaryBitwiseAnd,
        ExprBinaryBitwiseOr,
        ExprBinaryBitwiseXor,
        ExprBinaryShiftLeft,
        ExprBinaryShiftRight
    )
}

/// The right operand of a binary operator that has a combined-assign form.
fn right_operand_mut<'t, 'a>(expr: &'t mut Node<'a>) -> Option<&'t mut Node<'a>> {
    match expr {
        Node::ExprBinaryPlus(binary) => binary.right.as_mut(),
        Node::ExprBinaryMinus(binary) => binary.right.as_mut(),
        Node::ExprBinaryMul(binary) => binary.right.as_mut(),
        Node::ExprBinaryDiv(binary) => binary.right.as_mut(),
        Node::ExprBinaryMod(binary) => binary.right.as_mut(),
        Node::ExprBinaryPow(binary) => binary.right.as_mut(),
        Node::ExprBinaryConcat(binary) => binary.right.as_mut(),
        Node::ExprBinaryBitwiseAnd(binary) => binary.right.as_mut(),
        Node::ExprBinaryBitwiseOr(binary) => binary.right.as_mut(),
        Node::ExprBinaryBitwiseXor(binary) => binary.right.as_mut(),
        Node::ExprBinaryShiftLeft(binary) => binary.right.as_mut(),
        Node::ExprBinaryShiftRight(binary) => binary.right.as_mut(),
        _ => None,
    }
}

fn combine<'a>(arena: &'a Arena, node: &mut Node<'a>, types: Option<&TypeMap>) -> Option<Node<'a>> {
    let Node::ExprAssign(assign) = node else {
        return None;
    };
    let expr = assign.expr.as_ref()?;
    let (left, _, operator) = operands(expr)?;
    let operator = operator.filter(|operator| !has_comment(operator))?;
    let left = left?;
    if !comment_text(left).is_empty() {
        return None;
    }
    let target = assign.var.as_ref()?;
    if !is_plain_target(target) || token_text(target) != token_text(left) {
        return None;
    }
    // PHP throws on a combined assign to a string offset, like `$bytes[0] &= "\x7F"`
    if let Node::ExprArrayDimFetch(fetch) = left {
        // bytes of a string are changed by bitwise operators, the type is often not known there
        let is_bitwise = matches!(
            expr,
            Node::ExprBinaryBitwiseAnd(_) | Node::ExprBinaryBitwiseOr(_) | Node::ExprBinaryBitwiseXor(_)
        );
        // Rector reads the `@var` of a property too, like PHPStan's getType()
        let is_string = |value: &Node<'a>| {
            types
                .and_then(|types| types.documented(value))
                .is_some_and(|known| known.is(&Atom::String))
        };
        if is_bitwise || fetch.var.as_ref().is_some_and(is_string) {
            return None;
        }
    }

    let value = format!("{}=", String::from_utf8_lossy(operator.bytes()));
    let equal = Token {
        id: TokenId::char(b'='),
        value: None,
        position: None,
        free_floating: single_space(arena, assign.equal_tkn.and_then(|equal| equal.free_floating)),
    };
    let target = assign.var.take()?;
    let mut binary = assign.expr.take()?;
    if let Some(right) = right_operand_mut(&mut binary) {
        let trivia = leading_token(right).and_then(|leading| leading.free_floating);
        set_leading_trivia(arena, right, single_space(arena, trivia));
    }
    combined_assign!(arena, &mut binary, target, &equal, &value,
        ExprBinaryPlus => ExprAssignPlus, T_PLUS_EQUAL;
        ExprBinaryMinus => ExprAssignMinus, T_MINUS_EQUAL;
        ExprBinaryMul => ExprAssignMul, T_MUL_EQUAL;
        ExprBinaryDiv => ExprAssignDiv, T_DIV_EQUAL;
        ExprBinaryMod => ExprAssignMod, T_MOD_EQUAL;
        ExprBinaryPow => ExprAssignPow, T_POW_EQUAL;
        ExprBinaryConcat => ExprAssignConcat, T_CONCAT_EQUAL;
        ExprBinaryBitwiseAnd => ExprAssignBitwiseAnd, T_AND_EQUAL;
        ExprBinaryBitwiseOr => ExprAssignBitwiseOr, T_OR_EQUAL;
        ExprBinaryBitwiseXor => ExprAssignBitwiseXor, T_XOR_EQUAL;
        ExprBinaryShiftLeft => ExprAssignShiftLeft, T_SL_EQUAL;
        ExprBinaryShiftRight => ExprAssignShiftRight, T_SR_EQUAL;
    )
}

/// The spacing around a combined operator: one space, as Rector prints it, unless a comment stands there.
fn single_space<'a>(arena: &'a Arena, trivia: Trivia<'a>) -> Trivia<'a> {
    if trivia.is_none() || tokens::whitespace_only(trivia) {
        return tokens::whitespace(arena, " ");
    }
    trivia
}

/// Whether evaluating an assignment target twice is the same as once. On top
/// of [`sideeffect::free`] it admits a static property fetch, like
/// `self::$count`, and a name spelled by a plain expression, like `$$name`.
fn is_plain_target(node: &Node<'_>) -> bool {
    match node {
        Node::ExprVariable(target) => match &target.name {
            Some(Node::Identifier(_)) => true,
            Some(name) => is_plain_target(name),
            None => sideeffect::free(node),
        },
        Node::ExprStaticPropertyFetch(target) => {
            let class_plain = match &target.class {
                Some(Node::Name(_) | Node::NameFullyQualified(_) | Node::Identifier(_)) => true,
                Some(class) => is_plain_target(class),
                None => false,
            };
            class_plain && target.prop.as_ref().is_some_and(is_plain_target)
        }
        Node::ExprArrayDimFetch(target) => {
            if target.dim.as_ref().is_some_and(|dim| !sideeffect::free(dim)) {
                return false;
            }
            target.var.as_ref().is_some_and(is_plain_target)
        }
        Node::ExprPropertyFetch(target) => {
            let prop_plain = match &target.prop {
                Some(Node::Identifier(_)) => true,
                Some(prop) => is_plain_target(prop),
                None => false,
            };
            prop_plain && target.var.as_ref().is_some_and(is_plain_target)
        }
        Node::ScalarEncapsed(target) => target
            .parts
            .iter()
            .flatten()
            .all(|part| matches!(part, Node::ScalarEncapsedStringPart(_)) || is_plain_target(part)),
        _ => sideeffect::free(node),
    }
}

fn has_comment(carrier: &Token<'_>) -> bool {
    carrier
        .free_floating
        .unwrap_or_default()
        .iter()
        .any(|trivia| trivia.id == TokenId::T_COMMENT || trivia.id == TokenId::T_DOC_COMMENT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn keeps_a_target_with_a_side_effect() {
        for key in [
            "$i++",
            "--$i",
            "$i = 5",
            "$this->next()",
            "yield",
            "yield from [1]",
            "include 'key.php'",
            "eval('return 1;')",
            "print 'key'",
            "`date`",
        ] {
            let source = format!("<?php\nfunction run() {{ $items[{key}] = $items[{key}] + 10; }}");
            assert_rule(&CombinedAssign, &source, &source);
        }
    }

    #[test]
    fn folds_a_plus_into_plus_equal() {
        assert_rule(&CombinedAssign, "<?php\n$value = $value + 5;", "<?php\n$value += 5;");
    }

    #[test]
    fn folds_every_arithmetic_and_bitwise_operator() {
        assert_rule(
            &CombinedAssign,
            "<?php\n$a = $a - 1;\n$a = $a * 2;\n$a = $a / 3;\n$a = $a % 4;\n$a = $a ** 5;\n$a = $a & 6;\n$a = $a | 7;\n$a = $a ^ 8;\n$a = $a << 9;\n$a = $a >> 10;",
            "<?php\n$a -= 1;\n$a *= 2;\n$a /= 3;\n$a %= 4;\n$a **= 5;\n$a &= 6;\n$a |= 7;\n$a ^= 8;\n$a <<= 9;\n$a >>= 10;",
        );
    }

    #[test]
    fn folds_a_concat_into_concat_equal() {
        assert_rule(
            &CombinedAssign,
            "<?php\n$this->content = $this->content . PHP_EOL;",
            "<?php\n$this->content .= PHP_EOL;",
        );
    }

    #[test]
    fn puts_one_space_around_the_combined_operator() {
        assert_rule(
            &CombinedAssign,
            "<?php\n$match[4] = $match[4].$rest;\n$value   = $value\n    + 5;",
            "<?php\n$match[4] .= $rest;\n$value += 5;",
        );
    }

    #[test]
    fn folds_an_array_dim_target_with_a_literal_key() {
        assert_rule(
            &CombinedAssign,
            "<?php\n$items['count'] = $items['count'] + $step * 2;",
            "<?php\n$items['count'] += $step * 2;",
        );
    }

    #[test]
    fn folds_static_property_targets_on_a_named_class() {
        assert_rule(
            &CombinedAssign,
            "<?php\nself::$count = self::$count + 1;\nstatic::$flags = static::$flags | 4;\n\\Foo\\Bar::$items['a'] = \\Foo\\Bar::$items['a'] . 'x';",
            "<?php\nself::$count += 1;\nstatic::$flags |= 4;\n\\Foo\\Bar::$items['a'] .= 'x';",
        );
    }

    #[test]
    fn folds_a_static_property_target_on_a_variable_class() {
        assert_rule(
            &CombinedAssign,
            "<?php\n$class::$count = $class::$count + 1;",
            "<?php\n$class::$count += 1;",
        );
    }

    #[test]
    fn folds_targets_named_by_a_plain_expression() {
        assert_rule(
            &CombinedAssign,
            "<?php\n$$name = $$name . 'x';\nself::${'a'} = self::${'a'} / 2;\n$this->{'a'} = $this->{'a'} - 1;\n$this->{\" $key\"} = $this->{\" $key\"} * 3;",
            "<?php\n$$name .= 'x';\nself::${'a'} /= 2;\n$this->{'a'} -= 1;\n$this->{\" $key\"} *= 3;",
        );
    }

    #[test]
    fn keeps_a_target_named_by_a_call() {
        let source = "<?php\n$this->{name()} = $this->{name()} + 1;\n${name()} = ${name()} + 1;";
        assert_rule(&CombinedAssign, source, source);
    }

    #[test]
    fn keeps_the_target_on_the_right_side_only() {
        let source = "<?php\n$value = 5 - $value;";
        assert_rule(&CombinedAssign, source, source);
    }

    #[test]
    fn keeps_a_left_associative_chain_whose_left_operand_is_not_the_target() {
        let source = "<?php\n$value = $value - $a - $b;";
        assert_rule(&CombinedAssign, source, source);
    }

    #[test]
    fn keeps_a_different_target() {
        let source = "<?php\n$value = $other + 5;";
        assert_rule(&CombinedAssign, source, source);
    }

    #[test]
    fn keeps_a_target_with_a_call_in_its_key() {
        let source = "<?php\n$items[key($items)] = $items[key($items)] + 1;";
        assert_rule(&CombinedAssign, source, source);
    }

    #[test]
    fn keeps_a_null_coalesce() {
        let source = "<?php\n$value = $value ?? 5;";
        assert_rule(&CombinedAssign, source, source);
    }

    #[test]
    fn keeps_a_bitwise_operator_on_a_possible_string_offset() {
        let source = "<?php\n$d[0] = $d[0] & \"\\xFC\";\n$h[1] = $h[1] | chr(0x80);\n$items[0] = $items[0] ^ 1;";
        assert_rule(&CombinedAssign, source, source);
    }

    #[test]
    fn keeps_any_operator_on_a_string_offset() {
        let source = "<?php\nfunction run(string $digits) {\n    $digits[0] = $digits[0] + 1;\n    $digits[1] = $digits[1] . 'a';\n    return $digits;\n}";
        assert_rule(&CombinedAssign, source, source);
    }

    #[test]
    fn folds_an_operator_on_an_array_item() {
        assert_rule(
            &CombinedAssign,
            "<?php\nfunction run(array $counts) {\n    $counts[0] = $counts[0] + 1;\n}",
            "<?php\nfunction run(array $counts) {\n    $counts[0] += 1;\n}",
        );
    }

    #[test]
    fn keeps_an_assignment_whose_operator_carries_a_comment() {
        let source = "<?php\n$value = $value /* step */ + 5;";
        assert_rule(&CombinedAssign, source, source);
    }

    #[test]
    fn keeps_an_offset_of_a_property_documented_as_a_string() {
        let source = "<?php\nclass SomeClass\n{\n    /** @var string */\n    private $bytes = 'abc';\n\n    public function run()\n    {\n        $this->bytes[0] = $this->bytes[0] + 1;\n    }\n}";
        assert_rule(&CombinedAssign, source, source);
    }
}
