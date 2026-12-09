//! Names the positional arguments of the `OneToOne` and `Index` mappings,
//! whose parameter order ORM 3 changed.

use php_parser::ast::{Argument, Node};
use php_parser::visitor::nsresolver::resolved_name;
use php_parser::visitor::walk_mut::for_each_child_mut;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::is_first_class_callable;
use rustor_base::rule::internal::funccall::is_constant;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::snippet;

const ONE_TO_ONE_CLASS: &str = "Doctrine\\ORM\\Mapping\\OneToOne";
const INDEX_CLASS: &str = "Doctrine\\ORM\\Mapping\\Index";

const ONE_TO_ONE_2X_PARAMS: &[&str] = &[
    "mappedBy",
    "inversedBy",
    "targetEntity",
    "cascade",
    "fetch",
    "orphanRemoval",
];
const INDEX_2X_PARAMS: &[&str] = &["columns", "fields", "name", "flags", "options"];

/// Turns `#[ORM\Index(['email'], null, 'email_idx')]` into
/// `#[ORM\Index(columns: ['email'], name: 'email_idx')]`, and the same for a
/// `new ORM\Index(...)` and OneToOne, dropping a positional null, the default
/// of every parameter. Arguments already in ORM 3 order, or in an order it
/// cannot tell, are left alone.
pub struct OneToOneAndIndexPositionalArgsToNamedArgs;

impl Rule for OneToOneAndIndexPositionalArgsToNamedArgs {
    fn name(&self) -> &'static str {
        "doctrine-one-to-one-and-index-positional-args-to-named-args"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        rename_innermost_first(root, context)
    }
}

/// Renames the children first, so an outer call prints the inner one already
/// renamed; reports whether anything was renamed.
fn rename_innermost_first<'a>(node: &mut Node<'a>, context: &FileContext<'a>) -> bool {
    let mut changed = false;
    for_each_child_mut(node, &mut |child| changed |= rename_innermost_first(child, context));
    let (class, arguments, separators) = match node {
        Node::Attribute(typed) => (typed.name.as_ref(), &mut typed.args, &mut typed.separator_tkns),
        Node::ExprNew(typed) => (typed.class.as_ref(), &mut typed.args, &mut typed.separator_tkns),
        _ => return changed,
    };
    let Some(param_names) = class.and_then(|class| param_names(class, arguments.as_deref().unwrap_or_default())) else {
        return changed;
    };
    let mut rendered = Vec::new();
    for (position, argument) in arguments.iter().flatten().enumerate() {
        let Node::Argument(typed) = argument else {
            return changed;
        };
        if typed.name.is_some() {
            rendered.push(snippet::print(argument));
            continue;
        }
        let Some(expr) = typed.expr.as_ref() else {
            return changed;
        };
        // null is the default of every parameter, so it can be dropped
        if is_constant(expr, "null") {
            continue;
        }
        rendered.push(format!("{}: {}", param_names[position], snippet::print(expr)));
    }
    let Some(Node::ExprFunctionCall(parsed)) =
        snippet::parse_expression(context.arena, &format!("f({})", rendered.join(", ")))
    else {
        return changed;
    };
    *arguments = parsed.args.take();
    *separators = parsed.separator_tkns.take();
    true
}

/// The 2.x parameter names of the mapping the arguments are passed to, when
/// they are in 2.x order.
fn param_names(class: &Node<'_>, arguments: &[Node<'_>]) -> Option<&'static [&'static str]> {
    if is_first_class_callable(arguments) {
        return None;
    }
    let positional = positional_arguments(arguments)?;
    let first = positional.first()?;
    let class_name = resolved_name(class).unwrap_or_default();
    let class_name = class_name.strip_prefix('\\').unwrap_or(class_name);
    if class_name.eq_ignore_ascii_case(ONE_TO_ONE_CLASS) {
        return (is_one_to_one_in_2x_order(&positional, arguments) && positional.len() <= ONE_TO_ONE_2X_PARAMS.len())
            .then_some(ONE_TO_ONE_2X_PARAMS);
    }
    if class_name.eq_ignore_ascii_case(INDEX_CLASS) {
        // 3.x starts with string $name, 2.x with array $columns
        return (matches!(first.expr, Some(Node::ExprArray(_))) && positional.len() <= INDEX_2X_PARAMS.len())
            .then_some(INDEX_2X_PARAMS);
    }
    None
}

