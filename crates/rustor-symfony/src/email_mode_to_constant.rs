//! Replaces the string mode of an Email constraint attribute with the Email::VALIDATION_MODE_* constant Symfony 5.2
//! added.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{identifier_name, move_leading_trivia};
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::phpstring;
use rustor_base::rule::internal::snippet::parse_expression;
use rustor_base::rule::internal::symfony::is_class_name;

const EMAIL_CLASS: &str = "Symfony\\Component\\Validator\\Constraints\\Email";

/// The VALIDATION_MODE_* constant of Email by value.
fn constant_by_mode(mode: &[u8]) -> Option<&'static str> {
    match mode {
        b"html5" => Some("VALIDATION_MODE_HTML5"),
        b"html5-allow-no-tld" => Some("VALIDATION_MODE_HTML5_ALLOW_NO_TLD"),
        b"loose" => Some("VALIDATION_MODE_LOOSE"),
        b"strict" => Some("VALIDATION_MODE_STRICT"),
        _ => None,
    }
}

/// Turns `#[Email(mode: 'strict')]` into `#[Email(mode: \...\Email::VALIDATION_MODE_STRICT)]`.
pub struct EmailModeToConstant;

impl Rule for EmailModeToConstant {
    fn name(&self) -> &'static str {
        "email-mode-to-constant"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::Attribute(attribute) = node else {
                return true;
            };
            if !attribute
                .name
                .as_ref()
                .is_some_and(|name| is_class_name(name, EMAIL_CLASS))
            {
                return true;
            }
            for argument in attribute.args.iter_mut().flatten() {
                let Node::Argument(argument) = argument else {
                    continue;
                };
                if identifier_name(argument.name.as_ref()) != Some("mode") {
                    continue;
                }
                let Some(Node::ScalarString(literal)) = argument.expr.as_ref() else {
                    continue;
                };
                let Some(constant) =
                    phpstring::decode(literal.value.unwrap_or_default()).and_then(|(mode, _)| constant_by_mode(&mode))
                else {
                    continue;
                };
                let Some(mut fetch) = parse_expression(arena, &format!("\\{EMAIL_CLASS}::{constant}")) else {
                    continue;
                };
                if let Some(literal) = argument.expr.as_ref() {
                    move_leading_trivia(arena, literal, &mut fetch);
                }
                argument.expr = Some(fetch);
                changed = true;
            }
            true
        });
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::EmailModeToConstant;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&EmailModeToConstant, source, expected);
    }

    #[test]
    fn replaces_known_modes() {
        check(
            "<?php
use Symfony\\Component\\Validator\\Constraints as Assert;
final class EmailMode
{
    #[Assert\\Email(mode: 'strict')]
    public $strict;
    #[Assert\\Email(message: 'Invalid', mode: 'html5-allow-no-tld')]
    public $html5AllowNoTld;
}",
            "<?php
use Symfony\\Component\\Validator\\Constraints as Assert;
final class EmailMode
{
    #[Assert\\Email(mode: \\Symfony\\Component\\Validator\\Constraints\\Email::VALIDATION_MODE_STRICT)]
    public $strict;
    #[Assert\\Email(message: 'Invalid', mode: \\Symfony\\Component\\Validator\\Constraints\\Email::VALIDATION_MODE_HTML5_ALLOW_NO_TLD)]
    public $html5AllowNoTld;
}",
        );
    }

    #[test]
    fn leaves_unknown_modes_constants_and_other_constraints_untouched() {
        check(
            "<?php
use Symfony\\Component\\Validator\\Constraints\\Email;
use Symfony\\Component\\Validator\\Constraints\\NotBlank;
final class SkipUnknownMode
{
    #[Email(mode: 'unknown')]
    public $unknown;
    #[Email(mode: Email::VALIDATION_MODE_HTML5)]
    public $already;
    #[NotBlank(message: 'strict')]
    public $other;
}",
            "<?php
use Symfony\\Component\\Validator\\Constraints\\Email;
use Symfony\\Component\\Validator\\Constraints\\NotBlank;
final class SkipUnknownMode
{
    #[Email(mode: 'unknown')]
    public $unknown;
    #[Email(mode: Email::VALIDATION_MODE_HTML5)]
    public $already;
    #[NotBlank(message: 'strict')]
    public $other;
}",
        );
    }
}
