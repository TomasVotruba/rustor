//! Walks a subtree, swaps nodes in their slots, edits statement lists and
//! reaches the tokens carrying the trivia.

use php_parser::ast::{Arena, ExprBrackets, IntoNode, Node, StmtExpression, Vec};
use php_parser::token::{Token, TokenId};
use php_parser::visitor::leading::leading_token_mut;
use php_parser::visitor::walk::for_each_child;
use php_parser::visitor::walk_mut::for_each_child_mut;

pub use php_parser::visitor::leading::leading_token;

use super::tokens::{self, Trivia, whitespace_only};

mod clone;
mod each_token;

pub use clone::clone;
pub use each_token::{for_each_token, for_each_token_mut};

/// Calls visit for every node of a subtree, root first, descending into a
/// node's children only when visit returns true.
pub fn inspect<'t, 'a>(node: &'t Node<'a>, visit: &mut dyn FnMut(&'t Node<'a>) -> bool) {
    if !visit(node) {
        return;
    }
    for_each_child(node, &mut |child| inspect(child, visit));
}

/// Like [`inspect`], with nodes the visit may change.
pub fn inspect_mut<'a>(node: &mut Node<'a>, visit: &mut dyn FnMut(&mut Node<'a>) -> bool) {
    if !visit(node) {
        return;
    }
    for_each_child_mut(node, &mut |child| inspect_mut(child, visit));
}

/// Puts the trivia ahead of the subtree, in place of what led it. A subtree
/// holding no token is left alone.
pub fn set_leading_trivia<'a>(arena: &'a Arena, node: &mut Node<'a>, trivia: Trivia<'a>) {
    if let Some(slot) = leading_token_mut(node) {
        *slot = tokens::with_trivia(arena, slot, trivia);
    }
}

/// Offers every child slot under root to replace, writing back the node it
/// returns, then descends into whatever sits in the slot. The root itself
/// sits in no slot, so it is never offered.
pub fn replace<'a>(root: &mut Node<'a>, replace_node: &mut dyn FnMut(&mut Node<'a>) -> Option<Node<'a>>) {
    for_each_child_mut(root, &mut |child| {
        if let Some(replacement) = replace_node(child) {
            *child = replacement;
        }
        replace(child, replace_node);
    });
}

/// Like [`replace`], for a rewrite that depends on the node holding the slot:
/// decide sees each child with its parent, and build makes the replacement of
/// a child decide picked, or leaves it by returning none.
pub fn replace_with_parent<'a>(
    root: &mut Node<'a>,
    decide: &mut dyn FnMut(&Node<'a>, &Node<'a>) -> bool,
    build: &mut dyn FnMut(&mut Node<'a>) -> Option<Node<'a>>,
) {
    let mut picked = std::vec::Vec::new();
    let parent: &Node<'a> = root;
    for_each_child(parent, &mut |child| picked.push(decide(child, parent)));

    let mut index = 0;
    for_each_child_mut(root, &mut |child| {
        if picked.get(index) == Some(&true)
            && let Some(replacement) = build(child)
        {
            *child = replacement;
        }
        index += 1;
        replace_with_parent(child, decide, build);
    });
}

