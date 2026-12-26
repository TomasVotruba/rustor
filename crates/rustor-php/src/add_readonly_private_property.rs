//! Marks a typed private property `readonly` when the constructor is the only
//! thing that ever writes it (PHP 8.1+). Marking a whole class `readonly` is
//! left to the readonly-class rule.
//!
//! Smarter than Rector on purpose, do not change it to match: a property that reflection or a bound closure may write
//! stays writable, where Rector has no such check.

mod narrowing;
mod references;
mod reflection;
mod writes;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Arena, Node, Parameter, StmtClass, StmtClassMethod, StmtPropertyList, Vec};
use php_parser::token::{Token, TokenId};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::attributes_resolved_name;

pub use reflection::{ReflectedProperties, ReflectionWriteCollector};

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::doctrine;
use rustor_base::rule::internal::nodeutil::{identifier, identifier_name};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::privatize::has_modifier;
use rustor_base::rule::internal::propertyinit::this_property_name;
use rustor_base::rule::internal::tokens;
use writes::{ClassMethods, ReferenceSites, node_id, scan_nested_scopes, scan_writes};

/// Adds `readonly` to private properties only the constructor writes.
#[derive(Default)]
pub struct AddReadonlyPrivateProperty {
    pub php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
    collector: Option<Arc<Collector>>,
    reflected_properties: ReflectedProperties,
    by_reference_functions: HashSet<String>,
    hydrated_classes: HashSet<String>,
}

impl AddReadonlyPrivateProperty {
    pub fn new(php_version: Option<Version>) -> Self {
        AddReadonlyPrivateProperty {
            php_version,
            ..Default::default()
        }
    }

    /// Sees the properties a used trait declares in another file.
    pub fn with_registry(php_version: Option<Version>, class_registry: Arc<Registry>) -> Self {
        AddReadonlyPrivateProperty {
            php_version,
            class_registry: Some(class_registry),
            ..Default::default()
        }
    }

    /// Reads the project's method signatures, so a property passed to a
    /// by-reference parameter of a resolved method is left writable.
    pub fn with_collector(mut self, collector: Arc<Collector>) -> Self {
        self.collector = Some(collector);
        self
    }

    /// The lower-cased names of the project's functions declaring a
    /// by-reference parameter.
    pub fn with_by_reference_functions(mut self, by_reference_functions: HashSet<String>) -> Self {
        self.by_reference_functions = by_reference_functions;
        self
    }

    /// The classes a serializer hydrates across the project, by fully qualified name.
    pub fn with_hydrated_classes(mut self, hydrated_classes: HashSet<String>) -> Self {
        self.hydrated_classes = hydrated_classes;
        self
    }

    /// The properties written through reflection across the project.
    pub fn with_reflected_properties(mut self, reflected_properties: ReflectedProperties) -> Self {
        self.reflected_properties = reflected_properties;
        self
    }
}

impl Rule for AddReadonlyPrivateProperty {
    fn name(&self) -> &'static str {
        "add-readonly-private-property"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 1)))
        {
            return false;
        }

        let marked = {
            let root: &Node<'a> = root;
            let local_registry;
            let class_registry = match self.class_registry.as_deref() {
                Some(class_registry) => class_registry,
                None => {
                    let mut built = Registry::new();
                    built.collect(root);
                    local_registry = built;
                    &local_registry
                }
            };

            // a function sharing the file is seen even without the project-wide sets
            let mut local = ReflectionWriteCollector::new();
            local.collect(root);
            let marker = Marker {
                class_registry,
                reflected_properties: &self.reflected_properties,
                hydrated_classes: &self.hydrated_classes,
                references: ReferenceSites {
                    functions: self
                        .by_reference_functions
                        .union(local.by_reference_function_names())
                        .cloned()
                        .collect(),
                    arguments: references::by_reference_arguments(root, context, self.collector.as_deref()),
                },
            };

            let mut marked = HashSet::new();
            inspect(root, &mut |node| {
                if let Node::StmtClass(class) = node {
                    marker.mark(node, class, &mut marked);
                }
                true
            });
            marked
        };
        if marked.is_empty() {
            return false;
        }

        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            if !marked.contains(&node_id(node)) {
                return true;
            }
            match node {
                Node::StmtPropertyList(property_list) => {
                    push_readonly(arena, &mut property_list.modifiers);
                    if let Some(carrier) = docblock::property_leading_token_mut(property_list) {
                        drop_readonly_tag(arena, carrier);
                    }
                }
                Node::Parameter(parameter) => {
                    push_readonly(arena, &mut parameter.modifiers);
                    if let Some(carrier) = parameter_leading_token_mut(parameter) {
                        drop_readonly_tag(arena, carrier);
                    }
                }
                _ => {}
            }
            true
        });
        true
    }
}

/// Decides, class by class, which property lists and promoted parameters
/// become readonly.
struct Marker<'r> {
    class_registry: &'r Registry,
    reflected_properties: &'r ReflectedProperties,
    hydrated_classes: &'r HashSet<String>,
    references: ReferenceSites,
}

impl Marker<'_> {
    /// Adds the addresses of the class's eligible property lists and promoted
    /// parameters to marked.
    fn mark(&self, node: &Node<'_>, class: &StmtClass<'_>, marked: &mut HashSet<usize>) {
        // PHP rejects a redundant readonly modifier on a property of a readonly class
        if has_modifier(class.modifiers.as_deref(), "readonly") {
            return;
        }
        // Doctrine hydrates mapped classes through reflection after construction
        if doctrine::is_mapped(class) {
            return;
        }
        let Some((constructor_node, constructor)) = sole_constructor(class) else {
            return;
        };
        let class_fqn = attributes_resolved_name(&class.attributes);
        // a serializer writes the properties of the class it hydrates, inherited ones included
        if class_fqn.is_some_and(|class_fqn| {
            self.hydrated_classes
                .iter()
                .any(|hydrated| self.class_registry.is_subtype_of(hydrated, class_fqn))
        }) {
            return;
        }
        // a used trait out of view may declare a same-named non-readonly property
        if class_fqn.is_some_and(|class_fqn| self.class_registry.uses_unresolved_trait(class_fqn)) {
            return;
        }

        // as in Rector, a used trait may write any property
        if class
            .stmts
            .iter()
            .flatten()
            .any(|statement| matches!(statement, Node::StmtTraitUse(_)))
        {
            return;
        }

        let class_methods = methods_by_name(class);
        let class_writes = scan_writes(node, &class_methods, &self.references);
        if class_writes.dynamic {
            return;
        }
        let constructor_writes = scan_writes(constructor_node, &class_methods, &self.references);
        let always_assigned = always_assigned_names(constructor);
        let narrowed = narrowing::narrowed_names(node, constructor);
        let nested_writes = scan_nested_scopes(node, &class_methods, &self.references);
        let indexed = indexed_properties(node);
        let api_params = api_tagged_params(constructor);

        let mut eligible = std::vec::Vec::new();
        for statement in class.stmts.iter().flatten() {
            let Node::StmtPropertyList(property_list) = statement else {
                continue;
            };
            if has_modifier(property_list.modifiers.as_deref(), "readonly")
                || !is_markable_property(property_list)
                || has_api_tag(property_list)
            {
                continue;
            }
            let names = declared_names(property_list);
            let eligible_names = !names.is_empty()
                && !names
                    .iter()
                    .any(|name| self.reflected_properties.writes(class_fqn, name))
                && names.iter().all(|name| {
                    !nested_writes.contains(*name)
                        && !indexed.contains(*name)
                        && count(&class_writes.total, name) == 1
                        && count(&constructor_writes.plain_this_assign, name) == 1
                        && always_assigned.contains(*name)
                        && !narrowed.contains(*name)
                });
            if eligible_names {
                eligible.push(node_id(statement));
            }
        }

        // a promoted parameter is written by the promotion itself, so any further write rules it out
        for parameter_node in constructor.params.iter().flatten() {
            let Node::Parameter(parameter) = parameter_node else {
                continue;
            };
            if parameter
                .modifiers
                .as_ref()
                .is_none_or(|modifiers| modifiers.is_empty())
                || has_modifier(parameter.modifiers.as_deref(), "readonly")
                || !is_markable_parameter(parameter)
            {
                continue;
            }
            let Some(name) = variable_name(parameter.var.as_ref()) else {
                continue;
            };
            if api_params.contains(name)
                || self.reflected_properties.writes(class_fqn, name)
                || count(&class_writes.total, name) > 0
                || nested_writes.contains(name)
                || indexed.contains(name)
            {
                continue;
            }
            eligible.push(node_id(parameter_node));
        }

        marked.extend(eligible);
    }
}

