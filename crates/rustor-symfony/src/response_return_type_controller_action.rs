//! Declares the Response class a controller action returns - port of Rector's
//! ResponseReturnTypeControllerActionRector. An action is a public method with a route or an `Action` suffix.
//! Returning only `$this->redirect()` gives RedirectResponse, `$this->file()` BinaryFileResponse, `$this->json()`
//! JsonResponse, `$this->stream()` StreamedResponse and `$this->render()` and friends Response; otherwise the proven
//! Response classes of the returned values, as a union. A `#[Template]` action returning arrays gets `array`.
//!
//! Unlike Rector, every path must return, a method a scanned subclass overrides is kept, a non-final controller
//! extending a scanned class is skipped (a type-guarded base in Rector's config), and so is a `$this->render()` the
//! project redeclares.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Arena, Node, StmtClass, StmtClassMethod, StmtReturn};
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classscope::has_final_modifier;
use rustor_base::rule::internal::docclass::{self, Imports};
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::methodreturn::{
    always_returns, collect_returns, file_registry, overridden_methods_in,
};
use rustor_base::rule::internal::methodvoid::is_public;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect_mut, set_leading_trivia};
use rustor_base::rule::internal::scope::{Scope, walk};
use rustor_base::rule::internal::snippet::parse_statements;
use rustor_base::rule::internal::symfony::{
    RESPONSE_CLASS, has_attribution, in_controller, is_framework_controller, is_subtype, method_route, object_types,
};
use rustor_base::rule::internal::tokens;
use rustor_base::rule::internal::types::Types;

const TEMPLATE_CLASSES: &[&str] = &[
    "sensio\\bundle\\frameworkextrabundle\\configuration\\template",
    "symfony\\bridge\\twig\\attribute\\template",
];

/// The controller helpers and the Response class they return, in the order Rector tries them.
const HELPER_RESPONSES: &[(&[&str], &str)] = &[
    (
        &["redirectToRoute", "redirect"],
        "Symfony\\Component\\HttpFoundation\\RedirectResponse",
    ),
    (&["file"], "Symfony\\Component\\HttpFoundation\\BinaryFileResponse"),
    (&["json"], "Symfony\\Component\\HttpFoundation\\JsonResponse"),
    (&["stream"], "Symfony\\Component\\HttpFoundation\\StreamedResponse"),
    (&["render", "forward", "renderForm"], RESPONSE_CLASS),
];

/// Types the actions.
#[derive(Default)]
pub struct ResponseReturnTypeControllerAction {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
    collector: Option<Arc<Collector>>,
}

impl ResponseReturnTypeControllerAction {
    pub fn new(php_version: Option<Version>) -> Self {
        ResponseReturnTypeControllerAction {
            php_version,
            ..Self::default()
        }
    }

    /// Proves controllers, subclasses and method return types among every scanned file.
    pub fn with_registry(
        php_version: Option<Version>,
        class_registry: Arc<Registry>,
        collector: Arc<Collector>,
    ) -> Self {
        ResponseReturnTypeControllerAction {
            php_version,
            class_registry: Some(class_registry),
            collector: Some(collector),
        }
    }

