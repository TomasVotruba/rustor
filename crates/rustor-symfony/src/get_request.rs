//! Injects the request into a controller action instead of fetching it - port of Rector's GetRequestRector.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{
    Arena, ExprMethodCall, ExprVariable, Identifier, IntoNode, Node, Parameter, StmtClass, StmtClassMethod,
    Vec as ArenaVec,
};
use php_parser::token::TokenId;
use php_parser::visitor::leading::leading_token_mut;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::string_value;
use rustor_base::rule::internal::classmember::methods;
use rustor_base::rule::internal::docblock::{doc_comment, method_leading_token};
use rustor_base::rule::internal::localcallee::is_this;
use rustor_base::rule::internal::nodeutil::{
    fully_qualified_name, has_attribute, has_modifier, identifier_name, move_leading_trivia, text,
};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, replace};
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::symfony::{in_controller, positional_argument};
use rustor_base::rule::internal::tokens;

const REQUEST_CLASS: &str = "Symfony\\Component\\HttpFoundation\\Request";

/// Adds a `\Symfony\Component\HttpFoundation\Request $request` parameter to a routed controller action calling
/// `$this->getRequest()` or `$this->get('request')`, and uses it in place of those calls. An untyped `$request`
/// parameter is typed instead.
///
/// Unlike Rector, an action that a collected parent declares, or whose parameters end in a variadic or an optional
/// one, is left alone: the new required parameter would break its signature.
#[derive(Default)]
pub struct GetRequest {
    class_registry: Option<Arc<Registry>>,
}

impl GetRequest {
    pub fn new() -> Self {
        Self::default()
    }

    /// Resolves controller hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        GetRequest {
            class_registry: Some(class_registry),
        }
    }

    /// Whether a collected ancestor declares the method public or protected.
    fn inherits_method(&self, class: &StmtClass<'_>, method_name: &str) -> bool {
        let (Some(extends), Some(registry)) = (&class.extends, self.class_registry.as_deref()) else {
            return false;
        };
        let Some(parent_fqn) = resolved_name(extends) else {
            return true;
        };
        registry.inherits_visible_method(parent_fqn, method_name).0
    }
}

impl Rule for GetRequest {
    fn name(&self) -> &'static str {
        "symfony-get-request"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut actions: HashSet<usize> = HashSet::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Node::StmtClass(class) = node else {
                    return;
                };
                if !in_controller(&resolver, scope) {
                    return;
                }
                for method in methods(class) {
                    if !is_action_fetching_request(method) {
                        continue;
                    }
                    let name = identifier_name(method.name.as_ref()).unwrap_or_default();
                    if self.inherits_method(class, name) {
                        continue;
                    }
                    actions.insert(method as *const StmtClassMethod<'a> as usize);
                }
            });
        }
        if actions.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClassMethod(method) = node
                && actions.contains(&(&**method as *const StmtClassMethod<'a> as usize))
            {
                changed |= inject_request(arena, method);
            }
            true
        });
        changed
    }
}

fn is_action_fetching_request(method: &StmtClassMethod<'_>) -> bool {
    let Some(body) = method.stmt.as_ref() else {
        return false;
    };
    if !has_route_docblock(method) || !is_action(method) || !has_return(body) {
        return false;
    }
    let mut found = false;
    inspect(body, &mut |node| {
        if let Node::ExprMethodCall(call) = node
            && fetches_request(call)
        {
            found = true;
        }
        !found
    });
    found
}

fn has_route_docblock(method: &StmtClassMethod<'_>) -> bool {
    let Some((_, comment)) = doc_comment(method_leading_token(method)) else {
        return false;
    };
    comment.contains("@Route")
        || comment.contains("Symfony\\Component\\Routing\\Annotation\\Route")
        || comment.contains("Sensio\\Bundle\\FrameworkExtraBundle\\Configuration\\Route")
}

/// Whether the method is a public instance method not marked as a setter the container calls.
fn is_action(method: &StmtClassMethod<'_>) -> bool {
    if has_modifier(method, "static") || has_modifier(method, "private") || has_modifier(method, "protected") {
        return false;
    }
    if doc_comment(method_leading_token(method)).is_some_and(|(_, comment)| comment.contains("@required")) {
        return false;
    }
    !has_attribute(
        method.attr_groups.as_deref().unwrap_or_default(),
        "Symfony\\Contracts\\Service\\Attribute\\Required",
    )
}

