//! Turns services a controller fetches from the container into constructor dependencies - port of Rector's
//! GetToConstructorInjectionRector.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{ExprMethodCall, Node, StmtClass};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::callarg::string_value;
use rustor_base::rule::internal::classmember::parse_members;
use rustor_base::rule::internal::classscope::has_final_modifier;
use rustor_base::rule::internal::doctrine::node_address;
use rustor_base::rule::internal::localcallee::is_this;
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier_name};
use rustor_base::rule::internal::nodewalk::{comment_text, indentation, inspect, inspect_mut, replace};
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::symfony::{in_controller, is_identifier, positional_argument, this_property_fetch};
use rustor_base::servicemap::ServiceMap;

const PHP_80: Version = Version::new(8, 0);
const PHP_81: Version = Version::new(8, 1);

/// Replaces `$this->get(SomeService::class)` in a Symfony controller with `$this->someService`, promoted from a new
/// constructor. A string service id resolves to its class through the Symfony container XML. Rector also merges
/// into an existing constructor or parent one; this only adds a constructor to a class whose collected ancestors up
/// to the Symfony controller declare none, and needs PHP 8.0 for the promotion.
#[derive(Default)]
pub struct GetToConstructorInjection {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
    service_map: Option<Arc<ServiceMap>>,
}

impl GetToConstructorInjection {
    /// Reads the PHP version, resolves controller hierarchies declared in other files and service ids registered in
    /// the container.
    pub fn new(
        php_version: Option<Version>,
        class_registry: Option<Arc<Registry>>,
        service_map: Option<Arc<ServiceMap>>,
    ) -> Self {
        GetToConstructorInjection {
            php_version,
            class_registry,
            service_map,
        }
    }
}

/// The constructor source and the fetches to swap for properties in one class.
struct Plan {
    constructor: String,
    fetches: HashMap<usize, String>,
}

impl Rule for GetToConstructorInjection {
    fn name(&self) -> &'static str {
        "get-to-constructor-injection"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self.php_version.is_some_and(|version| version.less(&PHP_80)) {
            return false;
        }
        let mut plans: HashMap<usize, Plan> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let resolver = Resolver::with_class_registry(tree, self.class_registry.as_deref());
            objecttype::walk(tree, &mut |node, scope| {
                let Node::StmtClass(class) = node else {
                    return;
                };
                if !in_controller(&resolver, scope) || !self.can_add_constructor(class) {
                    return;
                }
                if let Some(plan) = self.plan(class) {
                    plans.insert(std::ptr::from_ref(&class.attributes) as usize, plan);
                }
            });
        }
        if plans.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            let Some(plan) = plans.remove(&(std::ptr::from_ref(&class.attributes) as usize)) else {
                return true;
            };
            let Some(constructor) = parse_members(arena, &plan.constructor)
                .and_then(|mut members| if members.len() == 1 { members.pop() } else { None })
            else {
                return true;
            };
            changed = true;
            for statement in class.stmts.iter_mut().flatten() {
                replace(statement, &mut |node| {
                    let property = plan.fetches.get(&node_address(node))?;
                    Some(this_property_fetch(arena, property, Some(node)))
                });
            }
            insert_before_first_method(class, constructor);
            true
        });
        changed
    }
}

impl GetToConstructorInjection {
    /// Whether the class declares no constructor, no `get()` of its own and no `@required` setter, its collected
    /// ancestors declare no constructor either, and its subclasses do not.
    fn can_add_constructor(&self, class: &StmtClass<'_>) -> bool {
        for statement in class.stmts.iter().flatten() {
            let Node::StmtClassMethod(method) = statement else {
                continue;
            };
            let name = identifier_name(method.name.as_ref()).unwrap_or_default();
            if name.eq_ignore_ascii_case("__construct") || name.eq_ignore_ascii_case("get") {
                return false;
            }
            if comment_text(statement).contains("@required") {
                return false;
            }
        }
        if self.may_be_overridden(class, "__construct") {
            return false;
        }
        let (Some(extends), Some(registry)) = (&class.extends, self.class_registry.as_deref()) else {
            return class.extends.is_some();
        };
        let parent = resolved_name(extends).unwrap_or_default();
        !registry
            .inherits_visible_method(parent.strip_prefix('\\').unwrap_or(parent), "__construct")
            .0
    }

