//! Drops the key variable of a `foreach ($x as $key => $value)` when nothing
//! in the same function scope reads it, along with a `@var` line for it in the
//! docblock above. A scope that reaches variables by a runtime name -
//! compact(), $$name, eval, include - keeps every key.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Arena, Node, StmtForeach};
use php_parser::token::{Token, TokenId};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::{docblock, funccall, nodeutil, nodewalk, tokens};

/// Functions that reach the variables of the calling scope by name.
const DYNAMIC_ACCESS_FUNCTIONS: &[&str] = &["compact", "extract", "get_defined_vars", "parse_str"];

/// Removes the unread key variable of a keyed foreach.
pub struct RemoveUnusedForeachKey;

impl Rule for RemoveUnusedForeachKey {
    fn name(&self) -> &'static str {
        "remove-unused-foreach-key"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["foreach"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            if matches!(
                node,
                Node::Root(_)
                    | Node::StmtFunction(_)
                    | Node::StmtClassMethod(_)
                    | Node::ExprClosure(_)
                    | Node::ExprArrowFunction(_)
            ) {
                changed |= process_scope(arena, node);
            }
            true
        });
        changed
    }
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

/// Drops the key of every keyed foreach in the scope whose key name is never
/// read within it. Returns whether it dropped any.
fn process_scope<'a>(arena: &'a Arena, scope: &mut Node<'a>) -> bool {
    let mut droppable: HashMap<usize, String> = HashMap::new();
    {
        let mut key_nodes = HashSet::new();
        let mut read_count: HashMap<&str, usize> = HashMap::new();
        let mut keyed_foreaches = Vec::new();
        let mut dynamic_access = false;
        nodewalk::inspect(scope, &mut |node| {
            match node {
                Node::ExprFunctionCall(call) => {
                    if funccall::single_name_part(call.function.as_ref()).is_some_and(|part| {
                        DYNAMIC_ACCESS_FUNCTIONS.contains(&nodeutil::text(part.value).to_lowercase().as_str())
                    }) {
                        dynamic_access = true;
                    }
                }
                Node::ExprEval(_)
                | Node::ExprInclude(_)
                | Node::ExprIncludeOnce(_)
                | Node::ExprRequire(_)
                | Node::ExprRequireOnce(_) => dynamic_access = true,
                Node::StmtForeach(foreach) => {
                    if let Some(key) = foreach.key.as_ref()
                        && let Some(name) = key_name(foreach)
                    {
                        key_nodes.insert(address(key));
                        keyed_foreaches.push((node, name));
                    }
                }
                Node::ExprVariable(variable) if !key_nodes.contains(&address(node)) => {
                    match nodeutil::identifier_name(variable.name.as_ref()) {
                        Some(name) => *read_count.entry(name).or_default() += 1,
                        None => dynamic_access = true,
                    }
                }
                _ => {}
            }
            true
        });
        if dynamic_access {
            return false;
        }
        for (node, name) in keyed_foreaches {
            let Node::StmtForeach(foreach) = node else {
                continue;
            };
            if read_count.get(name).copied().unwrap_or_default() != 0 || drop_would_lose_comment(foreach) {
                continue;
            }
            droppable.insert(address(node), name.to_string());
        }
    }
    if droppable.is_empty() {
        return false;
    }
    let mut changed = false;
    nodewalk::inspect_mut(scope, &mut |node| {
        if let Some(name) = droppable.get(&address(node))
            && let Node::StmtForeach(foreach) = node
        {
            drop_key(arena, foreach);
            drop_key_var_tag(arena, foreach, name);
            changed = true;
        }
        true
    });
    changed
}

/// The plain variable name a foreach binds its key to.
fn key_name<'a>(foreach: &StmtForeach<'a>) -> Option<&'a str> {
    let Some(Node::ExprVariable(variable)) = foreach.key.as_ref() else {
        return None;
    };
    nodeutil::identifier_name(variable.name.as_ref())
}

/// Removes the key and its `=>`, moving the whitespace that followed `as`
/// onto whatever now comes first - the ampersand of a by-reference value,
/// otherwise the value variable.
fn drop_key<'a>(arena: &'a Arena, foreach: &mut StmtForeach<'a>) {
    if let Some(key_leading) = foreach.key.as_ref().and_then(nodewalk::leading_token) {
        let trivia = key_leading.free_floating;
        if let Some(ampersand) = foreach.ampersand_tkn {
            foreach.ampersand_tkn = Some(tokens::with_trivia(arena, ampersand, trivia));
        } else if let Some(var) = foreach.var.as_mut() {
            nodewalk::set_leading_trivia(arena, var, trivia);
        }
    }
    foreach.key = None;
    foreach.double_arrow_tkn = None;
}