/// The properties the class indexes as `$this->name[...]`, read or written: Rector counts any such fetch as a
/// change.
fn indexed_properties<'a>(class: &Node<'a>) -> HashSet<&'a str> {
    let mut names = HashSet::new();
    inspect(class, &mut |node| {
        if let Node::ExprArrayDimFetch(fetch) = node
            && let Some(name) = this_property_name(fetch.var.as_ref())
        {
            names.insert(name);
        }
        true
    });
    names
}

fn count(counts: &HashMap<String, usize>, name: &str) -> usize {
    counts.get(name).copied().unwrap_or_default()
}

/// The class's first `__construct`, with its node.
fn sole_constructor<'t, 'a>(class: &'t StmtClass<'a>) -> Option<(&'t Node<'a>, &'t StmtClassMethod<'a>)> {
    class.stmts.iter().flatten().find_map(|statement| match statement {
        Node::StmtClassMethod(method)
            if identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("__construct")) =>
        {
            Some((statement, &**method))
        }
        _ => None,
    })
}

/// The properties a top-level constructor statement assigns as `$this->name = …`,
/// chained assigns included; one written only in a branch may stay uninitialized.
fn always_assigned_names<'a>(constructor: &StmtClassMethod<'a>) -> HashSet<&'a str> {
    let mut names = HashSet::new();
    let Some(Node::StmtStmtList(body)) = &constructor.stmt else {
        return names;
    };
    for statement in body.stmts.iter().flatten() {
        let Node::StmtExpression(expression) = statement else {
            continue;
        };
        let mut current = expression.expr.as_ref();
        while let Some(Node::ExprAssign(assign)) = current {
            if let Some(Node::ExprPropertyFetch(fetch)) = assign.var.as_ref()
                && variable_name(fetch.var.as_ref()) == Some("this")
                && let Some(name) = identifier_name(fetch.prop.as_ref())
            {
                names.insert(name);
            }
            current = assign.expr.as_ref();
        }
    }
    names
}

/// The class's methods by lower-cased name.
fn methods_by_name<'t, 'a>(class: &'t StmtClass<'a>) -> ClassMethods<'t, 'a> {
    let mut methods = HashMap::new();
    for statement in class.stmts.iter().flatten() {
        if let Node::StmtClassMethod(method) = statement
            && let Some(name) = identifier_name(method.name.as_ref())
        {
            methods.insert(name.to_lowercase(), &**method);
        }
    }
    methods
}

/// Whether a property list may carry `readonly`: private, typed, not static,
/// without hooks and with no default on any name.
fn is_markable_property(node: &StmtPropertyList<'_>) -> bool {
    if node.r#type.is_none() || node.hooks.is_some() {
        return false;
    }
    let modifiers = node.modifiers.as_deref();
    if !has_modifier(modifiers, "private") || has_modifier(modifiers, "static") || has_modifier(modifiers, "readonly") {
        return false;
    }
    let props = node.props.as_deref().unwrap_or_default();
    props
        .iter()
        .all(|property| matches!(property, Node::StmtProperty(declared) if declared.expr.is_none()))
        && !props.is_empty()
}

/// Whether a promoted parameter may carry `readonly`: private, typed, not
/// variadic, not by reference and without hooks.
fn is_markable_parameter(node: &Parameter<'_>) -> bool {
    if node.r#type.is_none() || node.variadic_tkn.is_some() || node.ampersand_tkn.is_some() || node.hooks.is_some() {
        return false;
    }
    has_modifier(node.modifiers.as_deref(), "private") && !has_modifier(node.modifiers.as_deref(), "readonly")
}

/// The names a property list declares, without `$`; empty when one is unreadable.
fn declared_names<'a>(node: &StmtPropertyList<'a>) -> std::vec::Vec<&'a str> {
    let mut names = std::vec::Vec::new();
    for property in node.props.iter().flatten() {
        let Node::StmtProperty(declared) = property else {
            return std::vec::Vec::new();
        };
        let Some(name) = variable_name(declared.var.as_ref()) else {
            return std::vec::Vec::new();
        };
        names.push(name);
    }
    names
}

/// Whether a property's docblock carries `@api`.
fn has_api_tag(property_list: &StmtPropertyList<'_>) -> bool {
    docblock::doc_comment(docblock::property_leading_token(property_list)).is_some_and(|(_, doc)| doc.contains("@api"))
}

/// The constructor parameters whose `@param` description mentions `@api`.
fn api_tagged_params(constructor: &StmtClassMethod<'_>) -> HashSet<String> {
    let Some((_, doc)) = docblock::doc_comment(docblock::leading_token(constructor)) else {
        return HashSet::new();
    };
    docblock::parse(doc)
        .params
        .into_iter()
        .filter(|param| param.description.contains("@api"))
        .map(|param| param.name.strip_prefix('$').unwrap_or(&param.name).to_string())
        .collect()
}

/// The name of a variable without its `$`.
fn variable_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::ExprVariable(variable)) = node else {
        return None;
    };
    let name = identifier_name(variable.name.as_ref())?;
    Some(name.strip_prefix('$').unwrap_or(name))
}