    fn may_be_overridden(&self, class: &StmtClass<'_>, method_name: &str) -> bool {
        if has_final_modifier(class) {
            return false;
        }
        let (Some(class_name), Some(registry)) = (
            attributes_resolved_name(&class.attributes),
            self.class_registry.as_deref(),
        ) else {
            return true;
        };
        let (declared, resolvable) =
            registry.descendant_declares_method(class_name.strip_prefix('\\').unwrap_or(class_name), method_name);
        declared || !resolvable
    }

    fn plan(&self, class: &StmtClass<'_>) -> Option<Plan> {
        let is_taken = self.taken_names(class);
        let mut taken = HashSet::new();
        let mut dependencies: Vec<(String, String)> = Vec::new();
        let mut property_of: HashMap<String, String> = HashMap::new();
        let mut fetches = HashMap::new();
        for statement in class.stmts.iter().flatten() {
            let Node::StmtClassMethod(method) = statement else {
                continue;
            };
            if has_modifier(method, "static") {
                continue;
            }
            let Some(body) = &method.stmt else {
                continue;
            };
            inspect(body, &mut |node| {
                if matches!(node, Node::StmtClass(_)) {
                    return false;
                }
                let Node::ExprMethodCall(call) = node else {
                    return true;
                };
                let Some(service_class) = self.fetched_class(call) else {
                    return true;
                };
                let key = service_class.to_lowercase();
                let property = match property_of.get(&key) {
                    Some(property) => property.clone(),
                    None => {
                        let property = free_name(&property_name(&service_class), |name| {
                            taken.contains(name) || is_taken(name)
                        });
                        taken.insert(property.clone());
                        property_of.insert(key, property.clone());
                        dependencies.push((service_class, property.clone()));
                        property
                    }
                };
                fetches.insert(node_address(node), property);
                true
            });
        }
        if dependencies.is_empty() {
            return None;
        }
        Some(Plan {
            constructor: self.constructor(class, &dependencies),
            fetches,
        })
    }

    /// The class of `$this->get(SomeService::class)`, or of `$this->get('some_service')` from the container.
    fn fetched_class(&self, call: &ExprMethodCall<'_>) -> Option<String> {
        let arguments = call.args.as_deref().unwrap_or_default();
        if !is_identifier(call.method.as_ref(), "get") || !is_this(call.var.as_ref()) || arguments.len() != 1 {
            return None;
        }
        let expr = positional_argument(arguments, 0)?.expr.as_ref()?;
        if let Some(id) = string_value(expr) {
            let class = self
                .service_map
                .as_deref()?
                .service_class(&String::from_utf8_lossy(&id))?;
            return Some(class.strip_prefix('\\').unwrap_or(class).to_string());
        }
        let Node::ExprClassConstFetch(fetch) = expr else {
            return None;
        };
        if !is_identifier(fetch.r#const.as_ref(), "class") {
            return None;
        }
        let class_node = fetch.class.as_ref()?;
        if !matches!(
            class_node,
            Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_)
        ) {
            return None;
        }
        let class = resolved_name(class_node).unwrap_or_default();
        let class = class.strip_prefix('\\').unwrap_or(class);
        match class.to_lowercase().as_str() {
            "" | "self" | "static" | "parent" => None,
            _ => Some(class.to_string()),
        }
    }

    /// Tells the property names the class reads or declares, and those a collected ancestor declares.
    fn taken_names(&self, class: &StmtClass<'_>) -> impl Fn(&str) -> bool {
        let mut taken = HashSet::new();
        for statement in class.stmts.iter().flatten() {
            inspect(statement, &mut |node| {
                match node {
                    Node::StmtProperty(property) => {
                        if let Some(name) = variable_name(property.var.as_ref()) {
                            taken.insert(name.to_string());
                        }
                    }
                    // a property set dynamically, or inherited from an unknown parent
                    Node::ExprPropertyFetch(fetch) => {
                        if let Some(name) = identifier_name(fetch.prop.as_ref()) {
                            taken.insert(name.to_string());
                        }
                    }
                    _ => {}
                }
                true
            });
        }
        let parent = class
            .extends
            .as_ref()
            .and_then(resolved_name)
            .map(|parent| parent.strip_prefix('\\').unwrap_or(parent).to_string())
            .unwrap_or_default();
        let registry = self.class_registry.clone();
        move |name: &str| {
            if taken.contains(name) {
                return true;
            }
            match registry.as_deref() {
                Some(registry) if !parent.is_empty() => registry.inherits_visible_property(&parent, name).0,
                _ => false,
            }
        }
    }

    /// The constructor promoting every dependency, indented like the class members.
    fn constructor(&self, class: &StmtClass<'_>, dependencies: &[(String, String)]) -> String {
        let indentation = class
            .stmts
            .as_deref()
            .unwrap_or_default()
            .first()
            .map(indentation)
            .filter(|found| !found.is_empty())
            .unwrap_or_else(|| "    ".to_string());
        let modifier = if self.php_version.is_some_and(|version| version.less(&PHP_81)) {
            "private"
        } else {
            "private readonly"
        };
        let parameters: Vec<String> = dependencies
            .iter()
            .map(|(class, property)| format!("{modifier} \\{class} ${property}"))
            .collect();
        format!(
            "\n{indentation}public function __construct({})\n{indentation}{{\n{indentation}}}",
            parameters.join(", ")
        )
    }
}