/// The expression in brackets, which take over its leading trivia.
pub fn bracketed<'a>(arena: &'a Arena, mut expr: Node<'a>) -> Node<'a> {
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

/// The token values of a subtree, in print order and without the trivia
/// hanging off them, so two expressions written the same way give the same
/// text. Separator tokens are left out.
pub fn token_text(node: &Node<'_>) -> String {
    let mut bytes = std::vec::Vec::new();
    for_each_token(node, &mut |token| bytes.extend_from_slice(token.bytes()));
    String::from_utf8_lossy(&bytes).into_owned()
}

/// The comments hanging off the tokens of a subtree, in print order, each
/// followed by a newline.
pub fn comment_text(node: &Node<'_>) -> String {
    let mut text = String::new();
    for_each_token(node, &mut |token| text.push_str(&token_comments(Some(token))));
    text
}

/// The comments hanging off one token, each followed by a newline.
pub fn token_comments(carrier: Option<&Token<'_>>) -> String {
    let mut bytes = std::vec::Vec::new();
    for trivia in carrier.and_then(|carrier| carrier.free_floating).unwrap_or_default() {
        if trivia.id == TokenId::T_COMMENT || trivia.id == TokenId::T_DOC_COMMENT {
            bytes.extend_from_slice(trivia.bytes());
            bytes.push(b'\n');
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// The indentation the node's first line sits at, or "" when its leading
/// trivia holds no line break followed by plain whitespace.
pub fn indentation(node: &Node<'_>) -> String {
    let Some(leading) = leading_token(node) else {
        return String::new();
    };
    let mut bytes = std::vec::Vec::new();
    for trivia in leading.free_floating.unwrap_or_default() {
        bytes.extend_from_slice(trivia.bytes());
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

/// The indentation of the line each of the starts tokens opens on, keyed by token address. It reads
/// the tokens of root in print order, so it holds after earlier rules moved or removed lines, unlike
/// positions from the parse.
pub fn line_indentations<'a>(
    root: &Node<'a>,
    starts: &std::collections::HashSet<*const Token<'a>>,
) -> std::collections::HashMap<*const Token<'a>, String> {
    let mut indentations = std::collections::HashMap::new();
    let mut line = std::vec::Vec::new();
    for_each_token(root, &mut |carrier| {
        for trivia in carrier.free_floating.unwrap_or_default() {
            line_tail(&mut line, trivia.bytes());
        }
        let address: *const Token<'a> = carrier;
        if starts.contains(&address) {
            let width = line.iter().take_while(|&&byte| byte == b' ' || byte == b'\t').count();
            indentations.insert(address, String::from_utf8_lossy(&line[..width]).into_owned());
        }
        line_tail(&mut line, carrier.bytes());
    });
    indentations
}

/// Appends text to the current line, starting over after a line break.
fn line_tail(line: &mut std::vec::Vec<u8>, text: &[u8]) {
    match text.iter().rposition(|&byte| byte == b'\n') {
        Some(newline) => {
            line.clear();
            line.extend_from_slice(&text[newline + 1..]);
        }
        None => line.extend_from_slice(text),
    }
}

/// Moves every line of a subtree that starts with from_indent to start with
/// to_indent instead. Only the trivia between tokens is touched, not the text
/// of a multi-line string.
pub fn reindent<'a>(arena: &'a Arena, node: &mut Node<'a>, from_indent: &str, to_indent: &str) {
    if from_indent == to_indent {
        return;
    }
    // a line comment carries its own line break, so a line can start at the
    // beginning of the next piece of trivia
    let mut at_line_start = false;
    for_each_token_mut(node, &mut |slot| {
        if let Some(trivia) = slot.free_floating {
            let mut changed = false;
            let mut rewritten = std::vec::Vec::with_capacity(trivia.len());
            for item in trivia {
                let text = item.bytes();
                let reindented = reindent_text(text, from_indent.as_bytes(), to_indent.as_bytes(), at_line_start);
                at_line_start = text.ends_with(b"\n");
                if reindented == text {
                    rewritten.push(*item);
                } else {
                    changed = true;
                    let value: &'a [u8] = arena.alloc_slice_copy(&reindented);
                    rewritten.push(Token {
                        value: Some(value),
                        ..*item
                    });
                }
            }
            if changed {
                let trivia: &'a [Token<'a>] = arena.alloc_slice_copy(&rewritten);
                *slot = tokens::with_trivia(arena, slot, Some(trivia));
            }
        }
        at_line_start = false;
    });
}

fn reindent_text(text: &[u8], from_indent: &[u8], to_indent: &[u8], at_line_start: bool) -> std::vec::Vec<u8> {
    let mut result = std::vec::Vec::with_capacity(text.len());
    for (index, line) in text.split(|&byte| byte == b'\n').enumerate() {
        if index > 0 {
            result.push(b'\n');
        }
        // a blank line stays blank
        if (index > 0 || at_line_start)
            && !line.is_empty()
            && let Some(rest) = line.strip_prefix(from_indent)
        {
            result.extend_from_slice(to_indent);
            result.extend_from_slice(rest);
        } else {
            result.extend_from_slice(line);
        }
    }
    result
}

/// Drops the statements remove picks. A removed statement takes its comments
/// and the whitespace before it with it, as php-parser prints a removal; when
/// the removed run opens the list, the first survivor inherits the leading
/// whitespace of the run's first statement instead, so no stray blank line is
/// left behind. The survivor also keeps an open tag the run starts with.
pub fn remove_statements<'a>(
    arena: &'a Arena,
    statements: &mut Vec<'a, Node<'a>>,
    remove: &mut dyn FnMut(&Node<'a>) -> bool,
) {
    let all = std::mem::replace(statements, Vec::new_in(arena));
    let mut pending: Option<RemovedRun<'a>> = None;
    for mut statement in all {
        if remove(&statement) {
            let (open_tag, whitespace) = leading_trivia_parts(&statement);
            pending = Some(match pending {
                None => RemovedRun {
                    opens_list: opens_list(statements),
                    open_tag,
                    whitespace,
                },
                Some(run) => run.extend(open_tag, whitespace),
            });
            continue;
        }
        if let Some(run) = pending.take() {
            run.hand_to(arena, &mut statement);
        }
        statements.push(statement);
    }
}

/// The trivia a run of removed statements leaves to the statement after it.
struct RemovedRun<'a> {
    opens_list: bool,
    open_tag: Option<&'a Token<'a>>,
    whitespace: Option<&'a Token<'a>>,
}

impl<'a> RemovedRun<'a> {
    fn extend(self, open_tag: Option<&'a Token<'a>>, whitespace: Option<&'a Token<'a>>) -> Self {
        Self {
            opens_list: self.opens_list,
            open_tag: self.open_tag.or(open_tag),
            whitespace: self.whitespace.or(whitespace),
        }
    }

    fn hand_to(self, arena: &'a Arena, statement: &mut Node<'a>) {
        let Some(slot) = leading_token_mut(statement) else {
            return;
        };
        let mut rewritten = slot.free_floating.unwrap_or_default().to_vec();
        let mut changed = false;
        if let Some(pending) = self.whitespace
            && let Some(first) = rewritten.first_mut()
            && first.id == TokenId::T_WHITESPACE
            && self.opens_list
        {
            let value = own_indentation(pending.bytes(), first.bytes());
            first.value = Some(arena.alloc_slice_copy(&value));
            changed = true;
        }
        if let Some(open_tag) = self.open_tag {
            rewritten.insert(0, *open_tag);
            changed = true;
        }
        if !changed {
            return;
        }
        let rewritten: &'a [Token<'a>] = arena.alloc_slice_copy(&rewritten);
        *slot = tokens::with_trivia(arena, slot, Some(rewritten));
    }
}

