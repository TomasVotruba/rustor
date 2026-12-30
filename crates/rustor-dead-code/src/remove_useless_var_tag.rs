//! Drops a bare `@var` tag restating the native type of a property or class
//! constant, or the class of a `new` or same-file `self` factory assigned to a
//! variable. With the class hierarchy it also drops a tag naming a parent of
//! the native class, or a class of the file's namespace nothing declares.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Arena, Node, StmtNamespace};
use php_parser::token::Token;
use php_parser::visitor::leading::leading_token_mut;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::{self, TagLine};
use rustor_base::rule::internal::docclass::{self, Imports};
use rustor_base::rule::internal::nodeutil::text;
use rustor_base::rule::internal::nodewalk::{comment_text, inspect_mut, leading_token, token_text};
use rustor_base::rule::internal::propertyinit::has_modifier;

/// Removes `@var` tags the native type already says.
#[derive(Default)]
pub struct RemoveUselessVarTag {
    class_registry: Option<Arc<Registry>>,
}

impl RemoveUselessVarTag {
    pub fn new() -> Self {
        RemoveUselessVarTag::default()
    }

    /// Reads class hierarchies and known classes from the scanned files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        RemoveUselessVarTag {
            class_registry: Some(class_registry),
        }
    }
}

/// What the hierarchy-aware checks read about the file.
struct HierarchyContext<'r> {
    registry: &'r Registry,
    imports: Imports,
    templates: HashSet<String>,
}

impl Rule for RemoveUselessVarTag {
    fn name(&self) -> &'static str {
        "remove-useless-var-tag"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["@var"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let self_factories = collect_self_factories(root);
        let imports = docclass::collect(root);
        let hierarchy = self.class_registry.as_deref().map(|registry| HierarchyContext {
            registry,
            imports: docclass::collect(root),
            templates: template_names(root),
        });
        let mut namespace = String::new();
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtNamespace(statement) = node {
                namespace = namespace_name(statement);
            }
            let Some(tag) = single_var_tag(node) else {
                return true;
            };
            if is_prunable(node, &tag, hierarchy.as_ref(), &imports, &self_factories, &namespace) {
                remove_var_tag(arena, leading_token_mut(node));
                changed = true;
            }
            true
        });
        changed
    }
}

/// Drops the `@var` tag, printing a multi-line docblock as Rector does.
fn remove_var_tag<'a>(arena: &'a Arena, carrier: Option<&mut &'a Token<'a>>) {
    let Some(carrier) = carrier else {
        return;
    };
    if let Some((doc_index, comment)) = docblock::doc_comment(Some(*carrier)) {
        let removed: HashSet<usize> = comment
            .split('\n')
            .enumerate()
            .filter(|(_, line)| docblock::parse_tag_line(line).is_some_and(|tag| tag.name == "@var"))
            .map(|(index, _)| index)
            .collect();
        if let Some(new_value) = docblock::rector_remove_lines(comment, &removed) {
            docblock::update(arena, carrier, doc_index, &new_value);
            return;
        }
    }
    docblock::remove_tags(arena, Some(carrier), |tag| tag.name == "@var");
}

/// Whether the node's `@var` tag is bare, names a variable the node accepts and
/// adds nothing to the type the node already states.
fn is_prunable(
    node: &Node<'_>,
    tag: &TagLine,
    hierarchy: Option<&HierarchyContext<'_>>,
    imports: &Imports,
    self_factories: &HashSet<String>,
    namespace: &str,
) -> bool {
    if !tag.description.is_empty() || tag.r#type.is_empty() {
        return false;
    }
    let documented_type = tag.r#type.as_str();
    match node {
        Node::StmtPropertyList(property_list) => {
            let Some(native) = property_list.r#type.as_ref() else {
                return false;
            };
            let [Node::StmtProperty(property)] = property_list.props.as_deref().unwrap_or_default() else {
                return false;
            };
            let property_name = property.var.as_ref().map(token_text).unwrap_or_default();
            let native_type = docblock::type_to_string(native);
            (tag.variable.is_empty() || tag.variable == property_name)
                && (restates_native_type(documented_type, &native_type)
                    || restates_resolved_type(documented_type, &native_type, imports)
                    || hierarchy.is_some_and(|hierarchy| is_needless_class(hierarchy, documented_type, native)))
        }
        Node::StmtClassConstList(constant_list) => {
            let Some(native) = constant_list.r#type.as_ref() else {
                return false;
            };
            tag.variable.is_empty() && restates_native_type(documented_type, &docblock::type_to_string(native))
        }
        Node::StmtExpression(statement) => {
            let Some(Node::ExprAssign(assign)) = statement.expr.as_ref() else {
                return false;
            };
            let Some(variable @ Node::ExprVariable(expr_variable)) = assign.var.as_ref() else {
                return false;
            };
            if !matches!(expr_variable.name, Some(Node::Identifier(_))) {
                return false;
            }
            let Some(expr) = assign.expr.as_ref() else {
                return false;
            };
            let assigned_class = match self_factory_class(expr, self_factories, namespace) {
                Some(class_name) => class_name,
                None => match expr {
                    Node::ExprNew(new) => match new.class.as_ref() {
                        Some(class @ (Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_))) => {
                            token_text(class)
                        }
                        _ => return false,
                    },
                    _ => return false,
                },
            };
            (tag.variable.is_empty() || tag.variable == token_text(variable))
                && restates_native_type(documented_type, &assigned_class)
        }
        _ => false,
    }
}

