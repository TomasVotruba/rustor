//! Rewrites the idioms that read the first or last value of an array - `$a[array_key_first($a)]`,
//! `array_values($a)[0]` and their last counterparts - into the `array_first()` and `array_last()` calls PHP 8.5
//! added.

use std::collections::HashSet;

use php_parser::ast::{Arena, ExprArrayDimFetch, Node};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall::{self, adopt_leading_trivia, single_name_part};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{comment_text, inspect, replace, token_comments, token_text};
use rustor_base::rule::internal::{sideeffect, tokens};

/// Replaces `$a[array_key_first($a)]` with `array_first($a)` and `$a[array_key_last($a)]` with `array_last($a)`.
#[derive(Default)]
pub struct ArrayFirstLast {
    php_version: Option<Version>,
}

impl ArrayFirstLast {
    pub fn new(php_version: Option<Version>) -> Self {
        ArrayFirstLast { php_version }
    }
}

impl Rule for ArrayFirstLast {
    fn name(&self) -> &'static str {
        "array-first-last"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["array_key_first", "array_key_last", "array_values"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 5)))
        {
            return false;
        }
        let arena = context.arena;
        let written = written_fetches(root);
        let mut changed = false;
        replace(root, &mut |node| {
            let Node::ExprArrayDimFetch(fetch) = node else {
                return None;
            };
            if written.contains(&fetch_key(fetch)) || has_comment(fetch) {
                return None;
            }
            let replacement = as_key_lookup(arena, fetch).or_else(|| as_values_lookup(arena, fetch));
            changed |= replacement.is_some();
            replacement
        });
        changed
    }
}

fn fetch_key(fetch: &ExprArrayDimFetch<'_>) -> usize {
    std::ptr::from_ref(fetch) as usize
}

/// Folds `$a[array_key_first($a)]` into `array_first($a)`, reusing the key call so only its name changes.
fn as_key_lookup<'a>(arena: &'a Arena, fetch: &mut ExprArrayDimFetch<'a>) -> Option<Node<'a>> {
    let (call, name) = named_call(fetch.dim.as_ref()?, &["array_key_first", "array_key_last"])?;
    if !same_free_expr(fetch.var.as_ref()?, first_argument(call)?) {
        return None;
    }
    let mut call = fetch.dim.take()?;
    if let Some(var) = &fetch.var {
        adopt_leading_trivia(arena, &mut call, var);
    }
    rename(arena, &mut call, &name.replacen("_key", "", 1));
    Some(call)
}

/// Folds `array_values($a)[0]` into `array_first($a)` and `array_values($a)[count($a) - 1]` into
/// `array_last($a)`, reusing the `array_values()` call so only its name changes.
fn as_values_lookup<'a>(arena: &'a Arena, fetch: &mut ExprArrayDimFetch<'a>) -> Option<Node<'a>> {
    let call = funccall::named(fetch.var.as_ref()?, "array_values", 1)?;
    let new_name = if is_integer(fetch.dim.as_ref(), "0") {
        "array_first"
    } else {
        let Some(Node::ExprBinaryMinus(minus)) = &fetch.dim else {
            return None;
        };
        if !is_integer(minus.right.as_ref(), "1") {
            return None;
        }
        let (count_call, _) = named_call(minus.left.as_ref()?, &["count"])?;
        if !same_free_expr(first_argument(call)?, first_argument(count_call)?) {
            return None;
        }
        "array_last"
    };
    let mut call = fetch.var.take()?;
    rename(arena, &mut call, new_name);
    Some(call)
}

