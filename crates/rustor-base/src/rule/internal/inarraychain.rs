//! Folds a chain of comparisons of one subject against several values into an
//! `in_array()` call, shared by the `||` of `===` and the `&&` of `!==` rules.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Arena, ExprArray, ExprArrayItem, ExprConstFetch, IntoNode, Name, Node, Vec as ArenaVec};

use super::flow::{Atom, Kind};
use super::funccall;
use super::nodeutil::{name_part, node_id};
use super::nodewalk::{self, comment_text, leading_token, set_leading_trivia, token_comments, token_text};
use super::sideeffect;
use super::tokens::{self, Trivia};
use crate::rector::FileContext;

/// The shortest chain worth folding, as in Rector.
const MINIMUM_COMPARISONS: usize = 3;

/// Splits a node into the operand slots of the boolean operator joining the
/// chain, or hands the node back when it is not one.
pub type Join =
    for<'t, 'a> fn(&'t mut Node<'a>) -> Result<(&'t mut Option<Node<'a>>, &'t mut Option<Node<'a>>), &'t mut Node<'a>>;

/// Splits a node into the compared subject and value slots of a comparison,
/// with whether it is strict.
pub type Compare =
    for<'t, 'a> fn(&'t mut Node<'a>) -> Option<(&'t mut Option<Node<'a>>, &'t mut Option<Node<'a>>, bool)>;

/// The type of a compared value.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ValueKind {
    Null,
    Native(Kind),
}

/// The types of the values compared in the file by node id, unknown ones left out. None without a chain of
/// booleans, to skip the types.
pub fn value_kinds<'a>(root: &Node<'a>, context: &FileContext<'a>) -> Option<HashMap<usize, ValueKind>> {
    let mut has_chain = false;
    let mut values = Vec::new();
    nodewalk::inspect(root, &mut |node| {
        match node {
            Node::ExprBinaryBooleanOr(_) | Node::ExprBinaryBooleanAnd(_) => has_chain = true,
            Node::ExprBinaryIdentical(comparison) => values.extend(&comparison.right),
            Node::ExprBinaryEqual(comparison) => values.extend(&comparison.right),
            Node::ExprBinaryNotIdentical(comparison) => values.extend(&comparison.right),
            Node::ExprBinaryNotEqual(comparison) => values.extend(&comparison.right),
            _ => {}
        }
        true
    });
    if !has_chain || values.len() < MINIMUM_COMPARISONS {
        return None;
    }

    let types = context.file_object_types(root);
    let kinds = values.into_iter().filter_map(|value| {
        let kind = match types.kind(value) {
            Kind::Unknown if types.bound(value)?.is(&Atom::Null) => ValueKind::Null,
            Kind::Unknown => return None,
            kind => ValueKind::Native(kind),
        };
        Some((node_id(value), kind))
    });
    Some(kinds.collect())
}

/// Builds `in_array($subject, [values...][, true])` from a left-nested chain of
/// at least three comparisons of the same side-effect free subject. Strict and
/// loose comparisons mixed, a value that is not safe to evaluate eagerly, an
/// empty string, values of different types, or a comment past the chain's first
/// token decline. Brackets around the whole chain stay, as Rector prints it.
/// The chain's leading trivia is detached and returned, for the caller to put
/// on whatever now comes first.
pub fn fold<'a>(
    arena: &'a Arena,
    chain: &mut Node<'a>,
    join: Join,
    compare: Compare,
    kinds: &HashMap<usize, ValueKind>,
) -> Option<(Node<'a>, Trivia<'a>)> {
    if matches!(chain, Node::ExprBrackets(_)) {
        return None;
    }
    let leading = leading_token(chain)?;
    if comment_text(chain) != token_comments(Some(leading)) {
        return None;
    }
    let leading_trivia = leading.free_floating;

    // collected right to left
    let mut comparisons = Vec::new();
    let mut current = chain;
    loop {
        match join(unwrapped(current)?) {
            Ok((left, right)) => {
                comparisons.push(right.as_mut()?);
                current = left.as_mut()?;
            }
            Err(node) => {
                comparisons.push(node);
                break;
            }
        }
    }
    if comparisons.len() < MINIMUM_COMPARISONS {
        return None;
    }

    let mut subjects = Vec::new();
    let mut values = Vec::new();
    let mut strict = false;
    for (index, comparison) in comparisons.into_iter().enumerate() {
        let (subject, value, is_strict) = compare(unwrapped(comparison)?)?;
        if subject.is_none() || !value.as_ref().is_some_and(is_eager_safe) {
            return None;
        }
        // mixing == and === has no single in_array() strictness
        if index > 0 && is_strict != strict {
            return None;
        }
        strict = is_strict;
        subjects.push(subject);
        values.push(value);
    }

    // evaluated once instead of once per comparison
    let subject_text = token_text(subjects.last()?.as_ref()?);
    if !is_repeatable(subjects.last()?.as_ref()?) {
        return None;
    }
    for other in &subjects {
        if other.as_ref().map(token_text).as_deref() != Some(subject_text.as_str()) {
            return None;
        }
    }

    if values.iter().filter_map(|value| value.as_ref()).any(is_empty_string) {
        return None;
    }
    let mut known_kinds = values.iter().filter_map(|value| kinds.get(&node_id(value.as_ref()?)));
    if let Some(first) = known_kinds.next()
        && known_kinds.any(|kind| kind != first)
    {
        return None;
    }

    let mut subject = subjects.pop()?.take()?;
    set_leading_trivia(arena, &mut subject, None);

    let mut items = ArenaVec::new_in(arena);
    let mut separators = ArenaVec::new_in(arena);
    for (index, slot) in values.into_iter().rev().enumerate() {
        let mut value = slot.take()?;
        if index == 0 {
            set_leading_trivia(arena, &mut value, None);
        } else {
            set_leading_trivia(arena, &mut value, tokens::whitespace(arena, " "));
            separators.push(tokens::char_token(arena, b','));
        }
        items.push(
            ExprArrayItem {
                val: Some(value),
                ..Default::default()
            }
            .node(arena),
        );
    }

    let haystack = ExprArray {
        open_bracket_tkn: Some(tokens::char_token(arena, b'[')),
        items: Some(items),
        separator_tkns: Some(separators),
        close_bracket_tkn: Some(tokens::char_token(arena, b']')),
        ..Default::default()
    }
    .node(arena);

    let mut arguments = vec![subject, haystack];
    if strict {
        let mut parts = ArenaVec::new_in(arena);
        parts.push(name_part(arena, "true", None));
        arguments.push(
            ExprConstFetch {
                r#const: Some(
                    Name {
                        parts: Some(parts),
                        ..Default::default()
                    }
                    .node(arena),
                ),
                ..Default::default()
            }
            .node(arena),
        );
    }
    Some((funccall::new(arena, "in_array", arguments), leading_trivia))
}

