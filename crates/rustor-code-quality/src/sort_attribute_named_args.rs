//! Reorders the named arguments of an attribute to follow its constructor's parameter order. Attribute arguments are
//! constant expressions, so the order changes nothing but readability. The attribute class must be declared in the
//! scanned files.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Arena, Attribute, Node};
use php_parser::token::{Token, TokenId};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::attributeconstructor;
use rustor_base::rule::internal::nodeutil::{identifier_name, node_id};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, leading_token, set_leading_trivia, token_comments};

/// Sorts named attribute arguments into constructor parameter order.
#[derive(Default)]
pub struct SortAttributeNamedArgs {
    class_registry: Option<Arc<Registry>>,
}

impl SortAttributeNamedArgs {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves attribute classes against a project-wide registry.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        SortAttributeNamedArgs {
            class_registry: Some(class_registry),
        }
    }

    /// The constructor parameter names of each attribute to sort, by attribute address.
    fn plan(&self, root: &Node<'_>) -> HashMap<usize, Vec<String>> {
        let mut resolver = None;
        let mut plans = HashMap::new();
        inspect(root, &mut |node| {
            let Node::Attribute(attribute) = node else {
                return true;
            };
            let arguments = attribute.args.as_deref().unwrap_or_default();
            if arguments.len() < 2 || !has_named_argument(arguments) {
                return true;
            }
            let resolver = resolver
                .get_or_insert_with(|| attributeconstructor::Resolver::new(root, self.class_registry.as_deref()));
            if let Some(names) = resolver.parameter_names(attribute) {
                plans.insert(node_id(node), names);
            }
            true
        });
        plans
    }
}

impl Rule for SortAttributeNamedArgs {
    fn name(&self) -> &'static str {
        "sort-attribute-named-args"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let plans = self.plan(root);
        if plans.is_empty() {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Some(names) = plans.get(&node_id(node)) else {
                return true;
            };
            if let Node::Attribute(attribute) = node {
                changed |= !has_comment_behind_argument(context.arena, attribute)
                    && sort_named_arguments(context.arena, attribute, names);
            }
            true
        });
        changed
    }
}

fn has_named_argument(arguments: &[Node<'_>]) -> bool {
    arguments
        .iter()
        .any(|argument| matches!(argument, Node::Argument(argument) if argument.name.is_some()))
}

/// The trivia before an argument.
struct Gap<'a> {
    /// The whitespace, which stays in its slot.
    space: &'a [Token<'a>],
    /// The comments above the argument, up to it.
    above: &'a [Token<'a>],
}

impl<'a> Gap<'a> {
    fn new(arena: &'a Arena, token: Option<&Token<'a>>) -> Self {
        let trivia = split_line_breaks(arena, trivia(token));
        let (space, above) = trivia.split_at(trivia.iter().position(is_comment).unwrap_or(trivia.len()));
        Gap { space, above }
    }
}

fn trivia<'a>(token: Option<&Token<'a>>) -> &'a [Token<'a>] {
    token.and_then(|token| token.free_floating).unwrap_or_default()
}

/// The trivia with the line break a line comment carries as whitespace of its own.
fn split_line_breaks<'a>(arena: &'a Arena, trivia: &[Token<'a>]) -> &'a [Token<'a>] {
    let mut split = Vec::with_capacity(trivia.len());
    for token in trivia {
        let text = token.value.unwrap_or_default();
        let length = text.trim_ascii_end().len();
        if token.id != TokenId::T_COMMENT || !text[length..].contains(&b'\n') {
            split.push(*token);
            continue;
        }
        split.push(Token {
            value: Some(&text[..length]),
            ..*token
        });
        split.push(Token {
            id: TokenId::T_WHITESPACE,
            value: Some(&text[length..]),
            ..*token
        });
    }
    arena.alloc_slice_copy(&split)
}

fn is_comment(trivia: &Token<'_>) -> bool {
    matches!(trivia.id, TokenId::T_COMMENT | TokenId::T_DOC_COMMENT)
}

fn breaks_line(trivia: &Token<'_>) -> bool {
    trivia.id == TokenId::T_WHITESPACE && trivia.bytes().contains(&b'\n')
}

/// Whether a comment stands behind an argument or the opening parenthesis: it would end up next to another argument.
fn has_comment_behind_argument<'a>(arena: &'a Arena, attribute: &Attribute<'a>) -> bool {
    // a comment between an argument and its comma
    let mut separators = attribute.separator_tkns.iter().flatten();
    if separators.any(|separator| !token_comments(Some(separator)).is_empty()) {
        return true;
    }
    let first_comment_and_break = |token: Option<&Token<'a>>| {
        let trivia = split_line_breaks(arena, trivia(token));
        (trivia.iter().position(is_comment), trivia.iter().position(breaks_line))
    };
    let mut arguments = attribute.args.iter().flatten();
    if arguments.any(|argument| {
        matches!(first_comment_and_break(leading_token(argument)), (Some(comment), Some(line_break)) if comment < line_break)
    }) {
        return true;
    }
    match first_comment_and_break(attribute.close_parenthesis_tkn) {
        (Some(comment), Some(line_break)) => comment < line_break,
        (comment, _) => comment.is_some(),
    }
}