/// Removes a `@var Type $key` line for the dropped key from the docblock above
/// the foreach, and the whole docblock once nothing is left in it.
fn drop_key_var_tag<'a>(arena: &'a Arena, foreach: &mut StmtForeach<'a>, name: &str) {
    let Some((doc_index, comment)) = docblock::doc_comment(foreach.foreach_tkn) else {
        return;
    };
    let lines: Vec<&str> = comment.split('\n').collect();
    let kept: Vec<&str> = lines
        .iter()
        .copied()
        .filter(|line| !is_key_var_line(line, name))
        .collect();
    if kept.len() == lines.len() {
        return;
    }
    let pruned = docblock::tidy(&kept.join("\n"));
    if let Some(carrier) = foreach.foreach_tkn.as_mut() {
        docblock::update(arena, carrier, doc_index, &pruned);
    }
}

/// Whether a docblock line is just `@var Type $name`. A line that also opens
/// or closes a multi-line docblock only matches when it is the whole
/// single-line docblock.
fn is_key_var_line(line: &str, name: &str) -> bool {
    let trimmed = line.trim();
    let opens = trimmed.starts_with("/*");
    let closes = trimmed.ends_with("*/");
    if opens != closes {
        return false;
    }
    let trimmed = trimmed.strip_prefix("/**").unwrap_or(trimmed);
    let trimmed = trimmed.strip_suffix("*/").unwrap_or(trimmed);
    let trimmed = trimmed.strip_prefix('*').unwrap_or(trimmed);
    let fields: Vec<&str> = trimmed.split_whitespace().collect();
    fields.len() == 3 && fields[0] == "@var" && fields[2] == name
}

/// Whether removing the key would discard a comment on the dropped `=>` or on
/// the overwritten whitespace before the value.
fn drop_would_lose_comment(foreach: &StmtForeach<'_>) -> bool {
    let overwritten = foreach
        .ampersand_tkn
        .or_else(|| foreach.var.as_ref().and_then(nodewalk::leading_token));
    token_has_comment(foreach.double_arrow_tkn) || token_has_comment(overwritten)
}

fn token_has_comment(carrier: Option<&Token<'_>>) -> bool {
    carrier
        .and_then(|carrier| carrier.free_floating)
        .unwrap_or_default()
        .iter()
        .any(|trivia| trivia.id == TokenId::T_COMMENT || trivia.id == TokenId::T_DOC_COMMENT)
}

