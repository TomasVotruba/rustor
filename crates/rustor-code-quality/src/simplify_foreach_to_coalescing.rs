//! Replaces a loop that only looks up one key,
//!
//! ```php
//! foreach ($map as $key => $value) {
//!     if ($key === $needle) {
//!         return $value;
//!     }
//! }
//! return $default;
//! ```
//!
//! with `return $map[$needle] ?? $default;`, and the assigning form `if ($key === $needle) { $target = $value; }`
//! with `$target = $map[$needle] ?? $target;`. As in Rector, the iterated expression must natively be an array - a
//! typed parameter, an array local or a `$this->property` typed `array` - and a null value or a key PHP casts (a
//! numeric string) is looked up as Rector does. On top of that the needle must be pure and not read the loop
//! variables, and in the assigning form the loop variables must not be read after the loop.

use std::collections::HashSet;

use php_parser::ast::{
    Arena, ExprArrayDimFetch, ExprAssign, ExprBinaryCoalesce, ExprBinaryIdentical, IntoNode, Node, StmtClass,
    StmtExpression, StmtForeach, StmtIf, StmtReturn,
};
use php_parser::token::{Token, TokenId};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::flow::Atom;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{
    clone, indentation, inspect, rewrite_statements, set_leading_trivia, token_text,
};
use rustor_base::rule::internal::types::Types;
use rustor_base::rule::internal::{classscope, keptcomments, methodreturn, precedence, samefile, sideeffect, tokens};

/// Replaces a key-searching foreach with a `??` lookup.
#[derive(Default)]
pub struct SimplifyForeachToCoalescing;

impl SimplifyForeachToCoalescing {
    pub fn new() -> Self {
        Self
    }
}

impl Rule for SimplifyForeachToCoalescing {
    fn name(&self) -> &'static str {
        "simplify-foreach-to-coalescing"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let native_arrays = collect_native_arrays(root, context);
        let arena = context.arena;
        let mut changed = false;
        rewrite_statements(root, &mut |statements| {
            // Rector gives up on the whole list once a loop body uses another value, or an assigning loop compares
            // something other than its key
            for statement in statements.iter() {
                if let Node::StmtForeach(foreach) = statement
                    && let Some(lookup) = match_lookup(foreach, &native_arrays)
                    && (!lookup.uses_value || (lookup.assign && !has_key_side(lookup.condition, foreach)))
                {
                    return;
                }
            }

            let mut index = 0;
            while index < statements.len() {
                let Some(consumes_next) = plan(statements, index, &native_arrays) else {
                    index += 1;
                    continue;
                };
                changed = true;
                let next = if consumes_next {
                    Some(statements.remove(index + 1))
                } else {
                    None
                };
                let comments = folded_comments(arena, &statements[index], next.as_ref());
                if let Node::StmtForeach(foreach) = &mut statements[index]
                    && let Some(mut replacement) = build(arena, foreach, next)
                {
                    keptcomments::append(arena, &mut replacement, &comments);
                    statements[index] = replacement;
                }
                index += 1;
            }
        });
        changed
    }
}

/// The foreach loops, by address, whose iterated expression natively holds an array.
fn collect_native_arrays<'a>(root: &Node<'a>, context: &FileContext<'a>) -> HashSet<usize> {
    let types = context.file_object_types(root);
    let mut native_arrays = HashSet::new();
    classscope::walk(root, &mut |node, scope| {
        if let Node::StmtForeach(foreach) = node {
            let class = scope
                .class
                .filter(|_| scope.kind == classscope::Kind::Class && !scope.in_closure);
            if foreach
                .expr
                .as_ref()
                .is_some_and(|expr| is_native_array(expr, &types, class))
            {
                native_arrays.insert(address(foreach));
            }
        }
        true
    });
    native_arrays
}

fn address(foreach: &StmtForeach<'_>) -> usize {
    std::ptr::from_ref(foreach) as usize
}

/// The single `if` a matching loop body consists of.
struct Lookup<'t, 'a> {
    condition: &'t ExprBinaryIdentical<'a>,
    /// set for an assignment, unset for a return
    assign: bool,
    /// set when the return or the assigned value is the loop value
    uses_value: bool,
}