/// Whether the method itself returns, outside nested functions and classes.
fn has_return(body: &Node<'_>) -> bool {
    let mut found = false;
    inspect(body, &mut |node| {
        match node {
            Node::StmtReturn(_) => found = true,
            Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => {
                return false;
            }
            _ => {}
        }
        !found
    });
    found
}

/// Whether the call is `$this->getRequest()` or `$this->get('request')`.
fn fetches_request(call: &ExprMethodCall<'_>) -> bool {
    if !is_this(call.var.as_ref()) {
        return false;
    }
    let name = identifier_name(call.method.as_ref()).unwrap_or_default();
    if name.eq_ignore_ascii_case("getRequest") {
        return true;
    }
    let arguments = call.args.as_deref().unwrap_or_default();
    if !name.eq_ignore_ascii_case("get") || arguments.len() != 1 {
        return false;
    }
    positional_argument(arguments, 0)
        .and_then(|argument| argument.expr.as_ref())
        .and_then(string_value)
        .is_some_and(|value| value == b"request")
}

fn inject_request<'a>(arena: &'a Arena, method: &mut StmtClassMethod<'a>) -> bool {
    let Some(variable_name) = request_parameter(arena, method) else {
        return false;
    };
    let Some(body) = method.stmt.as_mut() else {
        return true;
    };
    replace(body, &mut |node| {
        let Node::ExprMethodCall(call) = node else {
            return None;
        };
        if !fetches_request(call) {
            return None;
        }
        let mut variable = new_variable(arena, &variable_name);
        move_leading_trivia(arena, node, &mut variable);
        Some(variable)
    });
    true
}

/// Types an untyped `$request` parameter, or adds one under a free name, and returns its name.
fn request_parameter<'a>(arena: &'a Arena, method: &mut StmtClassMethod<'a>) -> Option<String> {
    let mut taken: HashSet<String> = HashSet::new();
    for parameter in method.params.iter_mut().flatten() {
        let Node::Parameter(parameter) = parameter else {
            return None;
        };
        let name = parameter_name(parameter);
        if name == "request" && parameter.r#type.is_none() && parameter.variadic_tkn.is_none() {
            let trivia = parameter
                .var
                .as_ref()
                .and_then(php_parser::visitor::leading::leading_token)
                .and_then(|leading| leading.free_floating);
            parameter.r#type = Some(fully_qualified_name(arena, REQUEST_CLASS, trivia));
            if let Some(leading) = parameter.var.as_mut().and_then(leading_token_mut) {
                *leading = tokens::with_trivia(arena, leading, tokens::whitespace(arena, " "));
            }
            return Some(name);
        }
        if parameter.variadic_tkn.is_some() || parameter.default_value.is_some() {
            return None;
        }
        taken.insert(name);
    }

    let mut name = "request".to_string();
    for prefix in ["main", "default"] {
        if !taken.contains(&name) {
            break;
        }
        name = format!("{prefix}Request");
    }
    if taken.contains(&name) {
        return None;
    }

    let has_parameters = method.params.as_ref().is_some_and(|params| !params.is_empty());
    let type_trivia = if has_parameters {
        tokens::whitespace(arena, " ")
    } else {
        None
    };
    let mut variable = new_variable(arena, &name);
    if let Some(leading) = leading_token_mut(&mut variable) {
        *leading = tokens::with_trivia(arena, leading, tokens::whitespace(arena, " "));
    }
    let parameter = Parameter {
        r#type: Some(fully_qualified_name(arena, REQUEST_CLASS, type_trivia)),
        var: Some(variable),
        ..Default::default()
    }
    .node(arena);
    if has_parameters {
        let parameter_count = method.params.as_ref().map_or(0, |params| params.len());
        let separators = method.separator_tkns.get_or_insert_with(|| ArenaVec::new_in(arena));
        if separators.len() < parameter_count {
            separators.push(tokens::char_token(arena, b','));
        }
    }
    method
        .params
        .get_or_insert_with(|| ArenaVec::new_in(arena))
        .push(parameter);
    Some(name)
}

fn parameter_name(parameter: &Parameter<'_>) -> String {
    let Some(Node::ExprVariable(variable)) = parameter.var.as_ref() else {
        return String::new();
    };
    let Some(Node::Identifier(name)) = variable.name.as_ref() else {
        return String::new();
    };
    let name = text(name.value);
    name.strip_prefix('$').unwrap_or(name).to_string()
}

fn new_variable<'a>(arena: &'a Arena, name: &str) -> Node<'a> {
    let token = tokens::token(arena, TokenId::T_VARIABLE, &format!("${name}"));
    ExprVariable {
        name: Some(
            Identifier {
                identifier_tkn: Some(token),
                value: token.value,
                ..Default::default()
            }
            .node(arena),
        ),
        ..Default::default()
    }
    .node(arena)
}