/// Whether a property fetch reads off `$this`.
fn is_this_fetch(node: &Node<'_>) -> bool {
    matches!(node, Node::ExprPropertyFetch(fetch) if variable_name(fetch.var.as_ref()) == Some("this"))
}

/// Appends `readonly`, carrying the space separating it from the modifier before.
fn push_readonly<'a>(arena: &'a Arena, modifiers: &mut Option<Vec<'a, Node<'a>>>) {
    let mut modifier = identifier(arena, TokenId::T_READONLY, "readonly");
    if let Node::Identifier(readonly) = &mut modifier
        && let Some(token) = readonly.identifier_tkn.as_mut()
    {
        *token = tokens::with_trivia(arena, token, tokens::whitespace(arena, " "));
    }
    modifiers.get_or_insert_with(|| Vec::new_in(arena)).push(modifier);
}

/// The token carrying a promoted parameter's docblock, as a slot.
fn parameter_leading_token_mut<'t, 'a>(node: &'t mut Parameter<'a>) -> Option<&'t mut &'a Token<'a>> {
    if node.attr_groups.as_ref().is_some_and(|groups| !groups.is_empty()) {
        return None;
    }
    match node.modifiers.as_deref_mut()?.first_mut()? {
        Node::Identifier(identifier) => identifier.identifier_tkn.as_mut(),
        _ => None,
    }
}

/// Removes bare `@readonly` lines from the docblock on the carrier, the whole
/// docblock when nothing else is left. A tag with a description is kept.
fn drop_readonly_tag<'a>(arena: &'a Arena, carrier: &mut &'a Token<'a>) {
    let Some((doc_index, doc)) = docblock::doc_comment(Some(carrier)) else {
        return;
    };
    let lines: std::vec::Vec<&str> = doc.split('\n').collect();
    let kept: std::vec::Vec<&str> = lines
        .iter()
        .copied()
        .filter(|line| !is_bare_readonly_line(line))
        .collect();
    if kept.len() == lines.len() {
        return;
    }
    docblock::update(arena, carrier, doc_index, &docblock::tidy(&kept.join("\n")));
}