/// The arguments before the first named one; a spread or by-reference one
/// among them fails.
fn positional_arguments<'t, 'a>(arguments: &'t [Node<'a>]) -> Option<Vec<&'t Argument<'a>>> {
    let mut positional = Vec::new();
    for argument in arguments {
        let Node::Argument(argument) = argument else {
            return None;
        };
        if argument.name.is_some() {
            break;
        }
        if argument.variadic_tkn.is_some() || argument.ampersand_tkn.is_some() || argument.expr.is_none() {
            return None;
        }
        positional.push(&**argument);
    }
    Some(positional)
}

fn is_one_to_one_in_2x_order(positional: &[&Argument<'_>], arguments: &[Node<'_>]) -> bool {
    // 3.x starts with $targetEntity
    if is_class_constant_reference(positional[0].expr.as_ref()) {
        return false;
    }
    // 2.x has $targetEntity on the 3rd position
    if positional.len() > 2 && is_class_constant_reference(positional[2].expr.as_ref()) {
        return true;
    }
    // positional arguments next to a named $targetEntity can only be 2.x
    // $mappedBy/$inversedBy
    for argument in arguments {
        if let Node::Argument(argument) = argument
            && identifier_name(argument.name.as_ref()) == Some("targetEntity")
        {
            return positional.len() <= 2;
        }
    }
    false
}

fn is_class_constant_reference(expr: Option<&Node<'_>>) -> bool {
    let Some(Node::ExprClassConstFetch(fetch)) = expr else {
        return false;
    };
    identifier_name(fetch.r#const.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("class"))
}

#[cfg(test)]
mod tests {
    use super::OneToOneAndIndexPositionalArgsToNamedArgs;
    use rustor_base::testing::assert_rule;

    #[test]
    fn names_index_arguments_dropping_nulls() {
        assert_rule(
            &OneToOneAndIndexPositionalArgsToNamedArgs,
            "<?php\nuse Doctrine\\ORM\\Mapping as ORM;\n\n#[ORM\\Index(['email'], null, 'email_idx')]\n#[ORM\\Table(indexes: [new ORM\\Index(['created_at'], flags: ['fulltext'])])]\nclass SomeEntity\n{\n}\n",
            "<?php\nuse Doctrine\\ORM\\Mapping as ORM;\n\n#[ORM\\Index(columns: ['email'], name: 'email_idx')]\n#[ORM\\Table(indexes: [new ORM\\Index(columns: ['created_at'], flags: ['fulltext'])])]\nclass SomeEntity\n{\n}\n",
        );
    }

    #[test]
    fn names_one_to_one_arguments_in_2x_order() {
        assert_rule(
            &OneToOneAndIndexPositionalArgsToNamedArgs,
            "<?php\nuse Doctrine\\ORM\\Mapping as ORM;\n\nclass SomeEntity\n{\n    #[ORM\\OneToOne(null, 'owner', Address::class, ['persist'], 'EAGER', true)]\n    private $address;\n\n    #[ORM\\OneToOne('user', targetEntity: Avatar::class)]\n    private $avatar;\n}\n",
            "<?php\nuse Doctrine\\ORM\\Mapping as ORM;\n\nclass SomeEntity\n{\n    #[ORM\\OneToOne(inversedBy: 'owner', targetEntity: Address::class, cascade: ['persist'], fetch: 'EAGER', orphanRemoval: true)]\n    private $address;\n\n    #[ORM\\OneToOne(mappedBy: 'user', targetEntity: Avatar::class)]\n    private $avatar;\n}\n",
        );
    }

    #[test]
    fn skips_3x_order_and_ambiguous_arguments() {
        assert_rule(
            &OneToOneAndIndexPositionalArgsToNamedArgs,
            "<?php\nuse Doctrine\\ORM\\Mapping as ORM;\n\n#[ORM\\Index('email_idx', ['email'])]\nclass SomeEntity\n{\n    #[ORM\\OneToOne(Profile::class, 'user')]\n    private $profile;\n\n    #[ORM\\OneToOne('user')]\n    private $ambiguous;\n\n    #[ORM\\ManyToOne(Author::class, ['persist'])]\n    private $author;\n}\n",
            "<?php\nuse Doctrine\\ORM\\Mapping as ORM;\n\n#[ORM\\Index('email_idx', ['email'])]\nclass SomeEntity\n{\n    #[ORM\\OneToOne(Profile::class, 'user')]\n    private $profile;\n\n    #[ORM\\OneToOne('user')]\n    private $ambiguous;\n\n    #[ORM\\ManyToOne(Author::class, ['persist'])]\n    private $author;\n}\n",
        );
    }
}