fn variable_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::ExprVariable(variable)) = node else {
        return None;
    };
    let name = identifier_name(variable.name.as_ref())?;
    Some(name.strip_prefix('$').unwrap_or(name))
}

/// Numbers the name from 2 until it is free.
fn free_name(name: &str, is_taken: impl Fn(&str) -> bool) -> String {
    let mut candidate = name.to_string();
    let mut count = 2;
    while is_taken(&candidate) {
        candidate = format!("{name}{count}");
        count += 1;
    }
    candidate
}

/// Names a property after the short class name, without an Interface or Abstract affix, as Rector's PropertyNaming
/// does.
fn property_name(class: &str) -> String {
    let mut short_name = class.rsplit('\\').next().unwrap_or(class).to_string();
    for affix in ["interface", "abstract"] {
        let lower = short_name.to_ascii_lowercase();
        if lower.ends_with(affix) && short_name.is_char_boundary(short_name.len() - affix.len()) {
            short_name.truncate(short_name.len() - affix.len());
        } else if lower.starts_with(affix) && short_name.is_char_boundary(affix.len()) {
            short_name = short_name[affix.len()..].to_string();
        } else if has_interface_prefix(&short_name) {
            short_name = short_name[1..].to_string();
        }
    }
    short_name = short_name.replace('_', "");
    if short_name == "Factory" || short_name == "Repository" {
        let parts: Vec<&str> = class.split('\\').collect();
        if parts.len() > 1 {
            short_name = format!("{}{short_name}", lower_first(parts[parts.len() - 2]));
        }
    }
    lower_first(&short_name)
}

/// Matches `^I[A-Z]` by hand.
fn has_interface_prefix(name: &str) -> bool {
    let bytes = name.as_bytes();
    bytes.len() >= 2 && bytes[0] == b'I' && bytes[1].is_ascii_uppercase()
}

fn lower_first(text: &str) -> String {
    let mut characters = text.chars();
    match characters.next() {
        Some(first) => first.to_lowercase().chain(characters).collect(),
        None => String::new(),
    }
}