/// A one-argument call to one of the named functions, with the name it matched.
fn named_call<'t, 'a>(
    node: &'t Node<'a>,
    names: &[&'static str],
) -> Option<(&'t php_parser::ast::ExprFunctionCall<'a>, &'static str)> {
    names
        .iter()
        .find_map(|name| funccall::named(node, name, 1).map(|call| (call, *name)))
}

fn first_argument<'t, 'a>(call: &'t php_parser::ast::ExprFunctionCall<'a>) -> Option<&'t Node<'a>> {
    match call.args.as_deref()?.first()? {
        Node::Argument(argument) => argument.expr.as_ref(),
        _ => None,
    }
}

/// Renames a call to a one-part function name, keeping its qualification.
fn rename<'a>(arena: &'a Arena, call: &mut Node<'a>, name: &str) {
    let Node::ExprFunctionCall(call) = call else {
        return;
    };
    let parts = match &mut call.function {
        Some(Node::Name(function)) => function.parts.as_deref_mut(),
        Some(Node::NameFullyQualified(function)) => function.parts.as_deref_mut(),
        _ => None,
    };
    let Some([Node::NamePart(part)]) = parts else {
        return;
    };
    match part.string_tkn {
        Some(token) => {
            let token = tokens::with_value(arena, token, name);
            part.string_tkn = Some(token);
            part.value = token.value;
        }
        None => part.value = Some(arena.alloc_slice_copy(name.as_bytes())),
    }
}

/// Whether two expressions are written the same way and can be evaluated once instead of twice.
fn same_free_expr(left: &Node<'_>, right: &Node<'_>) -> bool {
    sideeffect::free(left) && token_text(left) == token_text(right)
}

fn is_integer(node: Option<&Node<'_>>, value: &str) -> bool {
    matches!(node, Some(Node::ScalarLnumber(number)) if text(number.value) == value)
}

/// Whether a comment sits inside the subscript, where the rewrite would drop it with the brackets or the key
/// call.
fn has_comment(fetch: &ExprArrayDimFetch<'_>) -> bool {
    fetch.dim.as_ref().is_some_and(|dim| !comment_text(dim).is_empty())
        || !token_comments(fetch.open_bracket_tkn).is_empty()
        || !token_comments(fetch.close_bracket_tkn).is_empty()
}

/// Native functions, lowercased, that take every argument by value, so an offset passed to one is only read.
const BY_VALUE_FUNCTIONS: &[&str] = &[
    "count",
    "sizeof",
    "strlen",
    "is_array",
    "is_string",
    "is_int",
    "is_null",
    "in_array",
    "array_keys",
    "array_values",
    "implode",
    "sprintf",
    "json_encode",
    "var_dump",
    "print_r",
    "var_export",
];

/// The addresses of every dim fetch sitting where PHP writes to, references or only probes a variable - an
/// assignment target, an increment, `unset()`, `isset()`, `empty()`, a foreach target, a by-reference array item,
/// an offset passed to a call that may take it by reference, or the value a by-reference function returns. A
/// call result cannot stand in any of those places, so a fetch among them is kept.
fn written_fetches(root: &Node<'_>) -> HashSet<usize> {
    let mut written = HashSet::new();
    let mut mark = |nodes: &mut dyn Iterator<Item = &Node<'_>>| {
        for node in nodes {
            inspect(node, &mut |inner| {
                if let Node::ExprArrayDimFetch(fetch) = inner {
                    written.insert(fetch_key(fetch));
                }
                true
            });
        }
    };

    inspect(root, &mut |node| {
        match node {
            Node::ExprAssignReference(typed) => mark(&mut typed.var.iter().chain(typed.expr.iter())),
            Node::StmtUnset(typed) => mark(&mut typed.vars.iter().flatten()),
            Node::ExprIsset(typed) => mark(&mut typed.vars.iter().flatten()),
            Node::ExprEmpty(typed) => mark(&mut typed.expr.iter()),
            Node::StmtForeach(typed) => {
                mark(&mut typed.key.iter().chain(typed.var.iter()));
                if typed.ampersand_tkn.is_some() {
                    mark(&mut typed.expr.iter());
                }
            }
            Node::ExprArrayItem(typed) => {
                if typed.ampersand_tkn.is_some() {
                    mark(&mut typed.val.iter());
                }
            }
            Node::ExprFunctionCall(typed) => {
                let by_value = single_name_part(typed.function.as_ref())
                    .is_some_and(|part| BY_VALUE_FUNCTIONS.contains(&text(part.value).to_lowercase().as_str()));
                if !by_value {
                    mark(&mut offset_arguments(typed.args.as_deref()));
                }
            }
            Node::ExprMethodCall(typed) => mark(&mut offset_arguments(typed.args.as_deref())),
            Node::ExprNullsafeMethodCall(typed) => mark(&mut offset_arguments(typed.args.as_deref())),
            Node::ExprStaticCall(typed) => mark(&mut offset_arguments(typed.args.as_deref())),
            Node::ExprNew(typed) => mark(&mut offset_arguments(typed.args.as_deref())),
            Node::StmtFunction(typed) => {
                if typed.ampersand_tkn.is_some() {
                    mark(&mut returned_values(typed.stmts.as_deref().unwrap_or_default()).into_iter());
                }
            }
            Node::StmtClassMethod(typed) => {
                if typed.ampersand_tkn.is_some() {
                    mark(&mut returned_values(typed.stmt.as_slice()).into_iter());
                }
            }
            Node::ExprClosure(typed) => {
                if typed.ampersand_tkn.is_some() {
                    mark(&mut returned_values(typed.stmts.as_deref().unwrap_or_default()).into_iter());
                }
            }
            Node::ExprArrowFunction(typed) => {
                if typed.ampersand_tkn.is_some() {
                    mark(&mut typed.expr.iter());
                }
            }
            _ => {
                if let Some(target) = write_target(node) {
                    mark(&mut std::iter::once(target));
                }
            }
        }
        true
    });
    written
}

