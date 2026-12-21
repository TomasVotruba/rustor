//! Rewrites `while (list($key, $value) = each($array))` as
//! `foreach ($array as $key => $value)`. each() was deprecated in PHP 7.2 and
//! removed in 8.0. A list taking only the key iterates array_keys() instead.

use php_parser::ast::{Arena, Argument, ExprFunctionCall, ExprList, IntoNode, Name, Node, StmtForeach, StmtWhile};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::name_part;
use rustor_base::rule::internal::{blankline, funccall, nodewalk, sideeffect, tokens};

/// Replaces a while/each() loop with foreach.
#[derive(Default)]
pub struct WhileEachToForeach {
    php_version: Option<Version>,
}

impl WhileEachToForeach {
    pub fn with_version(php_version: Option<Version>) -> Self {
        WhileEachToForeach { php_version }
    }
}

impl Rule for WhileEachToForeach {
    fn name(&self) -> &'static str {
        "while-each-to-foreach"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["while"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 2)))
        {
            return false;
        }
        let mut changed = false;
        nodewalk::replace(root, &mut |node| {
            // the rewrite takes the loop apart once it is eligible, even when it then gives up
            if let Node::StmtWhile(while_statement) = node
                && eligible(while_statement).is_some()
            {
                changed = true;
            }
            as_foreach(context.arena, node)
        });
        changed
    }
}

/// What a list assigns: the position of the key and of the value among its
/// items, and whether it takes the key alone.
struct Targets {
    key: Option<usize>,
    value: usize,
    keys_only: bool,
}

/// The foreach a `while (list(...) = each($array))` loop stands for. The list
/// must take a key, a value or both into plain variables; a comment inside the
/// condition would be lost, so such a loop is left alone.
fn as_foreach<'a>(arena: &'a Arena, node: &mut Node<'a>) -> Option<Node<'a>> {
    let Node::StmtWhile(while_statement) = node else {
        return None;
    };
    let targets = eligible(while_statement)?;
    let Some(Node::ExprAssign(assign)) = while_statement.cond.as_mut() else {
        return None;
    };
    let mut each_call = assign.expr.take()?;
    if let Node::ExprErrorSuppress(suppress) = each_call {
        each_call = suppress.expr.take()?;
    }
    let Node::ExprFunctionCall(call) = &mut each_call else {
        return None;
    };
    let mut iterated = funccall::take_argument_expressions(call).into_iter().next()?;
    let Some(Node::ExprList(list)) = assign.var.as_mut() else {
        return None;
    };
    let mut values = list_values(list);
    let mut value_var = values.get_mut(targets.value)?.take()?;
    let key_var = targets.key.and_then(|key| values.get_mut(key)?.take());

    nodewalk::set_leading_trivia(arena, &mut iterated, None);
    if targets.keys_only {
        iterated = array_keys(arena, iterated);
    }
    let spaced = || tokens::whitespace(arena, " ");
    nodewalk::set_leading_trivia(arena, &mut value_var, spaced());

    let while_token = while_statement.while_tkn?;
    let mut foreach = StmtForeach {
        foreach_tkn: Some(tokens::with_trivia(
            arena,
            tokens::token(arena, TokenId::T_FOREACH, "foreach"),
            while_token.free_floating,
        )),
        open_parenthesis_tkn: Some(tokens::with_trivia(arena, tokens::char_token(arena, b'('), spaced())),
        expr: Some(iterated),
        as_tkn: Some(tokens::with_trivia(
            arena,
            tokens::token(arena, TokenId::T_AS, "as"),
            spaced(),
        )),
        var: Some(value_var),
        close_parenthesis_tkn: while_statement.close_parenthesis_tkn,
        stmt: while_statement.stmt.take(),
        ..Default::default()
    };
    // Rector prints the new foreach afresh: the brace opens on its line and the
    // body runs one statement a line
    if let Some(Node::StmtStmtList(body)) = foreach.stmt.as_mut()
        && let Some(open) = body.open_curly_bracket_tkn
        && nodewalk::token_comments(Some(open)).is_empty()
    {
        body.open_curly_bracket_tkn = Some(tokens::with_trivia(arena, open, spaced()));
        let statements = body.stmts.as_deref_mut().unwrap_or_default();
        blankline::collapse(arena, statements, &mut body.close_curly_bracket_tkn);
    }
    if let Some(mut key_var) = key_var {
        nodewalk::set_leading_trivia(arena, &mut key_var, spaced());
        foreach.key = Some(key_var);
        foreach.double_arrow_tkn = Some(tokens::with_trivia(
            arena,
            tokens::token(arena, TokenId::T_DOUBLE_ARROW, "=>"),
            spaced(),
        ));
    }
    Some(foreach.node(arena))
}

/// The targets of a loop that can become a foreach.
fn eligible(while_statement: &StmtWhile<'_>) -> Option<Targets> {
    if while_statement.while_tkn.is_none() || while_statement.colon_tkn.is_some() {
        return None;
    }
    let Some(cond @ Node::ExprAssign(assign)) = &while_statement.cond else {
        return None;
    };
    let Some(Node::ExprList(list)) = &assign.var else {
        return None;
    };
    let mut each_call = assign.expr.as_ref()?;
    if let Node::ExprErrorSuppress(suppress) = each_call {
        each_call = suppress.expr.as_ref()?;
    }
    funccall::named(each_call, "each", 1)?;
    let targets = list_targets(list)?;
    if !nodewalk::comment_text(cond).is_empty()
        || !nodewalk::token_comments(while_statement.open_parenthesis_tkn).is_empty()
        || !nodewalk::token_comments(while_statement.close_parenthesis_tkn).is_empty()
    {
        return None;
    }
    Some(targets)
}

