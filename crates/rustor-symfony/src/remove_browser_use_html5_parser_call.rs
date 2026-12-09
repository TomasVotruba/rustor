//! Removes the AbstractBrowser::useHtml5Parser() call Symfony 7.4 deprecated, as the native HTML5 parser is always
//! used - port of Rector's RemoveBrowserUseHtml5ParserCallRector.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::symfony::{is_identifier, is_receiver_instance_of, remove_fluent_calls};

/// AbstractBrowser and its Symfony children, which sit in vendor/ and so are never scanned.
const BROWSER_CLASSES: &[&str] = &[
    "Symfony\\Component\\BrowserKit\\AbstractBrowser",
    "Symfony\\Component\\BrowserKit\\HttpBrowser",
    "Symfony\\Component\\HttpKernel\\HttpKernelBrowser",
    "Symfony\\Bundle\\FrameworkBundle\\KernelBrowser",
];

/// Removes `$client->useHtml5Parser(false);` and unwraps the call from a chain,
/// `$client->useHtml5Parser(false)->request(...)` to `$client->request(...)`.
#[derive(Default)]
pub struct RemoveBrowserUseHtml5ParserCall {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
    collector: Option<Arc<Collector>>,
}

impl RemoveBrowserUseHtml5ParserCall {
    /// Acts only when the project targets PHP 8.4 or newer, as below it the flag still switches between libxml and
    /// the masterminds/html5 parser, none counting as the newest; proves the receiver through the scanned classes and
    /// method return types.
    pub fn with_collector(
        php_version: Option<Version>,
        class_registry: Arc<Registry>,
        collector: Arc<Collector>,
    ) -> Self {
        RemoveBrowserUseHtml5ParserCall {
            php_version,
            class_registry: Some(class_registry),
            collector: Some(collector),
        }
    }
}

impl Rule for RemoveBrowserUseHtml5ParserCall {
    fn name(&self) -> &'static str {
        "remove-browser-use-html5-parser-call"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 4)))
        {
            return false;
        }
        let mut picked = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                if !is_identifier(call.method.as_ref(), "useHtml5Parser") {
                    return;
                }
                if call.var.as_ref().is_some_and(|receiver| {
                    is_receiver_instance_of(&resolver, self.collector.as_deref(), receiver, scope, BROWSER_CLASSES)
                }) {
                    picked.insert(node_address(node));
                }
            });
        }
        if picked.is_empty() {
            return false;
        }
        remove_fluent_calls(context.arena, root, &picked);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::RemoveBrowserUseHtml5ParserCall;
    use rustor_base::testing::assert_rule;

    #[test]
    fn removes_a_standalone_call_and_unwraps_a_chained_one() {
        assert_rule(
            &RemoveBrowserUseHtml5ParserCall::default(),
            "<?php
use Symfony\\Component\\BrowserKit\\AbstractBrowser;
final class SomeTest
{
    private AbstractBrowser $browser;

    public function run(AbstractBrowser $client)
    {
        $client->useHtml5Parser(false);
        $this->browser->useHtml5Parser(false);
        return $client->useHtml5Parser(false)->request('GET', '/');
    }
}",
            "<?php
use Symfony\\Component\\BrowserKit\\AbstractBrowser;
final class SomeTest
{
    private AbstractBrowser $browser;

    public function run(AbstractBrowser $client)
    {
        return $client->request('GET', '/');
    }
}",
        );
    }

    #[test]
    fn removes_the_call_on_a_kernel_browser() {
        assert_rule(
            &RemoveBrowserUseHtml5ParserCall::default(),
            "<?php
use Symfony\\Bundle\\FrameworkBundle\\KernelBrowser;
function run(KernelBrowser $client) {
    $client->useHtml5Parser(false);
    $client->request('GET', '/');
}",
            "<?php
use Symfony\\Bundle\\FrameworkBundle\\KernelBrowser;
function run(KernelBrowser $client) {
    $client->request('GET', '/');
}",
        );
    }

    #[test]
    fn leaves_another_object_untouched() {
        let source = "<?php
function run(\\stdClass $client) {
    $client->useHtml5Parser(false);
}";
        assert_rule(&RemoveBrowserUseHtml5ParserCall::default(), source, source);
    }
}
