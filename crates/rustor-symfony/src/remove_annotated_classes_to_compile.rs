//! Removes the annotated classes to compile Symfony 7.1 deprecated from Kernel and Extension classes - port of
//! Rector's RemoveAnnotatedClassesToCompileRector.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect_mut, remove_statements};
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::symfony::{is_identifier, is_subtype};

const KERNEL_CLASS: &str = "Symfony\\Component\\HttpKernel\\Kernel";

/// The HttpKernel Extension and its Symfony child, which sit in vendor/ and so are never scanned.
const EXTENSION_CLASSES: &[&str] = &[
    "Symfony\\Component\\HttpKernel\\DependencyInjection\\Extension",
    "Symfony\\Component\\HttpKernel\\DependencyInjection\\ConfigurableExtension",
];

/// Drops getAnnotatedClassesToCompile() from a Kernel or an Extension, setAnnotatedClassCache() from a Kernel, and
/// the `$this->addAnnotatedClassesToCompile(...)` statements of an Extension's methods.
#[derive(Default)]
pub struct RemoveAnnotatedClassesToCompile {
    class_registry: Option<Arc<Registry>>,
}

impl RemoveAnnotatedClassesToCompile {
    /// Proves Kernel and Extension subclasses declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        RemoveAnnotatedClassesToCompile {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for RemoveAnnotatedClassesToCompile {
    fn name(&self) -> &'static str {
        "remove-annotated-classes-to-compile"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        // each matched class, and whether it is an extension rather than a kernel
        let mut classes = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Node::StmtClass(class) = node else {
                    return;
                };
                if class.extends.is_none() {
                    return;
                }
                let is_extension = EXTENSION_CLASSES
                    .iter()
                    .any(|extension| is_subtype(&resolver, &scope.class_name, extension));
                if is_extension || is_subtype(&resolver, &scope.class_name, KERNEL_CLASS) {
                    classes.insert(node_address(node), is_extension);
                }
            });
        }
        if classes.is_empty() {
            return false;
        }
        inspect_mut(root, &mut |node| {
            let Some(&is_extension) = classes.get(&node_address(node)) else {
                return true;
            };
            let Node::StmtClass(class) = node else {
                return true;
            };
            let Some(statements) = class.stmts.as_mut() else {
                return true;
            };
            remove_statements(arena, statements, &mut |statement| {
                let Node::StmtClassMethod(method) = statement else {
                    return false;
                };
                let name = identifier_name(method.name.as_ref()).unwrap_or_default();
                name.eq_ignore_ascii_case("getAnnotatedClassesToCompile")
                    || !is_extension && name.eq_ignore_ascii_case("setAnnotatedClassCache")
            });
            if !is_extension {
                return true;
            }
            for statement in statements.iter_mut() {
                if let Node::StmtClassMethod(method) = statement
                    && let Some(Node::StmtStmtList(body)) = method.stmt.as_mut()
                    && let Some(body_statements) = body.stmts.as_mut()
                {
                    remove_statements(arena, body_statements, &mut is_add_annotated_classes_call);
                }
            }
            true
        });
        true
    }
}

/// Matches a `$this->addAnnotatedClassesToCompile(...)` statement.
fn is_add_annotated_classes_call(statement: &Node<'_>) -> bool {
    let Node::StmtExpression(expression) = statement else {
        return false;
    };
    let Some(Node::ExprMethodCall(call)) = expression.expr.as_ref() else {
        return false;
    };
    let Some(Node::ExprVariable(receiver)) = call.var.as_ref() else {
        return false;
    };
    identifier_name(receiver.name.as_ref()) == Some("$this")
        && is_identifier(call.method.as_ref(), "addAnnotatedClassesToCompile")
}

#[cfg(test)]
mod tests {
    use super::RemoveAnnotatedClassesToCompile;
    use rustor_base::testing::assert_rule;

    #[test]
    fn removes_the_call_from_an_extension() {
        assert_rule(
            &RemoveAnnotatedClassesToCompile::default(),
            "<?php
use Symfony\\Component\\DependencyInjection\\ContainerBuilder;
use Symfony\\Component\\HttpKernel\\DependencyInjection\\Extension;
final class SomeExtension extends Extension
{
    public function load(array $configs, ContainerBuilder $container): void
    {
        $container->setParameter('some', 'value');
        $this->addAnnotatedClassesToCompile(['App\\\\Controller\\\\']);
    }
}",
            "<?php
use Symfony\\Component\\DependencyInjection\\ContainerBuilder;
use Symfony\\Component\\HttpKernel\\DependencyInjection\\Extension;
final class SomeExtension extends Extension
{
    public function load(array $configs, ContainerBuilder $container): void
    {
        $container->setParameter('some', 'value');
    }
}",
        );
    }

    #[test]
    fn removes_the_methods_from_a_kernel() {
        assert_rule(
            &RemoveAnnotatedClassesToCompile::default(),
            "<?php
use Symfony\\Component\\HttpKernel\\Kernel;
abstract class SomeKernel extends Kernel
{
    public function getAnnotatedClassesToCompile(): array
    {
        return ['App\\\\Controller\\\\'];
    }

    public function setAnnotatedClassCache(array $annotatedClasses): void
    {
        parent::setAnnotatedClassCache($annotatedClasses);
    }

    public function getProjectDir(): string
    {
        return __DIR__;
    }
}",
            "<?php
use Symfony\\Component\\HttpKernel\\Kernel;
abstract class SomeKernel extends Kernel
{
    public function getProjectDir(): string
    {
        return __DIR__;
    }
}",
        );
    }

    #[test]
    fn leaves_another_class_untouched() {
        let source = "<?php
final class SomeClass
{
    public function getAnnotatedClassesToCompile(): array
    {
        return [];
    }
}";
        assert_rule(&RemoveAnnotatedClassesToCompile::default(), source, source);
    }
}
