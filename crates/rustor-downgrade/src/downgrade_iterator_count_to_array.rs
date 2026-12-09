//! Wraps the argument of `iterator_count()` and `iterator_to_array()`, which
//! accept arrays only since PHP 8.2, in
//! `is_array($x) ? new \ArrayIterator($x) : $x`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Argument, ExprFunctionCall, ExprTernary, Node};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::downgrade::{expression, node_id};
use rustor_base::rule::internal::funccall::{named, single_name_part};
use rustor_base::rule::internal::nodeutil::{identifier_name, name_text, text};
use rustor_base::rule::internal::nodewalk::{
    clone, inspect, inspect_mut, leading_token, set_leading_trivia, token_text,
};
use rustor_base::rule::internal::objecttype::{self, Resolver, Scope};

/// Wraps a possibly-array iterator argument in an ArrayIterator.
#[derive(Default)]
pub struct DowngradeIteratorCountToArray {
    class_registry: Option<Arc<Registry>>,
}

impl DowngradeIteratorCountToArray {
    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        DowngradeIteratorCountToArray {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for DowngradeIteratorCountToArray {
    fn name(&self) -> &'static str {
        "downgrade-iterator-count-to-array"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut wrapped = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let mut guarded = HashSet::new();
            inspect(tree, &mut |node| {
                if let Node::ExprTernary(ternary) = node
                    && let Some(call) = guarded_call(ternary)
                {
                    guarded.insert(call);
                }
                true
            });
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Node::ExprFunctionCall(call) = node else {
                    return;
                };
                if guarded.contains(&node_id(node)) || !is_iterator_call(call) {
                    return;
                }
                let Some(argument) = iterator_argument(call) else {
                    return;
                };
                let Some(expr) = argument.expr.as_ref() else {
                    return;
                };
                if is_wrapped(expr) || !may_be_array(&resolver, expr, scope) {
                    return;
                }
                wrapped.insert(node_id(expr));
            });
        }
        if wrapped.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::Argument(argument) = node else {
                return true;
            };
            if !argument
                .expr
                .as_ref()
                .is_some_and(|expr| wrapped.contains(&node_id(expr)))
            {
                return true;
            }
            let Some(value) = argument.expr.take() else {
                return true;
            };
            let Some(leading) = leading_token(&value) else {
                argument.expr = Some(value);
                return true;
            };
            let trivia = leading.free_floating;
            changed = true;
            let nodes = HashMap::from([
                ("checked", clone(arena, &value)),
                ("wrapped", clone(arena, &value)),
                ("value", value),
            ]);
            if let Some(mut replacement) = expression(
                arena,
                "is_array($__checked) ? new \\ArrayIterator($__wrapped) : $__value",
                nodes,
            ) {
                set_leading_trivia(arena, &mut replacement, trivia);
                argument.expr = Some(replacement);
            }
            false
        });
        changed
    }
}

fn is_iterator_call(call: &ExprFunctionCall<'_>) -> bool {
    single_name_part(call.function.as_ref()).is_some_and(|part| {
        let name = text(part.value);
        name.eq_ignore_ascii_case("iterator_count") || name.eq_ignore_ascii_case("iterator_to_array")
    })
}

/// The `iterator` argument, by name or first position.
fn iterator_argument<'t, 'a>(call: &'t ExprFunctionCall<'a>) -> Option<&'t Argument<'a>> {
    for (index, argument) in call.args.as_deref().unwrap_or_default().iter().enumerate() {
        let Node::Argument(argument) = argument else {
            return None;
        };
        if argument.variadic_tkn.is_some() || argument.placeholder_tkn.is_some() || argument.expr.is_none() {
            return None;
        }
        if argument.name.is_none() {
            if index == 0 {
                return Some(argument);
            }
            continue;
        }
        if identifier_name(argument.name.as_ref()) == Some("iterator") {
            return Some(argument);
        }
    }
    None
}

