//! Replaces the Sensio #[Security] attribute with the #[IsGranted] attribute Symfony 6.2 ships.

use php_parser::ast::{Arena, Attribute, Node};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrineannotation::parse_attribute;
use rustor_base::rule::internal::nodewalk::{inspect_mut, token_text};
use rustor_base::rule::internal::phpstring;
use rustor_base::rule::internal::symfony::print_node;

const SECURITY_ATTRIBUTE: &str = "Sensio\\Bundle\\FrameworkExtraBundle\\Configuration\\Security";
const IS_GRANTED_ATTRIBUTE: &str = "Symfony\\Component\\Security\\Http\\Attribute\\IsGranted";
const EXPRESSION_CLASS: &str = "Symfony\\Component\\ExpressionLanguage\\Expression";

/// Turns `#[Security("is_granted('ROLE_ADMIN')")]` into `#[IsGranted(attribute: 'ROLE_ADMIN')]`, a role with a
/// subject into the subject argument, and any other expression into an Expression object.
///
/// An attribute passing more than the expression positionally stays untouched, since the second positional argument
/// of IsGranted is the subject, not the message.
pub struct SecurityAttributeToIsGrantedAttribute;

impl Rule for SecurityAttributeToIsGrantedAttribute {
    fn name(&self) -> &'static str {
        "security-attribute-to-is-granted-attribute"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let groups = match node {
                Node::StmtClass(typed) => &mut typed.attr_groups,
                Node::StmtClassMethod(typed) => &mut typed.attr_groups,
                _ => return true,
            };
            for group in groups.iter_mut().flatten() {
                let Node::AttributeGroup(group) = group else {
                    continue;
                };
                for attribute in group.attrs.iter_mut().flatten() {
                    if let Node::Attribute(attribute) = attribute
                        && is_security(attribute)
                    {
                        changed |= convert(arena, attribute);
                    }
                }
            }
            true
        });
        changed
    }
}

fn is_security(attribute: &Attribute<'_>) -> bool {
    let resolved = attribute.name.as_ref().and_then(resolved_name).unwrap_or_default();
    resolved
        .strip_prefix('\\')
        .unwrap_or(resolved)
        .eq_ignore_ascii_case(SECURITY_ATTRIBUTE)
}

fn convert<'a>(arena: &'a Arena, attribute: &mut Attribute<'a>) -> bool {
    let Some(args) = attribute.args.as_deref().filter(|args| !args.is_empty()) else {
        return false;
    };
    let mut arguments: std::vec::Vec<String> = std::vec::Vec::new();
    for (index, argument_node) in args.iter().enumerate() {
        let Node::Argument(argument) = argument_node else {
            return false;
        };
        if argument.variadic_tkn.is_some() {
            return false;
        }
        if index == 0 {
            if argument
                .name
                .as_ref()
                .is_some_and(|name| token_text(name) != "expression")
            {
                return false;
            }
            let Some(expr) = argument.expr.as_ref() else {
                return false;
            };
            arguments.extend(expression_arguments(expr));
            continue;
        }
        if argument.name.is_none() {
            return false;
        }
        arguments.push(print_node(argument_node).trim().to_string());
    }
    let Some(Node::AttributeGroup(group)) =
        parse_attribute(arena, &format!("\\{IS_GRANTED_ATTRIBUTE}({})", arguments.join(", ")))
    else {
        return false;
    };
    let Some(Node::Attribute(parsed)) = group.attrs.as_mut().and_then(|attrs| attrs.pop()) else {
        return false;
    };
    attribute.name = parsed.name.take();
    attribute.open_parenthesis_tkn = parsed.open_parenthesis_tkn;
    attribute.args = parsed.args.take();
    attribute.separator_tkns = parsed.separator_tkns.take();
    attribute.close_parenthesis_tkn = parsed.close_parenthesis_tkn;
    true
}

/// The security expression mapped to the attribute and subject arguments.
fn expression_arguments(expr: &Node<'_>) -> std::vec::Vec<String> {
    if let Node::ScalarString(scalar) = expr
        && let Some((value, _)) = phpstring::decode(scalar.value.unwrap_or_default())
        && let Ok(value) = String::from_utf8(value)
    {
        if let Some((role, subject)) = is_granted_and_subject(&value) {
            return vec![
                format!("attribute: {}", quoted(role)),
                format!("subject: {}", quoted(subject)),
            ];
        }
        if let Some(role) = sole_is_granted(&value) {
            return vec![format!("attribute: {}", quoted(role))];
        }
    }
    vec![format!(
        "attribute: new \\{EXPRESSION_CLASS}({})",
        print_node(expr).trim()
    )]
}