/// Whether a statement following the kept ones opens its list: nothing
/// precedes it, or only a `namespace X;` declaration.
fn opens_list(kept: &[Node<'_>]) -> bool {
    match kept.last() {
        None => true,
        Some(Node::StmtNamespace(namespace)) => namespace.semi_colon_tkn.is_some(),
        Some(_) => false,
    }
}

/// The open tag a statement's leading trivia starts with, and the whitespace
/// opening the trivia, after that tag.
fn leading_trivia_parts<'a>(statement: &Node<'a>) -> (Option<&'a Token<'a>>, Option<&'a Token<'a>>) {
    let trivia = leading_token(statement)
        .and_then(|token| token.free_floating)
        .unwrap_or_default();
    let open_tag = trivia.first().filter(|first| first.id == TokenId::T_OPEN_TAG);
    let rest = if open_tag.is_some() { &trivia[1..] } else { trivia };
    let whitespace = rest.first().filter(|first| first.id == TokenId::T_WHITESPACE);
    (open_tag, whitespace)
}

/// The line breaks of the removed run's whitespace with the survivor's own indentation, so a removed
/// statement that opened with a comment at another column does not shift the survivor.
fn own_indentation(removed: &[u8], survivor: &[u8]) -> std::vec::Vec<u8> {
    let (Some(removed_break), Some(survivor_break)) = (
        removed.iter().rposition(|&byte| byte == b'\n'),
        survivor.iter().rposition(|&byte| byte == b'\n'),
    ) else {
        return removed.to_vec();
    };
    [&removed[..=removed_break], &survivor[survivor_break + 1..]].concat()
}

/// Hands every statement list of the tree - a file, a namespace, a block, a
/// case, a class, a function or closure body - to rewrite, then descends into
/// the statements it kept.
pub fn rewrite_statements<'a>(root: &mut Node<'a>, rewrite: &mut dyn FnMut(&mut Vec<'a, Node<'a>>)) {
    if let Some(Some(statements)) = statements_mut(root) {
        rewrite(statements);
    }
    for_each_child_mut(root, &mut |child| rewrite_statements(child, rewrite));
}

fn statements_mut<'t, 'a>(node: &'t mut Node<'a>) -> Option<&'t mut Option<Vec<'a, Node<'a>>>> {
    Some(match node {
        Node::Root(n) => &mut n.stmts,
        Node::StmtCase(n) => &mut n.stmts,
        Node::StmtCatch(n) => &mut n.stmts,
        Node::StmtClass(n) => &mut n.stmts,
        Node::StmtDefault(n) => &mut n.stmts,
        Node::StmtFinally(n) => &mut n.stmts,
        Node::StmtFunction(n) => &mut n.stmts,
        Node::StmtEnum(n) => &mut n.stmts,
        Node::StmtInterface(n) => &mut n.stmts,
        Node::StmtNamespace(n) => &mut n.stmts,
        Node::StmtStmtList(n) => &mut n.stmts,
        Node::StmtTrait(n) => &mut n.stmts,
        Node::StmtTry(n) => &mut n.stmts,
        Node::ExprClosure(n) => &mut n.stmts,
        _ => return None,
    })
}