/// The iterator call in the non-array branch of an
/// `is_array($x) ? ... : iterator_*($x)` ternary, by node id.
fn guarded_call(ternary: &ExprTernary<'_>) -> Option<usize> {
    let (mut condition, mut not_array_branch) = (ternary.cond.as_ref()?, ternary.if_false.as_ref());
    if let Node::ExprBooleanNot(negated) = condition {
        condition = negated.expr.as_ref()?;
        not_array_branch = ternary.if_true.as_ref();
    }
    let check = named(condition, "is_array", 1)?;
    let call_node = not_array_branch?;
    let Node::ExprFunctionCall(call) = call_node else {
        return None;
    };
    if !is_iterator_call(call) {
        return None;
    }
    let argument = iterator_argument(call)?.expr.as_ref()?;
    let Some([Node::Argument(checked)]) = check.args.as_deref() else {
        return None;
    };
    if token_text(argument) != token_text(checked.expr.as_ref()?) {
        return None;
    }
    Some(node_id(call_node))
}

/// Whether the expression is the wrap this rule writes.
fn is_wrapped(expr: &Node<'_>) -> bool {
    let Node::ExprTernary(ternary) = expr else {
        return false;
    };
    if !ternary
        .cond
        .as_ref()
        .is_some_and(|cond| named(cond, "is_array", 1).is_some())
    {
        return false;
    }
    let Some(Node::ExprNew(new)) = ternary.if_true.as_ref() else {
        return false;
    };
    new.class.as_ref().is_some_and(|class| {
        let name = to_string(class);
        name.strip_prefix('\\')
            .unwrap_or(&name)
            .eq_ignore_ascii_case("ArrayIterator")
    })
}

/// Whether a plain variable is proven to be declared by a parameter that may
/// hold an array: untyped, or typed with array, iterable or mixed. A variable
/// read three times by the wrap has no side effect.
fn may_be_array<'t, 'a>(resolver: &Resolver<'t, 'a, '_>, expr: &Node<'_>, scope: &Scope<'t, 'a>) -> bool {
    let Node::ExprVariable(variable) = expr else {
        return false;
    };
    let Some(name) = identifier_name(variable.name.as_ref()) else {
        return false;
    };
    if name == "$this" {
        return false;
    }
    let Some((_, Some(Node::Parameter(parameter)))) = resolver.sole_definition(name, scope) else {
        return false;
    };
    parameter.r#type.as_ref().is_none_or(allows_array)
}

fn allows_array(type_node: &Node<'_>) -> bool {
    match type_node {
        Node::Nullable(typed) => typed.expr.as_ref().is_some_and(allows_array),
        Node::Union(typed) => typed.types.as_deref().unwrap_or_default().iter().any(allows_array),
        Node::Name(_) | Node::Identifier(_) => {
            let name = to_string(type_node).to_lowercase();
            matches!(name.as_str(), "array" | "iterable" | "mixed")
        }
        _ => false,
    }
}

/// The text of a name or identifier, without a leading `\`.
fn to_string(node: &Node<'_>) -> String {
    match node {
        Node::Identifier(identifier) => text(identifier.value).to_string(),
        _ => name_text(node),
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeIteratorCountToArray;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(
            &DowngradeIteratorCountToArray::default(),
            Version::new(8, 2),
            source,
            expected,
        );
    }

    #[test]
    fn wraps_an_untyped_parameter() {
        check(
            "<?php function run($data) { return iterator_to_array($data); }",
            "<?php function run($data) { return iterator_to_array(is_array($data) ? new \\ArrayIterator($data) : $data); }",
        );
    }

    #[test]
    fn wraps_an_array_or_traversable_parameter_passed_by_name() {
        check(
            "<?php function run(array|\\Traversable $data) { return iterator_to_array(preserve_keys: false, iterator: $data); }",
            "<?php function run(array|\\Traversable $data) { return iterator_to_array(preserve_keys: false, iterator: is_array($data) ? new \\ArrayIterator($data) : $data); }",
        );
    }

    #[test]
    fn skips_a_traversable_parameter() {
        let source = "<?php function run(?\\Traversable $data) { return iterator_count($data); }";
        check(source, source);
    }

    #[test]
    fn skips_a_call_guarded_by_is_array() {
        let source = "<?php function run($data) { return ! is_array($data) ? iterator_count($data) : count($data); }";
        check(source, source);
    }

    #[test]
    fn skips_an_argument_already_wrapped() {
        let source = "<?php function run($data) { return iterator_count(is_array($data) ? new \\ArrayIterator($data) : $data); }";
        check(source, source);
    }

    #[test]
    fn skips_a_method_call_that_would_run_three_times() {
        let source = "<?php function run($object) { return iterator_count($object->items()); }";
        check(source, source);
    }
}
