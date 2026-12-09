//! Removes UserInterface::eraseCredentials(), which Symfony 8.0 no longer calls, keeping its body where serialization
//! runs.

use php_parser::ast::{Arena, Node, StmtClass, StmtClassMethod, Vec};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classmember::parse_members;
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodewalk::{indentation, inspect_mut, remove_statements};
use rustor_base::rule::internal::symfony::{is_identifier, is_name};

const USER_INTERFACE: &str = "Symfony\\Component\\Security\\Core\\User\\UserInterface";

/// Drops eraseCredentials() from a class implementing UserInterface. Its statements are prepended to __serialize(),
/// else appended to serialize(), else moved into a new public serialize() method.
pub struct RemoveEraseCredentials;

impl Rule for RemoveEraseCredentials {
    fn name(&self) -> &'static str {
        "remove-erase-credentials"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClass(class) = node
                && implements_user_interface(class)
            {
                changed |= remove_erase_credentials(arena, class);
            }
            true
        });
        changed
    }
}

fn remove_erase_credentials<'a>(arena: &'a Arena, class: &mut StmtClass<'a>) -> bool {
    let Some(statements) = class.stmts.as_mut() else {
        return false;
    };
    let Some(method_node) = statements
        .iter_mut()
        .find(|statement| is_method(statement, "eraseCredentials"))
    else {
        return false;
    };
    let indent = indentation(method_node);
    let address = node_address(method_node);
    let body = match method_node {
        Node::StmtClassMethod(method) => {
            body_mut(arena, method).map(|list| std::mem::replace(list, Vec::new_in(arena)))
        }
        _ => None,
    };
    remove_statements(arena, statements, &mut |statement| node_address(statement) == address);
    let Some(body) = body.filter(|body| !body.is_empty()) else {
        return true;
    };
    if let Some(target) = method_mut(statements, "__serialize").and_then(|method| body_mut(arena, method)) {
        let existing = std::mem::replace(target, body);
        target.extend(existing);
        return true;
    }
    if let Some(target) = method_mut(statements, "serialize").and_then(|method| body_mut(arena, method)) {
        target.extend(body);
        return true;
    }
    let Some(mut members) = parse_members(
        arena,
        &format!("\n{indent}public function serialize()\n{indent}{{\n{indent}}}"),
    ) else {
        return true;
    };
    if members.len() != 1 {
        return true;
    }
    let Some(mut member) = members.pop() else {
        return true;
    };
    let Some(target) = (match &mut member {
        Node::StmtClassMethod(method) => body_mut(arena, method),
        _ => None,
    }) else {
        return true;
    };
    *target = body;
    statements.push(member);
    true
}

fn implements_user_interface(class: &StmtClass<'_>) -> bool {
    class
        .implements
        .iter()
        .flatten()
        .any(|implement| resolved_name(implement).is_some_and(|name| is_name(name, USER_INTERFACE)))
}

fn is_method(statement: &Node<'_>, name: &str) -> bool {
    matches!(statement, Node::StmtClassMethod(method) if is_identifier(method.name.as_ref(), name))
}

fn method_mut<'t, 'a>(statements: &'t mut [Node<'a>], name: &str) -> Option<&'t mut StmtClassMethod<'a>> {
    statements.iter_mut().find_map(|statement| match statement {
        Node::StmtClassMethod(method) if is_identifier(method.name.as_ref(), name) => Some(&mut **method),
        _ => None,
    })
}

fn body_mut<'t, 'a>(arena: &'a Arena, method: &'t mut StmtClassMethod<'a>) -> Option<&'t mut Vec<'a, Node<'a>>> {
    match method.stmt.as_mut()? {
        Node::StmtStmtList(list) => Some(list.stmts.get_or_insert_with(|| Vec::new_in(arena))),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::RemoveEraseCredentials;
    use rustor_base::testing::assert_rule;

    #[test]
    fn removes_an_empty_erasecredentials() {
        assert_rule(
            &RemoveEraseCredentials,
            "<?php
use Symfony\\Component\\Security\\Core\\User\\UserInterface;
final class SimpleUser implements UserInterface
{
    public function getRoles(): array
    {
    }

    public function eraseCredentials()
    {
    }

    public function getUserIdentifier(): string
    {
    }
}",
            "<?php
use Symfony\\Component\\Security\\Core\\User\\UserInterface;
final class SimpleUser implements UserInterface
{
    public function getRoles(): array
    {
    }

    public function getUserIdentifier(): string
    {
    }
}",
        );
    }

    #[test]
    fn prepends_the_body_to_serialize() {
        assert_rule(
            &RemoveEraseCredentials,
            "<?php
use Symfony\\Component\\Security\\Core\\User\\UserInterface;
final class User implements UserInterface
{
    private ?string $plainPassword = null;

    public function eraseCredentials()
    {
        $this->plainPassword = null;
    }

    public function __serialize(): array
    {
        return (array) $this;
    }
}",
            "<?php
use Symfony\\Component\\Security\\Core\\User\\UserInterface;
final class User implements UserInterface
{
    private ?string $plainPassword = null;

    public function __serialize(): array
    {
        $this->plainPassword = null;
        return (array) $this;
    }
}",
        );
    }

    #[test]
    fn moves_the_body_into_a_new_serialize() {
        assert_rule(
            &RemoveEraseCredentials,
            "<?php
use Symfony\\Component\\Security\\Core\\User\\UserInterface;
final class User implements UserInterface
{
    private $value;

    public function eraseCredentials()
    {
        $this->value = null;
    }

    public function getUserIdentifier(): string
    {
    }
}",
            "<?php
use Symfony\\Component\\Security\\Core\\User\\UserInterface;
final class User implements UserInterface
{
    private $value;

    public function getUserIdentifier(): string
    {
    }
    public function serialize()
    {
        $this->value = null;
    }
}",
        );
    }

    #[test]
    fn leaves_a_class_not_implementing_userinterface_untouched() {
        let source = "<?php
final class User
{
    public function eraseCredentials()
    {
    }
}";
        assert_rule(&RemoveEraseCredentials, source, source);
    }
}
