//! Prefixes `$form->isValid()` conditions with `$form->isSubmitted() &&` - port of Rector's FormIsValidRector.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{ExprMethodCall, Node};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::funccall::adopt_leading_trivia;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::snippet::parse_expression;
use rustor_base::rule::internal::symfony::is_instance_of_across_assignments;

const FORM: &str = "Symfony\\Component\\Form\\Form";

/// Rewrites `if ($form->isValid())` to check isSubmitted() first. An if nested in the body of
/// `if ($form->isSubmitted())` is already checked.
#[derive(Default)]
pub struct FormIsValid {
    class_registry: Option<Arc<Registry>>,
}

impl FormIsValid {
    /// Proves Form subclasses declared in other files.
    pub fn with_registry(class_registry: Option<Arc<Registry>>) -> Self {
        FormIsValid { class_registry }
    }
}

impl Rule for FormIsValid {
    fn name(&self) -> &'static str {
        "symfony-form-is-valid"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut variables: HashMap<usize, String> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let checked = submitted_checked(tree);
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Node::StmtIf(if_statement) = node else {
                    return;
                };
                let address = node_address(node);
                if checked.contains(&address) {
                    return;
                }
                let Some((call, variable_name)) = variable_call(if_statement.cond.as_ref()) else {
                    return;
                };
                if !is_method(call, "isValid")
                    || !call
                        .var
                        .as_ref()
                        .is_some_and(|var| is_instance_of_across_assignments(&resolver, var, scope, &[FORM]))
                {
                    return;
                }
                variables.insert(address, variable_name.to_string());
            });
        }
        if variables.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            let Some(variable_name) = variables.get(&node_address(node)) else {
                return true;
            };
            let Node::StmtIf(if_statement) = node else {
                return true;
            };
            let Some(mut condition) = parse_expression(
                arena,
                &format!("{variable_name}->isSubmitted() && {variable_name}->isValid()"),
            ) else {
                return true;
            };
            if let Some(old) = if_statement.cond.as_ref() {
                adopt_leading_trivia(arena, &mut condition, old);
            }
            if_statement.cond = Some(condition);
            true
        });
        true
    }
}

/// Collects every if nested in the body of an `if ($variable->isSubmitted())`.
fn submitted_checked(root: &Node<'_>) -> HashSet<usize> {
    let mut checked = HashSet::new();
    inspect(root, &mut |node| {
        let Node::StmtIf(if_statement) = node else {
            return true;
        };
        let Some((call, _)) = variable_call(if_statement.cond.as_ref()) else {
            return true;
        };
        if !is_method(call, "isSubmitted") {
            return true;
        }
        let Some(body) = if_statement.stmt.as_ref() else {
            return true;
        };
        inspect(body, &mut |nested| {
            if let Node::StmtIf(_) = nested {
                checked.insert(node_address(nested));
            }
            true
        });
        true
    });
    checked
}

/// Reads a condition that is a method call on a named variable.
fn variable_call<'t, 'a>(condition: Option<&'t Node<'a>>) -> Option<(&'t ExprMethodCall<'a>, &'a str)> {
    let Some(Node::ExprMethodCall(call)) = condition else {
        return None;
    };
    let Some(Node::ExprVariable(variable)) = call.var.as_ref() else {
        return None;
    };
    let name = identifier_name(variable.name.as_ref())?;
    Some((call, name))
}

fn is_method(call: &ExprMethodCall<'_>, name: &str) -> bool {
    identifier_name(call.method.as_ref()).is_some_and(|method_name| method_name.eq_ignore_ascii_case(name))
}

#[cfg(test)]
mod tests {
    use super::FormIsValid;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&FormIsValid::with_registry(None), source, expected);
    }

    #[test]
    fn checks_issubmitted_before_isvalid() {
        check(
            r#"<?php
use Symfony\Component\Form\Form;
class SomeController
{
    public function action()
    {
        $form = new Form();
        if ($form->isValid()) {
            $this->processForm($form);
        }
    }
}"#,
            r#"<?php
use Symfony\Component\Form\Form;
class SomeController
{
    public function action()
    {
        $form = new Form();
        if ($form->isSubmitted() && $form->isValid()) {
            $this->processForm($form);
        }
    }
}"#,
        );
    }

    #[test]
    fn leaves_an_if_nested_under_issubmitted_untouched() {
        check(
            r#"<?php
use Symfony\Component\Form\Form;
class SomeController
{
    public function action()
    {
        $form = new Form();
        if ($form->isSubmitted()) {
            if ($form->isValid()) {
                $this->processForm($form);
            }
        }
    }
}"#,
            r#"<?php
use Symfony\Component\Form\Form;
class SomeController
{
    public function action()
    {
        $form = new Form();
        if ($form->isSubmitted()) {
            if ($form->isValid()) {
                $this->processForm($form);
            }
        }
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_negated_condition_untouched() {
        check(
            r#"<?php
use Symfony\Component\Form\Form;
class SomeController
{
    public function action()
    {
        $form = new Form();
        if (!$form->isSubmitted() || !$form->isValid()) {
            $this->doSomething();
        }
    }
}"#,
            r#"<?php
use Symfony\Component\Form\Form;
class SomeController
{
    public function action()
    {
        $form = new Form();
        if (!$form->isSubmitted() || !$form->isValid()) {
            $this->doSomething();
        }
    }
}"#,
        );
    }

    #[test]
    fn leaves_isvalid_on_an_unknown_object_untouched() {
        check(
            r#"<?php
function action($form)
{
    if ($form->isValid()) {
    }
}"#,
            r#"<?php
function action($form)
{
    if ($form->isValid()) {
    }
}"#,
        );
    }
}
