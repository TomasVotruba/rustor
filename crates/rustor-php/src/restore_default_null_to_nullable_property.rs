//! Gives a nullable typed property with no default an explicit `= null`: unlike
//! an untyped property, a typed one starts uninitialized, so reading it before
//! any write throws instead of returning null. A property an initializer
//! assigns, as Rector's ConstructorAssignDetector reads it, is left alone, as
//! are readonly, hooked and grouped properties and any property of an
//! anonymous class.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Arena, ExprConstFetch, IntoNode, Name, Node, StmtClass, StmtClassMethod, Vec};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::class_leading_token;
use rustor_base::rule::internal::nodeutil::{identifier_name, name_part, name_text, text};
use rustor_base::rule::internal::nodewalk::{comment_text, inspect, inspect_mut, token_comments, token_text};
use rustor_base::rule::internal::phpunit::TestClasses;
use rustor_base::rule::internal::propertyinit::{constructor, has_modifier, this_property_name, variable_name};
use rustor_base::rule::internal::tokens;

/// The attributes that have a container call the method on creation.
const AUTOWIRE_ATTRIBUTES: [&str; 2] = [
    "Symfony\\Contracts\\Service\\Attribute\\Required",
    "Nette\\DI\\Attributes\\Inject",
];

/// Adds `= null` to nullable typed properties without a default.
#[derive(Default)]
pub struct RestoreDefaultNullToNullableProperty {
    pub php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
}

impl RestoreDefaultNullToNullableProperty {
    pub fn new(php_version: Option<Version>) -> Self {
        RestoreDefaultNullToNullableProperty {
            php_version,
            class_registry: None,
        }
    }

    /// Judges test cases by the project-wide class hierarchy.
    pub fn with_class_registry(mut self, class_registry: Arc<Registry>) -> Self {
        self.class_registry = Some(class_registry);
        self
    }
}

impl Rule for RestoreDefaultNullToNullableProperty {
    fn name(&self) -> &'static str {
        "restore-default-null-to-nullable-property"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 4)))
        {
            return false;
        }
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            if class.name.is_none() || is_readonly_class(class) {
                return true;
            }
            let class_ref: &StmtClass<'_> = class;
            let initializers = initializer_methods(class_ref, &test_classes);
            let assigned: HashSet<String> = class_ref
                .stmts
                .iter()
                .flatten()
                .filter(|statement| is_eligible(statement))
                .filter_map(|statement| match statement {
                    Node::StmtPropertyList(list) => match list.props.as_deref() {
                        Some([Node::StmtProperty(property)]) => variable_name(property.var.as_ref()),
                        _ => None,
                    },
                    _ => None,
                })
                .filter(|name| is_assigned_conditionally(class_ref, &initializers, name))
                .map(str::to_string)
                .collect();
            for statement in class.stmts.iter_mut().flatten() {
                if !is_eligible(statement) {
                    continue;
                }
                let Node::StmtPropertyList(property_list) = statement else {
                    continue;
                };
                let Some(Node::StmtProperty(property)) =
                    property_list.props.as_mut().and_then(|props| props.first_mut())
                else {
                    continue;
                };
                if variable_name(property.var.as_ref()).is_some_and(|name| assigned.contains(name)) {
                    continue;
                }
                let space = tokens::whitespace(arena, " ");
                property.equal_tkn = Some(tokens::with_trivia(arena, tokens::char_token(arena, b'='), space));
                property.expr = Some(null_fetch(arena));
                changed = true;
            }
            true
        });
        changed
    }
}

fn is_readonly_class(class: &StmtClass<'_>) -> bool {
    has_modifier(class.modifiers.as_deref(), "readonly")
        || token_comments(class_leading_token(class)).contains("@immutable")
}

