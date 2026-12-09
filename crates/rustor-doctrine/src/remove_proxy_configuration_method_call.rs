//! Drops the Doctrine ORM Configuration proxy calls, as ORM 4.0 always uses native lazy objects, a port of Rector's
//! RemoveProxyConfigurationMethodCallRector.

use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::{is_method, remove_configuration_calls};
use rustor_base::rule::internal::nodewalk::inspect;

/// Removes setProxyDir(), setProxyNamespace(), setAutoGenerateProxyClasses() and enableNativeLazyObjects()
/// statements.
#[derive(Default)]
pub struct RemoveProxyConfigurationMethodCall {
    registry: Option<Arc<Registry>>,
}

impl RemoveProxyConfigurationMethodCall {
    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(registry: Arc<Registry>) -> Self {
        RemoveProxyConfigurationMethodCall {
            registry: Some(registry),
        }
    }
}

impl Rule for RemoveProxyConfigurationMethodCall {
    fn name(&self) -> &'static str {
        "doctrine-remove-proxy-configuration-method-call"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let methods = [
            "setProxyDir",
            "setProxyNamespace",
            "setAutoGenerateProxyClasses",
            "enableNativeLazyObjects",
        ];
        let mut called = false;
        inspect(root, &mut |node| {
            if let Node::ExprMethodCall(call) = node
                && is_method(call, &methods)
            {
                called = true;
            }
            !called
        });
        if !called {
            return false;
        }
        remove_configuration_calls(context.arena, root, self.registry.as_deref(), &methods);
        true
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::RemoveProxyConfigurationMethodCall;
    use rustor_base::classresolver::Registry;
    use rustor_base::testing::{assert_rule, with_root};

    fn assert_applies(source: &str, expected: &str) {
        let mut registry = Registry::new();
        with_root(source, |_, root| registry.collect(root));
        assert_rule(
            &RemoveProxyConfigurationMethodCall::with_registry(Arc::new(registry)),
            source,
            expected,
        );
    }

    #[test]
    fn removes_the_proxy_calls_on_a_configuration() {
        assert_applies(
            r#"<?php
use Doctrine\ORM\Configuration;
final class Setup
{
    public function configure(Configuration $config, bool $isDevMode): void
    {
        $config->setProxyDir(__DIR__ . '/proxies');
        $config->setProxyNamespace('Proxies');
        $config->setAutoGenerateProxyClasses($isDevMode);
        $config->enableNativeLazyObjects(true);
        $config->setEagerFetchBatchSize(50);
    }
}"#,
            r#"<?php
use Doctrine\ORM\Configuration;
final class Setup
{
    public function configure(Configuration $config, bool $isDevMode): void
    {
        $config->setEagerFetchBatchSize(50);
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_call_whose_argument_runs_code() {
        let source = r#"<?php
use Doctrine\ORM\Configuration;
final class Setup
{
    public function configure(Configuration $config): void
    {
        $config->setProxyDir($this->createProxyDir());
        $result = $config->setProxyNamespace('Proxies');
    }
}"#;
        assert_applies(source, source);
    }
}