/// Whether a docblock line holds the `@readonly` tag alone.
fn is_bare_readonly_line(line: &str) -> bool {
    let content = line.trim();
    let content = content.strip_prefix("/**").unwrap_or(content);
    let content = content.strip_suffix("*/").unwrap_or(content);
    content.trim_start_matches(['*', ' ']).trim() == "@readonly"
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::version::Version;

    use super::{AddReadonlyPrivateProperty, ReflectionWriteCollector};
    use crate::readonly_class::ReadonlyClass;
    use rustor_base::classresolver::Registry;
    use rustor_base::rector::Rule;
    use rustor_base::testing::{assert_rule, with_root};

    fn check(source: &str, expected: &str) {
        assert_rule(&AddReadonlyPrivateProperty::default(), source, expected);
    }

    /// The registry of the sources, names resolved.
    fn registry(sources: &[&str]) -> Arc<Registry> {
        let mut registry = Registry::new();
        for source in sources {
            with_root(source, |_, root| registry.collect(root));
        }
        Arc::new(registry)
    }

    /// The collector of the source, names resolved.
    fn collected(source: &str) -> ReflectionWriteCollector {
        let mut collector = ReflectionWriteCollector::new();
        with_root(source, |_, root| collector.collect(root));
        collector
    }

    #[test]
    fn marks_a_property_the_constructor_alone_assigns() {
        check(
            r#"<?php
class Repository
{
    private string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#,
            r#"<?php
class Repository
{
    private readonly string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#,
        );
    }

    #[test]
    fn skips_a_property_assigned_only_in_a_branch() {
        let source = r#"<?php
class ThumbAlbumResource
{
    private Carbon $created_at_carbon;

    public function __construct(AbstractAlbum $data)
    {
        if ($data instanceof BaseSmartAlbum) {
            $policy = AlbumProtectionPolicy::ofSmartAlbum($data);
        } else {
            $this->created_at_carbon = $data->created_at;
        }
    }
}"#;
        check(source, source);
    }

    #[test]
    fn marks_properties_of_a_chained_assign() {
        check(
            r#"<?php
class Repository
{
    private string $name;
    private string $alias;

    public function __construct(string $name)
    {
        $this->name = $this->alias = $name;
    }
}"#,
            r#"<?php
class Repository
{
    private readonly string $name;
    private readonly string $alias;

    public function __construct(string $name)
    {
        $this->name = $this->alias = $name;
    }
}"#,
        );
    }

    #[test]
    fn marks_a_promoted_parameter() {
        check(
            r#"<?php
class Repository
{
    public function __construct(private LoggerInterface $logger)
    {
    }
}"#,
            r#"<?php
class Repository
{
    public function __construct(private readonly LoggerInterface $logger)
    {
    }
}"#,
        );
    }

    #[test]
    fn marks_a_promoted_parameter_that_keeps_its_default() {
        check(
            r#"<?php
class Repository
{
    public function __construct(private int $limit = 10)
    {
    }
}"#,
            r#"<?php
class Repository
{
    public function __construct(private readonly int $limit = 10)
    {
    }
}"#,
        );
    }

    #[test]
    fn marks_a_nullable_property() {
        check(
            r#"<?php
class Repository
{
    private ?string $name;

    public function __construct(?string $name)
    {
        $this->name = $name;
    }
}"#,
            r#"<?php
class Repository
{
    private readonly ?string $name;

    public function __construct(?string $name)
    {
        $this->name = $name;
    }
}"#,
        );
    }

    #[test]
    fn leaves_an_untyped_property_untouched() {
        check(
            r#"<?php
class Repository
{
    private $name;

    public function __construct($name)
    {
        $this->name = $name;
    }
}"#,
            r#"<?php
class Repository
{
    private $name;

    public function __construct($name)
    {
        $this->name = $name;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_property_with_a_default_untouched() {
        check(
            r#"<?php
class Repository
{
    private string $name = 'default';

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#,
            r#"<?php
class Repository
{
    private string $name = 'default';

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_property_a_setter_writes_untouched() {
        check(
            r#"<?php
class Repository
{
    private string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }

    public function rename(string $name): void
    {
        $this->name = $name;
    }
}"#,
            r#"<?php
class Repository
{
    private string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }

    public function rename(string $name): void
    {
        $this->name = $name;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_property_a_method_assigns_an_array_to_untouched() {
        check(
            r#"<?php
class Mailer
{
    private array $errors;

    public function __construct(private string $name)
    {
    }

    public function clearErrors(): void
    {
        $this->errors = [];
    }
}"#,
            r#"<?php
class Mailer
{
    private array $errors;

    public function __construct(private readonly string $name)
    {
    }

    public function clearErrors(): void
    {
        $this->errors = [];
    }
}"#,
        );
    }

    #[test]
    fn skips_a_property_assigned_a_constant_value() {
        for value in [
            "-1",
            "0",
            "'en'",
            "false",
            "null",
            "self::CODE",
            "['a' => 1, 'b' => [-2]]",
            "__LINE__",
            "[...['a']]",
        ] {
            let source = r#"<?php
class Workbook
{
    private mixed $countryCode;

    public function __construct()
    {
        $this->countryCode = VALUE;
    }

    public function hasCountry(): bool
    {
        return $this->countryCode !== -1;
    }
}"#
            .replace("VALUE", value);
            check(&source, &source);
        }
    }

    #[test]
    fn marks_a_property_assigned_a_dynamic_value() {
        for value in [
            "['first' => $name]",
            "[self::CODE => 1]",
            "'a' . PHP_EOL",
            "- -1",
            "static::CODE",
            "\"a $name\"",
        ] {
            let source = r#"<?php
class Workbook
{
    private mixed $value;

    public function __construct(string $name)
    {
        $this->value = VALUE;
    }
}"#
            .replace("VALUE", value);
            check(&source, &source.replace("private mixed", "private readonly mixed"));
        }
    }

    #[test]
    fn skips_a_property_whose_assignment_phpstan_ignores() {
        for assignment in [
            "$this->settings = $settings; //* @phpstan-ignore assign.propertyType (unknown shape)",
            "// @phpstan-ignore assign.propertyType\n        $this->settings = $settings;",
            "/** @phpstan-ignore-next-line */\n        $this->settings = $settings;",
            "$this->settings = $settings; // @phpstan-ignore-line\n        $this->load();",
            "/**\n         * @phpstan-ignore assign.propertyType\n */ $this->settings = $settings;",
            "$this->settings = // @phpstan-ignore assign.propertyType\n            $settings;",
        ] {
            let source = r#"<?php
class PageSettings
{
    /** @var object{scale: int}&stdClass */
    private stdClass $settings;

    public function __construct(stdClass $settings)
    {
        ASSIGNMENT
    }
}"#
            .replace("ASSIGNMENT", assignment);
            check(&source, &source);
        }
    }

    #[test]
    fn marks_a_property_next_to_an_ignored_statement() {
        let source = r#"<?php
class PageSettings
{
    private stdClass $settings;

    public function __construct(stdClass $settings)
    {
        $settings->load(); // @phpstan-ignore method.notFound
        $this->settings = $settings;
        // @phpstan-ignore method.notFound
        $settings->reload();
    }
}"#;
        check(source, &source.replace("private stdClass", "private readonly stdClass"));
    }

    #[test]
    fn leaves_a_property_a_compound_assignment_writes_untouched() {
        check(
            r#"<?php
class Repository
{
    private string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
        $this->name .= '!';
    }
}"#,
            r#"<?php
class Repository
{
    private string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
        $this->name .= '!';
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_property_an_increment_writes_untouched() {
        check(
            r#"<?php
class Repository
{
    private int $hits;

    public function __construct()
    {
        $this->hits = 0;
    }

    public function bump(): void
    {
        $this->hits++;
    }
}"#,
            r#"<?php
class Repository
{
    private int $hits;

    public function __construct()
    {
        $this->hits = 0;
    }

    public function bump(): void
    {
        $this->hits++;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_property_written_through_an_element_untouched() {
        check(
            r#"<?php
class Repository
{
    private array $rows;

    public function __construct()
    {
        $this->rows = [];
    }

    public function add($row): void
    {
        $this->rows[] = $row;
    }
}"#,
            r#"<?php
class Repository
{
    private array $rows;

    public function __construct()
    {
        $this->rows = [];
    }

    public function add($row): void
    {
        $this->rows[] = $row;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_property_handed_to_a_by_reference_function_untouched() {
        check(
            r#"<?php
class Repository
{
    private array $rows;

    public function __construct(array $rows)
    {
        $this->rows = $rows;
    }

    public function order(): void
    {
        sort($this->rows);
    }
}"#,
            r#"<?php
class Repository
{
    private array $rows;

    public function __construct(array $rows)
    {
        $this->rows = $rows;
    }

    public function order(): void
    {
        sort($this->rows);
    }
}"#,
        );
    }

    #[test]
    fn marks_a_property_passed_by_value_to_a_native_function_taking_another_argument_by_reference() {
        check(
            r#"<?php
final class Address
{
    private string $address;
    private array $matches;

    public function __construct(string $address)
    {
        $this->address = $address;
        $this->matches = [];
    }

    public function isValid(): bool
    {
        return (bool) preg_match('/@/', $this->address, $this->matches);
    }
}"#,
            r#"<?php
final class Address
{
    private readonly string $address;
    private array $matches;

    public function __construct(string $address)
    {
        $this->address = $address;
        $this->matches = [];
    }

    public function isValid(): bool
    {
        return (bool) preg_match('/@/', $this->address, $this->matches);
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_property_a_by_reference_foreach_walks_untouched() {
        check(
            r#"<?php
class Repository
{
    private array $rows;

    public function __construct(array $rows)
    {
        $this->rows = $rows;
    }

    public function trim(): void
    {
        foreach ($this->rows as &$row) {
            $row = trim($row);
        }
    }
}"#,
            r#"<?php
class Repository
{
    private array $rows;

    public function __construct(array $rows)
    {
        $this->rows = $rows;
    }

    public function trim(): void
    {
        foreach ($this->rows as &$row) {
            $row = trim($row);
        }
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_property_unset_reaches_untouched() {
        check(
            r#"<?php
class Repository
{
    private string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }

    public function forget(): void
    {
        unset($this->name);
    }
}"#,
            r#"<?php
class Repository
{
    private string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }

    public function forget(): void
    {
        unset($this->name);
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_property_a_closure_writes_untouched() {
        check(
            r#"<?php
class Repository
{
    private string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }

    public function renamer(): callable
    {
        return function (string $next) {
            $this->name = $next;
        };
    }
}"#,
            r#"<?php
class Repository
{
    private string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }

    public function renamer(): callable
    {
        return function (string $next) {
            $this->name = $next;
        };
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_property_written_on_another_instance_untouched() {
        check(
            r#"<?php
class Repository
{
    private string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }

    public function withName(string $name): self
    {
        $clone = clone $this;
        $clone->name = $name;
        return $clone;
    }
}"#,
            r#"<?php
class Repository
{
    private string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }

    public function withName(string $name): self
    {
        $clone = clone $this;
        $clone->name = $name;
        return $clone;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_protected_property_untouched() {
        check(
            r#"<?php
class Repository
{
    protected string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#,
            r#"<?php
class Repository
{
    protected string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_public_property_untouched() {
        check(
            r#"<?php
class Repository
{
    public string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#,
            r#"<?php
class Repository
{
    public string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_static_property_untouched() {
        check(
            r#"<?php
class Repository
{
    private static string $name;

    public function __construct(string $name)
    {
        self::$name = $name;
    }
}"#,
            r#"<?php
class Repository
{
    private static string $name;

    public function __construct(string $name)
    {
        self::$name = $name;
    }
}"#,
        );
    }

    #[test]
    fn leaves_an_already_readonly_property_untouched() {
        check(
            r#"<?php
class Repository
{
    private readonly string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#,
            r#"<?php
class Repository
{
    private readonly string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_property_the_constructor_never_assigns_untouched() {
        check(
            r#"<?php
class Repository
{
    private string $name;

    public function __construct()
    {
    }
}"#,
            r#"<?php
class Repository
{
    private string $name;

    public function __construct()
    {
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_class_without_a_constructor_untouched() {
        check(
            r#"<?php
class Repository
{
    private string $name;
}"#,
            r#"<?php
class Repository
{
    private string $name;
}"#,
        );
    }

    #[test]
    fn leaves_a_class_writing_a_property_by_variable_name_untouched() {
        check(
            r#"<?php
class Repository
{
    private string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }

    public function set(string $key, $value): void
    {
        $this->$key = $value;
    }
}"#,
            r#"<?php
class Repository
{
    private string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }

    public function set(string $key, $value): void
    {
        $this->$key = $value;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_trait_untouched() {
        check(
            r#"<?php
trait Named
{
    private string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#,
            r#"<?php
trait Named
{
    private string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_readonly_class_untouched() {
        check(
            r#"<?php
readonly class Repository
{
    private string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#,
            r#"<?php
readonly class Repository
{
    private string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#,
        );
    }

    #[test]
    fn marks_several_properties_in_one_class() {
        check(
            r#"<?php
class Repository
{
    private string $name;
    private int $limit;

    public function __construct(string $name, int $limit)
    {
        $this->name = $name;
        $this->limit = $limit;
    }
}"#,
            r#"<?php
class Repository
{
    private readonly string $name;
    private readonly int $limit;

    public function __construct(string $name, int $limit)
    {
        $this->name = $name;
        $this->limit = $limit;
    }
}"#,
        );
    }

    #[test]
    fn marks_a_property_alongside_a_promoted_parameter() {
        check(
            r#"<?php
class Repository
{
    private string $name;

    public function __construct(string $name, private LoggerInterface $logger)
    {
        $this->name = $name;
    }
}"#,
            r#"<?php
class Repository
{
    private readonly string $name;

    public function __construct(string $name, private readonly LoggerInterface $logger)
    {
        $this->name = $name;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_property_a_used_trait_also_declares() {
        check(
            r#"<?php
trait HasName
{
    private string $name;
}
class Repository
{
    use HasName;

    private string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#,
            r#"<?php
trait HasName
{
    private string $name;
}
class Repository
{
    use HasName;

    private string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_promoted_parameter_a_used_trait_also_declares() {
        check(
            r#"<?php
trait HasRequest
{
    private Request $request;
}
class Notification
{
    use HasRequest;

    public function __construct(private Request $request)
    {
    }
}"#,
            r#"<?php
trait HasRequest
{
    private Request $request;
}
class Notification
{
    use HasRequest;

    public function __construct(private Request $request)
    {
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_class_using_a_trait_untouched() {
        let source = r#"<?php
trait HasLogger
{
    private LoggerInterface $logger;
}
class Repository
{
    use HasLogger;

    private string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#;
        check(source, source);
    }

    #[test]
    fn leaves_a_property_the_class_indexes_untouched() {
        check(
            r#"<?php
final class Tokens
{
    public function __construct(private array $tokens, private array $items)
    {
    }

    public function has(int $position): bool
    {
        return isset($this->tokens[$position]) && $this->items !== [];
    }
}"#,
            r#"<?php
final class Tokens
{
    public function __construct(private array $tokens, private readonly array $items)
    {
    }

    public function has(int $position): bool
    {
        return isset($this->tokens[$position]) && $this->items !== [];
    }
}"#,
        );
    }

    #[test]
    fn skips_a_property_tagged_api() {
        check(
            r#"<?php
class Repository
{
    /**
     * @api written by reflection in tests
     */
    private string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#,
            r#"<?php
class Repository
{
    /**
     * @api written by reflection in tests
     */
    private string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#,
        );
    }

    #[test]
    fn skips_a_promoted_parameter_whose_param_mentions_api() {
        check(
            r#"<?php
class Mailer
{
    /**
     * @param Transport $transport @api cannot be readonly as changed in tests via reflection
     */
    public function __construct(
        private Transport $transport,
        private Logger $logger,
    ) {
    }
}"#,
            r#"<?php
class Mailer
{
    /**
     * @param Transport $transport @api cannot be readonly as changed in tests via reflection
     */
    public function __construct(
        private Transport $transport,
        private readonly Logger $logger,
    ) {
    }
}"#,
        );
    }

    #[test]
    fn skips_a_property_passed_to_a_fully_qualified_by_reference_function() {
        check(
            r#"<?php
class Basket
{
    private array $fruits;

    public function __construct()
    {
        $this->fruits = ['banana', 'pear', 'apple'];
        \sort($this->fruits);
    }
}"#,
            r#"<?php
class Basket
{
    private array $fruits;

    public function __construct()
    {
        $this->fruits = ['banana', 'pear', 'apple'];
        \sort($this->fruits);
    }
}"#,
        );
    }

    #[test]
    fn skips_a_promoted_parameter_taken_by_reference() {
        check(
            r#"<?php
final class Index
{
    public function __construct(private array &$items)
    {
    }
}"#,
            r#"<?php
final class Index
{
    public function __construct(private array &$items)
    {
    }
}"#,
        );
    }

    #[test]
    fn skips_a_property_passed_to_an_own_method_by_reference() {
        check(
            r#"<?php
final class Collector
{
    public function __construct(
        private array $items,
    ) {
        $this->fill($this->items);
    }

    public function fill(array &$items): void
    {
    }
}"#,
            r#"<?php
final class Collector
{
    public function __construct(
        private array $items,
    ) {
        $this->fill($this->items);
    }

    public function fill(array &$items): void
    {
    }
}"#,
        );
    }

    #[test]
    fn marks_a_property_passed_to_an_own_method_by_value() {
        check(
            r#"<?php
class Collector
{
    public function __construct(
        private array $items,
    ) {
        $this->fill($this->items);
    }

    public function fill(array $items): void
    {
    }
}"#,
            r#"<?php
class Collector
{
    public function __construct(
        private readonly array $items,
    ) {
        $this->fill($this->items);
    }

    public function fill(array $items): void
    {
    }
}"#,
        );
    }

    #[test]
    fn marks_a_property_passed_to_a_method_whose_signature_is_out_of_view_as_rector_does() {
        check(
            r#"<?php
final class Installer
{
    public function __construct(
        private object $output
    ) {
    }

    public function prepare(): void
    {
        $installer = new PackageInstaller();
        $installer->install($this->output);
    }
}"#,
            r#"<?php
final class Installer
{
    public function __construct(
        private readonly object $output
    ) {
    }

    public function prepare(): void
    {
        $installer = new PackageInstaller();
        $installer->install($this->output);
    }
}"#,
        );
    }

    #[test]
    fn skips_a_property_bound_by_reference_to_a_statement() {
        check(
            r#"<?php
class UserQuery
{
    public function __construct(
        private int $id
    ) {
    }

    public function prepare(PDO $connection): void
    {
        $statement = $connection->prepare('SELECT * FROM users WHERE id = :id');
        $statement->bindParam('id', $this->id, PDO::PARAM_INT);
        $statement->execute();
    }
}"#,
            r#"<?php
class UserQuery
{
    public function __construct(
        private int $id
    ) {
    }

    public function prepare(PDO $connection): void
    {
        $statement = $connection->prepare('SELECT * FROM users WHERE id = :id');
        $statement->bindParam('id', $this->id, PDO::PARAM_INT);
        $statement->execute();
    }
}"#,
        );
    }

    #[test]
    fn skips_a_property_returned_by_reference() {
        check(
            r#"<?php
final class Lines
{
    public function __construct(
        private array $byLine = [],
    ) {
    }

    public function &getByLine(): array
    {
        return $this->byLine;
    }
}"#,
            r#"<?php
final class Lines
{
    public function __construct(
        private array $byLine = [],
    ) {
    }

    public function &getByLine(): array
    {
        return $this->byLine;
    }
}"#,
        );
    }

    #[test]
    fn skips_a_property_referenced_in_an_array_item() {
        let source = r#"<?php
final class Items
{
    public function __construct(private array $items)
    {
    }

    public function share(): array
    {
        return [&$this->items];
    }
}"#;
        check(source, source);
    }

    #[test]
    fn leaves_a_class_writing_a_property_by_variable_name_in_a_foreach_untouched() {
        let source = r#"<?php
final class Items
{
    private array $items;

    public function __construct(array $items)
    {
        $this->items = $items;
    }

    public function run(string $name, array $values): void
    {
        foreach ($values as $this->$name) {
        }
    }
}"#;
        check(source, source);
    }

    #[test]
    fn skips_a_property_passed_to_a_project_function_by_reference() {
        check(
            r#"<?php
function fill(array &$items): void
{
}

final class Collector
{
    public function __construct(private array $items)
    {
        fill($this->items);
    }
}"#,
            r#"<?php
function fill(array &$items): void
{
}

final class Collector
{
    public function __construct(private array $items)
    {
        fill($this->items);
    }
}"#,
        );
    }

    #[test]
    fn skips_a_property_a_used_trait_writes() {
        check(
            r#"<?php
final class Holder
{
    use WritableTrait;

    public function __construct(private stdClass $value)
    {
    }
}

trait WritableTrait
{
    public function setValue(stdClass $value): void
    {
        $this->value = $value;
    }
}"#,
            r#"<?php
final class Holder
{
    use WritableTrait;

    public function __construct(private stdClass $value)
    {
    }
}

trait WritableTrait
{
    public function setValue(stdClass $value): void
    {
        $this->value = $value;
    }
}"#,
        );
    }

    #[test]
    fn drops_a_bare_readonly_docblock_the_modifier_replaces() {
        check(
            r#"<?php
class User
{
    /**
     * @readonly
     */
    private string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#,
            r#"<?php
class User
{
    private readonly string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#,
        );
    }

    #[test]
    fn drops_a_one_line_readonly_docblock_on_a_promoted_parameter() {
        check(
            r#"<?php
class User
{
    public function __construct(
        /** @readonly */
        private string $name
    ) {
    }
}"#,
            r#"<?php
class User
{
    public function __construct(
        private readonly string $name
    ) {
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_readonly_tag_that_carries_a_description() {
        check(
            r#"<?php
class User
{
    /**
     * @readonly set once by the factory
     */
    private string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#,
            r#"<?php
class User
{
    /**
     * @readonly set once by the factory
     */
    private readonly string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#,
        );
    }

    #[test]
    fn drops_only_the_readonly_line_and_keeps_the_rest_of_the_docblock() {
        check(
            r#"<?php
class User
{
    /**
     * Display name.
     *
     * @readonly
     */
    private string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#,
            r#"<?php
class User
{
    /**
     * Display name.
     */
    private readonly string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#,
        );
    }

    #[test]
    fn skips_older_php() {
        let source = r#"<?php
class Repository
{
    private string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#;
        assert_rule(
            &AddReadonlyPrivateProperty::new(Some(Version::new(8, 0))),
            source,
            source,
        );
    }

    #[test]
    fn skips_property_declared_by_trait_in_another_file() {
        let trait_source = r#"<?php
trait HasName
{
    private string $name;
}"#;
        let class_source = r#"<?php
class Repository
{
    use HasName;

    private string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#;
        let rule = AddReadonlyPrivateProperty::with_registry(
            Some(Version::new(8, 1)),
            registry(&[trait_source, class_source]),
        );
        assert_rule(&rule, class_source, class_source);
    }

    #[test]
    fn skips_promoted_parameter_when_used_trait_is_unscanned() {
        let class_source = r#"<?php
class PageHitNotification
{
    use MessageRequestTrait;

    public function __construct(private Request $request)
    {
    }
}"#;
        let rule = AddReadonlyPrivateProperty::with_registry(Some(Version::new(8, 1)), registry(&[class_source]));
        assert_rule(&rule, class_source, class_source);
    }

    #[test]
    fn reflection_write_collector_records_lookup_names() {
        let collector = collected(
            r#"<?php
$a = $reflectionClass->getProperty('alpha');
$b = new \ReflectionProperty($object, 'beta');
$c = $other?->getProperty('gamma');
$d = new \ReflectionProperty(Config::class, 'delta');
$e = (new \ReflectionClass(Config::class))->getProperty('epsilon');"#,
        );
        let reflected = collector.reflected();
        for want in ["alpha", "beta", "gamma"] {
            assert!(reflected.writes(None, want), "{want} not recorded: {reflected:?}");
        }
        // a property of the class the call names, of no other
        for want in ["delta", "epsilon"] {
            assert!(
                reflected.writes(Some("Config"), want),
                "{want} not recorded: {reflected:?}"
            );
            assert!(
                !reflected.writes(Some("Other"), want),
                "{want} recorded for any class: {reflected:?}"
            );
        }
    }

    #[test]
    fn leaves_reflected_property_writable() {
        let source = r#"<?php
final class Config
{
    private string $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#;
        let collector = collected(r#"<?php $r = new \ReflectionProperty(Config::class, 'name');"#);
        let rule = AddReadonlyPrivateProperty::new(Some(Version::new(8, 1)))
            .with_reflected_properties(collector.reflected().clone());
        assert_rule(&rule, source, source);
    }

    #[test]
    fn keeps_property_reflected_without_a_class_name_writable() {
        let source = r#"<?php
final class Config
{
    public function __construct(private string $name)
    {
    }
}"#;
        for call in [
            "$r = new \\ReflectionProperty($object, 'name');",
            "$r = new \\ReflectionProperty(self::class, 'name');",
            "$r = $reflection->getProperty('name');",
            "(function () { $this->name = 'x'; })->call($object);",
        ] {
            let collector = collected(&format!("<?php {call}"));
            let rule = AddReadonlyPrivateProperty::new(Some(Version::new(8, 1)))
                .with_reflected_properties(collector.reflected().clone());
            assert_rule(&rule, source, source);
        }
    }

    #[test]
    fn skips_property_passed_to_by_reference_function_in_another_file() {
        let source = r#"<?php
final class Collector
{
    public function __construct(private array $items)
    {
        \App\fill($this->items);
    }
}"#;
        let collector = collected(r#"<?php namespace App; function fill(array &$items): void {}"#);
        let rule = AddReadonlyPrivateProperty::new(Some(Version::new(8, 1)))
            .with_by_reference_functions(collector.by_reference_function_names().clone());
        assert_rule(&rule, source, source);
    }

    #[test]
    fn skips_a_property_passed_to_a_by_reference_constructor_parameter() {
        let source = r#"<?php
final class AsyncContext
{
    public function __construct(ResponseInterface &$response)
    {
    }
}

final class AsyncResponse
{
    private ResponseInterface $response;

    public function __construct(ResponseInterface $response)
    {
        $this->response = $response;
    }

    private static function passthru(self $r): AsyncContext
    {
        return new AsyncContext($r->response);
    }
}"#;
        check(source, source);
    }

    #[test]
    fn reflection_write_collector_records_bound_closure_writes() {
        let collector = collected(
            r#"<?php
\Closure::bind(function () { $this->alpha = 'x'; }, $user, User::class)();
$alter = Closure::bind(static function (User $user) { $user->beta = 'x'; }, null, User::class);
(function () { $this->gamma = 'x'; })->bindTo($user, User::class);
(fn () => $this->delta = 'x')->call($user);"#,
        );
        let reflected = collector.reflected();
        for want in ["alpha", "beta", "gamma"] {
            assert!(
                reflected.writes(Some("User"), want),
                "{want} not recorded: {reflected:?}"
            );
            assert!(
                !reflected.writes(Some("Other"), want),
                "{want} recorded for any class: {reflected:?}"
            );
        }
        // call() binds the scope of the object, which is unknown here
        assert!(
            reflected.writes(Some("Other"), "delta"),
            "delta not recorded: {reflected:?}"
        );
    }

    #[test]
    fn leaves_a_property_a_bound_closure_writes_writable() {
        let source = r#"<?php
final class InMemoryUser
{
    public function __construct(
        private ?string $password,
    ) {
    }
}"#;
        let collector = collected(
            r#"<?php \Closure::bind(static function (InMemoryUser $user) { $user->password = 'changed!'; }, null, InMemoryUser::class);"#,
        );
        let rule = AddReadonlyPrivateProperty::new(Some(Version::new(8, 1)))
            .with_reflected_properties(collector.reflected().clone());
        assert_rule(&rule, source, source);
    }

    #[test]
    fn skips_the_parent_of_a_class_a_serializer_hydrates() {
        let source = r#"<?php
abstract class InheritedPrivatePropertyParent
{
    private \DateTimeImmutable $occurredOn;

    public function __construct()
    {
        $this->occurredOn = new \DateTimeImmutable();
    }
}

final class InheritedPrivatePropertyChild extends InheritedPrivatePropertyParent
{
}"#;
        let collector = collected(
            r#"<?php $serializer->denormalize(['occurredOn' => 'now'], InheritedPrivatePropertyChild::class);"#,
        );
        assert!(collector.hydrated_classes().contains("InheritedPrivatePropertyChild"));
        let rule = AddReadonlyPrivateProperty::with_registry(Some(Version::new(8, 1)), registry(&[source]))
            .with_hydrated_classes(collector.hydrated_classes().clone());
        assert_rule(&rule, source, source);
    }

    /// Parses the source as php_version, applies this rule, then ReadonlyClass to the result.
    fn check_with_readonly_class(php_version: Version, source: &str, expected: &str) {
        let arena = php_parser::ast::Arena::new();
        let config = php_parser::Config {
            version: Some(php_version),
        };
        let result = php_parser::parse(&arena, source.as_bytes(), config).expect("supported version");
        assert!(result.errors.is_empty(), "parse errors: {:?}", result.errors);
        let mut root = result.root.expect("root node");
        let context = rustor_base::rector::FileContext::new(&arena, &mut root);

        let before = rustor_base::testing::print(&root);
        let changed = AddReadonlyPrivateProperty::new(Some(php_version)).apply(&mut root, &context);
        assert!(
            changed || rustor_base::testing::print(&root) == before,
            "add-readonly-private-property changed the tree but returned false"
        );
        ReadonlyClass::with_version(Some(php_version)).apply(&mut root, &context);

        let actual = rustor_base::testing::print(&root);
        assert_eq!(actual, expected, "\nexpected:\n{expected}\n\ngot:\n{actual}");
    }

    #[test]
    fn with_readonly_class_collapses_a_final_class_whose_properties_are_all_eligible() {
        check_with_readonly_class(
            Version::new(8, 2),
            r#"<?php
final class Money
{
    private int $amount;

    private string $currency;

    public function __construct(int $amount, string $currency)
    {
        $this->amount = $amount;
        $this->currency = $currency;
    }
}"#,
            r#"<?php
final readonly class Money
{
    private int $amount;

    private string $currency;

    public function __construct(int $amount, string $currency)
    {
        $this->amount = $amount;
        $this->currency = $currency;
    }
}"#,
        );
    }

    #[test]
    fn with_readonly_class_keeps_a_non_final_class_with_no_subclass() {
        check_with_readonly_class(
            Version::new(8, 2),
            r#"<?php
class Money
{
    private int $amount;

    public function __construct(int $amount)
    {
        $this->amount = $amount;
    }
}"#,
            r#"<?php
class Money
{
    private readonly int $amount;

    public function __construct(int $amount)
    {
        $this->amount = $amount;
    }
}"#,
        );
    }

    #[test]
    fn with_readonly_class_collapses_a_class_of_only_promoted_parameters() {
        check_with_readonly_class(
            Version::new(8, 2),
            r#"<?php
final class Point
{
    public function __construct(private int $x, private int $y)
    {
    }
}"#,
            r#"<?php
final readonly class Point
{
    public function __construct(private int $x, private int $y)
    {
    }
}"#,
        );
    }

    #[test]
    fn with_readonly_class_collapses_a_class_whose_promoted_parameter_is_already_readonly_stripping_it() {
        check_with_readonly_class(
            Version::new(8, 2),
            r#"<?php
final class ConstraintMustHaveAttributeRule
{
    public function __construct(
        private readonly ReflectionProvider $reflectionProvider,
    ) {
    }
}"#,
            r#"<?php
final readonly class ConstraintMustHaveAttributeRule
{
    public function __construct(
        private ReflectionProvider $reflectionProvider,
    ) {
    }
}"#,
        );
    }

    #[test]
    fn with_readonly_class_collapses_a_class_whose_property_is_already_readonly_stripping_it() {
        check_with_readonly_class(
            Version::new(8, 2),
            r#"<?php
final class Money
{
    private readonly int $amount;

    public function __construct(int $amount)
    {
        $this->amount = $amount;
    }
}"#,
            r#"<?php
final readonly class Money
{
    private int $amount;

    public function __construct(int $amount)
    {
        $this->amount = $amount;
    }
}"#,
        );
    }

    #[test]
    fn with_readonly_class_collapses_a_class_mixing_an_already_readonly_and_a_newly_eligible_member() {
        check_with_readonly_class(
            Version::new(8, 2),
            r#"<?php
final class Point
{
    public function __construct(private readonly int $x, private int $y)
    {
    }
}"#,
            r#"<?php
final readonly class Point
{
    public function __construct(private int $x, private int $y)
    {
    }
}"#,
        );
    }

    #[test]
    fn with_readonly_class_leaves_an_already_readonly_member_untouched_when_the_class_cannot_collapse() {
        check_with_readonly_class(
            Version::new(8, 2),
            r#"<?php
final class Command extends BaseCommand
{
    public function __construct(private readonly int $id)
    {
    }
}"#,
            r#"<?php
final class Command extends BaseCommand
{
    public function __construct(private readonly int $id)
    {
    }
}"#,
        );
    }

    #[test]
    fn with_readonly_class_leaves_a_subclassed_class_marking_each_property() {
        check_with_readonly_class(
            Version::new(8, 2),
            r#"<?php
class Base
{
    private int $id;

    public function __construct(int $id)
    {
        $this->id = $id;
    }
}
class Child extends Base
{
}"#,
            r#"<?php
class Base
{
    private readonly int $id;

    public function __construct(int $id)
    {
        $this->id = $id;
    }
}
class Child extends Base
{
}"#,
        );
    }

    #[test]
    fn with_readonly_class_leaves_a_class_with_a_public_property_marking_each_private_one() {
        check_with_readonly_class(
            Version::new(8, 2),
            r#"<?php
final class Mixed
{
    private int $safe;

    public int $open;

    public function __construct(int $safe)
    {
        $this->safe = $safe;
    }
}"#,
            r#"<?php
final class Mixed
{
    private readonly int $safe;

    public int $open;

    public function __construct(int $safe)
    {
        $this->safe = $safe;
    }
}"#,
        );
    }

    #[test]
    fn with_readonly_class_leaves_a_final_class_that_extends_a_parent_marking_each_property() {
        check_with_readonly_class(
            Version::new(8, 2),
            r#"<?php
final class Command extends BaseCommand
{
    private int $id;

    public function __construct(int $id)
    {
        $this->id = $id;
    }
}"#,
            r#"<?php
final class Command extends BaseCommand
{
    private readonly int $id;

    public function __construct(int $id)
    {
        $this->id = $id;
    }
}"#,
        );
    }

    #[test]
    fn with_readonly_class_leaves_an_abstract_class_marking_each_property() {
        check_with_readonly_class(
            Version::new(8, 2),
            r#"<?php
abstract class Base
{
    private int $id;

    public function __construct(int $id)
    {
        $this->id = $id;
    }
}"#,
            r#"<?php
abstract class Base
{
    private readonly int $id;

    public function __construct(int $id)
    {
        $this->id = $id;
    }
}"#,
        );
    }

    #[test]
    fn with_readonly_class_marks_each_property_below_php_8_2() {
        check_with_readonly_class(
            Version::new(8, 1),
            r#"<?php
final class Money
{
    private int $amount;

    public function __construct(int $amount)
    {
        $this->amount = $amount;
    }
}"#,
            r#"<?php
final class Money
{
    private readonly int $amount;

    public function __construct(int $amount)
    {
        $this->amount = $amount;
    }
}"#,
        );
    }

    #[test]
    fn with_readonly_class_leaves_a_doctrine_entity_mapped_by_loadmetadata_untouched() {
        check_with_readonly_class(
            Version::new(8, 2),
            r#"<?php
final class Lead
{
    public function __construct(private int $id)
    {
    }

    public static function loadMetadata(ClassMetadata $metadata): void
    {
    }
}"#,
            r#"<?php
final class Lead
{
    public function __construct(private int $id)
    {
    }

    public static function loadMetadata(ClassMetadata $metadata): void
    {
    }
}"#,
        );
    }

    #[test]
    fn with_readonly_class_leaves_a_doctrine_entity_marked_by_attribute_untouched() {
        check_with_readonly_class(
            Version::new(8, 2),
            r#"<?php
#[ORM\Entity]
final class Lead
{
    public function __construct(private int $id)
    {
    }
}"#,
            r#"<?php
#[ORM\Entity]
final class Lead
{
    public function __construct(private int $id)
    {
    }
}"#,
        );
    }

    #[test]
    fn with_readonly_class_leaves_a_doctrine_entity_marked_by_annotation_untouched() {
        check_with_readonly_class(
            Version::new(8, 2),
            r#"<?php
/**
 * @ORM\Entity
 */
class Lead
{
    public function __construct(private int $id)
    {
    }
}"#,
            r#"<?php
/**
 * @ORM\Entity
 */
class Lead
{
    public function __construct(private int $id)
    {
    }
}"#,
        );
    }

    #[test]
    fn with_readonly_class_leaves_a_class_with_a_hooked_promoted_parameter_alone_since_php_rejects_a_readonly_hooked_property()
     {
        check_with_readonly_class(
            Version::new(8, 4),
            r#"<?php
final class Settings
{
    public function __construct(private string $name {
        get {
            return $this->name;
        }
    })
    {
    }
}"#,
            r#"<?php
final class Settings
{
    public function __construct(private string $name {
        get {
            return $this->name;
        }
    })
    {
    }
}"#,
        );
    }

    #[test]
    fn with_readonly_class_leaves_a_hooked_declared_property_alone_since_php_rejects_a_readonly_hooked_property() {
        check_with_readonly_class(
            Version::new(8, 4),
            r#"<?php
final class Settings
{
    private string $name {
        get {
            return strtoupper($this->name);
        }
    }

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#,
            r#"<?php
final class Settings
{
    private string $name {
        get {
            return strtoupper($this->name);
        }
    }

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#,
        );
    }
}
