//! Parses PHP source written by a rule into nodes to splice into a tree, and
//! prints nodes back to source.

use php_parser::ast::{Arena, Node, Vec};
use php_parser::token::{Token, TokenId};
use php_parser::version::Version;
use php_parser::visitor::printer::{Printer, PrinterState};
use php_parser::{Config, parse};

use php_parser::visitor::leading::leading_token_mut;

use super::nodewalk::{inspect_mut, leading_token, set_leading_trivia};
use super::tokens::{self, Trivia, whitespace_only};

/// Parses PHP expression source into a node with no leading trivia.
pub fn parse_expression<'a>(arena: &'a Arena, code: &str) -> Option<Node<'a>> {
    let mut statements = parse_statements(arena, &format!("{code};"))?;
    if statements.len() != 1 {
        return None;
    }
    let Some(Node::StmtExpression(expression)) = statements.pop() else {
        return None;
    };
    let mut expr = expression.expr.take()?;
    set_leading_trivia(arena, &mut expr, None);
    Some(expr)
}

/// Parses PHP statement source, written with its leading line breaks and
/// indentation, into nodes ready to splice into a statement list. The first
/// statement leads with the code's own whitespace, not the `<?php ` the parse
/// needs.
pub fn parse_statements<'a>(arena: &'a Arena, code: &str) -> Option<Vec<'a, Node<'a>>> {
    let source: &'a str = arena.alloc_str(&format!("<?php {code}"));
    let config = Config {
        version: Some(Version::new(8, 5)),
    };
    let result = parse(arena, source.as_bytes(), config).ok()?;
    if !result.errors.is_empty() {
        return None;
    }
    let Some(Node::Root(root)) = result.root else {
        return None;
    };
    let mut statements = root.stmts.take()?;
    let first = statements.first_mut()?;
    if let Some(leading) = leading_token(first) {
        let trivia = drop_open_tag(arena, leading.free_floating);
        set_leading_trivia(arena, first, trivia);
    }
    Some(statements)
}

/// Removes the `<?php` and the one space after it from the trivia ahead of the
/// first statement.
fn drop_open_tag<'a>(arena: &'a Arena, trivia: Trivia<'a>) -> Trivia<'a> {
    let items = trivia.unwrap_or_default();
    let Some(open_tag) = items.first() else {
        return trivia;
    };
    if open_tag.id != TokenId::T_OPEN_TAG {
        return trivia;
    }
    let rest = &items[1..];
    if let Some(space) = rest.first()
        && space.id == TokenId::T_WHITESPACE
    {
        let value = space.bytes();
        let trimmed = value.strip_prefix(b" ").unwrap_or(value);
        if trimmed.is_empty() {
            return Some(&rest[1..]);
        }
        let mut kept = rest.to_vec();
        kept[0] = Token {
            value: Some(arena.alloc_slice_copy(trimmed)),
            ..*space
        };
        return Some(arena.alloc_slice_copy(&kept));
    }
    Some(rest)
}

/// Gives a new node the leading trivia of the node it replaces, so the space
/// or comment before it survives.
pub fn replacement<'a>(arena: &'a Arena, mut replacement: Node<'a>, replaced: &Node<'a>) -> Node<'a> {
    let trivia = leading_token(replaced).and_then(|leading| leading.free_floating);
    set_leading_trivia(arena, &mut replacement, trivia);
    replacement
}

/// Renders a node as source, without its surrounding whitespace.
pub fn print(node: &Node<'_>) -> String {
    let mut printer = Printer::new(std::vec::Vec::new()).with_state(PrinterState::Php);
    if printer.print(node).is_err() {
        return String::new();
    }
    String::from_utf8_lossy(&printer.into_inner()).trim().to_string()
}

/// Lays out the expressions under node the way Rector's printer does: one
/// space around a binary operator, an assignment and a ternary's `?` and `:`,
/// and after each comma of a list, none before it. Only whitespace is
/// replaced, so a comment stays where it is.
pub fn space_operators<'a>(arena: &'a Arena, node: &mut Node<'a>) {
    inspect_mut(node, &mut |child| {
        space_node(arena, child);
        true
    });
}

