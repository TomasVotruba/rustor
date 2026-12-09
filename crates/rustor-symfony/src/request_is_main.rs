//! Turns `$request->getRequestType() === HttpKernel::MASTER_REQUEST` into `$request->isMainRequest()` - port of
//! Rector's RequestIsMainRector.
//!
//! isMainRequest() is picked only for a scanned Request declaring it, else isMasterRequest(), as Rector reflecting
//! Symfony's own Request does. Unlike Rector only `===` and `==` are rewritten, since a `!==` would flip the check.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{ExprClassConstFetch, Node};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::replace;
use rustor_base::rule::internal::objecttype::{Resolver, walk};
use rustor_base::rule::internal::symfony::{REQUEST_CLASS, is_identifier, is_instance_of, rename};

const KERNEL_CLASSES: &[&str] = &[
    "Symfony\\Component\\HttpKernel\\HttpKernelInterface",
    "Symfony\\Component\\HttpKernel\\HttpKernel",
];

/// Rewrites the comparisons.
#[derive(Default)]
pub struct RequestIsMain {
    class_registry: Option<Arc<Registry>>,
}

impl RequestIsMain {
    /// Reads the Request class among the scanned files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        RequestIsMain {
            class_registry: Some(class_registry),
        }
    }

    fn method_name(&self) -> &'static str {
        if let Some(registry) = self.class_registry.as_deref()
            && registry.inherits_visible_method(REQUEST_CLASS, "isMainRequest") == (true, true)
        {
            return "isMainRequest";
        }
        "isMasterRequest"
    }
}

impl Rule for RequestIsMain {
    fn name(&self) -> &'static str {
        "request-is-main"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut picked: HashSet<usize> = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            walk(tree, &mut |node, scope| {
                let (left, right) = match node {
                    Node::ExprBinaryIdentical(typed) => (typed.left.as_ref(), typed.right.as_ref()),
                    Node::ExprBinaryEqual(typed) => (typed.left.as_ref(), typed.right.as_ref()),
                    _ => return,
                };
                let Some(Node::ExprMethodCall(call)) = left else {
                    return;
                };
                if call.args.as_ref().is_some_and(|arguments| !arguments.is_empty())
                    || !is_identifier(call.method.as_ref(), "getRequestType")
                {
                    return;
                }
                let is_main_constant =
                    matches!(right, Some(Node::ExprClassConstFetch(fetch)) if is_main_request_constant(fetch));
                if !is_main_constant
                    || !call
                        .var
                        .as_ref()
                        .is_some_and(|var| is_instance_of(&resolver, var, scope, &[REQUEST_CLASS]))
                {
                    return;
                }
                picked.insert(node_address(node));
            });
        }
        if picked.is_empty() {
            return false;
        }
        let arena = context.arena;
        let method_name = self.method_name();
        replace(root, &mut |node| {
            if !picked.contains(&node_address(node)) {
                return None;
            }
            let left = match node {
                Node::ExprBinaryIdentical(typed) => typed.left.take(),
                Node::ExprBinaryEqual(typed) => typed.left.take(),
                _ => None,
            };
            let mut call = left?;
            if let Node::ExprMethodCall(typed) = &mut call
                && let Some(method) = typed.method.as_mut()
            {
                rename(arena, method, method_name);
            }
            Some(call)
        });
        true
    }
}

/// Whether the fetch reads `MASTER_REQUEST` or `MAIN_REQUEST` of the HttpKernel class or interface.
fn is_main_request_constant(fetch: &ExprClassConstFetch<'_>) -> bool {
    let Some(class) = fetch.class.as_ref().and_then(resolved_name) else {
        return false;
    };
    let class = class.strip_prefix('\\').unwrap_or(class);
    KERNEL_CLASSES.iter().any(|kernel| kernel.eq_ignore_ascii_case(class))
        && identifier_name(fetch.r#const.as_ref())
            .is_some_and(|name| name == "MASTER_REQUEST" || name == "MAIN_REQUEST")
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::ast::Arena;
    use php_parser::version::Version;
    use php_parser::{Config, parse};

    use super::RequestIsMain;
    use rustor_base::classresolver::Registry;
    use rustor_base::rector::{FileContext, Rule};
    use rustor_base::testing::print;

    fn check(source: &str, expected: &str) {
        let arena = Arena::new();
        let config = Config {
            version: Some(Version::new(8, 4)),
        };
        let mut root = parse(&arena, source.as_bytes(), config)
            .expect("supported version")
            .root
            .expect("root node");
        let context = FileContext::new(&arena, &mut root);
        let mut registry = Registry::new();
        registry.collect(&root);
        let before = print(&root);
        let changed = RequestIsMain::with_registry(Arc::new(registry)).apply(&mut root, &context);
        let actual = print(&root);
        assert!(changed || before == actual, "rule changed the tree but returned false");
        assert_eq!(actual, expected, "\nexpected:\n{expected}\n\ngot:\n{actual}");
    }

    /// main request
    #[test]
    fn main_request() {
        check(
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\BinaryOp\RequestIsMainRector\Fixture;

use Symfony\Component\HttpFoundation\Request;
use Symfony\Component\HttpKernel\HttpKernel;

final class SomeController
{
    public function index(Request $request)
    {
        return $request->getRequestType() === HttpKernel::MASTER_REQUEST;
    }

    public function second(Request $request)
    {
        return $request->getRequestType() === HttpKernel::MAIN_REQUEST;
    }
}"#,
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\BinaryOp\RequestIsMainRector\Fixture;

use Symfony\Component\HttpFoundation\Request;
use Symfony\Component\HttpKernel\HttpKernel;

final class SomeController
{
    public function index(Request $request)
    {
        return $request->isMasterRequest();
    }

    public function second(Request $request)
    {
        return $request->isMasterRequest();
    }
}"#,
        );
    }

    /// scanned request declaring isMainRequest
    #[test]
    fn scanned_request_declaring_ismainrequest() {
        check(
            r#"<?php

namespace Symfony\Component\HttpFoundation {
    class Request
    {
        public function isMainRequest(): bool
        {
            return true;
        }
    }
}

namespace App {
    use Symfony\Component\HttpFoundation\Request;
    use Symfony\Component\HttpKernel\HttpKernel;

    final class SomeController
    {
        public function index(Request $request)
        {
            return $request->getRequestType() === HttpKernel::MAIN_REQUEST;
        }
    }
}"#,
            r#"<?php

namespace Symfony\Component\HttpFoundation {
    class Request
    {
        public function isMainRequest(): bool
        {
            return true;
        }
    }
}

namespace App {
    use Symfony\Component\HttpFoundation\Request;
    use Symfony\Component\HttpKernel\HttpKernel;

    final class SomeController
    {
        public function index(Request $request)
        {
            return $request->isMainRequest();
        }
    }
}"#,
        );
    }

    /// skip different type
    #[test]
    fn skip_different_type() {
        let source = r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\BinaryOp\RequestIsMainRector\Fixture;

use Symfony\Component\HttpKernel\HttpKernel;

final class SkipDifferentType
{
    public function index(object $request)
    {
        return $request->getRequestType() === HttpKernel::MASTER_REQUEST;
    }
}"#;
        check(source, source);
    }

    /// skip not identical
    #[test]
    fn skip_not_identical() {
        let source = r#"<?php

use Symfony\Component\HttpFoundation\Request;
use Symfony\Component\HttpKernel\HttpKernelInterface;

final class SomeController
{
    public function index(Request $request)
    {
        return $request->getRequestType() !== HttpKernelInterface::MAIN_REQUEST;
    }
}"#;
        check(source, source);
    }
}
