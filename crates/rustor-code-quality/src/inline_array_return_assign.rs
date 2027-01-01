//! Folds a block that builds an array key by key and returns it into a single
//! `return [...]`: `$person = []; $person['name'] = 'Timmy'; return $person;`
//! becomes `return ['name' => 'Timmy'];`, one item per line. Every statement but the return has
//! to assign into the variable under literal keys or `[]`, and no value may read
//! the variable. A function body may skip the `$person = [];` start; any other
//! block needs it. A nested key only merges into the item right before it, and
//! a variable a reference, `global`, `static` or `finally` could see is left alone.

use std::collections::HashSet;

use php_parser::ast::{Arena, ExprArray, ExprArrayItem, IntoNode, Node, StmtReturn};
use php_parser::token::{Token, TokenId};
use php_parser::visitor::walk::for_each_child;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::keptcomments;
use rustor_base::rule::internal::nodewalk::{self, comment_text, leading_token, set_leading_trivia, token_comments};
use rustor_base::rule::internal::tokens::{self, Trivia};

/// Superglobals live outside the function, so a write to one is never local.
const SUPERGLOBALS: [&str; 10] = [
    "GLOBALS", "_SERVER", "_GET", "_POST", "_FILES", "_COOKIE", "_SESSION", "_REQUEST", "_ENV", "this",
];

/// Inlines array dim assigns into the returned array literal.
pub struct InlineArrayReturnAssign;

impl Rule for InlineArrayReturnAssign {
    fn name(&self) -> &'static str {
        "inline-array-return-assign"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut approved = HashSet::new();
        plan(root, None, &mut approved);
        if approved.is_empty() {
            return false;
        }
        let arena = context.arena;
        nodewalk::rewrite_statements(root, &mut |statements| {
            let Some(Node::StmtReturn(last)) = statements.last() else {
                return;
            };
            if !approved.contains(&std::ptr::from_ref::<StmtReturn<'a>>(last)) {
                return;
            }
            let replacement = build(arena, statements);
            statements.clear();
            statements.push(replacement);
        });
        true
    }
}

/// Collects the returns whose statement list folds, deciding every list
/// against the function, method or closure it returns from.
fn plan<'t, 'a>(node: &'t Node<'a>, function: Option<&'t Node<'a>>, approved: &mut HashSet<*const StmtReturn<'a>>) {
    let function = match node {
        Node::StmtFunction(_) | Node::StmtClassMethod(_) | Node::ExprClosure(_) | Node::ExprArrowFunction(_) => {
            Some(node)
        }
        _ => function,
    };
    if let Some(function) = function
        && let Some(statements) = statement_list(node)
        && let Some(Node::StmtReturn(last)) = statements.last()
        && is_inlinable(statements, function)
    {
        approved.insert(std::ptr::from_ref::<StmtReturn<'a>>(last));
    }
    for_each_child(node, &mut |child| plan(child, function, approved));
}

/// The statement lists [`nodewalk::rewrite_statements`] hands over.
fn statement_list<'t, 'a>(node: &'t Node<'a>) -> Option<&'t [Node<'a>]> {
    match node {
        Node::Root(n) => n.stmts.as_deref(),
        Node::StmtCase(n) => n.stmts.as_deref(),
        Node::StmtCatch(n) => n.stmts.as_deref(),
        Node::StmtClass(n) => n.stmts.as_deref(),
        Node::StmtDefault(n) => n.stmts.as_deref(),
        Node::StmtFinally(n) => n.stmts.as_deref(),
        Node::StmtFunction(n) => n.stmts.as_deref(),
        Node::StmtEnum(n) => n.stmts.as_deref(),
        Node::StmtInterface(n) => n.stmts.as_deref(),
        Node::StmtNamespace(n) => n.stmts.as_deref(),
        Node::StmtStmtList(n) => n.stmts.as_deref(),
        Node::StmtTrait(n) => n.stmts.as_deref(),
        Node::StmtTry(n) => n.stmts.as_deref(),
        Node::ExprClosure(n) => n.stmts.as_deref(),
        _ => None,
    }
}

