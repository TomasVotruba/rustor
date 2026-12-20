//! Turns the `AppBundle:Folder:file.html.twig` template notation a controller renders into
//! `@App/Folder/file.html.twig` - port of Rector's ConvertRenderTemplateShortNotationToBundleSyntaxRector.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::Node;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::string_value;
use rustor_base::rule::internal::classscope::Kind;
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::localcallee::is_this;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect_mut;
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::phpstring::encode;
use rustor_base::rule::internal::tokens;

const CONTROLLER: &str = "Symfony\\Bundle\\FrameworkBundle\\Controller\\Controller";

/// Rewrites the template literal of `$this->render()` and `$this->renderView()` in a Controller subclass.
#[derive(Default)]
pub struct ConvertRenderTemplateShortNotationToBundleSyntax {
    class_registry: Option<Arc<Registry>>,
}

impl ConvertRenderTemplateShortNotationToBundleSyntax {
    /// Proves Controller subclasses declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        ConvertRenderTemplateShortNotationToBundleSyntax {
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for ConvertRenderTemplateShortNotationToBundleSyntax {
    fn name(&self) -> &'static str {
        "symfony-convert-render-template-short-notation-to-bundle-syntax"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut literals: HashMap<usize, Vec<u8>> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Node::ExprMethodCall(call) = node else {
                    return;
                };
                let Some(first) = call.args.as_ref().and_then(|args| args.first()) else {
                    return;
                };
                if !is_render(identifier_name(call.method.as_ref())) || !is_this(call.var.as_ref()) {
                    return;
                }
                if scope.kind != Kind::Class || !resolver.is_subtype(&scope.class_name, CONTROLLER) {
                    return;
                }
                // a partial function application renders nothing yet
                let is_partial =
                    call.args.iter().flatten().any(
                        |argument| matches!(argument, Node::Argument(argument) if argument.placeholder_tkn.is_some()),
                    );
                if is_partial {
                    return;
                }
                let Node::Argument(argument) = first else {
                    return;
                };
                if argument.variadic_tkn.is_some() {
                    return;
                }
                let Some(literal @ Node::ScalarString(_)) = argument.expr.as_ref() else {
                    return;
                };
                let Some(template) = string_value(literal) else {
                    return;
                };
                let Some(converted) = bundle_syntax(&String::from_utf8_lossy(&template)) else {
                    return;
                };
                literals.insert(node_address(literal), encode(converted.as_bytes(), b'\''));
            });
        }
        if literals.is_empty() {
            return false;
        }
        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            let Some(raw) = literals.remove(&node_address(node)) else {
                return true;
            };
            let Node::ScalarString(literal) = node else {
                return true;
            };
            let raw = String::from_utf8_lossy(&raw);
            let value: &'a str = arena.alloc_str(&raw);
            literal.value = Some(value.as_bytes());
            if let Some(token) = literal.string_tkn {
                literal.string_tkn = Some(tokens::with_value(arena, token, &raw));
            }
            false
        });
        true
    }
}

fn is_render(name: Option<&str>) -> bool {
    name.is_some_and(|name| name.eq_ignore_ascii_case("render") || name.eq_ignore_ascii_case("renderView"))
}

/// Turns `appBundle:Landing\Main:index.html.twig` into `@app/Landing/Main/index.html.twig`, as Rector does.
fn bundle_syntax(template: &str) -> Option<String> {
    let colon = template.find(':')?;
    let converted = format!(
        "@{}{}",
        template[..colon].replace("Bundle", ""),
        template[colon..].replace(':', "/")
    );
    Some(converted.replace('\\', "/"))
}

#[cfg(test)]
mod tests {
    use super::ConvertRenderTemplateShortNotationToBundleSyntax;
    use rustor_base::testing::assert_rule;

    #[test]
    fn converts_render_and_renderview_templates() {
        assert_rule(
            &ConvertRenderTemplateShortNotationToBundleSyntax::default(),
            r#"<?php
use Symfony\Bundle\FrameworkBundle\Controller\Controller;
class BaseController extends Controller
{
    function indexAction()
    {
        $this->render('appBundle:Landing\Main:index.html.twig');
        $this->renderView('appBundle:Landing\Main:index.html.twig');
    }
}"#,
            r#"<?php
use Symfony\Bundle\FrameworkBundle\Controller\Controller;
class BaseController extends Controller
{
    function indexAction()
    {
        $this->render('@app/Landing/Main/index.html.twig');
        $this->renderView('@app/Landing/Main/index.html.twig');
    }
}"#,
        );
    }

    #[test]
    fn leaves_bundle_syntax_and_dynamic_templates_untouched() {
        assert_rule(
            &ConvertRenderTemplateShortNotationToBundleSyntax::default(),
            r#"<?php
use Symfony\Bundle\FrameworkBundle\Controller\Controller;
class BaseController extends Controller
{
    function indexAction($template)
    {
        $this->render('@app/Landing/Main/index.html.twig');
        $this->render($template);
    }
}"#,
            r#"<?php
use Symfony\Bundle\FrameworkBundle\Controller\Controller;
class BaseController extends Controller
{
    function indexAction($template)
    {
        $this->render('@app/Landing/Main/index.html.twig');
        $this->render($template);
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_partial_function_application_untouched() {
        let source = r#"<?php
use Symfony\Bundle\FrameworkBundle\Controller\Controller;
class BaseController extends Controller
{
    function indexAction()
    {
        $renderView = $this->renderView('AppBundle:Homepage:index.html.twig', ?);
    }
}"#;
        assert_rule(
            &ConvertRenderTemplateShortNotationToBundleSyntax::default(),
            source,
            source,
        );
    }

    #[test]
    fn leaves_a_class_that_is_no_controller_untouched() {
        assert_rule(
            &ConvertRenderTemplateShortNotationToBundleSyntax::default(),
            r#"<?php
class Renderer
{
    function indexAction()
    {
        $this->render('appBundle:Landing:index.html.twig');
    }
}"#,
            r#"<?php
class Renderer
{
    function indexAction()
    {
        $this->render('appBundle:Landing:index.html.twig');
    }
}"#,
        );
    }
}