fn space_node<'a>(arena: &'a Arena, node: &mut Node<'a>) {
    macro_rules! binary {
        ($($variant:ident),*) => {
            match node {
                $(Node::$variant(n) => {
                    set_whitespace(arena, &mut n.op_tkn, " ");
                    set_leading_whitespace(arena, n.right.as_mut(), " ");
                    return;
                })*
                _ => {}
            }
        };
    }
    macro_rules! assign {
        ($($variant:ident),*) => {
            match node {
                $(Node::$variant(n) => {
                    set_whitespace(arena, &mut n.equal_tkn, " ");
                    set_leading_whitespace(arena, n.expr.as_mut(), " ");
                    return;
                })*
                _ => {}
            }
        };
    }
    macro_rules! separated {
        ($($variant:ident => $list:ident),*) => {
            match node {
                $(Node::$variant(n) => {
                    space_separators(arena, n.separator_tkns.as_mut(), n.$list.as_mut());
                    return;
                })*
                _ => {}
            }
        };
    }

    if let Node::ExprTernary(ternary) = node {
        set_whitespace(arena, &mut ternary.question_tkn, " ");
        if ternary.if_true.is_none() {
            set_whitespace(arena, &mut ternary.colon_tkn, "");
        } else {
            set_leading_whitespace(arena, ternary.if_true.as_mut(), " ");
            set_whitespace(arena, &mut ternary.colon_tkn, " ");
        }
        set_leading_whitespace(arena, ternary.if_false.as_mut(), " ");
        return;
    }
    if let Node::Parameter(parameter) = node {
        set_whitespace(arena, &mut parameter.equal_tkn, " ");
        return;
    }
    binary!(
        ExprBinaryBitwiseAnd,
        ExprBinaryBitwiseOr,
        ExprBinaryBitwiseXor,
        ExprBinaryBooleanAnd,
        ExprBinaryBooleanOr,
        ExprBinaryCoalesce,
        ExprBinaryPipe,
        ExprBinaryConcat,
        ExprBinaryDiv,
        ExprBinaryEqual,
        ExprBinaryGreater,
        ExprBinaryGreaterOrEqual,
        ExprBinaryIdentical,
        ExprBinaryLogicalAnd,
        ExprBinaryLogicalOr,
        ExprBinaryLogicalXor,
        ExprBinaryMinus,
        ExprBinaryMod,
        ExprBinaryMul,
        ExprBinaryNotEqual,
        ExprBinaryNotIdentical,
        ExprBinaryPlus,
        ExprBinaryPow,
        ExprBinaryShiftLeft,
        ExprBinaryShiftRight,
        ExprBinarySmaller,
        ExprBinarySmallerOrEqual,
        ExprBinarySpaceship
    );
    assign!(
        StmtProperty,
        StmtStaticVar,
        ExprAssign,
        ExprAssignReference,
        ExprAssignBitwiseAnd,
        ExprAssignBitwiseOr,
        ExprAssignBitwiseXor,
        ExprAssignCoalesce,
        ExprAssignConcat,
        ExprAssignDiv,
        ExprAssignMinus,
        ExprAssignMod,
        ExprAssignMul,
        ExprAssignPlus,
        ExprAssignPow,
        ExprAssignShiftLeft,
        ExprAssignShiftRight
    );
    separated!(
        PropertyHook => params,
        Attribute => args,
        StmtClass => args,
        StmtClassMethod => params,
        StmtEcho => exprs,
        StmtFunction => params,
        StmtGlobal => vars,
        StmtStatic => vars,
        StmtUnset => vars,
        ExprArray => items,
        ExprArrowFunction => params,
        ExprClosure => params,
        ExprFunctionCall => args,
        ExprIsset => vars,
        ExprList => items,
        ExprMethodCall => args,
        ExprNullsafeMethodCall => args,
        ExprNew => args,
        ExprStaticCall => args,
        MatchArm => exprs
    );
}

fn space_separators<'a>(
    arena: &'a Arena,
    separators: Option<&mut Vec<'a, &'a Token<'a>>>,
    elements: Option<&mut Vec<'a, Node<'a>>>,
) {
    let Some(separators) = separators else {
        return;
    };
    let mut elements = elements;
    for (index, separator) in separators.iter_mut().enumerate() {
        set_token_whitespace(arena, separator, "");
        if let Some(element) = elements.as_deref_mut().and_then(|elements| elements.get_mut(index + 1)) {
            set_leading_whitespace(arena, Some(element), " ");
        }
    }
}

fn set_leading_whitespace<'a>(arena: &'a Arena, node: Option<&mut Node<'a>>, whitespace: &str) {
    if let Some(slot) = node.and_then(|node| leading_token_mut(node)) {
        set_token_whitespace(arena, slot, whitespace);
    }
}

fn set_whitespace<'a>(arena: &'a Arena, slot: &mut Option<&'a Token<'a>>, whitespace: &str) {
    if let Some(token) = slot.as_mut() {
        set_token_whitespace(arena, token, whitespace);
    }
}

/// Replaces the whitespace in front of a token, leaving it alone when a
/// comment sits there.
fn set_token_whitespace<'a>(arena: &'a Arena, slot: &mut &'a Token<'a>, whitespace: &str) {
    if !whitespace_only(slot.free_floating) {
        return;
    }
    let trivia = if whitespace.is_empty() {
        None
    } else {
        tokens::whitespace(arena, whitespace)
    };
    *slot = tokens::with_trivia(arena, slot, trivia);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_expression_rejects_statements() {
        let arena = Arena::new();
        assert!(parse_expression(&arena, "if (true) {}").is_none());
    }

    #[test]
    fn parse_statements_drops_open_tag() {
        let arena = Arena::new();
        let statements = parse_statements(&arena, "\n    $a = 1;\n    return $a;").expect("statements");
        assert_eq!(statements.len(), 2);
        assert_eq!(print(&statements[0]), "$a = 1;");

        let statements = parse_statements(&arena, "$b = 2;").expect("statements");
        assert_eq!(print(&statements[0]), "$b = 2;");
    }

    #[test]
    fn spaces_operators() {
        let arena = Arena::new();
        let mut statements = parse_statements(
            &arena,
            r#"$r="{$m[1]}x";return 's:'.strlen($r.$m[2]).f($a,$b ,$c)?"-":($d?:$e/* kept */.$f);"#,
        )
        .expect("statements");
        assert_eq!(statements.len(), 2);
        for statement in statements.iter_mut() {
            space_operators(&arena, statement);
        }
        assert_eq!(print(&statements[0]), r#"$r = "{$m[1]}x";"#);
        assert_eq!(
            print(&statements[1]),
            r#"return 's:' . strlen($r . $m[2]) . f($a, $b, $c) ? "-" : ($d ?: $e/* kept */. $f);"#
        );
    }
}