/// One item of the array being built: a value, or a nested array filled by
/// deeper keys.
struct ArrayItem<T> {
    /// None for an appended item.
    key: Option<T>,
    key_id: String,
    value: Option<T>,
    children: Vec<ArrayItem<T>>,
}

/// A path of keys, None for `[]`, each with its key id.
type Path<T> = Vec<(Option<T>, String)>;

fn is_inlinable<'a>(statements: &[Node<'a>], function: &Node<'a>) -> bool {
    if statements.len() < 3 {
        return false;
    }
    let Some(Node::StmtReturn(return_node)) = statements.last() else {
        return false;
    };
    let Some(name) = variable_name(return_node.expr.as_ref()) else {
        return false;
    };
    if SUPERGLOBALS.contains(&name) || returns_by_reference(function) || is_bound(function, name) {
        return false;
    }

    let mut assigns = &statements[..statements.len() - 1];
    if is_empty_array_init(&assigns[0], name) {
        assigns = &assigns[1..];
    } else if !is_body(statements, function, name) {
        // elsewhere the variable may already hold something
        return false;
    }

    let mut items = Vec::new();
    for statement in assigns {
        let Some((path, value)) = dim_assign(statement, name) else {
            return false;
        };
        if !insert(&mut items, path, value) {
            return false;
        }
    }
    if items.is_empty() {
        return false;
    }

    // only the comments leading the block survive
    let all_comments: String = statements.iter().map(comment_text).collect();
    all_comments == token_comments(leading_token(&statements[0]))
}

/// The `return [...]` replacing an approved statement list.
fn build<'a>(arena: &'a Arena, statements: &mut php_parser::ast::Vec<'a, Node<'a>>) -> Node<'a> {
    let indent = nodewalk::indentation(&statements[0]);
    let first_trivia = leading_token(&statements[0]).and_then(|token| token.free_floating);
    let name = match statements.last() {
        Some(Node::StmtReturn(return_node)) => variable_name(return_node.expr.as_ref()).unwrap_or_default(),
        _ => "",
    };
    let skip_start = is_empty_array_init(&statements[0], name);
    let count = statements.len();
    let mut items = Vec::new();
    for (index, statement) in statements.drain(..).enumerate() {
        if index == count - 1 || (index == 0 && skip_start) {
            continue;
        }
        if let Some((path, value)) = take_dim_assign(statement) {
            insert(&mut items, path, value);
        }
    }
    let mut array = build_array(arena, items);
    newline_items(arena, &mut array, &indent);
    set_leading_trivia(arena, &mut array, tokens::whitespace(arena, " "));
    let mut statement = StmtReturn {
        return_tkn: Some(tokens::with_trivia(
            arena,
            tokens::token(arena, TokenId::T_RETURN, "return"),
            first_trivia,
        )),
        expr: Some(array),
        semi_colon_tkn: Some(tokens::char_token(arena, b';')),
        ..Default::default()
    }
    .node(arena);
    // the @var would describe a variable that is gone
    keptcomments::drop_docs(arena, &mut statement, &|doc| doc.contains("@var"));
    statement
}

/// Reads `$name['a'][] = value;`, giving the keys and the value.
fn dim_assign<'t, 'a>(statement: &'t Node<'a>, name: &str) -> Option<(Path<&'t Node<'a>>, &'t Node<'a>)> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let Some(Node::ExprAssign(assign)) = &expression.expr else {
        return None;
    };
    let value = assign.expr.as_ref()?;
    if mentions_variable(value, name) || is_new_with_arguments(value) {
        return None;
    }
    let mut path = Vec::new();
    let mut target = assign.var.as_ref();
    while let Some(Node::ExprArrayDimFetch(fetch)) = target {
        let key_id = fetch.dim.as_ref().map(key_id).unwrap_or_default();
        if fetch.dim.is_some() && key_id.is_empty() {
            return None;
        }
        path.insert(0, (fetch.dim.as_ref(), key_id));
        target = fetch.var.as_ref();
    }
    if variable_name(target) != Some(name) || path.is_empty() {
        return None;
    }
    Some((path, value))
}

