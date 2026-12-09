//! Drops the `$userFqcn` constructor parameter of a RememberMeDetails subclass, which Symfony 7.4 removed from the
//! parent - port of Rector's RemoveRememberMeDetailsSubclassUserFqcnParamRector.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::paramremove::{remove_items, remove_params};
use rustor_base::rule::internal::samefile::find_method;
use rustor_base::rule::internal::symfony::{
    REMEMBER_ME_DETAILS_CLASS, is_identifier, is_subtype, parent_construct_call_mut, user_fqcn_parent_construct_call,
};

/// Turns `__construct($userFqcn, $userIdentifier, $expires, $value)` that only hands `$userFqcn` on to
/// `parent::__construct()` into `__construct($userIdentifier, $expires, $value)`, dropping the argument from the
/// parent call too.
#[derive(Default)]
pub struct RemoveRememberMeDetailsSubclassUserFqcnParam {
    class_registry: Option<Arc<Registry>>,
}

impl RemoveRememberMeDetailsSubclassUserFqcnParam {
    /// Proves RememberMeDetails subclasses declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        RemoveRememberMeDetailsSubclassUserFqcnParam {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for RemoveRememberMeDetailsSubclassUserFqcnParam {
    fn name(&self) -> &'static str {
        "remove-remember-me-details-subclass-user-fqcn-param"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        // each matched class with the argument count of its parent constructor call
        let mut classes = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Node::StmtClass(class) = node else {
                    return;
                };
                if class.extends.is_none() || !is_subtype(&resolver, &scope.class_name, REMEMBER_ME_DETAILS_CLASS) {
                    return;
                }
                let Some(constructor) = find_method(Some(class), "__construct") else {
                    return;
                };
                if let Some(call) = user_fqcn_parent_construct_call(constructor) {
                    classes.insert(node_address(node), call.args.as_ref().map_or(0, |args| args.len()));
                }
            });
        }
        if classes.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            let Some(&argument_count) = classes.get(&node_address(node)) else {
                return true;
            };
            let Node::StmtClass(class) = node else {
                return true;
            };
            let Some(constructor) = class.stmts.iter_mut().flatten().find_map(|statement| match statement {
                Node::StmtClassMethod(method) if is_identifier(method.name.as_ref(), "__construct") => Some(method),
                _ => None,
            }) else {
                return true;
            };
            remove_params(arena, constructor, &[0]);
            let Some(Node::StmtStmtList(list)) = constructor.stmt.as_mut() else {
                return true;
            };
            let Some(call) = parent_construct_call_mut(list.stmts.as_deref_mut().unwrap_or_default()) else {
                return true;
            };
            // keep the three arguments after the user class, as Rector does
            let drop: Vec<usize> = std::iter::once(0).chain(4..argument_count).collect();
            remove_items(
                arena,
                &mut call.args,
                &mut call.separator_tkns,
                &mut call.close_parenthesis_tkn,
                &drop,
            );
            true
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::RemoveRememberMeDetailsSubclassUserFqcnParam;
    use rustor_base::testing::assert_rule;

    #[test]
    fn removes_the_user_fqcn_param() {
        assert_rule(
            &RemoveRememberMeDetailsSubclassUserFqcnParam::default(),
            "<?php
use Symfony\\Component\\Security\\Http\\RememberMe\\RememberMeDetails;
final class CustomDetails extends RememberMeDetails
{
    public function __construct(string $userFqcn, string $userIdentifier, int $expires, string $value)
    {
        parent::__construct($userFqcn, $userIdentifier, $expires, $value);
    }
}",
            "<?php
use Symfony\\Component\\Security\\Http\\RememberMe\\RememberMeDetails;
final class CustomDetails extends RememberMeDetails
{
    public function __construct(string $userIdentifier, int $expires, string $value)
    {
        parent::__construct($userIdentifier, $expires, $value);
    }
}",
        );
    }

    #[test]
    fn leaves_a_param_used_elsewhere_untouched() {
        let source = "<?php
use Symfony\\Component\\Security\\Http\\RememberMe\\RememberMeDetails;
final class CustomDetails extends RememberMeDetails
{
    private string $userClass;

    public function __construct(string $userFqcn, string $userIdentifier, int $expires, string $value)
    {
        parent::__construct($userFqcn, $userIdentifier, $expires, $value);
        $this->userClass = $userFqcn;
    }
}";
        assert_rule(&RemoveRememberMeDetailsSubclassUserFqcnParam::default(), source, source);
    }

    #[test]
    fn leaves_another_parent_untouched() {
        let source = "<?php
final class CustomDetails extends SomeParentDetails
{
    public function __construct(string $userFqcn, string $userIdentifier, int $expires, string $value)
    {
        parent::__construct($userFqcn, $userIdentifier, $expires, $value);
    }
}";
        assert_rule(&RemoveRememberMeDetailsSubclassUserFqcnParam::default(), source, source);
    }
}
