//! Replaces the getDoctrine() and dispatchMessage() helpers of AbstractController, removed in Symfony 6, with
//! services injected through the constructor.

use php_parser::ast::{Arena, ExprMethodCall, ExprPropertyFetch, IntoNode, Node, StmtClass};
use php_parser::token::TokenId;
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classmember::{methods, parse_members};
use rustor_base::rule::internal::nodeutil::identifier;
use rustor_base::rule::internal::nodewalk::{
    indentation, inspect, inspect_mut, leading_token, replace, set_leading_trivia, token_text,
};
use rustor_base::rule::internal::tokens;

const PHP_80: Version = Version::new(8, 0);
const PHP_81: Version = Version::new(8, 1);

const CONTROLLER_CLASSES: &[&str] = &[
    "Symfony\\Bundle\\FrameworkBundle\\Controller\\AbstractController",
    "Symfony\\Bundle\\FrameworkBundle\\Controller\\Controller",
];

#[derive(Clone, Copy, PartialEq, Eq)]
struct Dependency {
    property_name: &'static str,
    class_name: &'static str,
}

const MANAGER_REGISTRY: Dependency = Dependency {
    property_name: "managerRegistry",
    class_name: "Doctrine\\Persistence\\ManagerRegistry",
};

const MESSAGE_BUS: Dependency = Dependency {
    property_name: "messageBus",
    class_name: "Symfony\\Component\\Messenger\\MessageBusInterface",
};

/// Turns `$this->getDoctrine()` into `$this->managerRegistry` and `$this->dispatchMessage($message)` into
/// `$this->messageBus->dispatch($message)`, adding a constructor with the promoted services. Only a controller
/// extending the Symfony base class directly, with no constructor and no property of the service name, changes.
#[derive(Default)]
pub struct GetHelperControllerToService {
    php_version: Option<Version>,
}

impl GetHelperControllerToService {
    /// Promotes readonly properties from PHP 8.1 and declines below PHP 8.0, which has no constructor promotion.
    pub fn with_version(php_version: Option<Version>) -> Self {
        GetHelperControllerToService { php_version }
    }

    fn refactor<'a>(&self, arena: &'a Arena, class: &mut StmtClass<'a>) -> bool {
        let mut dependencies: Vec<Dependency> = Vec::new();
        for statement in class.stmts.iter().flatten() {
            inspect(statement, &mut |node| {
                if matches!(node, Node::StmtClass(_)) {
                    return false;
                }
                let added = match this_call_name(node).map(str::to_lowercase).as_deref() {
                    Some("getdoctrine") => MANAGER_REGISTRY,
                    Some("dispatchmessage") => MESSAGE_BUS,
                    _ => return true,
                };
                if !dependencies.contains(&added) {
                    dependencies.push(added);
                }
                true
            });
        }
        if dependencies.is_empty() {
            return false;
        }
        if dependencies
            .iter()
            .any(|added| declares_property(class, added.property_name))
        {
            return false;
        }
        let Some(constructor) = self.constructor(arena, class, &dependencies) else {
            return false;
        };

        for statement in class.stmts.iter_mut().flatten() {
            replace(statement, &mut |node| {
                let name = this_call_name(node)?.to_lowercase();
                let Node::ExprMethodCall(call) = node else {
                    return None;
                };
                match name.as_str() {
                    "getdoctrine" => {
                        if call.args.as_ref().is_some_and(|arguments| !arguments.is_empty()) {
                            return None;
                        }
                        Some(property_fetch(arena, call, MANAGER_REGISTRY.property_name))
                    }
                    "dispatchmessage" => {
                        call.var = Some(property_fetch(arena, call, MESSAGE_BUS.property_name));
                        call.method = Some(identifier(arena, TokenId::T_STRING, "dispatch"));
                        None
                    }
                    _ => None,
                }
            });
        }
        insert_constructor(arena, class, constructor);
        true
    }

    fn constructor<'a>(
        &self,
        arena: &'a Arena,
        class: &StmtClass<'a>,
        dependencies: &[Dependency],
    ) -> Option<Node<'a>> {
        let modifier = if self.php_version.is_some_and(|version| version.less(&PHP_81)) {
            "private "
        } else {
            "private readonly "
        };
        let parameters: Vec<String> = dependencies
            .iter()
            .map(|added| format!("{modifier}\\{} ${}", added.class_name, added.property_name))
            .collect();
        let first_method = class
            .stmts
            .iter()
            .flatten()
            .find(|statement| matches!(statement, Node::StmtClassMethod(_)));
        let indent = first_method.map_or_else(|| "    ".to_string(), indentation);
        let mut members = parse_members(
            arena,
            &format!(
                "\n{indent}public function __construct({})\n{indent}{{\n{indent}}}",
                parameters.join(", ")
            ),
        )?;
        if members.len() != 1 {
            return None;
        }
        members.pop()
    }
}

impl Rule for GetHelperControllerToService {
    fn name(&self) -> &'static str {
        "get-helper-controller-to-service"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self.php_version.is_some_and(|version| version.less(&PHP_80)) {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClass(class) = node
                && class.extends.as_ref().is_some_and(is_controller)
                && !has_constructor(class)
            {
                changed |= self.refactor(arena, class);
            }
            true
        });
        changed
    }
}