/// Like [`dim_assign`], taking the keys and the value out of an approved
/// statement.
fn take_dim_assign(statement: Node<'_>) -> Option<(Path<Node<'_>>, Node<'_>)> {
    let Node::StmtExpression(expression) = statement else {
        return None;
    };
    let Some(Node::ExprAssign(assign)) = expression.expr.take() else {
        return None;
    };
    let value = assign.expr.take()?;
    let mut path = Vec::new();
    let mut target = assign.var.take();
    while let Some(Node::ExprArrayDimFetch(fetch)) = target {
        let dim = fetch.dim.take();
        let key_id = dim.as_ref().map(key_id).unwrap_or_default();
        path.insert(0, (dim, key_id));
        target = fetch.var.take();
    }
    Some((path, value))
}

/// Adds a value under its keys, merging a nested key into the last item only,
/// so the items keep the order the statements ran in.
fn insert<T>(items: &mut Vec<ArrayItem<T>>, path: Path<T>, value: T) -> bool {
    let mut path = path.into_iter();
    let Some((key, key_id)) = path.next() else {
        return false;
    };
    if path.len() == 0 {
        items.push(ArrayItem {
            key,
            key_id,
            value: Some(value),
            children: Vec::new(),
        });
        return true;
    }

    if key.is_some() {
        let found = items
            .iter()
            .position(|existing| existing.key_id == key_id || (existing.key.is_none() && key_id.starts_with("i:")));
        if let Some(index) = found {
            let existing = &items[index];
            // a nested write into an earlier or plain value, or into an index an append may have taken
            if index != items.len() - 1 || existing.value.is_some() || existing.key.is_none() {
                return false;
            }
            return insert(&mut items[index].children, path.collect(), value);
        }
    }

    let mut children = Vec::new();
    let inserted = insert(&mut children, path.collect(), value);
    items.push(ArrayItem {
        key,
        key_id,
        value: None,
        children,
    });
    inserted
}

fn build_array<'a>(arena: &'a Arena, items: Vec<ArrayItem<Node<'a>>>) -> Node<'a> {
    let implicit_keys = implicit_integer_keys(&items);
    let count = items.len();
    let mut array_items = php_parser::ast::Vec::new_in(arena);
    let mut separators = php_parser::ast::Vec::new_in(arena);
    for (index, item) in items.into_iter().enumerate() {
        let mut value = match item.value {
            Some(value) => value,
            None => build_array(arena, item.children),
        };
        let mut separator = if index > 0 { " " } else { "" };
        let mut array_item = ExprArrayItem::default();
        if let Some(mut key) = item.key
            && !implicit_keys.contains(&index)
        {
            set_leading_trivia(arena, &mut key, whitespace(arena, separator));
            array_item.key = Some(key);
            array_item.double_arrow_tkn = Some(tokens::with_trivia(
                arena,
                tokens::token(arena, TokenId::T_DOUBLE_ARROW, "=>"),
                tokens::whitespace(arena, " "),
            ));
            separator = " ";
        }
        set_leading_trivia(arena, &mut value, whitespace(arena, separator));
        array_item.val = Some(value);
        array_items.push(array_item.node(arena));
        if index + 1 < count {
            separators.push(tokens::char_token(arena, b','));
        }
    }
    ExprArray {
        open_bracket_tkn: Some(tokens::char_token(arena, b'[')),
        items: Some(array_items),
        separator_tkns: Some(separators),
        close_bracket_tkn: Some(tokens::char_token(arena, b']')),
        ..Default::default()
    }
    .node(arena)
}