/// Wraps each expression in a statement on its own line, at the indentation
/// of the replaced statement, the last one taking over its semicolon. The
/// first keeps that statement's comments or open tag; plain blank lines
/// before it are dropped.
pub fn expression_statements<'a>(
    arena: &'a Arena,
    expressions: std::vec::Vec<Node<'a>>,
    replaced: &Node<'a>,
) -> std::vec::Vec<Node<'a>> {
    let indent = indentation(replaced);
    let leading = leading_token(replaced);
    let replaced_semicolon = match replaced {
        Node::StmtExpression(statement) => statement.semi_colon_tkn,
        _ => None,
    };
    let count = expressions.len();
    let mut statements = std::vec::Vec::with_capacity(count);
    for (index, mut expression) in expressions.into_iter().enumerate() {
        let mut trivia = tokens::whitespace(arena, &format!("\n{indent}"));
        if index == 0
            && let Some(leading) = leading
            && !whitespace_only(leading.free_floating)
        {
            trivia = leading.free_floating;
        }
        set_leading_trivia(arena, &mut expression, trivia);
        let semicolon = if index == count - 1 {
            replaced_semicolon
        } else {
            Some(tokens::char_token(arena, b';'))
        };
        statements.push(
            StmtExpression {
                expr: Some(expression),
                semi_colon_tkn: semicolon,
                ..Default::default()
            }
            .node(arena),
        );
    }
    statements
}

#[cfg(test)]
mod tests {
    use super::{clone, comment_text, indentation, reindent, remove_statements, token_text};
    use crate::testing::{print, with_expression, with_root};

    #[test]
    fn token_text_drops_trivia_and_separators() {
        let text = with_expression("foo( /* x */ $a, $b['k'])", token_text);
        assert_eq!(text, "foo($a$b['k'])");
    }

    #[test]
    fn comment_text_joins_comments() {
        let text = with_expression("foo( /* x */ $a, // y\n $b)", comment_text);
        assert_eq!(text, "/* x */\n// y\n\n");
    }

    #[test]
    fn clone_prints_the_same() {
        let source = "<?php\nclass A {\n    public function run(int $a = 1): void { foo($a, ...$b); }\n}\n";
        with_root(source, |arena, root| assert_eq!(print(&clone(arena, root)), source));
    }

    #[test]
    fn reindent_moves_lines() {
        let source = "<?php\nif ($a) {\n    foo();\n\n    bar();\n}\n";
        with_root(source, |arena, root| {
            let php_parser::ast::Node::Root(file) = root else {
                panic!("root node");
            };
            let statement = &mut file.stmts.as_mut().expect("statements")[0];
            assert_eq!(indentation(statement), "");
            reindent(arena, statement, "    ", "  ");
            assert_eq!(print(root), "<?php\nif ($a) {\n  foo();\n\n  bar();\n}\n");
        });
    }

    #[test]
    fn remove_statements_drops_the_blank_line_before_a_removed_statement() {
        let source = "<?php\nfunction run() {\n    first();\n\n    drop();\n    keep();\n}\n";
        with_root(source, |arena, root| {
            let php_parser::ast::Node::Root(file) = root else {
                panic!("root node");
            };
            let php_parser::ast::Node::StmtFunction(function) = &mut file.stmts.as_mut().expect("statements")[0] else {
                panic!("function");
            };
            let body = function.stmts.as_mut().expect("body");
            remove_statements(arena, body, &mut |statement| token_text(statement) == "drop();");
            assert_eq!(print(root), "<?php\nfunction run() {\n    first();\n    keep();\n}\n");
        });
    }

    #[test]
    fn remove_statements_hands_leading_whitespace_to_the_survivor() {
        let source = "<?php\nfunction run() {\n    drop();\n\n    keep();\n}\n";
        with_root(source, |arena, root| {
            let php_parser::ast::Node::Root(file) = root else {
                panic!("root node");
            };
            let php_parser::ast::Node::StmtFunction(function) = &mut file.stmts.as_mut().expect("statements")[0] else {
                panic!("function");
            };
            let body = function.stmts.as_mut().expect("body");
            remove_statements(arena, body, &mut |statement| token_text(statement) == "drop();");
            assert_eq!(print(root), "<?php\nfunction run() {\n    keep();\n}\n");
        });
    }
}