/// Reads what the list assigns: `list($key, $value)`, `list(, $value)`, or the
/// key alone as `list($key)` or `list($key,)`, which iterate the keys.
fn list_targets(list: &ExprList<'_>) -> Option<Targets> {
    let items = list.items.as_deref().unwrap_or_default();
    if items.is_empty() || items.len() > 2 {
        return None;
    }
    let mut present = Vec::new();
    for item in items {
        let Node::ExprArrayItem(item) = item else {
            return None;
        };
        if item.key.is_some() || item.ampersand_tkn.is_some() || item.ellipsis_tkn.is_some() {
            return None;
        }
        if item.val.as_ref().is_some_and(|value| !sideeffect::free(value)) {
            return None;
        }
        present.push(item.val.is_some());
    }
    match present.as_slice() {
        [true] | [true, false] => Some(Targets {
            key: None,
            value: 0,
            keys_only: true,
        }),
        [first, true] => Some(Targets {
            key: first.then_some(0),
            value: 1,
            keys_only: false,
        }),
        _ => None,
    }
}

/// The value slots of the list items, in order.
fn list_values<'t, 'a>(list: &'t mut ExprList<'a>) -> Vec<&'t mut Option<Node<'a>>> {
    list.items
        .iter_mut()
        .flatten()
        .filter_map(|item| match item {
            Node::ExprArrayItem(item) => Some(&mut item.val),
            _ => None,
        })
        .collect()
}

fn array_keys<'a>(arena: &'a Arena, iterated: Node<'a>) -> Node<'a> {
    let mut parts = php_parser::ast::Vec::new_in(arena);
    parts.push(name_part(arena, "array_keys", None));
    let mut args = php_parser::ast::Vec::new_in(arena);
    args.push(
        Argument {
            expr: Some(iterated),
            ..Default::default()
        }
        .node(arena),
    );
    ExprFunctionCall {
        function: Some(
            Name {
                parts: Some(parts),
                ..Default::default()
            }
            .node(arena),
        ),
        open_parenthesis_tkn: Some(tokens::char_token(arena, b'(')),
        args: Some(args),
        close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
        ..Default::default()
    }
    .node(arena)
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::WhileEachToForeach;
    use rustor_base::testing::assert_rule;

    fn assert(source: &str, expected: &str) {
        assert_rule(&WhileEachToForeach::default(), source, expected);
    }

    #[test]
    fn converts_a_key_and_value_list() {
        assert(
            r"<?php
// before
while (list($key, $callback) = each($callbacks)) {
    // inside
}",
            r"<?php
// before
foreach ($callbacks as $key => $callback) {
    // inside
}",
        );
    }

    #[test]
    fn opens_the_brace_on_the_foreach_line() {
        assert(
            r"<?php
while (list($key, $value) = each($items))
{
    echo $key;

    echo $value;
}",
            r"<?php
foreach ($items as $key => $value) {
    echo $key;
    echo $value;
}",
        );
    }

    #[test]
    fn converts_a_value_only_list() {
        assert(
            r"<?php while (list(, $line) = each($lines)) {
    $out[] = $line;
}",
            r"<?php foreach ($lines as $line) {
    $out[] = $line;
}",
        );
    }

    #[test]
    fn converts_a_key_only_list_over_the_keys() {
        assert(
            r"<?php while (list($module) = each($modules)) {
    echo $module;
}",
            r"<?php foreach (array_keys($modules) as $module) {
    echo $module;
}",
        );
    }

    #[test]
    fn converts_a_key_list_with_a_trailing_comma_over_the_keys() {
        assert(
            r"<?php while(list($name,) = each($names)) {
    echo $name;
}",
            r"<?php foreach (array_keys($names) as $name) {
    echo $name;
}",
        );
    }

    #[test]
    fn converts_a_silenced_each() {
        assert(
            r"<?php while (list(, $item) = @each($items)) {
}",
            r"<?php foreach ($items as $item) {
}",
        );
    }

    #[test]
    fn converts_a_short_list() {
        assert(
            r"<?php while ([$key, $value] = each($items)) {
}",
            r"<?php foreach ($items as $key => $value) {
}",
        );
    }

    #[test]
    fn leaves_a_list_with_three_targets_untouched() {
        assert(
            r"<?php while (list($a, $b, $c) = each($items)) {
}",
            r"<?php while (list($a, $b, $c) = each($items)) {
}",
        );
    }

    #[test]
    fn leaves_another_call_untouched() {
        assert(
            r"<?php while (list($key, $value) = next($items)) {
}",
            r"<?php while (list($key, $value) = next($items)) {
}",
        );
    }

    #[test]
    fn leaves_a_condition_with_a_comment_untouched() {
        assert(
            r"<?php while (list($key, $value) = /* walk */ each($items)) {
}",
            r"<?php while (list($key, $value) = /* walk */ each($items)) {
}",
        );
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php while (list($key, $value) = each($items)) {\n}";
        assert_rule(
            &WhileEachToForeach::with_version(Some(Version::new(7, 1))),
            source,
            source,
        );
    }
}