/// Reads `foreach ($array as $key => $value) { if (a === b) { X } }` where X is a return or an assignment to
/// anything but an array item.
fn match_lookup<'t, 'a>(foreach: &'t StmtForeach<'a>, native_arrays: &HashSet<usize>) -> Option<Lookup<'t, 'a>> {
    if foreach.key.is_none() || foreach.ampersand_tkn.is_some() || foreach.colon_tkn.is_some() {
        return None;
    }
    let if_node = lookup_if(foreach)?;
    let Some(Node::ExprBinaryIdentical(condition)) = if_node.cond.as_ref() else {
        return None;
    };
    if !native_arrays.contains(&address(foreach)) {
        return None;
    }

    match only_statement(if_node.stmt.as_ref())? {
        Node::StmtReturn(inner) => Some(Lookup {
            condition,
            assign: false,
            uses_value: inner
                .expr
                .as_ref()
                .is_some_and(|expr| same_node(Some(expr), foreach.var.as_ref())),
        }),
        Node::StmtExpression(inner) => {
            let Some(Node::ExprAssign(assign)) = inner.expr.as_ref() else {
                return None;
            };
            if matches!(assign.var, Some(Node::ExprArrayDimFetch(_))) {
                return None;
            }
            Some(Lookup {
                condition,
                assign: true,
                uses_value: same_node(assign.expr.as_ref(), foreach.var.as_ref()),
            })
        }
        _ => None,
    }
}

fn lookup_if<'t, 'a>(foreach: &'t StmtForeach<'a>) -> Option<&'t StmtIf<'a>> {
    let Some(Node::StmtIf(if_node)) = only_statement(foreach.stmt.as_ref()) else {
        return None;
    };
    if if_node.colon_tkn.is_some()
        || if_node.else_if.as_ref().is_some_and(|else_ifs| !else_ifs.is_empty())
        || if_node.r#else.is_some()
    {
        return None;
    }
    Some(if_node)
}

/// Whether the statement at index is a loop to replace, and whether the replacement also consumes the return
/// that follows it.
fn plan(statements: &[Node<'_>], index: usize, native_arrays: &HashSet<usize>) -> Option<bool> {
    let Node::StmtForeach(foreach) = &statements[index] else {
        return None;
    };
    let lookup = match_lookup(foreach, native_arrays)?;
    needle_of(lookup.condition, foreach)?;
    let mut merged = vec![&statements[index]];
    merged.extend(folded(foreach));

    if !lookup.assign {
        let Some(next @ Node::StmtReturn(fallback)) = statements.get(index + 1) else {
            return None;
        };
        merged.push(next);
        if fallback.expr.is_none() || !keptcomments::all_lead(&[&statements[index], next], &merged) {
            return None;
        }
        return Some(true);
    }

    let Some(Node::StmtExpression(inner)) = only_statement(lookup_if(foreach)?.stmt.as_ref()) else {
        return None;
    };
    let Some(Node::ExprAssign(assign)) = inner.expr.as_ref() else {
        return None;
    };
    let target = assign.var.as_ref()?;
    if !sideeffect::free(target)
        || reads_loop_variables(&statements[index + 1..], foreach)
        || !keptcomments::all_lead(&[&statements[index]], &merged)
    {
        return None;
    }
    Some(false)
}

/// The `if` of the loop and the statement in it.
fn folded<'t, 'a>(foreach: &'t StmtForeach<'a>) -> Vec<&'t Node<'a>> {
    let mut nodes = Vec::new();
    if let Some(if_statement @ Node::StmtIf(if_node)) = only_statement(foreach.stmt.as_ref()) {
        nodes.push(if_statement);
        nodes.extend(only_statement(if_node.stmt.as_ref()));
    }
    nodes
}

/// The comments inside the loop and above the return after it, which go above the new statement.
fn folded_comments<'a>(arena: &'a Arena, foreach_node: &Node<'a>, next: Option<&Node<'a>>) -> Vec<Token<'a>> {
    let Node::StmtForeach(foreach) = foreach_node else {
        return Vec::new();
    };
    let mut merged = folded(foreach);
    merged.extend(next);
    keptcomments::leading(arena, &merged, &indentation(foreach_node))
}