    fn return_type<'t, 'a>(
        &self,
        method: &StmtClassMethod<'_>,
        returns: &[&StmtReturn<'_>],
        scope: &Scope<'t, 'a>,
        resolver: &Types<'_>,
        collector: &Collector,
        imports: &Imports,
    ) -> Option<String> {
        if has_attribution(method, TEMPLATE_CLASSES, imports) {
            if returns
                .iter()
                .any(|return_node| !matches!(return_node.expr, Some(Node::ExprArray(_))))
            {
                return None;
            }
            return Some("array".to_string());
        }
        for (methods, response) in HELPER_RESPONSES {
            if returns_helper(returns, methods, response, scope, collector) {
                return Some(format!("\\{response}"));
            }
        }

        let mut names: Vec<String> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for return_node in returns {
            let expr = return_node.expr.as_ref()?;
            let classes = object_types(resolver, Some(collector), expr, scope)?;
            let [class] = classes.as_slice() else {
                return None;
            };
            if !is_subtype(resolver, class, RESPONSE_CLASS) {
                return None;
            }
            if seen.insert(class.to_lowercase()) {
                names.push(format!("\\{}", class.strip_prefix('\\').unwrap_or(class)));
            }
        }
        if names.len() > 1 && self.php_version.is_some_and(|version| version.major < 8) {
            return None;
        }
        Some(names.join("|"))
    }
}

impl Rule for ResponseReturnTypeControllerAction {
    fn name(&self) -> &'static str {
        "response-return-type-controller-action"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut types: HashMap<usize, String> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let local_collector;
            let collector = match self.collector.as_deref() {
                Some(collector) => collector,
                None => {
                    let mut collector = Collector::new();
                    collector.collect(tree);
                    local_collector = collector;
                    &local_collector
                }
            };
            let resolver = context.object_types(tree, self.class_registry.as_deref());
            let overridden = match self.class_registry.as_deref() {
                Some(class_registry) => overridden_methods_in(tree, class_registry),
                None => overridden_methods_in(tree, &file_registry(tree)),
            };
            let imports = docclass::collect(tree);
            walk(tree, &mut |node, scope| {
                let Node::StmtClassMethod(method) = node else {
                    return;
                };
                if method.return_type.is_some()
                    || overridden.contains(&std::ptr::from_ref(&**method))
                    || !is_public(method)
                {
                    return;
                }
                let Some(body) = method.stmt.as_ref() else {
                    return;
                };
                let Some(Node::StmtClass(class)) = scope.class_like else {
                    return;
                };
                if !in_controller(&resolver, scope) || !is_typeable(class, scope) || !is_action(method, &imports) {
                    return;
                }
                let returns = collect_returns(body);
                if returns.is_empty() || !always_returns(body) {
                    return;
                }
                let mut method_scope = scope.clone();
                method_scope.function = Some(node);
                if let Some(type_text) =
                    self.return_type(method, &returns, &method_scope, &resolver, collector, &imports)
                {
                    types.insert(node_address(node), type_text);
                }
            });
        }
        if types.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Some(type_text) = types.get(&node_address(node)) else {
                return true;
            };
            if let Node::StmtClassMethod(method) = node
                && let Some(return_type) = parse_type(arena, type_text)
            {
                method.return_type = Some(return_type);
                changed = true;
            }
            true
        });
        changed
    }
}

/// Whether the class may get a return type: final, extending nothing, or extending a Symfony controller, as a
/// scanned base may guard against new return types.
fn is_typeable(class: &StmtClass<'_>, scope: &Scope<'_, '_>) -> bool {
    if has_final_modifier(class) || scope.parent_name.is_empty() {
        return true;
    }
    is_framework_controller(&scope.parent_name)
}

