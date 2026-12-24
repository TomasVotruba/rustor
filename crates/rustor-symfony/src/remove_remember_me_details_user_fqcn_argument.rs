//! Drops the user class argument Symfony 7.4 deprecated on the RememberMeDetails constructor, and on the constructor
//! of a subclass passing it on - port of Rector's RemoveRememberMeDetailsUserFqcnArgumentRector.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Node, StmtClassMethod};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::classsignature::vendor::with_file;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::paramremove::remove_items;
use rustor_base::rule::internal::samefile::find_method;
use rustor_base::rule::internal::scope;
use rustor_base::rule::internal::symfony::{
    REMEMBER_ME_DETAILS_CLASS, is_name, plain_arguments, user_fqcn_parent_construct_call,
};

/// Turns `new RememberMeDetails($userFqcn, $userIdentifier, $expires, $value)` into
/// `new RememberMeDetails($userIdentifier, $expires, $value)`. A subclass loses the first argument when it inherits
/// the constructor, already takes the new three parameters, or still takes the old ones only to pass the user class
/// on, as remove-remember-me-details-subclass-user-fqcn-param migrates it.
#[derive(Default)]
pub struct RemoveRememberMeDetailsUserFqcnArgument {
    class_registry: Option<Arc<Registry>>,
    collector: Option<Arc<Collector>>,
}

impl RemoveRememberMeDetailsUserFqcnArgument {
    /// Reads the subclasses and their constructors from the scanned files.
    pub fn with_collector(class_registry: Arc<Registry>, collector: Arc<Collector>) -> Self {
        RemoveRememberMeDetailsUserFqcnArgument {
            class_registry: Some(class_registry),
            collector: Some(collector),
        }
    }
}

impl Rule for RemoveRememberMeDetailsUserFqcnArgument {
    fn name(&self) -> &'static str {
        "remove-remember-me-details-user-fqcn-argument"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut drops: HashMap<usize, Vec<usize>> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let own_collector;
            let collector = match self.collector.as_deref() {
                Some(collector) => collector,
                None => {
                    let mut collector = Collector::new();
                    collector.collect(tree);
                    own_collector = collector;
                    &own_collector
                }
            };
            let resolver = context.object_types(tree, self.class_registry.as_deref());
            inspect(tree, &mut |node| {
                let Node::ExprNew(new_expr) = node else {
                    return true;
                };
                let arguments = new_expr.args.as_deref().unwrap_or_default();
                if arguments.len() <= 3 || !plain_arguments(arguments) {
                    return true;
                }
                let Some(class_name) = new_expr.class.as_ref().and_then(resolved_name) else {
                    return true;
                };
                let class_name = class_name.strip_prefix('\\').unwrap_or(class_name);
                let drop = if is_name(class_name, REMEMBER_ME_DETAILS_CLASS) {
                    // keep the three arguments after the user class, as Rector does
                    std::iter::once(0).chain(4..arguments.len()).collect()
                } else if resolver.is_subtype(class_name, REMEMBER_ME_DETAILS_CLASS)
                    && subclass_takes_user_fqcn(tree, collector, class_name, arguments.len())
                {
                    vec![0]
                } else {
                    return true;
                };
                drops.insert(node_address(node), drop);
                true
            });
        }
        if drops.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            if let Some(drop) = drops.get(&node_address(node))
                && let Node::ExprNew(new_expr) = node
            {
                remove_items(
                    arena,
                    &mut new_expr.args,
                    &mut new_expr.separator_tkns,
                    &mut new_expr.close_parenthesis_tkn,
                    drop,
                );
            }
            true
        });
        true
    }
}