/// Whether a statement declares a single nullable typed property with no
/// default, hooks or readonly marker.
fn is_eligible(statement: &Node<'_>) -> bool {
    let Node::StmtPropertyList(property_list) = statement else {
        return false;
    };
    let Some([Node::StmtProperty(property)]) = property_list.props.as_deref() else {
        return false;
    };
    if property_list.hooks.is_some() || property_list.open_curly_bracket_tkn.is_some() {
        return false;
    }
    if property.expr.is_some() || variable_name(property.var.as_ref()).is_none_or(str::is_empty) {
        return false;
    }
    if has_modifier(property_list.modifiers.as_deref(), "readonly") || comment_text(statement).contains("@readonly") {
        return false;
    }
    is_nullable(property_list.r#type.as_ref())
}

/// Whether a type is `?T` or a union with `null`.
fn is_nullable(type_node: Option<&Node<'_>>) -> bool {
    match type_node {
        Some(Node::Nullable(_)) => true,
        Some(Node::Union(union)) => union
            .types
            .iter()
            .flatten()
            .any(|member| token_text(member).trim().eq_ignore_ascii_case("null")),
        _ => false,
    }
}

/// The methods that run on creation: the constructor, `setUp()` and
/// `setUpBeforeClass()` of a test case, and the autowired ones.
fn initializer_methods<'t, 'a>(
    class: &'t StmtClass<'a>,
    test_classes: &TestClasses,
) -> std::vec::Vec<&'t StmtClassMethod<'a>> {
    let mut initializers: std::vec::Vec<&'t StmtClassMethod<'a>> = constructor(class).into_iter().collect();
    if test_classes.is_test_case(class) {
        initializers.extend(
            ["setup", "setupbeforeclass"]
                .iter()
                .filter_map(|name| method(class, name)),
        );
    }
    for statement in class.stmts.iter().flatten() {
        if let Node::StmtClassMethod(method) = statement
            && is_autowired(statement, method)
        {
            initializers.push(method);
        }
    }
    initializers
}

/// The class's own method of a lowercase name.
fn method<'t, 'a>(class: &'t StmtClass<'a>, name: &str) -> Option<&'t StmtClassMethod<'a>> {
    class.stmts.iter().flatten().find_map(|statement| match statement {
        Node::StmtClassMethod(method)
            if identifier_name(method.name.as_ref())
                .is_some_and(|method_name| method_name.eq_ignore_ascii_case(name)) =>
        {
            Some(&**method)
        }
        _ => None,
    })
}

/// Ports Rector's `ConstructorAssignDetector::isPropertyAssignedConditionally()`:
/// an initializer assigns the property with `=` anywhere in its body, unless
/// that first assignment reads the property, or both branches of a top-level
/// if/else do; else a top-level call of the constructor runs a method of the
/// class that assigns it as a statement of its own body.
fn is_assigned_conditionally(class: &StmtClass<'_>, initializers: &[&StmtClassMethod<'_>], name: &str) -> bool {
    let mut assigned = false;
    for initializer in initializers {
        let mut decided = None;
        for statement in body(initializer) {
            if is_if_else_assign(statement, name) {
                decided = Some(true);
                break;
            }
            inspect(statement, &mut |node| {
                if decided.is_some() {
                    return false;
                }
                if let Node::ExprAssign(assign) = node
                    && assigns_property(assign.var.as_ref(), name)
                {
                    decided = Some(!reads_assigned_property(
                        assign.var.as_ref(),
                        assign.expr.as_ref(),
                        name,
                    ));
                    return false;
                }
                true
            });
            if decided.is_some() {
                break;
            }
        }
        if let Some(decided) = decided {
            assigned = decided;
        }
    }
    assigned || is_filled_via_constructor_call(class, name)
}

fn body<'t, 'a>(method: &'t StmtClassMethod<'a>) -> &'t [Node<'a>] {
    match &method.stmt {
        Some(Node::StmtStmtList(list)) => list.stmts.as_deref().unwrap_or_default(),
        _ => &[],
    }
}

/// Whether a top-level if/else without elseif assigns the property in both
/// branches made only of expression statements.
fn is_if_else_assign(statement: &Node<'_>, name: &str) -> bool {
    let Node::StmtIf(if_statement) = statement else {
        return false;
    };
    if if_statement
        .else_if
        .as_ref()
        .is_some_and(|else_ifs| !else_ifs.is_empty())
    {
        return false;
    }
    let Some(Node::StmtElse(else_statement)) = &if_statement.r#else else {
        return false;
    };
    assigns_in_statements(if_statement.stmt.as_ref(), name) && assigns_in_statements(else_statement.stmt.as_ref(), name)
}