/// The docblock's `@var` tag, when it holds exactly one.
fn single_var_tag(node: &Node<'_>) -> Option<TagLine> {
    if !matches!(
        node,
        Node::StmtPropertyList(_) | Node::StmtClassConstList(_) | Node::StmtExpression(_)
    ) {
        return None;
    }
    let (_, comment) = docblock::doc_comment(leading_token(node))?;
    if docblock::count_tags(comment, "@var") != 1 {
        return None;
    }
    comment
        .split('\n')
        .filter_map(docblock::parse_tag_line)
        .find(|tag| tag.name == "@var")
}

/// Indexes the static methods returning `self` that the file's top-level
/// classes declare, keyed by lowercased namespace, class and method.
fn collect_self_factories(root: &Node<'_>) -> HashSet<String> {
    let mut self_factories = HashSet::new();
    if let Node::Root(file) = root {
        collect_into(
            file.stmts.as_deref().unwrap_or_default(),
            String::new(),
            &mut self_factories,
        );
    }
    self_factories
}

fn collect_into(statements: &[Node<'_>], mut namespace: String, self_factories: &mut HashSet<String>) {
    for statement in statements {
        match statement {
            Node::StmtNamespace(statement) => {
                namespace = namespace_name(statement);
                collect_into(
                    statement.stmts.as_deref().unwrap_or_default(),
                    namespace.clone(),
                    self_factories,
                );
            }
            Node::StmtClass(class) => {
                let Some(Node::Identifier(class_name)) = class.name.as_ref() else {
                    continue;
                };
                for member in class.stmts.iter().flatten() {
                    let Node::StmtClassMethod(method) = member else {
                        continue;
                    };
                    if !has_modifier(method.modifiers.as_deref(), "static")
                        || !method
                            .return_type
                            .as_ref()
                            .is_some_and(|return_type| token_text(return_type).eq_ignore_ascii_case("self"))
                    {
                        continue;
                    }
                    if let Some(Node::Identifier(method_name)) = method.name.as_ref() {
                        self_factories.insert(factory_key(&namespace, text(class_name.value), text(method_name.value)));
                    }
                }
            }
            _ => {}
        }
    }
}

fn factory_key(namespace: &str, class_name: &str, method_name: &str) -> String {
    format!("{namespace}\\{class_name}::{method_name}").to_lowercase()
}

fn namespace_name(node: &StmtNamespace<'_>) -> String {
    node.name
        .as_ref()
        .map(|name| token_text(name).trim().to_string())
        .unwrap_or_default()
}

/// The class name of `Foo::create()` when the file declares Foo in the current
/// namespace with a static `create(): self`.
fn self_factory_class(expression: &Node<'_>, self_factories: &HashSet<String>, namespace: &str) -> Option<String> {
    let Node::ExprStaticCall(call) = expression else {
        return None;
    };
    let Some(class_name @ Node::Name(name)) = call.class.as_ref() else {
        return None;
    };
    if name.parts.as_ref().is_none_or(|parts| parts.len() != 1) {
        return None;
    }
    let Some(Node::Identifier(method_name)) = call.call.as_ref() else {
        return None;
    };
    let written = token_text(class_name).trim().to_string();
    self_factories
        .contains(&factory_key(namespace, &written, text(method_name.value)))
        .then_some(written)
}

/// Whether a documented single class adds nothing to a property's native type:
/// the native class extends or implements it, or no known class carries its
/// name.
fn is_needless_class(hierarchy: &HierarchyContext<'_>, documented_type: &str, native: &Node<'_>) -> bool {
    let Some(documented_class) = hierarchy.imports.resolve(documented_type) else {
        return false;
    };
    if is_reserved_type_name(&documented_class) {
        return false;
    }
    // an unqualified name nothing imports points into the file's own namespace,
    // whose classes the run scans
    if !documented_type.contains('\\')
        && !hierarchy.templates.contains(&documented_type.to_lowercase())
        && documented_class.contains('\\')
        && !hierarchy.imports.known_in(&documented_class, Some(hierarchy.registry))
    {
        return true;
    }
    if !matches!(
        native,
        Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_)
    ) {
        return false;
    }
    let Some(native_class) = resolved_name(native) else {
        return false;
    };
    !native_class.eq_ignore_ascii_case(&documented_class)
        && hierarchy.registry.is_subtype_of(native_class, &documented_class)
}