/// The arguments that are an offset fetch, which a by-reference parameter would bind to.
fn offset_arguments<'t, 'a>(arguments: Option<&'t [Node<'a>]>) -> impl Iterator<Item = &'t Node<'a>> {
    arguments
        .unwrap_or_default()
        .iter()
        .filter_map(|argument| match argument {
            Node::Argument(argument) => argument
                .expr
                .as_ref()
                .filter(|expr| matches!(expr, Node::ExprArrayDimFetch(_))),
            _ => None,
        })
}

/// The values the statements return, leaving out the returns of nested functions, which return by their own
/// rules.
fn returned_values<'t, 'a>(statements: &'t [Node<'a>]) -> Vec<&'t Node<'a>> {
    let mut values = Vec::new();
    for statement in statements {
        inspect(statement, &mut |node| match node {
            Node::StmtReturn(typed) => {
                values.extend(typed.expr.as_ref());
                true
            }
            Node::StmtFunction(_) | Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtClass(_) => false,
            _ => true,
        });
    }
    values
}

/// The `var` of an assignment, compound assignment or increment.
fn write_target<'t, 'a>(node: &'t Node<'a>) -> Option<&'t Node<'a>> {
    match node {
        Node::ExprAssign(n) => n.var.as_ref(),
        Node::ExprAssignBitwiseAnd(n) => n.var.as_ref(),
        Node::ExprAssignBitwiseOr(n) => n.var.as_ref(),
        Node::ExprAssignBitwiseXor(n) => n.var.as_ref(),
        Node::ExprAssignCoalesce(n) => n.var.as_ref(),
        Node::ExprAssignConcat(n) => n.var.as_ref(),
        Node::ExprAssignDiv(n) => n.var.as_ref(),
        Node::ExprAssignMinus(n) => n.var.as_ref(),
        Node::ExprAssignMod(n) => n.var.as_ref(),
        Node::ExprAssignMul(n) => n.var.as_ref(),
        Node::ExprAssignPlus(n) => n.var.as_ref(),
        Node::ExprAssignPow(n) => n.var.as_ref(),
        Node::ExprAssignShiftLeft(n) => n.var.as_ref(),
        Node::ExprAssignShiftRight(n) => n.var.as_ref(),
        Node::ExprPreDec(n) => n.var.as_ref(),
        Node::ExprPreInc(n) => n.var.as_ref(),
        Node::ExprPostDec(n) => n.var.as_ref(),
        Node::ExprPostInc(n) => n.var.as_ref(),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn rewrites_the_first_key_lookup() {
        assert_rule(
            &ArrayFirstLast::default(),
            "<?php echo $array[array_key_first($array)];",
            "<?php echo array_first($array);",
        );
    }

    #[test]
    fn rewrites_the_last_key_lookup() {
        assert_rule(
            &ArrayFirstLast::default(),
            "<?php echo $array[array_key_last($array)];",
            "<?php echo array_last($array);",
        );
    }

    #[test]
    fn rewrites_a_property_fetch() {
        assert_rule(
            &ArrayFirstLast::default(),
            "<?php return $this->items[array_key_last($this->items)];",
            "<?php return array_last($this->items);",
        );
    }

    #[test]
    fn keeps_a_root_qualified_call() {
        assert_rule(
            &ArrayFirstLast::default(),
            r#"<?php $last = $rows[\array_key_last($rows)];"#,
            r#"<?php $last = \array_last($rows);"#,
        );
    }

    #[test]
    fn rewrites_the_first_array_values_lookup() {
        assert_rule(
            &ArrayFirstLast::default(),
            "<?php echo array_values($array)[0];",
            "<?php echo array_first($array);",
        );
    }

    #[test]
    fn rewrites_the_last_array_values_lookup() {
        assert_rule(
            &ArrayFirstLast::default(),
            "<?php echo array_values($array)[count($array) - 1];",
            "<?php echo array_last($array);",
        );
    }

    #[test]
    fn rewrites_array_values_of_a_call() {
        assert_rule(
            &ArrayFirstLast::default(),
            "<?php echo array_values(load())[0];",
            "<?php echo array_first(load());",
        );
    }

    #[test]
    fn keeps_the_indentation_of_the_statement() {
        assert_rule(
            &ArrayFirstLast::default(),
            r#"<?php
if ($ok) {
    $array[array_key_first($array)]->run();
}"#,
            r#"<?php
if ($ok) {
    array_first($array)->run();
}"#,
        );
    }

    #[test]
    fn rewrites_a_lookup_passed_to_a_by_value_native_function() {
        assert_rule(
            &ArrayFirstLast::default(),
            "<?php echo count($array[array_key_first($array)]);",
            "<?php echo count(array_first($array));",
        );
    }

    #[test]
    fn keeps_a_lookup_passed_to_a_call_that_may_take_it_by_reference() {
        let source = "<?php sort($array[array_key_first($array)]); $this->modify($array[array_key_last($array)]['k']);";
        assert_rule(&ArrayFirstLast::default(), source, source);
    }

    #[test]
    fn keeps_a_lookup_returned_by_reference() {
        let source = "<?php function &first(array $array) { return $array[array_key_first($array)]; } $fn = fn &() => $array[array_key_last($array)];";
        assert_rule(&ArrayFirstLast::default(), source, source);
    }

    #[test]
    fn rewrites_a_lookup_returned_by_value_from_a_closure_inside_a_by_reference_function() {
        assert_rule(
            &ArrayFirstLast::default(),
            "<?php function &outer(array $array) { $fn = function () use ($array) { return $array[array_key_first($array)]; }; return $fn; }",
            "<?php function &outer(array $array) { $fn = function () use ($array) { return array_first($array); }; return $fn; }",
        );
    }

    #[test]
    fn rewrites_a_lookup_read_on_the_right_of_an_assignment() {
        assert_rule(
            &ArrayFirstLast::default(),
            "<?php $first = $array[array_key_first($array)];",
            "<?php $first = array_first($array);",
        );
    }

    #[test]
    fn leaves_a_different_variable_untouched() {
        let source = "<?php echo $array[array_key_first($other)];";
        assert_rule(&ArrayFirstLast::default(), source, source);
    }

    #[test]
    fn leaves_a_different_count_variable_untouched() {
        let source = "<?php echo array_values($array)[count($other) - 1];";
        assert_rule(&ArrayFirstLast::default(), source, source);
    }

    #[test]
    fn leaves_a_non_zero_index_untouched() {
        let source = "<?php echo array_values($array)[1];";
        assert_rule(&ArrayFirstLast::default(), source, source);
    }

    #[test]
    fn leaves_a_count_lookup_of_a_call_untouched() {
        let source = "<?php echo array_values(load())[count(load()) - 1];";
        assert_rule(&ArrayFirstLast::default(), source, source);
    }

    #[test]
    fn leaves_a_key_lookup_on_a_call_untouched() {
        let source = "<?php echo load()[array_key_first(load())];";
        assert_rule(&ArrayFirstLast::default(), source, source);
    }

    #[test]
    fn leaves_an_unset_lookup_untouched() {
        let source = "<?php unset($a[array_key_last($a)]);";
        assert_rule(&ArrayFirstLast::default(), source, source);
    }

    #[test]
    fn leaves_an_assigned_lookup_untouched() {
        let source = r#"<?php $result[\array_key_first($result)] = $id;"#;
        assert_rule(&ArrayFirstLast::default(), source, source);
    }

    #[test]
    fn leaves_a_compound_assigned_lookup_untouched() {
        let source = r#"<?php $result[\array_key_first($result)] += $id;"#;
        assert_rule(&ArrayFirstLast::default(), source, source);
    }

    #[test]
    fn leaves_a_nested_assigned_lookup_untouched() {
        let source = r#"<?php $result[\array_key_last($result)]['id'] = $id;"#;
        assert_rule(&ArrayFirstLast::default(), source, source);
    }

    #[test]
    fn leaves_a_nested_compound_assigned_lookup_untouched() {
        let source = r#"<?php $result[\array_key_last($result)][0] += $id;"#;
        assert_rule(&ArrayFirstLast::default(), source, source);
    }

    #[test]
    fn leaves_an_incremented_lookup_untouched() {
        let source = "<?php $counts[array_key_last($counts)]++;";
        assert_rule(&ArrayFirstLast::default(), source, source);
    }

    #[test]
    fn leaves_a_referenced_lookup_untouched() {
        let source = "<?php $last = &$rows[array_key_last($rows)];";
        assert_rule(&ArrayFirstLast::default(), source, source);
    }

    #[test]
    fn leaves_an_isset_lookup_untouched() {
        let source = "<?php $has = isset($rows[array_key_last($rows)]);";
        assert_rule(&ArrayFirstLast::default(), source, source);
    }

    #[test]
    fn leaves_an_empty_lookup_untouched() {
        let source = "<?php $has = empty($rows[array_key_last($rows)]);";
        assert_rule(&ArrayFirstLast::default(), source, source);
    }

    #[test]
    fn leaves_a_destructured_lookup_untouched() {
        let source = "<?php [$rows[array_key_last($rows)]] = $values;";
        assert_rule(&ArrayFirstLast::default(), source, source);
    }

    #[test]
    fn leaves_a_foreach_target_untouched() {
        let source = "<?php foreach ($values as $rows[array_key_last($rows)]) {}";
        assert_rule(&ArrayFirstLast::default(), source, source);
    }

    #[test]
    fn leaves_a_by_reference_array_item_untouched() {
        let source = "<?php $refs = [&$rows[array_key_last($rows)]];";
        assert_rule(&ArrayFirstLast::default(), source, source);
    }

    #[test]
    fn leaves_a_commented_lookup_untouched() {
        let source = "<?php echo $rows[/* last */ array_key_last($rows)];";
        assert_rule(&ArrayFirstLast::default(), source, source);
    }

    #[test]
    fn leaves_a_namespaced_key_call_untouched() {
        let source = r#"<?php echo $rows[Util\array_key_last($rows)];"#;
        assert_rule(&ArrayFirstLast::default(), source, source);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php echo $array[array_key_first($array)];";
        assert_rule(&ArrayFirstLast::new(Some(Version::new(8, 4))), source, source);
    }
}