/// Puts each item on its own line, the lines inside the items moved along.
fn newline_items<'a>(arena: &'a Arena, array: &mut Node<'a>, indent: &str) {
    nodewalk::for_each_token_mut(array, &mut |slot| {
        let Some(trivia) = slot.free_floating else {
            return;
        };
        if !trivia.iter().any(|item| item.bytes().contains(&b'\n')) {
            return;
        }
        let moved: Vec<Token<'a>> = trivia
            .iter()
            .map(|item| {
                let text = String::from_utf8_lossy(item.bytes()).replace('\n', "\n    ");
                // blank lines stay empty
                let text = text.replace("\n    \n", "\n\n").replace("\n    \n", "\n\n");
                let value: &'a [u8] = arena.alloc_slice_copy(text.as_bytes());
                Token {
                    value: Some(value),
                    ..*item
                }
            })
            .collect();
        *slot = tokens::with_trivia(arena, slot, Some(arena.alloc_slice_copy(&moved)));
    });
    let Node::ExprArray(array) = array else {
        return;
    };
    for item in array.items.iter_mut().flatten() {
        set_leading_trivia(arena, item, tokens::whitespace(arena, &format!("\n{indent}    ")));
    }
    if let Some(separators) = &mut array.separator_tkns {
        separators.push(tokens::char_token(arena, b','));
    }
    array.close_bracket_tkn = Some(tokens::with_trivia(
        arena,
        tokens::char_token(arena, b']'),
        tokens::whitespace(arena, &format!("\n{indent}")),
    ));
}