/// Whether the subclass constructor a `new` with argument_count arguments reaches still takes the user class first.
fn subclass_takes_user_fqcn(root: &Node<'_>, collector: &Collector, class_name: &str, argument_count: usize) -> bool {
    let Some(declaring_class) = collector.declaring_class_up_to(class_name, "__construct", REMEMBER_ME_DETAILS_CLASS)
    else {
        return false;
    };
    // the constructor is inherited from RememberMeDetails itself
    if is_name(&declaring_class, REMEMBER_ME_DETAILS_CLASS) {
        return true;
    }
    if !collector.is_class(&declaring_class) {
        return false;
    }
    if let Some(constructor) = class_constructor(root, &declaring_class) {
        return constructor_takes_user_fqcn(constructor, argument_count);
    }
    // a constructor declared in another file is read from it, as Rector does
    let Some((_, file)) = collector.class_file(&declaring_class) else {
        return false;
    };
    let mut takes = false;
    with_file(file, |other| {
        takes = class_constructor(other, &declaring_class)
            .is_some_and(|constructor| constructor_takes_user_fqcn(constructor, argument_count));
    });
    takes
}

/// Whether a `new` with argument_count arguments passes the user class to the constructor.
fn constructor_takes_user_fqcn(constructor: &StmtClassMethod<'_>, argument_count: usize) -> bool {
    let parameters = constructor.params.as_deref().unwrap_or_default();
    // the constructor is already on the new three parameter signature
    if parameters.len() == 3 && argument_count == 4 {
        return parameters
            .iter()
            .all(|parameter| matches!(parameter, Node::Parameter(parameter) if parameter.variadic_tkn.is_none()));
    }
    // the constructor is on the old signature, to be migrated by remove-remember-me-details-subclass-user-fqcn-param
    user_fqcn_parent_construct_call(constructor).is_some() && argument_count == parameters.len()
}