#[cfg(test)]
mod tests {
    use super::GetRequest;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&GetRequest::new(), source, expected);
    }

    #[test]
    fn injects_the_request_into_a_routed_action() {
        check(
            r#"<?php
use Symfony\Bundle\FrameworkBundle\Controller\Controller;
class SomeController extends Controller
{
    /**
     * @Route("/some-action", name="some_action")
     */
    public function someAction()
    {
        return $this->getRequest()->getSomething();
    }
}"#,
            r#"<?php
use Symfony\Bundle\FrameworkBundle\Controller\Controller;
class SomeController extends Controller
{
    /**
     * @Route("/some-action", name="some_action")
     */
    public function someAction(\Symfony\Component\HttpFoundation\Request $request)
    {
        return $request->getSomething();
    }
}"#,
        );
    }

    #[test]
    fn picks_a_free_name_and_replaces_the_get_request_call() {
        check(
            r#"<?php
use Symfony\Bundle\FrameworkBundle\Controller\Controller;
class SomeController extends Controller
{
    /**
     * @Route("/some-action")
     */
    public function someAction(Other $request)
    {
        return $this->get('request')->getSomething();
    }
}"#,
            r#"<?php
use Symfony\Bundle\FrameworkBundle\Controller\Controller;
class SomeController extends Controller
{
    /**
     * @Route("/some-action")
     */
    public function someAction(Other $request, \Symfony\Component\HttpFoundation\Request $mainRequest)
    {
        return $mainRequest->getSomething();
    }
}"#,
        );
    }

    #[test]
    fn types_an_untyped_request_parameter() {
        check(
            r#"<?php
use Symfony\Bundle\FrameworkBundle\Controller\Controller;
class SomeController extends Controller
{
    /**
     * @Route("/some-action")
     */
    public function someAction($request)
    {
        return $this->getRequest()->getSomething();
    }
}"#,
            r#"<?php
use Symfony\Bundle\FrameworkBundle\Controller\Controller;
class SomeController extends Controller
{
    /**
     * @Route("/some-action")
     */
    public function someAction(\Symfony\Component\HttpFoundation\Request $request)
    {
        return $request->getSomething();
    }
}"#,
        );
    }

    #[test]
    fn skips_an_action_without_a_route() {
        check(
            r#"<?php
use Symfony\Bundle\FrameworkBundle\Controller\Controller;
class SomeController extends Controller
{
    public function someAction()
    {
        return $this->getRequest()->getSomething();
    }
}"#,
            r#"<?php
use Symfony\Bundle\FrameworkBundle\Controller\Controller;
class SomeController extends Controller
{
    public function someAction()
    {
        return $this->getRequest()->getSomething();
    }
}"#,
        );
    }

    #[test]
    fn skips_a_method_without_a_return() {
        check(
            r#"<?php
use Symfony\Bundle\FrameworkBundle\Controller\Controller;
class SomeController extends Controller
{
    /**
     * @Route("/some-action")
     */
    public function someAction()
    {
        $this->getRequest()->getSomething();
    }
}"#,
            r#"<?php
use Symfony\Bundle\FrameworkBundle\Controller\Controller;
class SomeController extends Controller
{
    /**
     * @Route("/some-action")
     */
    public function someAction()
    {
        $this->getRequest()->getSomething();
    }
}"#,
        );
    }

    #[test]
    fn skips_an_action_with_an_optional_parameter() {
        check(
            r#"<?php
use Symfony\Bundle\FrameworkBundle\Controller\Controller;
class SomeController extends Controller
{
    /**
     * @Route("/some-action")
     */
    public function someAction($page = 1)
    {
        return $this->getRequest()->getSomething();
    }
}"#,
            r#"<?php
use Symfony\Bundle\FrameworkBundle\Controller\Controller;
class SomeController extends Controller
{
    /**
     * @Route("/some-action")
     */
    public function someAction($page = 1)
    {
        return $this->getRequest()->getSomething();
    }
}"#,
        );
    }

    #[test]
    fn skips_a_class_that_is_not_a_controller() {
        check(
            r#"<?php
class SomeService
{
    /**
     * @Route("/some-action")
     */
    public function someAction()
    {
        return $this->getRequest();
    }
}"#,
            r#"<?php
class SomeService
{
    /**
     * @Route("/some-action")
     */
    public function someAction()
    {
        return $this->getRequest();
    }
}"#,
        );
    }
}