/// Names a `$this->name()` call.
fn this_call_name<'a>(node: &Node<'a>) -> Option<&'a str> {
    let Node::ExprMethodCall(call) = node else {
        return None;
    };
    let Some(variable @ Node::ExprVariable(_)) = &call.var else {
        return None;
    };
    if token_text(variable) != "$this" {
        return None;
    }
    let Some(Node::Identifier(method)) = &call.method else {
        return None;
    };
    Some(std::str::from_utf8(method.value.unwrap_or_default()).unwrap_or_default())
}

/// Builds `$this->name`, keeping the call's `$this` and arrow.
fn property_fetch<'a>(arena: &'a Arena, call: &mut ExprMethodCall<'a>, name: &str) -> Node<'a> {
    ExprPropertyFetch {
        var: call.var.take(),
        object_operator_tkn: call.object_operator_tkn,
        prop: Some(identifier(arena, TokenId::T_STRING, name)),
        ..Default::default()
    }
    .node(arena)
}

/// Puts the constructor in front of the first method, taking over its leading trivia.
fn insert_constructor<'a>(arena: &'a Arena, class: &mut StmtClass<'a>, mut constructor: Node<'a>) {
    let Some(statements) = class.stmts.as_mut() else {
        return;
    };
    let Some(index) = statements
        .iter()
        .position(|statement| matches!(statement, Node::StmtClassMethod(_)))
    else {
        statements.push(constructor);
        return;
    };
    let method = &mut statements[index];
    let method_trivia = leading_token(method).and_then(|token| token.free_floating);
    let indent = indentation(method);
    set_leading_trivia(arena, &mut constructor, method_trivia);
    set_leading_trivia(arena, method, tokens::whitespace(arena, &format!("\n{indent}")));
    statements.insert(index, constructor);
}

fn declares_property(class: &StmtClass<'_>, name: &str) -> bool {
    let variable = format!("${name}");
    class.stmts.iter().flatten().any(|statement| {
        let Node::StmtPropertyList(list) = statement else {
            return false;
        };
        list.props.iter().flatten().any(|property| {
            matches!(property, Node::StmtProperty(typed)
                if typed.var.as_ref().is_some_and(|var| token_text(var) == variable))
        })
    })
}

fn is_controller(extends: &Node<'_>) -> bool {
    let resolved = resolved_name(extends).unwrap_or_default();
    let resolved = resolved.strip_prefix('\\').unwrap_or(resolved);
    CONTROLLER_CLASSES
        .iter()
        .any(|controller| resolved.eq_ignore_ascii_case(controller))
}

fn has_constructor(class: &StmtClass<'_>) -> bool {
    methods(class).iter().any(|method| {
        method
            .name
            .as_ref()
            .is_some_and(|name| token_text(name).eq_ignore_ascii_case("__construct"))
    })
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::GetHelperControllerToService;
    use rustor_base::testing::assert_rule;

    /// injects the manager registry for getDoctrine calls
    #[test]
    fn injects_the_manager_registry_for_getdoctrine_calls() {
        assert_rule(
            &GetHelperControllerToService::with_version(Some(Version::new(8, 1))),
            r#"<?php
use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;

final class SomeController extends AbstractController
{
    public function run()
    {
        $productRepository = $this->getDoctrine()->getRepository(Product::class);

        $anotherRepository = $this->getDoctrine()->getRepository(Another::class);
    }
}"#,
            r#"<?php
use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;

final class SomeController extends AbstractController
{
    public function __construct(private readonly \Doctrine\Persistence\ManagerRegistry $managerRegistry)
    {
    }
    public function run()
    {
        $productRepository = $this->managerRegistry->getRepository(Product::class);

        $anotherRepository = $this->managerRegistry->getRepository(Another::class);
    }
}"#,
        );
    }

    /// injects the message bus for dispatchMessage calls
    #[test]
    fn injects_the_message_bus_for_dispatchmessage_calls() {
        assert_rule(
            &GetHelperControllerToService::with_version(Some(Version::new(8, 1))),
            r#"<?php
use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;

final class DispatchMessage extends AbstractController
{
    public function run()
    {
        $this->dispatchMessage('hey');
    }
}"#,
            r#"<?php
use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;

final class DispatchMessage extends AbstractController
{
    public function __construct(private readonly \Symfony\Component\Messenger\MessageBusInterface $messageBus)
    {
    }
    public function run()
    {
        $this->messageBus->dispatch('hey');
    }
}"#,
        );
    }

    /// leaves a call on another object untouched
    #[test]
    fn leaves_a_call_on_another_object_untouched() {
        assert_rule(
            &GetHelperControllerToService::with_version(Some(Version::new(8, 1))),
            r#"<?php
use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;

final class SkipAnotherCall extends AbstractController
{
    public function run($another)
    {
        $another->dispatchMessage('hey');
    }
}"#,
            r#"<?php
use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;

final class SkipAnotherCall extends AbstractController
{
    public function run($another)
    {
        $another->dispatchMessage('hey');
    }
}"#,
        );
    }

    /// leaves a controller with a constructor untouched
    #[test]
    fn leaves_a_controller_with_a_constructor_untouched() {
        assert_rule(
            &GetHelperControllerToService::with_version(Some(Version::new(8, 1))),
            r#"<?php
use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;

final class SkipConstructor extends AbstractController
{
    public function __construct(private Logger $logger)
    {
    }

    public function run()
    {
        $this->getDoctrine();
    }
}"#,
            r#"<?php
use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;

final class SkipConstructor extends AbstractController
{
    public function __construct(private Logger $logger)
    {
    }

    public function run()
    {
        $this->getDoctrine();
    }
}"#,
        );
    }
}