fn assigns_in_statements(branch: Option<&Node<'_>>, name: &str) -> bool {
    let statements = match branch {
        Some(Node::StmtStmtList(list)) => list.stmts.as_deref().unwrap_or_default(),
        Some(statement) => std::slice::from_ref(statement),
        None => return false,
    };
    let mut assigned = false;
    for statement in statements {
        let Node::StmtExpression(expression) = statement else {
            return false;
        };
        if let Some(Node::ExprAssign(assign)) = &expression.expr
            && assigns_property(assign.var.as_ref(), name)
        {
            assigned = true;
        }
    }
    assigned
}

/// Whether an assigned variable is the property or an offset of it.
fn assigns_property(var: Option<&Node<'_>>, name: &str) -> bool {
    match var {
        Some(Node::ExprArrayDimFetch(fetch)) => is_local_property_fetch(fetch.var.as_ref(), name),
        var => is_local_property_fetch(var, name),
    }
}

/// Whether a node is `$this->name`, `$this?->name`, `self::$name` or `static::$name`.
fn is_local_property_fetch(node: Option<&Node<'_>>, name: &str) -> bool {
    match node {
        Some(Node::ExprPropertyFetch(_)) => this_property_name(node) == Some(name),
        Some(Node::ExprNullsafePropertyFetch(fetch)) => {
            variable_name(fetch.var.as_ref()) == Some("this")
                && matches!(&fetch.prop, Some(Node::Identifier(identifier)) if text(identifier.value) == name)
        }
        Some(Node::ExprStaticPropertyFetch(fetch)) => {
            fetch
                .class
                .as_ref()
                .is_some_and(|class| matches!(name_text(class).to_lowercase().as_str(), "self" | "static"))
                && variable_name(fetch.prop.as_ref()) == Some(name)
        }
        _ => false,
    }
}

/// Whether `$this->name = ...` reads `$this->name` on its right side.
fn reads_assigned_property(var: Option<&Node<'_>>, expr: Option<&Node<'_>>, name: &str) -> bool {
    if this_property_name(var) != Some(name) {
        return false;
    }
    let Some(expr) = expr else {
        return false;
    };
    let mut found = false;
    inspect(expr, &mut |node| {
        if this_property_name(Some(node)) == Some(name) {
            found = true;
        }
        !found
    });
    found
}

/// Whether a top-level `$this->method()`, `self::method()` or
/// `static::method()` statement of the constructor runs a method of the class
/// that assigns the property as a statement of its own body.
fn is_filled_via_constructor_call(class: &StmtClass<'_>, name: &str) -> bool {
    let Some(constructor) = constructor(class) else {
        return false;
    };
    body(constructor).iter().any(|statement| {
        let Node::StmtExpression(expression) = statement else {
            return false;
        };
        let called = match &expression.expr {
            Some(Node::ExprMethodCall(call)) if variable_name(call.var.as_ref()) == Some("this") => {
                identifier_name(call.method.as_ref())
            }
            Some(Node::ExprStaticCall(call))
                if call
                    .class
                    .as_ref()
                    .is_some_and(|class| matches!(name_text(class).to_lowercase().as_str(), "self" | "static")) =>
            {
                identifier_name(call.call.as_ref())
            }
            _ => None,
        };
        let Some(called) = called.and_then(|called| method(class, &called.to_lowercase())) else {
            return false;
        };
        body(called).iter().any(|statement| {
            matches!(statement, Node::StmtExpression(expression)
                if matches!(&expression.expr, Some(Node::ExprAssign(assign))
                    if is_local_property_fetch(assign.var.as_ref(), name)))
        })
    })
}