/// The indexes of the integer keys PHP would assign anyway, the next index
/// after the largest one so far. After a negative first key the next index
/// depends on the PHP version, so it is unknown until a key from 0 up.
fn implicit_integer_keys(items: &[ArrayItem<Node<'_>>]) -> HashSet<usize> {
    let mut implicit = HashSet::new();
    let mut next_index: Option<i64> = Some(0);
    for (index, item) in items.iter().enumerate() {
        let Some(key) = &item.key else {
            next_index = next_index.map(|next| next.wrapping_add(1));
            continue;
        };
        let Some(number) = item.key_id.strip_prefix("i:") else {
            continue;
        };
        let value: i64 = number.parse().unwrap_or_default();
        if value < 0 {
            next_index = next_index.filter(|&next| next != 0);
            continue;
        }
        if let Node::ScalarLnumber(literal) = key
            && Some(value) == next_index
            && literal.value == Some(number.as_bytes())
        {
            implicit.insert(index);
        }
        next_index = Some(next_index.unwrap_or(0).max(value.wrapping_add(1)));
    }
    implicit
}

/// Names a literal array key the way PHP stores it, so `1` and `'1'` are the
/// same key; empty for anything else.
fn key_id(key: &Node<'_>) -> String {
    match key {
        Node::ScalarLnumber(literal) => {
            let digits: String = String::from_utf8_lossy(literal.value.unwrap_or_default())
                .chars()
                .filter(|&character| character != '_')
                .collect();
            parse_integer_literal(&digits).map_or_else(String::new, |number| format!("i:{number}"))
        }
        Node::ExprUnaryMinus(minus) => match minus.expr.as_ref().map(key_id).unwrap_or_default().strip_prefix("i:") {
            Some(number) if matches!(minus.expr, Some(Node::ScalarLnumber(_))) => number
                .parse::<i64>()
                .map_or_else(|_| String::new(), |number| format!("i:{}", number.wrapping_neg())),
            _ => String::new(),
        },
        Node::ScalarString(literal) => {
            let text = String::from_utf8_lossy(literal.value.unwrap_or_default()).into_owned();
            let bytes = text.as_bytes();
            if bytes.len() < 2 || bytes[0] != bytes[bytes.len() - 1] {
                return String::new();
            }
            match bytes[0] {
                b'\'' if text.contains('\\') => return String::new(),
                b'"' if text.contains(['\\', '$']) => return String::new(),
                b'\'' | b'"' => {}
                _ => return String::new(),
            }
            let inner = &text[1..text.len() - 1];
            match inner.parse::<i64>() {
                Ok(number) if number.to_string() == inner => format!("i:{inner}"),
                _ => format!("s:{inner}"),
            }
        }
        _ => String::new(),
    }
}

/// Parses an integer literal with its base prefix - `0x`, `0b`, `0o` or a
/// leading `0` for octal - as Go's `strconv.ParseInt(text, 0, 64)` does.
fn parse_integer_literal(text: &str) -> Option<i64> {
    let (negative, unsigned) = match text.as_bytes().first()? {
        b'-' => (true, &text[1..]),
        b'+' => (false, &text[1..]),
        _ => (false, text),
    };
    let lower = unsigned.to_ascii_lowercase();
    let (radix, digits) = if let Some(digits) = lower.strip_prefix("0x") {
        (16, digits)
    } else if let Some(digits) = lower.strip_prefix("0b") {
        (2, digits)
    } else if let Some(digits) = lower.strip_prefix("0o") {
        (8, digits)
    } else if lower.len() > 1 && lower.starts_with('0') {
        (8, &lower[1..])
    } else {
        (10, lower.as_str())
    };
    if digits.is_empty() || digits.starts_with(['+', '-']) {
        return None;
    }
    let magnitude = i128::from_str_radix(digits, radix).ok()?;
    let value = if negative { -magnitude } else { magnitude };
    i64::try_from(value).ok()
}

fn is_empty_array_init(statement: &Node<'_>, name: &str) -> bool {
    let Node::StmtExpression(expression) = statement else {
        return false;
    };
    let Some(Node::ExprAssign(assign)) = &expression.expr else {
        return false;
    };
    let Some(Node::ExprArray(array)) = &assign.expr else {
        return false;
    };
    array.items.as_ref().is_none_or(|items| items.is_empty()) && variable_name(assign.var.as_ref()) == Some(name)
}

/// Whether the statements are the function's own body, where the variable
/// starts out undefined unless it is a parameter or a closure import.
fn is_body<'a>(statements: &[Node<'a>], function: &Node<'a>, name: &str) -> bool {
    let (body, parameters) = match function {
        Node::StmtFunction(node) => (node.stmts.as_deref(), node.params.as_deref()),
        Node::StmtClassMethod(node) => (
            match &node.stmt {
                Some(Node::StmtStmtList(list)) => list.stmts.as_deref(),
                _ => None,
            },
            node.params.as_deref(),
        ),
        Node::ExprClosure(node) => {
            if node.uses.as_ref().is_some_and(|uses| !uses.is_empty()) {
                return false;
            }
            (node.stmts.as_deref(), node.params.as_deref())
        }
        _ => (None, None),
    };
    let body = body.unwrap_or_default();
    if body.is_empty() || !std::ptr::eq(body.as_ptr(), statements.as_ptr()) {
        return false;
    }
    !parameters.unwrap_or_default().iter().any(|parameter| {
        matches!(parameter, Node::Parameter(parameter) if variable_name(parameter.var.as_ref()) == Some(name))
    })
}

/// Whether something outside the block could still see the variable: a
/// reference, a global or static binding, or a finally block.
fn is_bound(function: &Node<'_>, name: &str) -> bool {
    let mut bound = false;
    nodewalk::inspect(function, &mut |node| {
        bound = bound
            || match node {
                Node::ExprAssignReference(_) | Node::StmtGlobal(_) | Node::StmtStatic(_) | Node::StmtFinally(_) => {
                    mentions_variable(node, name)
                }
                Node::ExprClosureUse(expr) => expr.ampersand_tkn.is_some() && mentions_variable(node, name),
                Node::Parameter(expr) => expr.ampersand_tkn.is_some() && mentions_option(expr.var.as_ref(), name),
                Node::StmtForeach(expr) => expr.ampersand_tkn.is_some() && mentions_option(expr.var.as_ref(), name),
                Node::ExprArrayItem(expr) => expr.ampersand_tkn.is_some() && mentions_option(expr.val.as_ref(), name),
                _ => false,
            };
        !bound
    });
    bound
}