fn is_empty_string(value: &Node<'_>) -> bool {
    matches!(value, Node::ScalarString(_)) && matches!(token_text(value).as_str(), "''" | "\"\"")
}

/// Whether reading the subject once is the same as reading it once per comparison.
fn is_repeatable(subject: &Node<'_>) -> bool {
    sideeffect::free(subject)
        || matches!(subject, Node::ExprStaticPropertyFetch(fetch)
        if matches!(&fetch.prop, Some(Node::ExprVariable(variable)) if matches!(variable.name, Some(Node::Identifier(_))))
            && matches!(
                fetch.class,
                Some(Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_) | Node::Identifier(_))
            ))
}

/// The expression inside any brackets.
fn unwrapped<'t, 'a>(node: &'t mut Node<'a>) -> Option<&'t mut Node<'a>> {
    match node {
        Node::ExprBrackets(brackets) => unwrapped(brackets.expr.as_mut()?),
        other => Some(other),
    }
}

/// The nodes sitting in a constant expression - a constant, property,
/// parameter, static variable or enum case default, or an attribute argument -
/// where a function call is not allowed, by node id.
pub fn constant_expressions(root: &Node<'_>) -> HashSet<usize> {
    let mut inside = HashSet::new();
    nodewalk::inspect(root, &mut |node| {
        let expr = match node {
            Node::StmtConstant(n) => n.expr.as_ref(),
            Node::StmtProperty(n) => n.expr.as_ref(),
            Node::Parameter(n) => n.default_value.as_ref(),
            Node::StmtStaticVar(n) => n.expr.as_ref(),
            Node::StmtEnumCase(n) => n.expr.as_ref(),
            Node::Attribute(_) => Some(node),
            _ => None,
        };
        if let Some(expr) = expr {
            nodewalk::inspect(expr, &mut |inner| {
                inside.insert(node_id(inner));
                true
            });
        }
        true
    });
    inside
}

/// Whether a value can be evaluated up front in the array literal, where the
/// chain would have short-circuited before reaching it.
fn is_eager_safe(value: &Node<'_>) -> bool {
    match value {
        Node::ExprVariable(expr) => matches!(expr.name, Some(Node::Identifier(_))),
        Node::ScalarString(_) | Node::ScalarLnumber(_) | Node::ScalarDnumber(_) | Node::ExprConstFetch(_) => true,
        Node::ExprClassConstFetch(expr) => {
            matches!(expr.r#const, Some(Node::Identifier(_)))
                && matches!(
                    expr.class,
                    Some(Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_))
                )
        }
        Node::ExprUnaryMinus(expr) => matches!(expr.expr, Some(Node::ScalarLnumber(_) | Node::ScalarDnumber(_))),
        Node::ExprArray(array) => array.items.iter().flatten().all(is_static_item),
        _ => false,
    }
}

/// An array item with a literal key and a value safe to evaluate up front, variables excluded.
fn is_static_item(item: &Node<'_>) -> bool {
    let Node::ExprArrayItem(item) = item else {
        return true;
    };
    item.ampersand_tkn.is_none()
        && matches!(item.key, None | Some(Node::ScalarString(_) | Node::ScalarLnumber(_)))
        && item
            .val
            .as_ref()
            .is_some_and(|value| !matches!(value, Node::ExprVariable(_)) && is_eager_safe(value))
}
