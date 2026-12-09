//! Reorders the named arguments of an attribute to follow its constructor's parameter order. Attribute arguments are
//! constant expressions, so the order changes nothing but readability. The attribute class must be declared in the
//! scanned files.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Arena, Node, Vec as ArenaVec};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::attributeconstructor;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{comment_text, inspect, inspect_mut, leading_token, set_leading_trivia};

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
                plans.insert(address(node), names);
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
            let Some(names) = plans.get(&address(node)) else {
                return true;
            };
            if let Node::Attribute(attribute) = node
                && let Some(arguments) = attribute.args.as_mut()
            {
                changed |= sort_named_arguments(context.arena, arguments, names);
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

/// Stably sorts the named arguments that follow the positional ones into parameter order. Each slot keeps its own
/// leading whitespace, so only the arguments move. Returns whether it moved any.
fn sort_named_arguments<'a>(
    arena: &'a Arena,
    arguments: &mut ArenaVec<'a, Node<'a>>,
    parameter_names: &[String],
) -> bool {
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
        if argument.variadic_tkn.is_some() || !comment_text(each).is_empty() {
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

    let named = arguments.split_off(first_named);
    let trivia: Vec<_> = named
        .iter()
        .map(|argument| leading_token(argument).and_then(|token| token.free_floating))
        .collect();
    let mut named: Vec<Option<Node<'a>>> = named.into_iter().map(Some).collect();
    for (slot, index) in sorted.into_iter().enumerate() {
        if let Some(mut argument) = named[index].take() {
            set_leading_trivia(arena, &mut argument, trivia[slot]);
            arguments.push(argument);
        }
    }
    true
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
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
}