fn returns_by_reference(function: &Node<'_>) -> bool {
    match function {
        Node::StmtFunction(node) => node.ampersand_tkn.is_some(),
        Node::StmtClassMethod(node) => node.ampersand_tkn.is_some(),
        Node::ExprClosure(node) => node.ampersand_tkn.is_some(),
        _ => false,
    }
}

/// Spots `new Foo($a, $b)`, which reads better on its own line.
fn is_new_with_arguments(expr: &Node<'_>) -> bool {
    let Node::ExprNew(new) = expr else {
        return false;
    };
    match new.args.as_deref().unwrap_or_default() {
        [] => false,
        [Node::Argument(argument)] if argument.variadic_tkn.is_some() && argument.expr.is_none() => false,
        _ => true,
    }
}

fn mentions_option(node: Option<&Node<'_>>, name: &str) -> bool {
    node.is_some_and(|node| mentions_variable(node, name))
}

fn mentions_variable(node: &Node<'_>, name: &str) -> bool {
    let mut found = false;
    nodewalk::inspect(node, &mut |child| {
        if variable_name(Some(child)) == Some(name) {
            found = true;
        }
        !found
    });
    found
}

fn variable_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::ExprVariable(variable)) = node else {
        return None;
    };
    match &variable.name {
        Some(Node::Identifier(identifier)) => std::str::from_utf8(identifier.value.unwrap_or_default()).ok(),
        _ => None,
    }
}