/// Builds the statement that replaces the loop, from the return that follows it when given.
fn build<'a>(arena: &'a Arena, foreach: &mut StmtForeach<'a>, next: Option<Node<'a>>) -> Option<Node<'a>> {
    let foreach_trivia = foreach.foreach_tkn.and_then(|token| token.free_floating);
    let key_text = foreach.key.as_ref().map(token_text);
    let array = foreach.expr.take()?;
    let if_node = match foreach.stmt.as_mut()? {
        Node::StmtStmtList(list) => list.stmts.as_mut()?.first_mut()?,
        statement => statement,
    };
    let Node::StmtIf(if_node) = if_node else {
        return None;
    };
    let Some(Node::ExprBinaryIdentical(condition)) = if_node.cond.as_mut() else {
        return None;
    };
    let needle = if condition.left.as_ref().map(token_text) == key_text {
        condition.right.take()?
    } else {
        condition.left.take()?
    };
    let fetch = lookup_fetch(arena, array, needle);

    if let Some(Node::StmtReturn(fallback)) = next {
        let mut right = fallback.expr.take()?;
        if !precedence::binds_tighter(&right, precedence::COALESCE) {
            right = precedence::wrap(arena, right);
        }
        set_leading_trivia(arena, &mut right, space(arena));
        return Some(
            StmtReturn {
                return_tkn: Some(tokens::with_trivia(
                    arena,
                    tokens::token(arena, TokenId::T_RETURN, "return"),
                    foreach_trivia,
                )),
                expr: Some(coalesce(arena, fetch, right)),
                semi_colon_tkn: Some(tokens::char_token(arena, b';')),
                ..Default::default()
            }
            .node(arena),
        );
    }

    let inner = match if_node.stmt.as_mut()? {
        Node::StmtStmtList(list) => list.stmts.as_mut()?.first_mut()?,
        statement => statement,
    };
    let Node::StmtExpression(inner) = inner else {
        return None;
    };
    let Some(Node::ExprAssign(assign)) = inner.expr.as_mut() else {
        return None;
    };
    let mut target = assign.var.take()?;
    let mut fallback = clone(arena, &target);
    set_leading_trivia(arena, &mut fallback, space(arena));
    set_leading_trivia(arena, &mut target, foreach_trivia);
    Some(
        StmtExpression {
            expr: Some(
                ExprAssign {
                    var: Some(target),
                    equal_tkn: Some(tokens::with_trivia(
                        arena,
                        tokens::char_token(arena, b'='),
                        space(arena),
                    )),
                    expr: Some(coalesce(arena, fetch, fallback)),
                    ..Default::default()
                }
                .node(arena),
            ),
            semi_colon_tkn: Some(tokens::char_token(arena, b';')),
            ..Default::default()
        }
        .node(arena),
    )
}

fn has_key_side(condition: &ExprBinaryIdentical<'_>, foreach: &StmtForeach<'_>) -> bool {
    same_node(condition.left.as_ref(), foreach.key.as_ref())
        || same_node(condition.right.as_ref(), foreach.key.as_ref())
}

/// The side of `$key === $needle` that is not the loop key. It is evaluated once instead of on every turn, so it
/// must be pure and must not read the loop variables.
fn needle_of<'t, 'a>(condition: &'t ExprBinaryIdentical<'a>, foreach: &StmtForeach<'a>) -> Option<&'t Node<'a>> {
    let needle = if same_node(condition.left.as_ref(), foreach.key.as_ref()) {
        condition.right.as_ref()
    } else if same_node(condition.right.as_ref(), foreach.key.as_ref()) {
        condition.left.as_ref()
    } else {
        return None;
    };
    if !sideeffect::pure(needle) || needle.is_some_and(|needle| mentions_loop_variable(needle, foreach)) {
        return None;
    }
    needle
}

/// Whether the iterated variable natively holds an array, or is `$this->property` of a property typed `array` in
/// the enclosing class.
fn is_native_array(expr: &Node<'_>, types: &Types<'_>, class: Option<&StmtClass<'_>>) -> bool {
    match expr {
        Node::ExprVariable(_) => types.bound(expr).is_some_and(|known| known.is(&Atom::ARRAY)),
        Node::ExprPropertyFetch(fetch) => {
            let Some(class) = class else {
                return false;
            };
            if !samefile::is_this(fetch.var.as_ref()) {
                return false;
            }
            identifier_name(fetch.prop.as_ref()).is_some_and(|name| has_array_property(class, name))
        }
        _ => false,
    }
}