/// The lowercased template type names the file's docblocks declare with a
/// `@template` tag or one of its variants.
fn template_names(root: &Node<'_>) -> HashSet<String> {
    let comments = comment_text(root);
    let bytes = comments.as_bytes();
    let mut names = HashSet::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'@' {
            index += 1;
            continue;
        }
        let tag_start = index + 1;
        let mut end = tag_start;
        while end < bytes.len() && (bytes[end].is_ascii_lowercase() || bytes[end] == b'-') {
            end += 1;
        }
        let mut name_start = end;
        while name_start < bytes.len() && matches!(bytes[name_start], b' ' | b'\t' | b'\n' | b'\r' | b'\x0c') {
            name_start += 1;
        }
        let mut name_end = name_start;
        if name_end < bytes.len() && (bytes[name_end].is_ascii_alphabetic() || bytes[name_end] == b'_') {
            name_end += 1;
            while name_end < bytes.len() && (bytes[name_end].is_ascii_alphanumeric() || bytes[name_end] == b'_') {
                name_end += 1;
            }
        }
        if comments[tag_start..end].contains("template") && name_start > end && name_end > name_start {
            names.insert(comments[name_start..name_end].to_lowercase());
            index = name_end;
        } else {
            index += 1;
        }
    }
    names
}

/// Whether a resolved docblock name is a type keyword rather than a class,
/// `Foo\int` resolved from a plain `int` included.
fn is_reserved_type_name(name: &str) -> bool {
    let short = name.rsplit_once('\\').map_or(name, |(_, short)| short).to_lowercase();
    matches!(
        short.as_str(),
        "self"
            | "static"
            | "this"
            | "parent"
            | "object"
            | "mixed"
            | "callable"
            | "iterable"
            | "array"
            | "string"
            | "int"
            | "integer"
            | "float"
            | "double"
            | "bool"
            | "boolean"
            | "null"
            | "void"
            | "never"
            | "resource"
            | "true"
            | "false"
            | "scalar"
            | "number"
            | "numeric"
    )
}

/// Whether a documented type spells the native type's union members, up to a
/// `null` only one of them has.
fn restates_native_type(documented_type: &str, native_type: &str) -> bool {
    if documented_type.is_empty() {
        return false;
    }
    let documented = docblock::doc_type_members(documented_type);
    let mut native = docblock::type_members(native_type);
    if documented.iter().any(|member| member == "bool") {
        native = widen_to_bool(native);
    }
    if documented == native {
        return true;
    }
    if native.iter().any(|member| member == "mixed") {
        return false;
    }
    without_null(documented) == without_null(native)
}

fn without_null(members: Vec<String>) -> Vec<String> {
    members.into_iter().filter(|member| member != "null").collect()
}

/// Like [`restates_native_type`], with class names resolved through the file's
/// imports and namespace, so `\App\Foo` restates an imported `Foo`.
fn restates_resolved_type(documented_type: &str, native_type: &str, imports: &Imports) -> bool {
    match (qualified(documented_type, imports), qualified(native_type, imports)) {
        (Some(documented), Some(native)) => restates_native_type(&documented, &native),
        _ => false,
    }
}

/// The type with each class member fully qualified. None when a member is
/// neither a keyword nor a resolvable class name.
fn qualified(type_text: &str, imports: &Imports) -> Option<String> {
    let joined: String = type_text.split_whitespace().collect();
    let (bare, nullable) = match joined.strip_prefix('?') {
        Some(bare) => (bare, true),
        None => (joined.as_str(), false),
    };
    let mut members = Vec::new();
    for member in bare.split('|') {
        if is_reserved_type_name(member) || member.eq_ignore_ascii_case("null") {
            members.push(member.to_string());
        } else {
            members.push(format!("\\{}", imports.resolve(member)?));
        }
    }
    if nullable {
        members.push("null".to_string());
    }
    Some(members.join("|"))
}