#[cfg(test)]
mod tests {
    use super::RemoveUnusedForeachKey;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&RemoveUnusedForeachKey, source, expected);
    }

    #[test]
    fn drops_a_key_the_body_never_reads() {
        check(
            r#"<?php foreach ($items as $key => $value) { echo $value; }"#,
            r#"<?php foreach ($items as $value) { echo $value; }"#,
        );
    }

    #[test]
    fn drops_a_key_the_body_never_reads_tight_spacing() {
        check(
            r#"<?php foreach ($items as $key=>$value) { echo $value; }"#,
            r#"<?php foreach ($items as $value) { echo $value; }"#,
        );
    }

    #[test]
    fn keeps_the_ampersand_of_a_by_reference_value() {
        check(
            r#"<?php foreach ($items as $key => &$value) { $value++; }"#,
            r#"<?php foreach ($items as &$value) { $value++; }"#,
        );
    }

    #[test]
    fn keeps_a_key_read_in_the_body() {
        check(
            r#"<?php foreach ($items as $key => $value) { echo $key; }"#,
            r#"<?php foreach ($items as $key => $value) { echo $key; }"#,
        );
    }

    #[test]
    fn keeps_a_key_read_after_the_loop_in_the_same_scope() {
        check(
            r#"<?php function run($items) { foreach ($items as $key => $value) { echo $value; } return $key; }"#,
            r#"<?php function run($items) { foreach ($items as $key => $value) { echo $value; } return $key; }"#,
        );
    }

    #[test]
    fn keeps_a_key_read_before_the_loop_in_the_same_scope() {
        check(
            r#"<?php function run($items, $key) { echo $key; foreach ($items as $key => $value) { echo $value; } }"#,
            r#"<?php function run($items, $key) { echo $key; foreach ($items as $key => $value) { echo $value; } }"#,
        );
    }

    #[test]
    fn keeps_a_key_captured_by_a_nested_closure() {
        check(
            r#"<?php function run($items) { foreach ($items as $key => $value) { $log = function () use ($key) { return $key; }; } }"#,
            r#"<?php function run($items) { foreach ($items as $key => $value) { $log = function () use ($key) { return $key; }; } }"#,
        );
    }

    #[test]
    fn keeps_a_key_read_by_a_nested_arrow_function() {
        check(
            r#"<?php function run($items) { foreach ($items as $key => $value) { $fn = fn() => $key; } }"#,
            r#"<?php function run($items) { foreach ($items as $key => $value) { $fn = fn() => $key; } }"#,
        );
    }

    #[test]
    fn drops_keys_of_two_independent_methods_sharing_a_name() {
        check(
            r#"<?php class C { function a($items) { foreach ($items as $key => $value) { echo $value; } } function b($rows) { foreach ($rows as $key => $row) { echo $row; } } }"#,
            r#"<?php class C { function a($items) { foreach ($items as $value) { echo $value; } } function b($rows) { foreach ($rows as $row) { echo $row; } } }"#,
        );
    }

    #[test]
    fn keeps_a_key_read_by_a_later_foreach_in_the_same_scope() {
        check(
            r#"<?php function run($first, $second) { foreach ($first as $key => $value) { echo $value; } foreach ($second as $row) { echo $key; } }"#,
            r#"<?php function run($first, $second) { foreach ($first as $key => $value) { echo $value; } foreach ($second as $row) { echo $key; } }"#,
        );
    }

    #[test]
    fn keeps_a_key_used_in_a_nested_foreach_body() {
        check(
            r#"<?php foreach ($rows as $key => $row) { foreach ($row as $inner) { echo $key; } }"#,
            r#"<?php foreach ($rows as $key => $row) { foreach ($row as $inner) { echo $key; } }"#,
        );
    }

    #[test]
    fn leaves_a_foreach_without_a_key_untouched() {
        check(
            r#"<?php foreach ($items as $value) { echo $value; }"#,
            r#"<?php foreach ($items as $value) { echo $value; }"#,
        );
    }

    #[test]
    fn keeps_a_key_when_a_comment_sits_before_the_value() {
        check(
            r#"<?php foreach ($items as $key => /* the value */ $value) { echo $value; }"#,
            r#"<?php foreach ($items as $key => /* the value */ $value) { echo $value; }"#,
        );
    }

    #[test]
    fn keeps_a_key_read_through_compact() {
        check(
            r#"<?php function run($items) { foreach ($items as $key => $value) { save(compact('key', 'value')); } }"#,
            r#"<?php function run($items) { foreach ($items as $key => $value) { save(compact('key', 'value')); } }"#,
        );
    }

    #[test]
    fn keeps_a_key_read_through_a_nested_compact_array() {
        check(
            r#"<?php function run($items) { foreach ($items as $key => $value) { save(compact(['key'], 'value')); } }"#,
            r#"<?php function run($items) { foreach ($items as $key => $value) { save(compact(['key'], 'value')); } }"#,
        );
    }

    #[test]
    fn keeps_a_key_when_the_scope_reads_get_defined_vars() {
        check(
            r#"<?php function run($items) { foreach ($items as $key => $value) { echo $value; } return get_defined_vars(); }"#,
            r#"<?php function run($items) { foreach ($items as $key => $value) { echo $value; } return get_defined_vars(); }"#,
        );
    }

    #[test]
    fn keeps_a_key_when_the_scope_reads_a_variable_variable() {
        check(
            r#"<?php function run($items, $name) { foreach ($items as $key => $value) { echo $$name; } }"#,
            r#"<?php function run($items, $name) { foreach ($items as $key => $value) { echo $$name; } }"#,
        );
    }

    #[test]
    fn keeps_a_key_when_the_scope_includes_a_file() {
        check(
            r#"<?php function run($items) { foreach ($items as $key => $value) { include 'row.php'; } }"#,
            r#"<?php function run($items) { foreach ($items as $key => $value) { include 'row.php'; } }"#,
        );
    }

    #[test]
    fn drops_a_key_when_compact_sits_in_another_method() {
        check(
            r#"<?php class C { function a($items) { foreach ($items as $key => $value) { echo $value; } } function b($key) { return compact('key'); } }"#,
            r#"<?php class C { function a($items) { foreach ($items as $value) { echo $value; } } function b($key) { return compact('key'); } }"#,
        );
    }

    #[test]
    fn drops_the_var_tag_of_a_dropped_key() {
        check(
            "<?php\n/**\n * @var int $key\n * @var string $value\n */\nforeach ($items as $key => $value) { echo $value; }",
            "<?php\n/**\n * @var string $value\n */\nforeach ($items as $value) { echo $value; }",
        );
    }

    #[test]
    fn drops_a_single_line_docblock_holding_only_the_var_tag_of_a_dropped_key() {
        check(
            "<?php\n/** @var int $key */\nforeach ($items as $key => $value) { echo $value; }",
            "<?php\nforeach ($items as $value) { echo $value; }",
        );
    }

    #[test]
    fn drops_an_unread_key_even_when_the_value_is_read_as_an_array_element() {
        check(
            r#"<?php foreach ($items as $key => $value) { $out[] = $value; }"#,
            r#"<?php foreach ($items as $value) { $out[] = $value; }"#,
        );
    }
}