fn has_array_property(class: &StmtClass<'_>, name: &str) -> bool {
    for statement in class.stmts.iter().flatten() {
        let Node::StmtPropertyList(property_list) = statement else {
            continue;
        };
        let is_array = property_list
            .r#type
            .as_ref()
            .and_then(methodreturn::type_text)
            .is_some_and(|type_text| type_text.eq_ignore_ascii_case("array"));
        if !is_array {
            continue;
        }
        for property in property_list.props.iter().flatten() {
            let Node::StmtProperty(property) = property else {
                continue;
            };
            if let Some(Node::ExprVariable(variable)) = property.var.as_ref()
                && let Some(property_name) = identifier_name(variable.name.as_ref())
                && property_name.strip_prefix('$').unwrap_or(property_name) == name
            {
                return !is_static(property_list.modifiers.as_deref());
            }
        }
    }
    false
}

fn is_static(modifiers: Option<&[Node<'_>]>) -> bool {
    modifiers
        .unwrap_or_default()
        .iter()
        .any(|modifier| identifier_name(Some(modifier)).is_some_and(|name| name.eq_ignore_ascii_case("static")))
}

/// Whether the statements after the loop mention its key or value variable, other than inside a later foreach
/// that binds the same name again.
fn reads_loop_variables(following: &[Node<'_>], foreach: &StmtForeach<'_>) -> bool {
    loop_variable_names(foreach).iter().any(|name| {
        following
            .iter()
            .any(|statement| mentions_outside_rebinding(statement, name))
    })
}

fn mentions_outside_rebinding(node: &Node<'_>, name: &str) -> bool {
    let mut found = false;
    inspect(node, &mut |child| {
        if found {
            return false;
        }
        if let Node::StmtForeach(later) = child
            && (variable_name(later.key.as_ref()) == name || variable_name(later.var.as_ref()) == name)
        {
            found = later
                .expr
                .as_ref()
                .is_some_and(|expr| mentions_outside_rebinding(expr, name));
            return false;
        }
        if variable_name(Some(child)) == name {
            found = true;
        }
        !found
    });
    found
}

fn mentions_loop_variable(node: &Node<'_>, foreach: &StmtForeach<'_>) -> bool {
    let names = loop_variable_names(foreach);
    let mut found = false;
    inspect(node, &mut |child| {
        if names.iter().any(|name| variable_name(Some(child)) == name) {
            found = true;
        }
        !found
    });
    found
}

/// The names the loop binds; a list destructuring binds several, so every variable inside the key and value
/// targets counts.
fn loop_variable_names(foreach: &StmtForeach<'_>) -> Vec<String> {
    let mut names = Vec::new();
    for target in [foreach.key.as_ref(), foreach.var.as_ref()].into_iter().flatten() {
        inspect(target, &mut |child| {
            let name = variable_name(Some(child));
            if !name.is_empty() {
                names.push(name.to_string());
            }
            true
        });
    }
    names
}

fn variable_name<'a>(node: Option<&Node<'a>>) -> &'a str {
    match node {
        Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()).unwrap_or_default(),
        _ => "",
    }
}

/// Builds `$array[$needle]`.
fn lookup_fetch<'a>(arena: &'a Arena, mut array: Node<'a>, mut needle: Node<'a>) -> Node<'a> {
    set_leading_trivia(arena, &mut array, space(arena));
    set_leading_trivia(arena, &mut needle, None);
    ExprArrayDimFetch {
        var: Some(array),
        open_bracket_tkn: Some(tokens::char_token(arena, b'[')),
        dim: Some(needle),
        close_bracket_tkn: Some(tokens::char_token(arena, b']')),
        ..Default::default()
    }
    .node(arena)
}

fn coalesce<'a>(arena: &'a Arena, left: Node<'a>, right: Node<'a>) -> Node<'a> {
    ExprBinaryCoalesce {
        left: Some(left),
        op_tkn: Some(tokens::with_trivia(
            arena,
            tokens::token(arena, TokenId::T_COALESCE, "??"),
            space(arena),
        )),
        right: Some(right),
        ..Default::default()
    }
    .node(arena)
}

fn same_node(first: Option<&Node<'_>>, second: Option<&Node<'_>>) -> bool {
    match (first, second) {
        (Some(first), Some(second)) => token_text(first) == token_text(second),
        _ => false,
    }
}

/// Unwraps a block holding a single statement.
fn only_statement<'t, 'a>(node: Option<&'t Node<'a>>) -> Option<&'t Node<'a>> {
    match node? {
        Node::StmtStmtList(list) => match list.stmts.as_deref() {
            Some([statement]) => Some(statement),
            _ => None,
        },
        node => Some(node),
    }
}

