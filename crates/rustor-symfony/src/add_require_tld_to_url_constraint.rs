//! Keeps the requireTld: false default of a Url constraint, which Symfony 8.0 turns to true.

use php_parser::ast::{Arena, Node, Vec as ArenaVec};
use php_parser::token::Token;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{identifier_name, name_text};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::snippet::parse_expression;
use rustor_base::rule::internal::symfony::{append_option, append_to_list, constant, is_class_name, lacks_option};
use rustor_base::rule::internal::tokens::char_token;

const URL_CLASS: &str = "Symfony\\Component\\Validator\\Constraints\\Url";
const REQUIRE_TLD: &str = "requireTld";
/// The position of the requireTld parameter.
const REQUIRE_TLD_POSITION: usize = 7;

/// Turns `new Url()` and `#[Url]` into `new Url(requireTld: false)` and `#[Url(requireTld: false)]`, adding the
/// option to a literal options array passed first instead.
pub struct AddRequireTldToUrlConstraint {
    enabled: bool,
}

impl AddRequireTldToUrlConstraint {
    pub fn new() -> Self {
        AddRequireTldToUrlConstraint { enabled: true }
    }

    /// Applies the rule only when the project's symfony/validator is proven 7.1 or later and below 8.0:
    /// requireTld does not exist before 7.1, and from 8.0 on its default is already true.
    pub fn for_validator(validator_within: bool) -> Self {
        AddRequireTldToUrlConstraint {
            enabled: validator_within,
        }
    }
}

impl Default for AddRequireTldToUrlConstraint {
    fn default() -> Self {
        Self::new()
    }
}

impl Rule for AddRequireTldToUrlConstraint {
    fn name(&self) -> &'static str {
        "add-require-tld-to-url-constraint"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if !self.enabled {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            match node {
                Node::ExprNew(typed)
                    if typed
                        .class
                        .as_ref()
                        .is_some_and(|class| is_class_name(class, URL_CLASS)) =>
                {
                    changed |= add_require_tld(
                        arena,
                        &mut typed.args,
                        &mut typed.separator_tkns,
                        &mut typed.open_parenthesis_tkn,
                        &mut typed.close_parenthesis_tkn,
                    );
                }
                Node::Attribute(typed) if typed.name.as_ref().is_some_and(|name| is_class_name(name, URL_CLASS)) => {
                    changed |= add_require_tld(
                        arena,
                        &mut typed.args,
                        &mut typed.separator_tkns,
                        &mut typed.open_parenthesis_tkn,
                        &mut typed.close_parenthesis_tkn,
                    );
                }
                _ => {}
            }
            true
        });
        changed
    }
}

/// Adds `requireTld: false` to the arguments, or to the options array literal passed first, unless requireTld is
/// passed already. Returns whether it added it.
fn add_require_tld<'a>(
    arena: &'a Arena,
    arguments: &mut Option<ArenaVec<'a, Node<'a>>>,
    separators: &mut Option<ArenaVec<'a, &'a Token<'a>>>,
    open_parenthesis: &mut Option<&'a Token<'a>>,
    close_parenthesis: &mut Option<&'a Token<'a>>,
) -> bool {
    for (position, argument) in arguments.iter().flatten().enumerate() {
        let Node::Argument(argument) = argument else {
            return false;
        };
        if argument.variadic_tkn.is_some() || argument.expr.is_none() {
            return false;
        }
        if let Some(name) = identifier_name(argument.name.as_ref()) {
            if name == REQUIRE_TLD {
                return false;
            }
            continue;
        }
        if position >= REQUIRE_TLD_POSITION {
            return false;
        }
    }
    if let Some(Node::Argument(first)) = arguments.as_deref_mut().and_then(<[Node<'a>]>::first_mut) {
        let named = identifier_name(first.name.as_ref());
        if is_options_argument(named, first.expr.as_ref()) {
            if let Some(Node::ExprArray(options)) = first.expr.as_mut()
                && lacks_option(options, REQUIRE_TLD)
            {
                append_option(arena, options, REQUIRE_TLD, constant(arena, "false"));
                return true;
            }
            return false;
        }
    }
    let Some(argument) = named_argument(arena) else {
        return false;
    };
    if open_parenthesis.is_none() {
        *open_parenthesis = Some(char_token(arena, b'('));
        *close_parenthesis = Some(char_token(arena, b')'));
    }
    append_to_list(arena, arguments, separators, argument);
    true
}

/// Whether the first argument is the options array: named options, or passed positionally and not null.
fn is_options_argument(name: Option<&str>, expr: Option<&Node<'_>>) -> bool {
    if let Some(name) = name {
        return name == "options";
    }
    match expr {
        Some(Node::ExprConstFetch(constant)) => !constant
            .r#const
            .as_ref()
            .is_some_and(|name| name_text(name).eq_ignore_ascii_case("null")),
        _ => true,
    }
}

/// Builds `requireTld: false`.
fn named_argument(arena: &Arena) -> Option<Node<'_>> {
    let Node::ExprFunctionCall(call) = parse_expression(arena, &format!("f({REQUIRE_TLD}: false)"))? else {
        return None;
    };
    let mut arguments = call.args.take()?;
    if arguments.len() != 1 {
        return None;
    }
    arguments.pop().filter(|argument| matches!(argument, Node::Argument(_)))
}

#[cfg(test)]
mod tests {
    use super::AddRequireTldToUrlConstraint;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&AddRequireTldToUrlConstraint::new(), source, expected);
    }

    #[test]
    fn adds_require_tld_false_to_url_attributes() {
        check(
            "<?php
use Symfony\\Component\\Validator\\Constraints as Assert;
final class Foo
{
    #[Assert\\Url]
    public string $homepage;

    #[Assert\\Url(message: 'Invalid URL')]
    public string $blog;
}",
            "<?php
use Symfony\\Component\\Validator\\Constraints as Assert;
final class Foo
{
    #[Assert\\Url(requireTld: false)]
    public string $homepage;

    #[Assert\\Url(message: 'Invalid URL', requireTld: false)]
    public string $blog;
}",
        );
    }

    #[test]
    fn adds_require_tld_false_to_new_url_constraints() {
        check(
            "<?php
use Symfony\\Component\\Validator\\Constraints\\Url;
return [
    new Url(),
    new Url(message: 'Invalid URL'),
    new Url(null, 'Invalid URL'),
    new Url(['message' => 'Invalid URL']),
];",
            "<?php
use Symfony\\Component\\Validator\\Constraints\\Url;
return [
    new Url(requireTld: false),
    new Url(message: 'Invalid URL', requireTld: false),
    new Url(null, 'Invalid URL', requireTld: false),
    new Url(['message' => 'Invalid URL', 'requireTld' => false]),
];",
        );
    }

    #[test]
    fn leaves_a_set_require_tld_computed_options_and_the_eighth_position_untouched() {
        let source = "<?php
use Symfony\\Component\\Validator\\Constraints\\Url;
return [
    new Url(requireTld: true),
    new Url(['requireTld' => true]),
    new Url($options),
    new Url(null, null, null, null, null, null, null, true),
];";
        check(source, source);
    }

    #[test]
    fn apply_outside_validator_range() {
        let source = "<?php
use Symfony\\Component\\Validator\\Constraints\\Url;
return new Url();";
        assert_rule(&AddRequireTldToUrlConstraint::for_validator(false), source, source);
    }
}