/// Puts the constructor before the first method, or last when the class has none.
fn insert_before_first_method<'a>(class: &mut StmtClass<'a>, constructor: Node<'a>) {
    let Some(statements) = class.stmts.as_mut() else {
        return;
    };
    let position = statements
        .iter()
        .position(|statement| matches!(statement, Node::StmtClassMethod(_)))
        .unwrap_or(statements.len());
    statements.insert(position, constructor);
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::version::Version;

    use super::GetToConstructorInjection;
    use rustor_base::servicemap::ServiceMap;
    use rustor_base::testing::assert_rule;

    /// promotes fetched services into a new constructor
    #[test]
    fn promotes_fetched_services_into_a_new_constructor() {
        assert_rule(
            &GetToConstructorInjection::new(Some(Version::new(8, 1)), None, None),
            r#"<?php
use App\Service\Mailer;
use App\Service\LoggerInterface;
use Symfony\Bundle\FrameworkBundle\Controller\Controller;
final class SomeController extends Controller
{
    private $name;
    public function send()
    {
        $this->get(Mailer::class)->send();
        $this->get(LoggerInterface::class)->log();
        return $this->get(Mailer::class);
    }
}"#,
            r#"<?php
use App\Service\Mailer;
use App\Service\LoggerInterface;
use Symfony\Bundle\FrameworkBundle\Controller\Controller;
final class SomeController extends Controller
{
    private $name;
    public function __construct(private readonly \App\Service\Mailer $mailer, private readonly \App\Service\LoggerInterface $logger)
    {
    }
    public function send()
    {
        $this->mailer->send();
        $this->logger->log();
        return $this->mailer;
    }
}"#,
        );
    }

    /// numbers a name already taken
    #[test]
    fn numbers_a_name_already_taken() {
        assert_rule(
            &GetToConstructorInjection::new(Some(Version::new(8, 1)), None, None),
            r#"<?php
use App\Service\Mailer;
use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;
final class SomeController extends AbstractController
{
    private $mailer;
    public function send()
    {
        return $this->get(Mailer::class);
    }
}"#,
            r#"<?php
use App\Service\Mailer;
use Symfony\Bundle\FrameworkBundle\Controller\AbstractController;
final class SomeController extends AbstractController
{
    private $mailer;
    public function __construct(private readonly \App\Service\Mailer $mailer2)
    {
    }
    public function send()
    {
        return $this->mailer2;
    }
}"#,
        );
    }

    /// skips a class with a constructor
    #[test]
    fn skips_a_class_with_a_constructor() {
        assert_rule(
            &GetToConstructorInjection::new(Some(Version::new(8, 1)), None, None),
            r#"<?php
use App\Service\Mailer;
use Symfony\Bundle\FrameworkBundle\Controller\Controller;
final class SomeController extends Controller
{
    public function __construct()
    {
    }
    public function send()
    {
        return $this->get(Mailer::class);
    }
}"#,
            r#"<?php
use App\Service\Mailer;
use Symfony\Bundle\FrameworkBundle\Controller\Controller;
final class SomeController extends Controller
{
    public function __construct()
    {
    }
    public function send()
    {
        return $this->get(Mailer::class);
    }
}"#,
        );
    }

    /// skips a string service id only the container knows
    #[test]
    fn skips_a_string_service_id_only_the_container_knows() {
        assert_rule(
            &GetToConstructorInjection::new(Some(Version::new(8, 1)), None, None),
            r#"<?php
use Symfony\Bundle\FrameworkBundle\Controller\Controller;
final class SomeController extends Controller
{
    public function send()
    {
        return $this->get('mailer');
    }
}"#,
            r#"<?php
use Symfony\Bundle\FrameworkBundle\Controller\Controller;
final class SomeController extends Controller
{
    public function send()
    {
        return $this->get('mailer');
    }
}"#,
        );
    }

    /// skips a class that is not a controller
    #[test]
    fn skips_a_class_that_is_not_a_controller() {
        assert_rule(
            &GetToConstructorInjection::new(Some(Version::new(8, 1)), None, None),
            r#"<?php
use App\Service\Mailer;
final class SomeService
{
    public function send()
    {
        return $this->get(Mailer::class);
    }
}"#,
            r#"<?php
use App\Service\Mailer;
final class SomeService
{
    public function send()
    {
        return $this->get(Mailer::class);
    }
}"#,
        );
    }

    #[test]
    fn applies_with_container() {
        let service_map = ServiceMap::parse(
            r#"<container><services>
    <service id="stdClass" class="stdClass"></service>
    <service id="some_service" alias="stdClass"></service>
</services></container>"#,
        )
        .expect("container");
        assert_rule(
            &GetToConstructorInjection::new(Some(Version::new(8, 1)), None, Some(Arc::new(service_map))),
            r#"<?php
use Symfony\Bundle\FrameworkBundle\Controller\Controller;
final class SomeController extends Controller
{
    public function render()
    {
        $service = $this->get('some_service');
        $this->get('unknown_service')->run();
        return $this->get('some_service')->callMe();
    }
}"#,
            r#"<?php
use Symfony\Bundle\FrameworkBundle\Controller\Controller;
final class SomeController extends Controller
{
    public function __construct(private readonly \stdClass $stdClass)
    {
    }
    public function render()
    {
        $service = $this->stdClass;
        $this->get('unknown_service')->run();
        return $this->stdClass->callMe();
    }
}"#,
        );
    }
}
