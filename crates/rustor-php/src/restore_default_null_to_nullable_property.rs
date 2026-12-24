//! Gives a nullable typed property with no default an explicit `= null`: unlike
//! an untyped property, a typed one starts uninitialized, so reading it before
//! any write throws instead of returning null. A property an initializer
//! mentions, directly or through a `$this` method call, is left alone, as are
//! readonly, hooked and grouped properties and any property of an anonymous
//! class.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use php_parser::ast::{Arena, ExprConstFetch, IntoNode, Name, Node, StmtClass, StmtClassMethod, Vec};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::class_leading_token;
use rustor_base::rule::internal::nodeutil::{identifier_name, name_part, text};
use rustor_base::rule::internal::nodewalk::{comment_text, inspect, inspect_mut, token_comments, token_text};
use rustor_base::rule::internal::phpunit::TestClasses;
use rustor_base::rule::internal::propertyinit::{constructor, has_modifier, variable_name};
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
            let Some(initializer_mentions) = initializer_properties(class, &test_classes) else {
                return true;
            };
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
                if variable_name(property.var.as_ref()).is_some_and(|name| initializer_mentions.contains(name)) {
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

/// The names of the `$this` properties the initializers mention, following
/// the `$this->method()` calls they make into methods of the class; none when
/// one fetches a property by a computed name.
fn initializer_properties<'t, 'a>(class: &'t StmtClass<'a>, test_classes: &TestClasses) -> Option<HashSet<String>> {
    let mut methods: HashMap<String, &'t StmtClassMethod<'a>> = HashMap::new();
    let class_methods = || {
        class.stmts.iter().flatten().filter_map(|statement| match statement {
            Node::StmtClassMethod(method) if method.stmt.is_some() => Some((statement, &**method)),
            _ => None,
        })
    };
    for (_, method) in class_methods() {
        if let Some(name) = identifier_name(method.name.as_ref()) {
            methods.insert(name.to_lowercase(), method);
        }
    }

    let mut visited: HashSet<usize> = HashSet::new();
    let mut pending = VecDeque::new();
    let mut add = |method, pending: &mut _| add_initializer(method, &mut visited, pending);
    add(constructor(class), &mut pending);
    if test_classes.is_test_case(class) {
        add(methods.get("setup").copied(), &mut pending);
        add(methods.get("setupbeforeclass").copied(), &mut pending);
    }
    for (statement, method) in class_methods() {
        if is_autowired(statement, method) {
            add(Some(method), &mut pending);
        }
    }

    let mut names = HashSet::new();
    let mut computed = false;
    while let Some(method) = pending.pop_front() {
        let Some(body) = method.stmt.as_ref() else {
            continue;
        };
        inspect(body, &mut |node| {
            match node {
                Node::ExprPropertyFetch(fetch) => {
                    if variable_name(fetch.var.as_ref()) != Some("this") {
                        return true;
                    }
                    match fetch.prop.as_ref() {
                        Some(Node::Identifier(identifier)) => {
                            names.insert(text(identifier.value).to_string());
                        }
                        _ => computed = true,
                    }
                }
                Node::ExprMethodCall(call) => {
                    if variable_name(call.var.as_ref()) != Some("this") {
                        return true;
                    }
                    let Some(name) = identifier_name(call.method.as_ref()) else {
                        return true;
                    };
                    if let Some(called) = methods.get(&name.to_lowercase()) {
                        add(Some(called), &mut pending);
                    }
                }
                _ => {}
            }
            true
        });
    }
    (!computed).then_some(names)
}

fn add_initializer<'t, 'a>(
    method: Option<&'t StmtClassMethod<'a>>,
    visited: &mut HashSet<usize>,
    pending: &mut VecDeque<&'t StmtClassMethod<'a>>,
) {
    if let Some(method) = method
        && visited.insert(address(method))
    {
        pending.push_back(method);
    }
}

fn address(method: &StmtClassMethod<'_>) -> usize {
    std::ptr::from_ref(method) as *const () as usize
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