/// Whether every return is `$this->helper(...)` of the methods, which the project does not redeclare to return
/// something else.
fn returns_helper(
    returns: &[&StmtReturn<'_>],
    methods: &[&str],
    response: &str,
    scope: &Scope<'_, '_>,
    collector: &Collector,
) -> bool {
    returns.iter().all(|return_node| {
        let Some(Node::ExprMethodCall(call)) = return_node.expr.as_ref() else {
            return false;
        };
        let Some(Node::ExprVariable(variable)) = call.var.as_ref() else {
            return false;
        };
        if identifier_name(variable.name.as_ref()) != Some("$this") {
            return false;
        }
        let Some(name) = identifier_name(call.method.as_ref()) else {
            return false;
        };
        if !methods.iter().any(|method| method.eq_ignore_ascii_case(name)) {
            return false;
        }
        collector
            .method(&scope.class_name, name)
            .is_none_or(|declared| declared.return_type.text.eq_ignore_ascii_case(response))
    })
}

/// Whether the method has a route, or is named with an `Action` suffix.
fn is_action(method: &StmtClassMethod<'_>, imports: &Imports) -> bool {
    method_route(method, imports).is_some()
        || identifier_name(method.name.as_ref()).is_some_and(|name| name.ends_with("Action"))
}

/// The return type node, with its leading space.
fn parse_type<'a>(arena: &'a Arena, type_text: &str) -> Option<Node<'a>> {
    let mut statements = parse_statements(arena, &format!("function reco_type_holder(): {type_text} {{}}\n"))?;
    if statements.len() != 1 {
        return None;
    }
    let Some(Node::StmtFunction(function)) = statements.pop() else {
        return None;
    };
    let mut return_type = function.return_type.take()?;
    set_leading_trivia(arena, &mut return_type, tokens::whitespace(arena, " "));
    Some(return_type)
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::ResponseReturnTypeControllerAction;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(
            &ResponseReturnTypeControllerAction::new(None),
            Version::new(8, 4),
            source,
            expected,
        );
    }

    /// binary file response
    #[test]
    fn binary_file_response() {
        check(
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\ClassMethod\ResponseReturnTypeControllerActionRector\Fixture;

use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;
use Symfony\Component\Routing\Annotation\Route;

final class BinaryFileResponse extends AbstractController
{
    #[Route]
    public function fileAction()
    {
        return $this->file('some_template');
    }
}"#,
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\ClassMethod\ResponseReturnTypeControllerActionRector\Fixture;

use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;
use Symfony\Component\Routing\Annotation\Route;

final class BinaryFileResponse extends AbstractController
{
    #[Route]
    public function fileAction(): \Symfony\Component\HttpFoundation\BinaryFileResponse
    {
        return $this->file('some_template');
    }
}"#,
        );
    }

    /// json or json new
    #[test]
    fn json_or_json_new() {
        check(
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\ClassMethod\ResponseReturnTypeControllerActionRector\Fixture;

use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;
use Symfony\Component\HttpFoundation\JsonResponse;
use Symfony\Component\Routing\Annotation\Route;

final class JsonOrJsonNew extends AbstractController
{
    /**
     * @Route()
     */
    public function jsonAction()
    {
        $jsonResponse = new JsonResponse('yes');
        if (mt_rand(0, 1)) {
            return $jsonResponse;
        } else {
            return new JsonResponse('no');
        }
    }
}"#,
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\ClassMethod\ResponseReturnTypeControllerActionRector\Fixture;

use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;
use Symfony\Component\HttpFoundation\JsonResponse;
use Symfony\Component\Routing\Annotation\Route;

final class JsonOrJsonNew extends AbstractController
{
    /**
     * @Route()
     */
    public function jsonAction(): \Symfony\Component\HttpFoundation\JsonResponse
    {
        $jsonResponse = new JsonResponse('yes');
        if (mt_rand(0, 1)) {
            return $jsonResponse;
        } else {
            return new JsonResponse('no');
        }
    }
}"#,
        );
    }

    /// union json and response
    #[test]
    fn union_json_and_response() {
        check(
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\ClassMethod\ResponseReturnTypeControllerActionRector\Fixture;

use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;
use Symfony\Component\HttpFoundation\JsonResponse;
use Symfony\Component\HttpFoundation\Response;
use Symfony\Component\Routing\Annotation\Route;

final class UnionJsonAndResponse extends AbstractController
{
    /**
     * @Route()
     */
    public function sendAction()
    {
        if (mt_rand(0, 1)) {
            return new JsonResponse('yes');
        }

        return new Response('no');
    }
}"#,
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\ClassMethod\ResponseReturnTypeControllerActionRector\Fixture;

use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;
use Symfony\Component\HttpFoundation\JsonResponse;
use Symfony\Component\HttpFoundation\Response;
use Symfony\Component\Routing\Annotation\Route;

final class UnionJsonAndResponse extends AbstractController
{
    /**
     * @Route()
     */
    public function sendAction(): \Symfony\Component\HttpFoundation\JsonResponse|\Symfony\Component\HttpFoundation\Response
    {
        if (mt_rand(0, 1)) {
            return new JsonResponse('yes');
        }

        return new Response('no');
    }
}"#,
        );
    }

    /// template response
    #[test]
    fn template_response() {
        check(
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\ClassMethod\ResponseReturnTypeControllerActionRector\Fixture;

use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;
use Symfony\Component\Routing\Annotation\Route;
use Sensio\Bundle\FrameworkExtraBundle\Configuration\Template;

final class TemplateController extends AbstractController
{
    #[Route]
    #[Template]
    public function testDetail()
    {
        return [];
    }
}"#,
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\ClassMethod\ResponseReturnTypeControllerActionRector\Fixture;

use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;
use Symfony\Component\Routing\Annotation\Route;
use Sensio\Bundle\FrameworkExtraBundle\Configuration\Template;

final class TemplateController extends AbstractController
{
    #[Route]
    #[Template]
    public function testDetail(): array
    {
        return [];
    }
}"#,
        );
    }

    /// redirect response
    #[test]
    fn redirect_response() {
        check(
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\ClassMethod\ResponseReturnTypeControllerActionRector\Fixture;

use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;
use Symfony\Component\Routing\Annotation\Route;

final class RedirectResponse extends AbstractController
{
    #[Route]
    public function redirectAction()
    {
        return $this->redirect('/');
    }

    #[Route]
    public function redirectToRouteAction()
    {
        return $this->redirectToRoute('some_template');
    }
}"#,
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\ClassMethod\ResponseReturnTypeControllerActionRector\Fixture;

use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;
use Symfony\Component\Routing\Annotation\Route;

final class RedirectResponse extends AbstractController
{
    #[Route]
    public function redirectAction(): \Symfony\Component\HttpFoundation\RedirectResponse
    {
        return $this->redirect('/');
    }

    #[Route]
    public function redirectToRouteAction(): \Symfony\Component\HttpFoundation\RedirectResponse
    {
        return $this->redirectToRoute('some_template');
    }
}"#,
        );
    }

    /// action suffix no route
    #[test]
    fn action_suffix_no_route() {
        check(
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\ClassMethod\ResponseReturnTypeControllerActionRector\Fixture;

use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;

final class ActionSuffixNoRoute extends AbstractController
{
    /**
     * Deletes an entity.
     *
     * @param int $id Entity ID
     */
    public function deleteEntityAction($id)
    {
        return $this->redirectToRoute('some_route', ['id' => $id]);
    }
}"#,
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\ClassMethod\ResponseReturnTypeControllerActionRector\Fixture;

use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;

final class ActionSuffixNoRoute extends AbstractController
{
    /**
     * Deletes an entity.
     *
     * @param int $id Entity ID
     */
    public function deleteEntityAction($id): \Symfony\Component\HttpFoundation\RedirectResponse
    {
        return $this->redirectToRoute('some_route', ['id' => $id]);
    }
}"#,
        );
    }

    /// skip not from current
    #[test]
    fn skip_not_from_current() {
        let source = r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\ClassMethod\ResponseReturnTypeControllerActionRector\Fixture;

use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;
use Symfony\Component\Routing\Annotation\Route;

final class SkipNotFromCurrentController extends AbstractController
{
    public function __construct(private RedirectManager $redirectManager)
    {
    }

    #[Route]
    public function redirect()
    {
        return $this->redirectManager->redirect('/');
    }
}

class RedirectManager
{
    public function redirect($url)
    {
        return $url;
    }
}"#;
        check(source, source);
    }

    /// skip void json response object
    #[test]
    fn skip_void_json_response_object() {
        let source = r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\ClassMethod\ResponseReturnTypeControllerActionRector\Fixture;

use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;
use Symfony\Component\Routing\Annotation\Route;

final class SkipVoidJsonResponseObject extends AbstractController
{
    /**
     * @Route()
     */
    public function jsonAction()
    {
        if (mt_rand(0, 1)) {
            $jsonResponse = new \Symfony\Component\HttpFoundation\JsonResponse('');
            return $jsonResponse;
        }
    }
}"#;
        check(source, source);
    }

    /// skip return in closure only
    #[test]
    fn skip_return_in_closure_only() {
        let source = r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\ClassMethod\ResponseReturnTypeControllerActionRector\Fixture;

use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;
use Symfony\Component\Routing\Annotation\Route;

final class SkipReturnInClosureOnly extends AbstractController
{
    #[Route]
    public function detail()
    {
        $callback = function () {
            return 'hey';
        };

        $callback();
    }
}"#;
        check(source, source);
    }

    /// skip no route
    #[test]
    fn skip_no_route() {
        let source = r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\ClassMethod\ResponseReturnTypeControllerActionRector\Fixture;

use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;

final class SkipNoRoute extends AbstractController
{
    public function detail()
    {
        return $this->render('some_template');
    }
}"#;
        check(source, source);
    }

    /// non guarded controller
    #[test]
    fn non_guarded_controller() {
        check(
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\ClassMethod\ResponseReturnTypeControllerActionRector\FixtureTypeGuarded;

use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;
use Symfony\Component\Routing\Annotation\Route;

class NonGuardedController extends AbstractController
{
    #[Route]
    public function detail()
    {
        return $this->render('some_template');
    }
}"#,
            r#"<?php

namespace Rector\Symfony\Tests\CodeQuality\Rector\ClassMethod\ResponseReturnTypeControllerActionRector\FixtureTypeGuarded;

use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;
use Symfony\Component\Routing\Annotation\Route;

class NonGuardedController extends AbstractController
{
    #[Route]
    public function detail(): \Symfony\Component\HttpFoundation\Response
    {
        return $this->render('some_template');
    }
}"#,
        );
    }

    /// docblock return of a trait method
    #[test]
    fn docblock_return_of_a_trait_method() {
        check(
            r#"<?php

namespace App;

use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;
use Symfony\Component\HttpFoundation\Response;
use Symfony\Component\Routing\Annotation\Route;

trait ViewTrait
{
    /**
     * @return Response
     */
    protected function handleView($view)
    {
        return new Response();
    }
}

final class ViewController extends AbstractController
{
    use ViewTrait;

    #[Route]
    public function list()
    {
        return $this->handleView([]);
    }
}"#,
            r#"<?php

namespace App;

use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;
use Symfony\Component\HttpFoundation\Response;
use Symfony\Component\Routing\Annotation\Route;

trait ViewTrait
{
    /**
     * @return Response
     */
    protected function handleView($view)
    {
        return new Response();
    }
}

final class ViewController extends AbstractController
{
    use ViewTrait;

    #[Route]
    public function list(): \Symfony\Component\HttpFoundation\Response
    {
        return $this->handleView([]);
    }
}"#,
        );
    }
}