/// Whether a container calls the method on creation.
fn is_autowired(statement: &Node<'_>, method: &StmtClassMethod<'_>) -> bool {
    if has_autowire_tag(&comment_text(statement)) {
        return true;
    }
    method.attr_groups.iter().flatten().any(|group| {
        let Node::AttributeGroup(group) = group else {
            return false;
        };
        group.attrs.iter().flatten().any(|attribute| {
            let Node::Attribute(attribute) = attribute else {
                return false;
            };
            let name = attribute.name.as_ref().and_then(resolved_name).unwrap_or_default();
            let name = name.strip_prefix('\\').unwrap_or(name);
            AUTOWIRE_ATTRIBUTES
                .iter()
                .any(|autowire_attribute| name.eq_ignore_ascii_case(autowire_attribute))
        })
    })
}

/// Whether a comment holds an `@required` or `@inject` tag.
fn has_autowire_tag(comments: &str) -> bool {
    ["@required", "@inject"].iter().any(|tag| {
        comments.match_indices(tag).any(|(index, _)| {
            !comments[index + tag.len()..]
                .bytes()
                .next()
                .is_some_and(|next| next.is_ascii_alphanumeric() || next == b'_')
        })
    })
}

fn null_fetch<'a>(arena: &'a Arena) -> Node<'a> {
    let mut parts = Vec::new_in(arena);
    parts.push(name_part(arena, "null", tokens::whitespace(arena, " ")));
    ExprConstFetch {
        r#const: Some(
            Name {
                parts: Some(parts),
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
    use php_parser::version::Version;

    use super::RestoreDefaultNullToNullableProperty;
    use rustor_base::testing::assert_rule;

    #[test]
    fn applies() {
        let cases = [
            // adds null to a nullable property
            (
                "<?php
class SomeClass
{
    public ?string $name;
}
",
                "<?php
class SomeClass
{
    public ?string $name = null;
}
",
            ),
            // adds null to a union with null
            (
                "<?php
class SomeClass
{
    private string|false|null $name;
}
",
                "<?php
class SomeClass
{
    private string|false|null $name = null;
}
",
            ),
            // keeps a property without null
            (
                "<?php
class SomeClass
{
    public string $name;
}
",
                "<?php
class SomeClass
{
    public string $name;
}
",
            ),
            // keeps a property the constructor assigns
            (
                "<?php
class SomeClass
{
    public ?string $name;
    public function __construct()
    {
        $this->name = 'a';
    }
}
",
                "<?php
class SomeClass
{
    public ?string $name;
    public function __construct()
    {
        $this->name = 'a';
    }
}
",
            ),
            // keeps a property a method the constructor calls assigns
            (
                "<?php
class SomeClass
{
    private ?string $name;
    public function __construct()
    {
        $this->parse();
    }
    private function parse(): void
    {
        $this->name = 'a';
    }
}
",
                "<?php
class SomeClass
{
    private ?string $name;
    public function __construct()
    {
        $this->parse();
    }
    private function parse(): void
    {
        $this->name = 'a';
    }
}
",
            ),
            // adds null to a property the constructor assigns by reference
            (
                "<?php
class SomeClass
{
    private ?array $name;
    public function __construct(array $name)
    {
        $this->name = &$name;
    }
}
",
                "<?php
class SomeClass
{
    private ?array $name = null;
    public function __construct(array $name)
    {
        $this->name = &$name;
    }
}
",
            ),
            // adds null to a property the constructor unsets
            (
                "<?php
class SomeClass
{
    public ?string $name;
    public function __construct()
    {
        unset($this->name);
    }
}
",
                "<?php
class SomeClass
{
    public ?string $name = null;
    public function __construct()
    {
        unset($this->name);
    }
}
",
            ),
            // adds null to a property a method called by a method the constructor calls assigns
            (
                "<?php
class SomeClass
{
    private ?string $name;
    public function __construct()
    {
        $this->init();
    }
    private function init(): void
    {
        $this->parse();
    }
    private function parse(): void
    {
        $this->name = 'a';
    }
}
",
                "<?php
class SomeClass
{
    private ?string $name = null;
    public function __construct()
    {
        $this->init();
    }
    private function init(): void
    {
        $this->parse();
    }
    private function parse(): void
    {
        $this->name = 'a';
    }
}
",
            ),
            // adds null to a property the constructor assigns from itself
            (
                "<?php
class SomeClass
{
    private ?string $name;
    public function __construct()
    {
        $this->name = $this->name ?? 'a';
    }
}
",
                "<?php
class SomeClass
{
    private ?string $name = null;
    public function __construct()
    {
        $this->name = $this->name ?? 'a';
    }
}
",
            ),
            // keeps a property the constructor assigns conditionally
            (
                "<?php
class SomeClass
{
    private ?string $name;
    public function __construct(bool $flag)
    {
        if ($flag) {
            $this->name = 'a';
        }
    }
}
",
                "<?php
class SomeClass
{
    private ?string $name;
    public function __construct(bool $flag)
    {
        if ($flag) {
            $this->name = 'a';
        }
    }
}
",
            ),
            // keeps a property a test case setUp assigns
            (
                "<?php
final class SomeTest extends TestCase
{
    private ?string $name;
    protected function setUp(): void
    {
        $this->name = 'a';
    }
}
",
                "<?php
final class SomeTest extends TestCase
{
    private ?string $name;
    protected function setUp(): void
    {
        $this->name = 'a';
    }
}
",
            ),
            // adds null to a property setUp assigns outside a test case
            (
                "<?php
final class SomeClass
{
    private ?string $name;
    public function setUp(): void
    {
        $this->name = 'a';
    }
}
",
                "<?php
final class SomeClass
{
    private ?string $name = null;
    public function setUp(): void
    {
        $this->name = 'a';
    }
}
",
            ),
            // keeps a property a required-tagged method assigns
            (
                "<?php
class SomeClass
{
    private ?Logger $logger;
    /** @required */
    public function setLogger(Logger $logger): void
    {
        $this->logger = $logger;
    }
}
",
                "<?php
class SomeClass
{
    private ?Logger $logger;
    /** @required */
    public function setLogger(Logger $logger): void
    {
        $this->logger = $logger;
    }
}
",
            ),
            // keeps a property a Required attribute method assigns
            (
                r#"<?php
use Symfony\Contracts\Service\Attribute\Required;
class SomeClass
{
    private ?Logger $logger;
    #[Required]
    public function setLogger(Logger $logger): void
    {
        $this->logger = $logger;
    }
}
"#,
                r#"<?php
use Symfony\Contracts\Service\Attribute\Required;
class SomeClass
{
    private ?Logger $logger;
    #[Required]
    public function setLogger(Logger $logger): void
    {
        $this->logger = $logger;
    }
}
"#,
            ),
            // adds null to a property a plain setter assigns
            (
                "<?php
class SomeClass
{
    private ?Logger $logger;
    public function setLogger(Logger $logger): void
    {
        $this->logger = $logger;
    }
}
",
                "<?php
class SomeClass
{
    private ?Logger $logger = null;
    public function setLogger(Logger $logger): void
    {
        $this->logger = $logger;
    }
}
",
            ),
            // keeps a readonly property
            (
                "<?php
class SomeClass
{
    public readonly ?string $name;
}
",
                "<?php
class SomeClass
{
    public readonly ?string $name;
}
",
            ),
            // keeps a property tagged readonly
            (
                "<?php
class SomeClass
{
    /** @readonly */
    public ?string $name;
}
",
                "<?php
class SomeClass
{
    /** @readonly */
    public ?string $name;
}
",
            ),
            // keeps an immutable class
            (
                "<?php
/** @immutable */
class SomeClass
{
    public ?string $name;
}
",
                "<?php
/** @immutable */
class SomeClass
{
    public ?string $name;
}
",
            ),
            // keeps an anonymous class
            (
                "<?php
$object = new class {
    public ?string $name;
};
",
                "<?php
$object = new class {
    public ?string $name;
};
",
            ),
            // keeps a trait
            (
                "<?php
trait SomeTrait
{
    public ?string $name;
}
",
                "<?php
trait SomeTrait
{
    public ?string $name;
}
",
            ),
        ];
        for (source, expected) in cases {
            assert_rule(&RestoreDefaultNullToNullableProperty::default(), source, expected);
        }
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php\nclass SomeClass\n{\n    public ?string $name;\n}\n";
        assert_rule(
            &RestoreDefaultNullToNullableProperty::new(Some(Version::new(7, 3))),
            source,
            source,
        );
    }
}