fn whitespace<'a>(arena: &'a Arena, value: &str) -> Trivia<'a> {
    if value.is_empty() {
        return None;
    }
    tokens::whitespace(arena, value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&InlineArrayReturnAssign, source, expected);
    }

    #[test]
    fn inlines_keyed_assigns_after_an_empty_start() {
        check(
            "<?php\nfunction run()\n{\n    $person = [];\n    $person['name'] = 'Timmy';\n    $person['surname'] = 'Back';\n    return $person;\n}",
            "<?php\nfunction run()\n{\n    return [\n        'name' => 'Timmy',\n        'surname' => 'Back',\n    ];\n}",
        );
    }

    #[test]
    fn inlines_a_function_body_without_a_start_merging_nested_keys() {
        check(
            "<?php\nfunction run()\n{\n    $data[0]['date'] = $date;\n    $data[0]['plus'] = +5;\n    $data[1]['minus'] = -6;\n    return $data;\n}",
            "<?php\nfunction run()\n{\n    return [\n        ['date' => $date, 'plus' => +5],\n        ['minus' => -6],\n    ];\n}",
        );
    }

    #[test]
    fn inlines_appends_and_keeps_the_leading_comment() {
        check(
            "<?php\nfunction run()\n{\n    // build\n    $items = [];\n    $items[] = 'Timmy';\n    $items['surname'] = 'Back';\n    return $items;\n}",
            "<?php\nfunction run()\n{\n    // build\n    return [\n        'Timmy',\n        'surname' => 'Back',\n    ];\n}",
        );
    }

    #[test]
    fn inlines_items_after_a_negative_key() {
        check(
            "<?php\nfunction run()\n{\n    $items[-5] = 'a';\n    $items[0] = 'b';\n    $items[1] = 'c';\n    $items[] = 'd';\n    return $items;\n}",
            "<?php\nfunction run()\n{\n    return [\n        -5 => 'a',\n        0 => 'b',\n        'c',\n        'd',\n    ];\n}",
        );
    }

    #[test]
    fn inlines_items_appended_to_nested_arrays() {
        check(
            "<?php\nfunction run()\n{\n    $events['save'][] = ['onSave', 255];\n    $events['delete'][] = ['onDelete', 255];\n    $events['delete'][] = ['onDeleteLate', -10];\n    return $events;\n}",
            "<?php\nfunction run()\n{\n    return [\n        'save' => [['onSave', 255]],\n        'delete' => [['onDelete', 255], ['onDeleteLate', -10]],\n    ];\n}",
        );
    }

    #[test]
    fn moves_the_lines_of_a_multi_line_item_along() {
        check(
            "<?php\nfunction run()\n{\n    $items = [];\n    $items['a'] = [\n        'b' => 1,\n\n        'c' => 2,\n    ];\n    return $items;\n}",
            "<?php\nfunction run()\n{\n    return [\n        'a' => [\n            'b' => 1,\n\n            'c' => 2,\n        ],\n    ];\n}",
        );
    }

    #[test]
    fn keeps_a_parameter_without_a_start() {
        let source = "<?php\nfunction run($person)\n{\n    $person['name'] = 'Timmy';\n    $person['id'] = 1;\n    return $person;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_by_reference_parameter() {
        let source = "<?php\nfunction run(&$person)\n{\n    $person = [];\n    $person['name'] = 'Timmy';\n    return $person;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_value_that_reads_the_array() {
        let source = "<?php\nfunction run()\n{\n    $items = [];\n    $items['a'] = 1;\n    $items['b'] = $items['a'];\n    return $items;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_self_referencing_value_in_an_expression_or_arrow_function() {
        let source = "<?php\nfinal class SkipSelfReferencingValue\n{\n    public function run()\n    {\n        $x = [];\n        $x['a'] = 1;\n        $x['b'] = $x['a'] + 1;\n\n        return $x;\n    }\n\n    public function runWithClosure()\n    {\n        $x = [];\n        $x['a'] = 1;\n        $x['b'] = fn () => $x['a'];\n\n        return $x;\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_dynamic_key() {
        let source = "<?php\nfunction run()\n{\n    $items = [];\n    $items[$key] = 1;\n    return $items;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_nested_key_that_would_merge_into_an_earlier_item() {
        let source = "<?php\nfunction run()\n{\n    $items['a']['x'] = 1;\n    $items['b'] = 2;\n    $items['a']['y'] = 3;\n    return $items;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_nested_key_into_an_index_an_append_may_have_taken() {
        let source =
            "<?php\nfunction run()\n{\n    $items[] = 'first';\n    $items[0]['x'] = 1;\n    return $items;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_nested_key_into_a_plain_value() {
        let source = "<?php\nfunction run()\n{\n    $items['a'] = 1;\n    $items['a']['x'] = 2;\n    return $items;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_comment_between_the_assigns() {
        let source = "<?php\nfunction run()\n{\n    $items = [];\n    $items['a'] = 1;\n    // second\n    $items['b'] = 2;\n    return $items;\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_global_variable() {
        let source = "<?php\nfunction run()\n{\n    global $items;\n    if ($a) {\n        $items = [];\n        $items['a'] = 1;\n        return $items;\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_inner_block_without_a_start() {
        let source = "<?php\nfunction run()\n{\n    $items['z'] = 0;\n    if ($a) {\n        $items['a'] = 1;\n        $items['b'] = 2;\n        return $items;\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_constructed_object_with_arguments() {
        let source =
            "<?php\nfunction run()\n{\n    $items = [];\n    $items[] = new Item('Tom', 99);\n    return $items;\n}";
        check(source, source);
    }

    #[test]
    fn drops_the_var_tag_of_the_variable() {
        check(
            "<?php\nfunction run()\n{\n    // the person\n    /** @var array<string, string> $person */\n    $person = [];\n    $person['name'] = 'Timmy';\n    $person['id'] = 1;\n    return $person;\n}",
            "<?php\nfunction run()\n{\n    // the person\n    return [\n        'name' => 'Timmy',\n        'id' => 1,\n    ];\n}",
        );
    }
}
