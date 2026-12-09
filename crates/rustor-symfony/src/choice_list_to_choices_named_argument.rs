//! Passes the list of a Choice constraint as the choices named argument, as Symfony 7.4 deprecates the options
//! array.

use std::collections::HashSet;

use php_parser::ast::{ExprClassConstFetch, Node};
use php_parser::token::TokenId;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodeutil::{identifier, identifier_name, name_text};
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token, set_leading_trivia};
use rustor_base::rule::internal::objecttype::{self, Scope};
use rustor_base::rule::internal::phpunit::array_items;
use rustor_base::rule::internal::symfony::{is_class_name, space};
use rustor_base::rule::internal::tokens;

const CHOICE_CLASS: &str = "Symfony\\Component\\Validator\\Constraints\\Choice";

/// Turns `new Choice(['a', 'b'])` and `#[Choice(['a', 'b'])]` into `new Choice(choices: ['a', 'b'])` and
/// `#[Choice(choices: ['a', 'b'])]`.
#[derive(Default)]
pub struct ChoiceListToChoicesNamedArgument;

impl ChoiceListToChoicesNamedArgument {
    pub fn new() -> Self {
        ChoiceListToChoicesNamedArgument
    }
}

impl Rule for ChoiceListToChoicesNamedArgument {
    fn name(&self) -> &'static str {
        "choice-list-to-choices-named-argument"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut named = HashSet::new();
        {
            let tree: &Node<'a> = root;
            objecttype::walk(tree, &mut |node, scope| {
                let (class, arguments) = match node {
                    Node::ExprNew(new) => (new.class.as_ref(), new.args.as_deref()),
                    Node::Attribute(attribute) => (attribute.name.as_ref(), attribute.args.as_deref()),
                    _ => return,
                };
                if !class.is_some_and(|class| is_class_name(class, CHOICE_CLASS)) {
                    return;
                }
                if let Some(argument) = choices_argument(arguments.unwrap_or_default(), scope) {
                    named.insert(argument);
                }
            });
        }
        if named.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            if !named.contains(&node_address(node)) {
                return true;
            }
            let leading = leading_token(node).and_then(|token| token.free_floating);
            set_leading_trivia(arena, node, None);
            if let Node::Argument(argument) = node {
                let mut name = identifier(arena, TokenId::T_STRING, "choices");
                set_leading_trivia(arena, &mut name, leading);
                if let Some(expr) = argument.expr.as_mut() {
                    set_leading_trivia(arena, expr, space(arena));
                }
                argument.name = Some(name);
                argument.colon_tkn = Some(tokens::char_token(arena, b':'));
            }
            true
        });
        true
    }
}

/// The address of the only argument when it is a non-empty list, passed positionally or as options; other
/// positional arguments would follow the named one, which PHP rejects.
fn choices_argument<'t, 'a>(arguments: &'t [Node<'a>], scope: &Scope<'t, 'a>) -> Option<usize> {
    let [node @ Node::Argument(argument)] = arguments else {
        return None;
    };
    if argument.variadic_tkn.is_some() || argument.ampersand_tkn.is_some() {
        return None;
    }
    let expr = argument.expr.as_ref()?;
    if let Some(name) = identifier_name(argument.name.as_ref())
        && name != "options"
    {
        return None;
    }
    is_non_empty_list(expr, scope).then(|| node_address(node))
}

/// Whether the expression is an array literal of unkeyed, unspread items, or a `self::CONSTANT` the enclosing class
/// declares as one.
fn is_non_empty_list<'t, 'a>(expr: &'t Node<'a>, scope: &Scope<'t, 'a>) -> bool {
    let expr = match expr {
        Node::ExprClassConstFetch(fetch) => match self_constant(fetch, scope) {
            Some(value) => value,
            None => return false,
        },
        _ => expr,
    };
    let Node::ExprArray(array) = expr else {
        return false;
    };
    let items = array_items(array);
    !items.is_empty()
        && items.iter().all(|item| {
            matches!(item, Node::ExprArrayItem(item)
                if item.key.is_none() && item.ellipsis_tkn.is_none() && item.val.is_some())
        })
}

/// The value of the `self::NAME` constant the enclosing class, interface or enum declares.
fn self_constant<'t, 'a>(fetch: &ExprClassConstFetch<'_>, scope: &Scope<'t, 'a>) -> Option<&'t Node<'a>> {
    let class @ Node::Name(_) = fetch.class.as_ref()? else {
        return None;
    };
    if !name_text(class).eq_ignore_ascii_case("self") {
        return None;
    }
    let constant_name = identifier_name(fetch.r#const.as_ref())?;
    let statements = match scope.class_like? {
        Node::StmtClass(class) => class.stmts.as_deref(),
        Node::StmtInterface(interface) => interface.stmts.as_deref(),
        Node::StmtEnum(declaration) => declaration.stmts.as_deref(),
        _ => return None,
    };
    for statement in statements.unwrap_or_default() {
        let Node::StmtClassConstList(constants) = statement else {
            continue;
        };
        for constant in constants.consts.iter().flatten() {
            if let Node::StmtConstant(constant) = constant
                && identifier_name(constant.name.as_ref()) == Some(constant_name)
            {
                return constant.expr.as_ref();
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::ChoiceListToChoicesNamedArgument;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&ChoiceListToChoicesNamedArgument::new(), source, expected);
    }

    #[test]
    fn names_the_list_of_choice_attributes_choices() {
        check(
            "<?php
use Symfony\\Component\\Validator\\Constraints as Assert;
final class Foo
{
    private const array STATUSES = ['draft', 'published'];

    #[Assert\\Choice(['draft', 'published'])]
    public string $status;

    #[Assert\\Choice(self::STATUSES)]
    public string $otherStatus;
}",
            "<?php
use Symfony\\Component\\Validator\\Constraints as Assert;
final class Foo
{
    private const array STATUSES = ['draft', 'published'];

    #[Assert\\Choice(choices: ['draft', 'published'])]
    public string $status;

    #[Assert\\Choice(choices: self::STATUSES)]
    public string $otherStatus;
}",
        );
    }

    #[test]
    fn names_the_list_of_new_choice_constraints_choices() {
        check(
            "<?php
use Symfony\\Component\\Validator\\Constraints\\Choice;
return [
    new Choice(['draft', 'published']),
    new Choice(options: ['draft', 'published']),
];",
            "<?php
use Symfony\\Component\\Validator\\Constraints\\Choice;
return [
    new Choice(choices: ['draft', 'published']),
    new Choice(choices: ['draft', 'published']),
];",
        );
    }

    #[test]
    fn leaves_options_several_arguments_empty_and_unknown_lists_untouched() {
        let source = "<?php
use Symfony\\Component\\Validator\\Constraints\\Choice;
final class Foo
{
    private const array OPTIONS = ['choices' => ['draft']];

    public function run(array $choices): array
    {
        return [
            new Choice(['choices' => ['draft', 'published'], 'multiple' => true]),
            new Choice(['draft', 'published'], null, null, true),
            new Choice([]),
            new Choice($choices),
            new Choice(self::OPTIONS),
            new Choice(static::OPTIONS),
            new Choice(callback: 'getStatuses'),
        ];
    }
}";
        check(source, source);
    }
}