/// Reads a native `false` or `true` member as `bool`.
fn widen_to_bool(members: Vec<String>) -> Vec<String> {
    let mut widened: Vec<String> = members
        .into_iter()
        .map(|member| {
            if member == "false" || member == "true" {
                "bool".to_string()
            } else {
                member
            }
        })
        .collect();
    widened.sort();
    widened.dedup();
    widened
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{assert_rule, with_root};

    #[test]
    fn removes_a_tag_of_a_scalar_alias() {
        let source = |tags: [&str; 4]| {
            format!(
                "<?php\nclass Limits\n{{\n{}    protected bool $strict = false;\n{}    protected ?int $limit = null;\n{}    protected float $ratio = 0.5;\n{}    protected bool $other = false;\n}}\n",
                tags[0], tags[1], tags[2], tags[3]
            )
        };
        let kept = "    /** @var integer */\n";
        assert_rule(
            &RemoveUselessVarTag::new(),
            &source([
                "    /** @var boolean */\n",
                "    /** @var integer|null */\n",
                "    /** @var double */\n",
                kept,
            ]),
            &source(["", "", "", kept]),
        );
    }

    #[test]
    fn removes_a_tag_naming_the_native_class_through_imports_or_namespace() {
        assert_rule(
            &RemoveUselessVarTag::new(),
            r##"<?php
namespace App\Cache;

use Illuminate\Support\Collection;

class MemoizedTaggedCache
{
    /**
     * The tagged cache instance.
     *
     * @var \App\Cache\TaggedCache
     */
    protected TaggedCache $taggedCache;

    /**
     * The collection of batched jobs.
     *
     * @var \Illuminate\Support\Collection
     */
    public Collection $jobs;

    /**
     * @var \Foo
     */
    public Foo $other;
}"##,
            r##"<?php
namespace App\Cache;

use Illuminate\Support\Collection;

class MemoizedTaggedCache
{
    /**
     * The tagged cache instance.
     */
    protected TaggedCache $taggedCache;

    /**
     * The collection of batched jobs.
     */
    public Collection $jobs;

    /**
     * @var \Foo
     */
    public Foo $other;
}"##,
        );
    }

    fn assert_case(source: &str, expected: &str) {
        assert_rule(&RemoveUselessVarTag::new(), source, expected);
    }

    fn assert_with_registry(source: &str, expected: &str) {
        let mut registry = Registry::new();
        with_root(source, |_, root| registry.collect(root));
        assert_rule(
            &RemoveUselessVarTag::with_registry(Arc::new(registry)),
            source,
            expected,
        );
    }

    #[test]
    fn removes_a_var_tag_restating_a_typed_property() {
        assert_case(
            "<?php
final class SomeClass
{
    /**
     * @var string
     */
    public string $name = 'name';
}",
            "<?php
final class SomeClass
{
    public string $name = 'name';
}",
        );
    }

    #[test]
    fn removes_a_var_tag_spelling_the_union_in_another_order() {
        assert_case(
            "<?php
class SomeClass
{
    /** @var string|false|null */
    private static null|string|false $separator = null;
}",
            "<?php
class SomeClass
{
    private static null|string|false $separator = null;
}",
        );
    }

    #[test]
    fn removes_a_var_tag_adding_a_null_the_native_type_rules_out() {
        assert_case(
            "<?php
class SomeClass
{
    /** @var Foo|null */
    private Foo $foo;
}",
            "<?php
class SomeClass
{
    private Foo $foo;
}",
        );
    }

    #[test]
    fn removes_a_var_tag_leaving_out_the_null_of_a_nullable_native_type() {
        assert_case(
            "<?php
use Psr\\Log\\LoggerInterface;

trait LoggerAwareTrait
{
    /**
     * This property will hold the logger instance injected by the ServiceManager.
     *
     * @var LoggerInterface
     */
    protected ?LoggerInterface $logger = null;

    /** @var bool */
    protected null|bool $savedSearch = null;
}",
            "<?php
use Psr\\Log\\LoggerInterface;

trait LoggerAwareTrait
{
    /**
     * This property will hold the logger instance injected by the ServiceManager.
     */
    protected ?LoggerInterface $logger = null;

    protected null|bool $savedSearch = null;
}",
        );
    }

    #[test]
    fn keeps_the_rest_of_the_docblock() {
        assert_case(
            "<?php
final class SomeClass
{
    /**
     * @internal Use @see Other::paths() instead
     * @var string
     */
    public const string NAME = 'value';
}",
            "<?php
final class SomeClass
{
    /**
     * @internal Use @see Other::paths() instead
     */
    public const string NAME = 'value';
}",
        );
    }

    #[test]
    fn removes_a_var_tag_over_a_new_instance_of_the_same_class() {
        assert_case(
            "<?php
use stdClass as std;

function run()
{
    /** @var std $std */
    $std = new std();
}",
            "<?php
use stdClass as std;

function run()
{
    $std = new std();
}",
        );
    }

    #[test]
    fn removes_a_var_tag_documenting_bool_over_a_native_false() {
        assert_case(
            "<?php
class SomeClass
{
    /** @var string|bool|null */
    private static string|false|null $separator = null;
}",
            "<?php
class SomeClass
{
    private static string|false|null $separator = null;
}",
        );
    }

    #[test]
    fn removes_a_var_tag_over_a_static_factory_returning_self_of_a_class_in_the_file() {
        assert_case(
            "<?php
namespace App;

class Translator
{
    public static function create(): self
    {
        return new self();
    }
}

/** @var Translator $translator */
$translator = Translator::create();",
            "<?php
namespace App;

class Translator
{
    public static function create(): self
    {
        return new self();
    }
}

$translator = Translator::create();",
        );
    }

    #[test]
    fn keeps_a_var_tag_over_a_factory_that_is_not_a_static_self_returning_method_of_the_file() {
        let source = "<?php
namespace App;

class Translator
{
    public static function create(): static
    {
        return new static();
    }

    public function build(): self
    {
        return new self();
    }
}

/** @var Translator $first */
$first = Translator::create();
/** @var Translator $second */
$second = Translator::build();
/** @var Translator $third */
$third = \\App\\Translator::create();
/** @var Translator $fourth */
$fourth = Missing::create();";
        assert_case(source, source);
    }

    #[test]
    fn keeps_a_var_tag_over_a_self_factory_of_a_class_in_another_namespace() {
        let source = "<?php
namespace App;

class Translator
{
    public static function create(): self
    {
        return new self();
    }
}

namespace Other;

/** @var Translator $translator */
$translator = Translator::create();";
        assert_case(source, source);
    }

    #[test]
    fn keeps_a_narrower_generic_described_or_other_variable_tag() {
        let source = "<?php
class SomeClass
{
    /** @var string|false|null */
    private static string|bool|null $separator = null;

    /** @var string[] */
    private array $names;

    /** @var string the name */
    private string $name;

    /** @var SomeMoreSpecificObject */
    public SomeObject $object;

    /** @var mixed */
    public $untyped;
}

/** @var DateTime $other */
$now = new DateTime();

/** @var DateTime $now */
$now = $factory->create();";
        assert_case(source, source);
    }

    #[test]
    fn removes_a_tag_naming_a_class_the_native_class_extends() {
        assert_with_registry(
            "<?php\nnamespace App;\n\nclass Base {}\n\nfinal class Specific extends Base {}\n\nfinal class SomeClass\n{\n    /**\n     * @var Base\n     */\n    public Specific $name;\n}",
            "<?php\nnamespace App;\n\nclass Base {}\n\nfinal class Specific extends Base {}\n\nfinal class SomeClass\n{\n    public Specific $name;\n}",
        );
    }

    #[test]
    fn removes_a_tag_naming_an_unknown_class_of_the_files_namespace() {
        assert_with_registry(
            "<?php\nnamespace App;\n\nfinal class SomeClass\n{\n    /** @var Missing */\n    private ?\\stdClass $value;\n}",
            "<?php\nnamespace App;\n\nfinal class SomeClass\n{\n    private ?\\stdClass $value;\n}",
        );
    }

    #[test]
    fn keeps_a_tag_naming_a_template_type() {
        let source = "<?php\nnamespace App;\n\n/**\n * @template TValue of \\stdClass\n */\nfinal class SomeClass\n{\n    /** @var TValue */\n    private \\stdClass $value;\n}";
        assert_with_registry(source, source);
    }

    #[test]
    fn keeps_a_tag_naming_an_imported_class() {
        let source = "<?php\nnamespace App;\n\nuse Vendor\\Narrow;\n\nfinal class SomeClass\n{\n    /** @var Narrow */\n    private \\stdClass $value;\n}";
        assert_with_registry(source, source);
    }

    #[test]
    fn keeps_a_tag_naming_a_narrower_class() {
        let source = "<?php\nnamespace App;\n\nclass Base {}\n\nfinal class Specific extends Base {}\n\nfinal class SomeClass\n{\n    /** @var Specific */\n    public Base $name;\n}";
        assert_with_registry(source, source);
    }
}
