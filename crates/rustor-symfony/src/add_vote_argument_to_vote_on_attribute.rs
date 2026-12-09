//! Adds the Symfony 7.3 `$vote` parameter to a voter's voteOnAttribute() or vote() method.

use php_parser::ast::{Node, StmtClass, StmtClassMethod};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::samefile::find_method;
use rustor_base::rule::internal::symfony::{append_to_list, is_name, parse_parameter};

const VOTER_CLASS: &str = "Symfony\\Component\\Security\\Core\\Authorization\\Voter\\Voter";
const VOTER_INTERFACE: &str = "Symfony\\Component\\Security\\Core\\Authorization\\Voter\\VoterInterface";
const VOTE_PARAMETER: &str = "?\\Symfony\\Component\\Security\\Core\\Authorization\\Voter\\Vote $vote = null";

/// Appends `?Vote $vote = null` to the three-parameter voteOnAttribute() of a class extending Voter, or vote() of a
/// class implementing VoterInterface.
pub struct AddVoteArgumentToVoteOnAttribute;

impl Rule for AddVoteArgumentToVoteOnAttribute {
    fn name(&self) -> &'static str {
        "add-vote-argument-to-vote-on-attribute"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            let Some(method) = vote_method(class) else {
                return true;
            };
            if method.params.as_ref().map_or(0, |params| params.len()) != 3 {
                return true;
            }
            let Some(parameter) = parse_parameter(arena, VOTE_PARAMETER) else {
                return true;
            };
            append_to_list(arena, &mut method.params, &mut method.separator_tkns, parameter);
            changed = true;
            true
        });
        changed
    }
}

fn vote_method<'t, 'a>(class: &'t mut StmtClass<'a>) -> Option<&'t mut StmtClassMethod<'a>> {
    let name = vote_method_name(class)?;
    class.stmts.iter_mut().flatten().find_map(|statement| match statement {
        Node::StmtClassMethod(method)
            if identifier_name(method.name.as_ref()).is_some_and(|own| own.eq_ignore_ascii_case(name)) =>
        {
            Some(&mut **method)
        }
        _ => None,
    })
}

/// The method to extend: voteOnAttribute() of a Voter subclass, else vote() of a VoterInterface implementation.
fn vote_method_name(class: &StmtClass<'_>) -> Option<&'static str> {
    let extends_voter = class
        .extends
        .as_ref()
        .is_some_and(|extends| is_name(resolved_name(extends).unwrap_or_default(), VOTER_CLASS));
    if extends_voter && find_method(Some(class), "voteOnAttribute").is_some() {
        return Some("voteOnAttribute");
    }
    let implements_interface = class
        .implements
        .iter()
        .flatten()
        .any(|implement| is_name(resolved_name(implement).unwrap_or_default(), VOTER_INTERFACE));
    (implements_interface && find_method(Some(class), "vote").is_some()).then_some("vote")
}

#[cfg(test)]
mod tests {
    use super::AddVoteArgumentToVoteOnAttribute;
    use rustor_base::testing::assert_rule;

    #[test]
    fn adds_the_vote_parameter_to_vote_on_attribute_of_a_voter() {
        assert_rule(
            &AddVoteArgumentToVoteOnAttribute,
            "<?php
use Symfony\\Component\\Security\\Core\\Authentication\\Token\\TokenInterface;
use Symfony\\Component\\Security\\Core\\Authorization\\Voter\\Voter;
final class MyVoter extends Voter
{
    protected function voteOnAttribute(string $attribute, $subject, TokenInterface $token): bool
    {
        return true;
    }
}",
            "<?php
use Symfony\\Component\\Security\\Core\\Authentication\\Token\\TokenInterface;
use Symfony\\Component\\Security\\Core\\Authorization\\Voter\\Voter;
final class MyVoter extends Voter
{
    protected function voteOnAttribute(string $attribute, $subject, TokenInterface $token, ?\\Symfony\\Component\\Security\\Core\\Authorization\\Voter\\Vote $vote = null): bool
    {
        return true;
    }
}",
        );
    }

    #[test]
    fn adds_the_vote_parameter_to_vote_of_a_voter_interface() {
        assert_rule(
            &AddVoteArgumentToVoteOnAttribute,
            "<?php
use Symfony\\Component\\Security\\Core\\Authorization\\Voter\\VoterInterface;
final class MyVoter implements VoterInterface
{
    public function vote(TokenInterface $token, mixed $subject, array $attributes): int
    {
        return 1;
    }
}",
            "<?php
use Symfony\\Component\\Security\\Core\\Authorization\\Voter\\VoterInterface;
final class MyVoter implements VoterInterface
{
    public function vote(TokenInterface $token, mixed $subject, array $attributes, ?\\Symfony\\Component\\Security\\Core\\Authorization\\Voter\\Vote $vote = null): int
    {
        return 1;
    }
}",
        );
    }

    #[test]
    fn leaves_a_method_already_taking_the_vote_untouched() {
        let source = "<?php
use Symfony\\Component\\Security\\Core\\Authorization\\Voter\\Voter;
final class MyVoter extends Voter
{
    protected function voteOnAttribute(string $attribute, $subject, $token, $vote = null): bool
    {
        return true;
    }
}";
        assert_rule(&AddVoteArgumentToVoteOnAttribute, source, source);
    }

    #[test]
    fn leaves_a_class_of_another_parent_untouched() {
        let source = "<?php
final class MyVoter extends AbstractVoter
{
    protected function voteOnAttribute(string $attribute, $subject, $token): bool
    {
        return true;
    }
}";
        assert_rule(&AddVoteArgumentToVoteOnAttribute, source, source);
    }
}