/// Stably sorts the named arguments that follow the positional ones into parameter order. Each slot keeps its own
/// whitespace, so only the arguments move, with their comments. Returns whether it moved any.
fn sort_named_arguments<'a>(arena: &'a Arena, attribute: &mut Attribute<'a>, parameter_names: &[String]) -> bool {
    let Some(arguments) = attribute.args.as_mut() else {
        return false;
    };
    let order: HashMap<&str, usize> = parameter_names
        .iter()
        .enumerate()
        .map(|(index, name)| (name.as_str(), index))
        .collect();

    let mut first_named = None;
    let mut positions = Vec::new();
    for (index, each) in arguments.iter().enumerate() {
        let Node::Argument(argument) = each else {
            return false;
        };
        if argument.variadic_tkn.is_some() {
            return false;
        }
        if argument.name.is_none() {
            if first_named.is_some() {
                return false;
            }
            continue;
        }
        first_named.get_or_insert(index);
        let name = identifier_name(argument.name.as_ref()).unwrap_or_default();
        let Some(&position) = order.get(name) else {
            return false;
        };
        positions.push(position);
    }
    let Some(first_named) = first_named else {
        return false;
    };

    let mut sorted: Vec<usize> = (0..positions.len()).collect();
    sorted.sort_by_key(|&index| positions[index]);
    if sorted.iter().enumerate().all(|(slot, &index)| slot == index) {
        return false;
    }

    let gaps: Vec<Gap<'a>> = arguments[first_named..]
        .iter()
        .map(leading_token)
        .map(|token| Gap::new(arena, token))
        .collect();

    let mut named: Vec<Option<Node<'a>>> = arguments.split_off(first_named).into_iter().map(Some).collect();
    for (slot, index) in sorted.into_iter().enumerate() {
        if let Some(mut argument) = named[index].take() {
            let trivia = [gaps[slot].space, gaps[index].above].concat();
            set_leading_trivia(arena, &mut argument, Some(arena.alloc_slice_copy(&trivia)));
            arguments.push(argument);
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&SortAttributeNamedArgs::new(), source, expected);
    }

    #[test]
    fn sorts_named_arguments_into_constructor_order() {
        check(
            "<?php\nnamespace App;\n#[\\Attribute]\nclass MyAttribute {\n    public function __construct($foo = null, $bar = null, $baz = null) {}\n}\n#[MyAttribute(bar: 1, foo: 2)]\n#[MyAttribute(1, baz: 2, bar: 3)]\nfinal class Handler {}",
            "<?php\nnamespace App;\n#[\\Attribute]\nclass MyAttribute {\n    public function __construct($foo = null, $bar = null, $baz = null) {}\n}\n#[MyAttribute(foo: 2, bar: 1)]\n#[MyAttribute(1, bar: 3, baz: 2)]\nfinal class Handler {}",
        );
    }

    #[test]
    fn resolves_an_imported_attribute() {
        check(
            "<?php\nnamespace App\\Attribute {\n#[\\Attribute]\nclass MyAttribute {\n    public function __construct($foo = null, $bar = null, $baz = null) {}\n}\n}\nnamespace App {\nuse App\\Attribute\\MyAttribute;\n#[MyAttribute(baz: 1, foo: 2)]\nfinal class Handler {}\n}",
            "<?php\nnamespace App\\Attribute {\n#[\\Attribute]\nclass MyAttribute {\n    public function __construct($foo = null, $bar = null, $baz = null) {}\n}\n}\nnamespace App {\nuse App\\Attribute\\MyAttribute;\n#[MyAttribute(foo: 2, baz: 1)]\nfinal class Handler {}\n}",
        );
    }

    #[test]
    fn keeps_an_attribute_of_an_unknown_class() {
        let source = "<?php\n#[Unknown(bar: 1, foo: 2)]\nfinal class Handler {}";
        check(source, source);
    }

    #[test]
    fn keeps_a_name_the_constructor_does_not_declare() {
        let source = "<?php\n#[\\Attribute]\nclass MyAttribute {\n    public function __construct($foo = null, $bar = null, $baz = null) {}\n}\n#[MyAttribute(other: 1, foo: 2)]\nfinal class Handler {}";
        check(source, source);
    }

    /// Checks one attribute of a class with the constructor parameters $foo, $bar and $baz.
    fn check_attribute(attribute: &str, expected: &str) {
        let source = |attribute: &str| {
            format!(
                "<?php\n#[\\Attribute]\nclass MyAttribute {{\n    public function __construct($foo = null, $bar = null, $baz = null) {{}}\n}}\n{attribute}\nfinal class Handler {{}}"
            )
        };
        check(&source(attribute), &source(expected));
    }

    #[test]
    fn keeps_one_argument_per_line() {
        check_attribute(
            "#[MyAttribute(\n    baz: [\n        'first',\n        'second',\n    ],\n    foo: ['read' => 'View'],\n    bar: 'Category',\n)]",
            "#[MyAttribute(\n    foo: ['read' => 'View'],\n    bar: 'Category',\n    baz: [\n        'first',\n        'second',\n    ],\n)]",
        );
        check_attribute(
            "#[MyAttribute(\n    bar: 1,\n    foo: 2\n)]",
            "#[MyAttribute(\n    foo: 2,\n    bar: 1\n)]",
        );
    }

    #[test]
    fn keeps_a_multi_line_array_on_the_line_of_the_attribute() {
        check_attribute(
            "#[MyAttribute(bar: 1, foo: [\n    'x',\n])]",
            "#[MyAttribute(foo: [\n    'x',\n], bar: 1)]",
        );
    }

    #[test]
    fn moves_a_comment_above_an_argument_with_it() {
        check_attribute(
            "#[MyAttribute(\n    // baz note\n    baz: 1,\n    /** foo note */\n    foo: 2,\n    bar: 3,\n)]",
            "#[MyAttribute(\n    /** foo note */\n    foo: 2,\n    bar: 3,\n    // baz note\n    baz: 1,\n)]",
        );
        check_attribute(
            "#[MyAttribute(bar: 2, /* first */ foo: 1)]",
            "#[MyAttribute(/* first */ foo: 1, bar: 2)]",
        );
    }

    #[test]
    fn moves_a_comment_inside_an_argument_with_it() {
        check_attribute(
            "#[MyAttribute(\n    bar: [\n        1, // one\n    ],\n    foo: 2,\n)]",
            "#[MyAttribute(\n    foo: 2,\n    bar: [\n        1, // one\n    ],\n)]",
        );
    }

    #[test]
    fn keeps_arguments_with_a_comment_behind_one() {
        for attribute in [
            "#[MyAttribute(\n    baz: 1, // baz note\n    // above foo\n    foo: 2,\n    bar: 3, # bar note\n)]",
            "#[MyAttribute(\n    bar: 1,\n    foo: 2 // foo note\n)]",
            "#[MyAttribute(\n    bar: 1,\n    foo: 2, /* foo note */\n)]",
            "#[MyAttribute( // attribute note\n    bar: 1,\n    foo: 2,\n)]",
            "#[MyAttribute(\n    1, // positional note\n    baz: 2,\n    bar: 3,\n)]",
            "#[MyAttribute(bar: 1, // bar note\n    foo: 2)]",
            "#[MyAttribute(bar: 1, foo: 2 /* foo note */)]",
            "#[MyAttribute(\n    bar: 1 /* bar note */,\n    foo: 2,\n)]",
        ] {
            check_attribute(attribute, attribute);
        }
    }
}