fn quoted(value: &str) -> String {
    String::from_utf8_lossy(&phpstring::encode(value.as_bytes(), b'\'')).into_owned()
}

fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// Splits `["']word["']` off the start of text, returning the word and the rest.
fn quoted_word(text: &str) -> Option<(&str, &str)> {
    let rest = text.strip_prefix(['"', '\''])?;
    let end = rest.bytes().position(|byte| !is_word_byte(byte)).unwrap_or(rest.len());
    if end == 0 {
        return None;
    }
    let (word, rest) = rest.split_at(end);
    Some((word, rest.strip_prefix(['"', '\''])?))
}

/// The role of `is_granted('ROLE')`.
fn sole_is_granted(value: &str) -> Option<&str> {
    let (role, rest) = quoted_word(value.strip_prefix("is_granted(")?)?;
    (rest == ")").then_some(role)
}

/// The role and subject of `is_granted('ROLE', subject)`.
fn is_granted_and_subject(value: &str) -> Option<(&str, &str)> {
    let (role, rest) = quoted_word(value.strip_prefix("is_granted(")?)?;
    let rest = rest.strip_prefix(',')?;
    let subject = rest.trim_start_matches(['\t', '\n', '\x0c', '\r', ' ']);
    if subject.len() == rest.len() {
        return None;
    }
    let subject = subject.strip_suffix(')')?;
    (!subject.is_empty() && subject.bytes().all(is_word_byte)).then_some((role, subject))
}

#[cfg(test)]
mod tests {
    use super::SecurityAttributeToIsGrantedAttribute;
    use rustor_base::testing::assert_rule;

    #[test]
    fn wraps_a_compound_expression_in_an_expression() {
        assert_rule(
            &SecurityAttributeToIsGrantedAttribute,
            r#"<?php
use Sensio\Bundle\FrameworkExtraBundle\Configuration\Security;

final class SimpleSecurity
{
    #[Security("is_granted('ROLE_ADMIN') and is_granted('ROLE_FRIENDLY_USER')")]
    public function index()
    {
    }
}"#,
            r#"<?php
use Sensio\Bundle\FrameworkExtraBundle\Configuration\Security;

final class SimpleSecurity
{
    #[\Symfony\Component\Security\Http\Attribute\IsGranted(attribute: new \Symfony\Component\ExpressionLanguage\Expression("is_granted('ROLE_ADMIN') and is_granted('ROLE_FRIENDLY_USER')"))]
    public function index()
    {
    }
}"#,
        );
    }

    #[test]
    fn reads_a_single_role_and_keeps_a_named_message() {
        assert_rule(
            &SecurityAttributeToIsGrantedAttribute,
            r#"<?php
use Sensio\Bundle\FrameworkExtraBundle\Configuration\Security;

#[Security("is_granted('ROLE_ADMIN')", message: 'Admins only')]
final class SingleIsGranted
{
}"#,
            r#"<?php
use Sensio\Bundle\FrameworkExtraBundle\Configuration\Security;

#[\Symfony\Component\Security\Http\Attribute\IsGranted(attribute: 'ROLE_ADMIN', message: 'Admins only')]
final class SingleIsGranted
{
}"#,
        );
    }

    #[test]
    fn reads_a_role_with_a_subject() {
        assert_rule(
            &SecurityAttributeToIsGrantedAttribute,
            r#"<?php
use Sensio\Bundle\FrameworkExtraBundle\Configuration\Security;

final class WithSecondArg
{
    #[Security("is_granted('ROLE_ADMIN', someArea)")]
    public function index()
    {
    }
}"#,
            r#"<?php
use Sensio\Bundle\FrameworkExtraBundle\Configuration\Security;

final class WithSecondArg
{
    #[\Symfony\Component\Security\Http\Attribute\IsGranted(attribute: 'ROLE_ADMIN', subject: 'someArea')]
    public function index()
    {
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_positional_message_untouched() {
        assert_rule(
            &SecurityAttributeToIsGrantedAttribute,
            r#"<?php
use Sensio\Bundle\FrameworkExtraBundle\Configuration\Security;

final class SkipPositionalMessage
{
    #[Security("is_granted('ROLE_ADMIN')", 'Admins only')]
    public function index()
    {
    }
}"#,
            r#"<?php
use Sensio\Bundle\FrameworkExtraBundle\Configuration\Security;

final class SkipPositionalMessage
{
    #[Security("is_granted('ROLE_ADMIN')", 'Admins only')]
    public function index()
    {
    }
}"#,
        );
    }
}
