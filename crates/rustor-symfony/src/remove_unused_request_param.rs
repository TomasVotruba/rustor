//! Drops a Request parameter a controller action never reads - port of Rector's RemoveUnusedRequestParamRector.
//!
//! Like Rector it keeps a method its own class calls or names in a string. On top, it keeps a method a scanned
//! parent or interface declares, or a scanned subclass declares too, since either fixes the signature.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Node, StmtClassMethod};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::methodusage;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::methodvoid::is_public;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::paramremove::{remove_items, unused_params};
use rustor_base::rule::internal::scope::walk;
use rustor_base::rule::internal::symfony::{REQUEST_CLASS, declared_by_ancestor, in_controller, is_subtype};
use rustor_base::rule::internal::types::Types;

/// Removes the parameters.
#[derive(Default)]
pub struct RemoveUnusedRequestParam {
    class_registry: Option<Arc<Registry>>,
}

impl RemoveUnusedRequestParam {
    pub fn new() -> Self {
        Self::default()
    }

    /// Proves controllers, parents and subclasses among every scanned file.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        RemoveUnusedRequestParam {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for RemoveUnusedRequestParam {
    fn name(&self) -> &'static str {
        "remove-unused-request-param"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut drops: HashMap<usize, Vec<usize>> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let local_registry;
            let class_registry = match self.class_registry.as_deref() {
                Some(class_registry) => class_registry,
                None => {
                    let mut class_registry = Registry::new();
                    class_registry.collect(tree);
                    local_registry = class_registry;
                    &local_registry
                }
            };
            let resolver = context.object_types(tree, Some(class_registry));
            walk(tree, &mut |node, scope| {
                let Node::StmtClass(class) = node else {
                    return;
                };
                if class.name.is_none() || !in_controller(&resolver, scope) {
                    return;
                }
                let mut used_names = HashSet::new();
                if methodusage::collect(Some(node), &mut used_names) {
                    return;
                }
                for statement in class.stmts.iter().flatten() {
                    let Node::StmtClassMethod(method) = statement else {
                        continue;
                    };
                    if !is_public(method)
                        || !matches!(method.stmt, Some(Node::StmtStmtList(_)))
                        || method.params.as_ref().is_none_or(|params| params.is_empty())
                    {
                        continue;
                    }
                    let Some(method_name) = identifier_name(method.name.as_ref()) else {
                        continue;
                    };
                    if used_names.iter().any(|name| name.eq_ignore_ascii_case(method_name))
                        || declared_by_ancestor(Some(class_registry), scope, method)
                    {
                        continue;
                    }
                    let (declared, resolvable) =
                        class_registry.descendant_declares_method(&scope.class_name, method_name);
                    if declared || !resolvable {
                        continue;
                    }
                    if let Some(drop) = request_params_to_drop(method, &resolver) {
                        drops.insert(node_address(statement), drop);
                    }
                }
            });
        }
        if drops.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            let Some(drop) = drops.get(&node_address(node)) else {
                return true;
            };
            if let Node::StmtClassMethod(method) = node {
                remove_items(
                    arena,
                    &mut method.params,
                    &mut method.separator_tkns,
                    &mut method.close_parenthesis_tkn,
                    drop,
                );
            }
            false
        });
        true
    }
}

/// The Request parameters to drop, none when one of them is read.
fn request_params_to_drop(method: &StmtClassMethod<'_>, resolver: &Types<'_>) -> Option<Vec<usize>> {
    let (unused, _) = unused_params(method);
    let mut drop = Vec::new();
    for (index, param) in method.params.iter().flatten().enumerate() {
        let Node::Parameter(parameter) = param else {
            continue;
        };
        let Some(type_name) = parameter.r#type.as_ref().and_then(resolved_name) else {
            continue;
        };
        if !is_subtype(resolver, type_name, REQUEST_CLASS) {
            continue;
        }
        if !unused.contains(&index) {
            return None;
        }
        drop.push(index);
    }
    (!drop.is_empty()).then_some(drop)
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::RemoveUnusedRequestParam;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&RemoveUnusedRequestParam::new(), Version::new(8, 4), source, expected);
    }

    /// do not override parent abstract class method
    #[test]
    fn do_not_override_parent_abstract_class_method() {
        check(
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\ClassMethod\RemoveUnusedRequestParamRector\Fixture;

use Symfony\Bundle\FrameworkBundle\Controller\Controller;
use Symfony\Component\HttpFoundation\Request;
use Symfony\Component\HttpFoundation\Response;

abstract class AbstractController extends Controller
{
    abstract public function fooAction(Request $request): Response;
}

class DontOverrideParentAbstractClassMethodController extends AbstractController
{
    public function fooAction(Request $request): Response
    {
        return new Response();
    }

    public function barAction(Request $request): Response
    {
        return new Response();
    }
}"#,
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\ClassMethod\RemoveUnusedRequestParamRector\Fixture;

use Symfony\Bundle\FrameworkBundle\Controller\Controller;
use Symfony\Component\HttpFoundation\Request;
use Symfony\Component\HttpFoundation\Response;

abstract class AbstractController extends Controller
{
    abstract public function fooAction(Request $request): Response;
}

class DontOverrideParentAbstractClassMethodController extends AbstractController
{
    public function fooAction(Request $request): Response
    {
        return new Response();
    }

    public function barAction(): Response
    {
        return new Response();
    }
}"#,
        );
    }

    /// skip used request param on caller
    #[test]
    fn skip_used_request_param_on_caller() {
        let source = r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\ClassMethod\RemoveUnusedRequestParamRector\Fixture;

use Symfony\Component\HttpFoundation\Request;
use Symfony\Bundle\FrameworkBundle\Controller\Controller;

final class SkipUsedRequestParamOnCaller extends Controller
{
    public function run(Request $request)
    {
        $this->verify($request);
    }

    public function verify(Request $request)
    {
    }
}"#;
        check(source, source);
    }

    /// skip used request param
    #[test]
    fn skip_used_request_param() {
        let source = r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\ClassMethod\RemoveUnusedRequestParamRector\Fixture;

use Symfony\Component\HttpFoundation\Request;
use Symfony\Bundle\FrameworkBundle\Controller\Controller;

final class SkipUsedRequestParam extends Controller
{
    public function run(Request $request)
    {
        echo $request->get('id');
    }
}"#;
        check(source, source);
    }

    /// some class
    #[test]
    fn some_class() {
        check(
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\ClassMethod\RemoveUnusedRequestParamRector\Fixture;

use Symfony\Component\HttpFoundation\Request;
use Symfony\Bundle\FrameworkBundle\Controller\Controller;

final class SomeController extends Controller
{
    public function run(Request $request, int $id)
    {
        echo $id;
    }
}"#,
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\ClassMethod\RemoveUnusedRequestParamRector\Fixture;

use Symfony\Component\HttpFoundation\Request;
use Symfony\Bundle\FrameworkBundle\Controller\Controller;

final class SomeController extends Controller
{
    public function run(int $id)
    {
        echo $id;
    }
}"#,
        );
    }
}