/// The constructor the class declares in the file.
fn class_constructor<'t, 'a>(root: &'t Node<'a>, class_name: &str) -> Option<&'t StmtClassMethod<'a>> {
    let mut constructor = None;
    scope::walk(root, &mut |node, scope| {
        if let Node::StmtClass(class) = node
            && constructor.is_none()
            && scope.class_name.eq_ignore_ascii_case(class_name)
        {
            constructor = find_method(Some(class), "__construct");
        }
    });
    constructor
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::RemoveRememberMeDetailsUserFqcnArgument;
    use rustor_base::classresolver::Registry;
    use rustor_base::classsignature::Collector;
    use rustor_base::testing::{assert_rule, with_root};

    #[test]
    fn reads_the_subclass_constructors_from_their_files() {
        let directory = std::env::temp_dir().join(format!("rustor-remember-me-details-{}", std::process::id()));
        std::fs::create_dir_all(&directory).expect("create directory");
        let classes = [
            (
                "MigratedDetails.php",
                "<?php
use Symfony\\Component\\Security\\Http\\RememberMe\\RememberMeDetails;
final class MigratedDetails extends RememberMeDetails
{
    public function __construct(string $userIdentifier, int $expires, string $value)
    {
        parent::__construct($userIdentifier, $expires, $value);
    }
}",
            ),
            (
                "OldDetails.php",
                "<?php
use Symfony\\Component\\Security\\Http\\RememberMe\\RememberMeDetails;
final class OldDetails extends RememberMeDetails
{
    public function __construct(string $userFqcn, string $userIdentifier, int $expires, string $value)
    {
        parent::__construct($userFqcn, $userIdentifier, $expires, $value);
    }
}",
            ),
        ];
        let mut collector = Collector::new();
        let mut registry = Registry::new();
        for (name, source) in classes {
            let path = directory.join(name);
            std::fs::write(&path, source).expect("write class");
            with_root(source, |_, root| {
                collector.collect_file(&path, root);
                registry.collect(root);
            });
        }
        let rule = RemoveRememberMeDetailsUserFqcnArgument::with_collector(Arc::new(registry), Arc::new(collector));
        assert_rule(
            &rule,
            "<?php
new MigratedDetails('App\\Entity\\User', $userIdentifier, $expires, $value);
new OldDetails('App\\Entity\\User', $userIdentifier, $expires, $value);",
            "<?php
new MigratedDetails($userIdentifier, $expires, $value);
new OldDetails($userIdentifier, $expires, $value);",
        );
        std::fs::remove_dir_all(&directory).expect("remove directory");
    }

    #[test]
    fn removes_the_user_class_argument() {
        assert_rule(
            &RemoveRememberMeDetailsUserFqcnArgument::default(),
            "<?php
use Symfony\\Component\\Security\\Http\\RememberMe\\RememberMeDetails;
new RememberMeDetails('App\\Entity\\User', $userIdentifier, $expires, $value);",
            "<?php
use Symfony\\Component\\Security\\Http\\RememberMe\\RememberMeDetails;
new RememberMeDetails($userIdentifier, $expires, $value);",
        );
    }

    #[test]
    fn removes_it_for_subclasses_inheriting_migrated_or_passing_it_on() {
        assert_rule(
            &RemoveRememberMeDetailsUserFqcnArgument::default(),
            "<?php
use Symfony\\Component\\Security\\Http\\RememberMe\\RememberMeDetails;
final class NoConstructorDetails extends RememberMeDetails
{
}
final class MigratedDetails extends RememberMeDetails
{
    public function __construct(string $userIdentifier, int $expires, string $value)
    {
        parent::__construct($userIdentifier, $expires, $value);
    }
}
final class OldDetails extends RememberMeDetails
{
    public function __construct(string $userFqcn, string $userIdentifier, int $expires, string $value)
    {
        parent::__construct($userFqcn, $userIdentifier, $expires, $value);
    }
}
new NoConstructorDetails('App\\Entity\\User', $userIdentifier, $expires, $value);
new MigratedDetails('App\\Entity\\User', $userIdentifier, $expires, $value);
new OldDetails('App\\Entity\\User', $userIdentifier, $expires, $value);",
            "<?php
use Symfony\\Component\\Security\\Http\\RememberMe\\RememberMeDetails;
final class NoConstructorDetails extends RememberMeDetails
{
}
final class MigratedDetails extends RememberMeDetails
{
    public function __construct(string $userIdentifier, int $expires, string $value)
    {
        parent::__construct($userIdentifier, $expires, $value);
    }
}
final class OldDetails extends RememberMeDetails
{
    public function __construct(string $userFqcn, string $userIdentifier, int $expires, string $value)
    {
        parent::__construct($userFqcn, $userIdentifier, $expires, $value);
    }
}
new NoConstructorDetails($userIdentifier, $expires, $value);
new MigratedDetails($userIdentifier, $expires, $value);
new OldDetails($userIdentifier, $expires, $value);",
        );
    }

    #[test]
    fn leaves_a_subclass_with_a_custom_constructor_untouched() {
        let source = "<?php
use Symfony\\Component\\Security\\Http\\RememberMe\\RememberMeDetails;
final class CustomDetails extends RememberMeDetails
{
    private string $userClass;

    public function __construct(string $userClass, string $userIdentifier, int $expires, string $value)
    {
        $this->userClass = $userClass;
        parent::__construct($userClass, $userIdentifier, $expires, $value);
    }
}
new CustomDetails('App\\Entity\\User', $userIdentifier, $expires, $value);";
        assert_rule(&RemoveRememberMeDetailsUserFqcnArgument::default(), source, source);
    }

    #[test]
    fn leaves_the_new_signature_and_unknown_classes_untouched() {
        let source = "<?php
use Symfony\\Component\\Security\\Http\\RememberMe\\RememberMeDetails;
new RememberMeDetails($userIdentifier, $expires, $value);
new UnknownDetails('App\\Entity\\User', $userIdentifier, $expires, $value);";
        assert_rule(&RemoveRememberMeDetailsUserFqcnArgument::default(), source, source);
    }
}