fn space(arena: &Arena) -> tokens::Trivia<'_> {
    tokens::whitespace(arena, " ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&SimplifyForeachToCoalescing::new(), source, expected);
    }

    #[test]
    fn folds_a_returning_loop_and_the_return_after_it() {
        check(
            "<?php\nfunction run(array $map, $current) {\n    foreach ($map as $old => $new) {\n        if ($current === $old) {\n            return $new;\n        }\n    }\n\n    return 45;\n}",
            "<?php\nfunction run(array $map, $current) {\n    return $map[$current] ?? 45;\n}",
        );
    }

    #[test]
    fn folds_an_assigning_loop_over_a_typed_array_property() {
        check(
            "<?php\nclass Mapper {\n    private array $map = [];\n    public function run($name, $node) {\n        foreach ($this->map as $old => $new) {\n            if ($name === $old) {\n                $node->value = $new;\n            }\n        }\n    }\n}",
            "<?php\nclass Mapper {\n    private array $map = [];\n    public function run($name, $node) {\n        $node->value = $this->map[$name] ?? $node->value;\n    }\n}",
        );
    }

    #[test]
    fn folds_consecutive_assigning_loops_reusing_the_loop_variables() {
        check(
            "<?php\nfunction run($input) {\n    $values = [];\n    $first = null;\n    $second = null;\n    foreach ($values as $key => $value) {\n        if ($key === $input) {\n            $first = $value;\n        }\n    }\n    foreach ($values as $key => $value) {\n        if ($input === $key) {\n            $second = $value;\n        }\n    }\n}",
            "<?php\nfunction run($input) {\n    $values = [];\n    $first = null;\n    $second = null;\n    $first = $values[$input] ?? $first;\n    $second = $values[$input] ?? $second;\n}",
        );
    }

    #[test]
    fn keeps_an_assigning_loop_whose_value_is_read_afterwards() {
        check(
            "<?php\nfunction run(array $values, $input) {\n    $found = null;\n    foreach ($values as $key => $value) {\n        if ($key === $input) {\n            $found = $value;\n        }\n    }\n    return [$found, $value];\n}",
            "<?php\nfunction run(array $values, $input) {\n    $found = null;\n    foreach ($values as $key => $value) {\n        if ($key === $input) {\n            $found = $value;\n        }\n    }\n    return [$found, $value];\n}",
        );
    }

    #[test]
    fn keeps_a_loop_over_a_value_not_known_to_be_an_array() {
        check(
            "<?php\nfunction run($values, $input) {\n    foreach ($values as $key => $value) {\n        if ($key === $input) {\n            return $value;\n        }\n    }\n    return null;\n}",
            "<?php\nfunction run($values, $input) {\n    foreach ($values as $key => $value) {\n        if ($key === $input) {\n            return $value;\n        }\n    }\n    return null;\n}",
        );
    }

    #[test]
    fn keeps_a_loop_returning_something_else() {
        check(
            "<?php\nfunction run(array $values, $input) {\n    foreach ($values as $key => $value) {\n        if ($key === $input) {\n            return 15;\n        }\n    }\n    return 0;\n}",
            "<?php\nfunction run(array $values, $input) {\n    foreach ($values as $key => $value) {\n        if ($key === $input) {\n            return 15;\n        }\n    }\n    return 0;\n}",
        );
    }

    #[test]
    fn keeps_a_call_on_the_key() {
        check(
            "<?php\nfunction run(array $headers, $name) {\n    foreach ($headers as $key => $value) {\n        if (strtolower($key) === $name) {\n            return $value;\n        }\n    }\n    return null;\n}",
            "<?php\nfunction run(array $headers, $name) {\n    foreach ($headers as $key => $value) {\n        if (strtolower($key) === $name) {\n            return $value;\n        }\n    }\n    return null;\n}",
        );
    }

    #[test]
    fn keeps_a_loop_followed_by_a_throw() {
        check(
            "<?php\nfunction run(array $config, $name) {\n    foreach ($config as $key => $value) {\n        if ($name === $key) {\n            return $value;\n        }\n    }\n    throw new Exception();\n}",
            "<?php\nfunction run(array $config, $name) {\n    foreach ($config as $key => $value) {\n        if ($name === $key) {\n            return $value;\n        }\n    }\n    throw new Exception();\n}",
        );
    }
}
