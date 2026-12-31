//! Adds a type to an untyped private property whose type can be read from its
//! literal default and every assignment made to it within the class: a
//! literal, an interpolated or concatenated string, a `self::` constant of a
//! literal, a `new` of a named class (or of an anonymous class extending one),
//! a `new` of a class named by an expression (as `object`), a `$this` method
//! declaring its return type, a local of one native type, a ternary of such
//! branches, a typed parameter the method never rebinds, a typed property of such a
//! parameter, a closure, a native function call, `$this` (as `self`) or, in a
//! PHPUnit test case, `$this->createMock()`. An append counts as an array
//! write, a `.=` as a string write, and an arithmetic compound assignment that
//! may give a float joins `float` to an `int` type. A `null` or missing default makes the type nullable - a missing one
//! then gets `= null` - unless the constructor of a class that is final
//! or that no scanned class extends, or the `setUp()` of a test case no subclass replaces, assigns the
//! property up front. Writes of different types join into a union on PHP
//! 8.0+. Rector's `inline_public` option types protected and public
//! properties too. Requires PHP 7.4+.
//!
//! A property a getter only returns and a setter only assigns takes the
//! getter's return type joined with the setter's parameter type, as Rector's
//! PropertyTypeFromStrictSetterGetterRector does, with its defaults.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{
    Arena, IntoNode, Node, ScalarDnumber, ScalarLnumber, ScalarString, StmtClass, StmtClassMethod, StmtProperty,
    StmtPropertyList,
};
use php_parser::token::{Token, TokenId};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::doctrine::{self, last_name_part};
use rustor_base::rule::internal::flow::Kind;
use rustor_base::rule::internal::funccall::single_name_part;
use rustor_base::rule::internal::jmspropertytype::null_default;
use rustor_base::rule::internal::methodreturn::{file_registry, is_written, merge_types, type_text};
use rustor_base::rule::internal::nativefunction;
use rustor_base::rule::internal::nodeutil::{identifier_name, is_boolean_constant, name_text, node_id, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::propertyinit;
use rustor_base::rule::internal::propertyinit::has_modifier;
use rustor_base::rule::internal::propertywrite;
use rustor_base::rule::internal::scope;
use rustor_base::rule::internal::setupvartype::add_property_type;
use rustor_base::rule::internal::tokens;
use rustor_base::rule::internal::types::{FileTypes, Types};
use rustor_base::rule::internal::variablescope::has_hidden_access;

const MOCK_OBJECT_TYPE: &str = "\\PHPUnit\\Framework\\MockObject\\MockObject";

/// The Doctrine ORM annotations and attributes mapping a property to a column
/// or association, which Doctrine hydrates whatever its default suggests.
const DOCTRINE_FIELD_MARKERS: [&str; 7] = [
    "Column",
    "Id",
    "Embedded",
    "ManyToOne",
    "OneToMany",
    "ManyToMany",
    "OneToOne",
];

/// The parameter types a property can take on as written.
const PARAMETER_TYPES: [&str; 7] = ["int", "float", "string", "bool", "array", "iterable", "object"];

/// The single-word type names that are no class.
const RESERVED_TYPE_NAMES: [&str; 10] = [
    "self", "static", "parent", "callable", "mixed", "void", "never", "null", "false", "true",
];

/// Types private properties from their default and every write.
#[derive(Default)]
pub struct AddPrivatePropertyType {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
    signatures: Option<Arc<Collector>>,
    /// Rector's `inline_public` option: type protected and public properties too.
    inline_public: bool,
    /// Only PropertyTypeFromStrictSetterGetterRector is picked: no type from the writes.
    only_setter_getter: bool,
    /// Only TypedPropertyFromAssignsRector is picked: no type from a setter and getter.
    only_assigns: bool,
}

impl AddPrivatePropertyType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddPrivatePropertyType {
            php_version,
            ..Default::default()
        }
    }

    /// Also reads the declared types of the scanned classes' properties from
    /// signatures.
    pub fn with_collector(
        php_version: Option<Version>,
        class_registry: Option<Arc<Registry>>,
        signatures: Arc<Collector>,
    ) -> Self {
        AddPrivatePropertyType {
            php_version,
            class_registry,
            signatures: Some(signatures),
            ..Default::default()
        }
    }

    /// Reads Rector's `inline_public` option, off by default.
    pub fn configure(&mut self, configuration: &str) -> Result<(), String> {
        let options: serde_json::Value = serde_json::from_str(configuration).map_err(|error| error.to_string())?;
        self.inline_public = options
            .get("inline_public")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        Ok(())
    }
}

impl Rule for AddPrivatePropertyType {
    fn name(&self) -> &'static str {
        "add-private-property-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 4)))
        {
            return false;
        }
        let file_wide;
        let class_registry = match self.class_registry.as_deref() {
            Some(class_registry) => class_registry,
            None => {
                file_wide = file_registry(root);
                &file_wide
            }
        };
        let typer = Typer {
            class_registry,
            project_registry: self.class_registry.as_deref(),
            signatures: self.signatures.as_deref(),
            inline_public: self.inline_public,
            union_allowed: self
                .php_version
                .is_none_or(|version| !version.less(&Version::new(8, 0))),
            php_version: self.php_version,
            only_setter_getter: self.only_setter_getter,
            only_assigns: self.only_assigns,
        };
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if matches!(node, Node::StmtClass(_)) {
                let typings = typer.typings(node);
                changed |= !typings.is_empty();
                apply_typings(arena, node, typings);
            }
            true
        });
        changed
    }

    fn only_rector_rules(&mut self, rector_rules: &[String]) {
        self.only_setter_getter = rector_rules == ["PropertyTypeFromStrictSetterGetterRector"];
        self.only_assigns = rector_rules == ["TypedPropertyFromAssignsRector"];
    }
}

struct Typer<'r> {
    class_registry: &'r Registry,
    /// The registry of every scanned file, none when only this file is known.
    project_registry: Option<&'r Registry>,
    signatures: Option<&'r Collector>,
    inline_public: bool,
    union_allowed: bool,
    php_version: Option<Version>,
    only_setter_getter: bool,
    only_assigns: bool,
}

/// How a typed property's default changes.
enum DefaultEdit {
    Keep,
    /// The `= null` an untyped property implicitly had.
    AddMissingNull,
    /// The default Rector gives a property typed from its setter and getter.
    SetterGetter,
}

struct Typing {
    index: usize,
    type_name: String,
    default_edit: DefaultEdit,
    spellings: Arc<HashMap<String, String>>,
}

/// Per property name, the type of each write and whether a write the rule
/// cannot vouch for disqualifies it.
#[derive(Default)]
struct PropertyUsage {
    write_types: HashMap<String, Vec<String>>,
    disqualified: HashSet<String>,
    computed_static: bool,
    /// Properties a compound assignment may turn into a float, e.g. `+= 1.5` or `/= 4`
    float_compound: HashSet<String>,
}

impl Typer<'_> {
    fn typings(&self, class_node: &Node<'_>) -> Vec<Typing> {
        let mut typings = Vec::new();
        let Node::StmtClass(class) = class_node else {
            return typings;
        };
        // Doctrine hydrates a mapped class's properties through reflection, so a
        // type read from a default literal can reject the loaded value
        if doctrine::is_mapped(class) {
            return typings;
        }
        let statements = class.stmts.as_deref().unwrap_or_default();
        let class_fqn = attributes_resolved_name(&class.attributes);
        // a write to a computed name could store anything in any property
        if propertywrite::collect(class_node).computed {
            return typings;
        }

        let constant_types = own_constant_types(class);
        let usage = collect_property_usage(class_node, &parameter_writes(class, self.signatures), &constant_types);
        let mut assigned_up_front = constructor_assigned(class_node, self.project_registry);
        if self.set_up_always_runs(class) {
            for name in set_up_assigned(class).unwrap_or_default() {
                assigned_up_front.get_or_insert_with(HashSet::new).insert(name);
            }
        }
        let mut spellings = None;

        for (index, statement) in statements.iter().enumerate() {
            let Node::StmtPropertyList(list) = statement else {
                continue;
            };
            let Some((name, default_type)) = typeable_property_default(list, self.inline_public, &constant_types)
            else {
                continue;
            };
            if is_doctrine_mapped_property(list) {
                continue;
            }
            // a used trait declaring the same property must match it exactly, one writing it may store anything
            if class_fqn.is_some_and(|class_fqn| {
                self.class_registry.trait_declares_property(class_fqn, name)
                    || self.class_registry.trait_writes_property(class_fqn, name)
            }) {
                continue;
            }
            let is_static = has_modifier(list.modifiers.as_deref(), "static");
            if usage.disqualified.contains(name) || (is_static && usage.computed_static) {
                continue;
            }
            let Some(Node::StmtProperty(property)) = list.props.as_deref().and_then(<[Node<'_>]>::first) else {
                continue;
            };
            if !is_static
                && !self.only_assigns
                && has_modifier(list.modifiers.as_deref(), "private")
                && let Some(type_name) = setter_getter_type(class, name, property)
            {
                typings.push(Typing {
                    index,
                    type_name,
                    default_edit: DefaultEdit::SetterGetter,
                    spellings: spellings
                        .get_or_insert_with(|| Arc::new(class_name_spellings(class_node)))
                        .clone(),
                });
                continue;
            }
            if self.only_setter_getter {
                continue;
            }

            let no_writes = Vec::new();
            let write_types = usage.write_types.get(name).unwrap_or(&no_writes);
            let Some((mut members, mut nullable)) = resolve_members(default_type, write_types) else {
                continue;
            };
            // an int would cut the decimal part a compound assignment may add
            if usage.float_compound.contains(name)
                && members.iter().any(|member| member.eq_ignore_ascii_case("int"))
                && !members.iter().any(|member| member.eq_ignore_ascii_case("float"))
            {
                members.push("float".to_string());
            }
            // a static property is read without an instance, before any
            // constructor or setUp() runs
            if !is_static
                && property.expr.is_none()
                && assigned_up_front
                    .as_ref()
                    .is_some_and(|assigned| assigned.contains(name))
                && !writes_null(write_types)
            {
                nullable = false;
            }
            let Some(type_name) = self.join_members(&members, nullable) else {
                continue;
            };
            typings.push(Typing {
                index,
                type_name,
                default_edit: if nullable {
                    DefaultEdit::AddMissingNull
                } else {
                    DefaultEdit::Keep
                },
                spellings: spellings
                    .get_or_insert_with(|| Arc::new(class_name_spellings(class_node)))
                    .clone(),
            });
        }
        typings
    }

    /// Whether PHPUnit runs the class's own `setUp()` before each test: the
    /// class extends a test case and no subclass can replace setUp().
    fn set_up_always_runs(&self, class: &StmtClass<'_>) -> bool {
        if class.name.is_none() || !last_name_part(class.extends.as_ref()).ends_with("TestCase") {
            return false;
        }
        if has_modifier(class.modifiers.as_deref(), "final") {
            return true;
        }
        let Some(class_fqn) = attributes_resolved_name(&class.attributes) else {
            return false;
        };
        self.class_registry
            .descendant_overrides(class_fqn, "setUp")
            .is_some_and(|overrides| overrides.is_empty())
    }

    /// Prints the members as one type: a single one, nullable with `?`, or a
    /// union from PHP 8.0 with null last.
    fn join_members(&self, members: &[String], nullable: bool) -> Option<String> {
        if let [member] = members {
            return Some(if nullable { format!("?{member}") } else { member.clone() });
        }
        if !self.union_allowed {
            return None;
        }
        let type_name = merge_types(members, self.php_version.as_ref()).or_else(|| object_scalar_union(members))?;
        Some(if nullable {
            format!("{type_name}|null")
        } else {
            type_name
        })
    }
}

fn apply_typings<'a>(arena: &'a Arena, class_node: &mut Node<'a>, typings: Vec<Typing>) {
    let Node::StmtClass(class) = class_node else {
        return;
    };
    let Some(statements) = class.stmts.as_mut() else {
        return;
    };
    for typing in typings {
        let Some(Node::StmtPropertyList(list)) = statements.get_mut(typing.index) else {
            continue;
        };
        add_property_type(arena, list, &typing.type_name);
        if let Some(Node::StmtProperty(property)) = list.props.as_mut().and_then(|props| props.first_mut()) {
            match typing.default_edit {
                DefaultEdit::Keep => {}
                DefaultEdit::AddMissingNull => add_missing_null_default(arena, property),
                DefaultEdit::SetterGetter => decorate_setter_getter_default(arena, property, &typing.type_name),
            }
        }
        remove_redundant_var_tag(arena, list, &typing.type_name, &typing.spellings);
    }
}

/// Each class name as written in the class body, lowercased, mapped to the
/// `\Name` it resolves to, so a docblock naming a class the same way can be
/// matched to it.
fn class_name_spellings(class_node: &Node<'_>) -> HashMap<String, String> {
    let mut spellings = HashMap::new();
    inspect(class_node, &mut |inner| {
        if matches!(inner, Node::Name(_))
            && let Some(written) = type_text(inner)
            && let Some(resolved) = class_name(inner)
        {
            spellings.insert(written.to_lowercase(), resolved);
        }
        true
    });
    spellings
}

/// Whether any write may store null: a null literal or a nullable parameter.
fn writes_null(write_types: &[String]) -> bool {
    write_types
        .iter()
        .any(|write_type| write_type == "null" || write_type.starts_with('?') || write_type.ends_with("|null"))
}

/// The properties the constructor assigns on every path before anything could
/// read them. A subclass constructor could skip the parent one, so the class
/// must be final, anonymous or extended by no scanned class.
fn constructor_assigned(class_node: &Node<'_>, project_registry: Option<&Registry>) -> Option<HashSet<String>> {
    let Node::StmtClass(class) = class_node else {
        return None;
    };
    if propertyinit::has_hooks(class) || propertyinit::is_mapped(class_node) {
        return None;
    }
    if !has_modifier(class.modifiers.as_deref(), "final")
        && !propertyinit::is_unextended_concrete(class, project_registry)
    {
        return None;
    }
    Some(propertyinit::assigned_on_every_path(class))
}

/// A property list's bare name and the type read from its literal default,
/// `null` for a null or missing default - only for a private (or with
/// inline_public any), untyped property declared alone with a literal default
/// or none.
fn typeable_property_default<'a>(
    list: &StmtPropertyList<'a>,
    inline_public: bool,
    constant_types: &HashMap<String, &'static str>,
) -> Option<(&'a str, &'static str)> {
    if list.r#type.is_some() {
        return None;
    }
    let [Node::StmtProperty(property)] = list.props.as_deref()? else {
        return None;
    };
    if !inline_public && !has_modifier(list.modifiers.as_deref(), "private") {
        return None;
    }
    let type_name = match &property.expr {
        Some(expr) if is_null(expr) => "null",
        Some(expr) => classify_literal(expr).or_else(|| self_constant_type(expr, constant_types))?,
        None => "null",
    };
    Some((property_name(property.var.as_ref())?, type_name))
}

/// Decides the property type from its default's type and the type of every
/// write, as Rector's AssignToPropertyTypeInferer does: the members of all
/// writes in order of appearance, a constant bool widened to bool. A literal
/// default must be one of them; a property only ever set by its literal
/// default takes that type. A null or missing default makes it nullable.
fn resolve_members(default_type: &str, write_types: &[String]) -> Option<(Vec<String>, bool)> {
    let mut members = Vec::new();
    let mut seen = HashSet::new();
    let mut nullable = false;
    for write_type in write_types {
        let parts: Vec<&str> = match write_type.strip_prefix('?') {
            Some(rest) => vec![rest, "null"],
            None => write_type.split('|').collect(),
        };
        for part in parts {
            let (part, lowered) = match part.to_lowercase().as_str() {
                "null" => {
                    nullable = true;
                    continue;
                }
                "true" | "false" => ("bool", "bool".to_string()),
                lowered => (part, lowered.to_string()),
            };
            if !seen.insert(lowered) {
                continue;
            }
            members.push(part.to_string());
        }
    }

    if default_type != "null" {
        if members.is_empty() && !nullable {
            return Some((vec![default_type.to_string()], false));
        }
        return seen
            .contains(&default_type.to_lowercase())
            .then_some((members, nullable));
    }
    (!members.is_empty()).then_some((members, true))
}

/// Joins `object` with scalar and array members, a union PHP accepts though
/// merge_types leaves `object` out.
fn object_scalar_union(members: &[String]) -> Option<String> {
    let mut saw_object = false;
    for member in members {
        match member.to_lowercase().as_str() {
            "object" => saw_object = true,
            "int" | "float" | "string" | "bool" | "array" => {}
            _ => return None,
        }
    }
    saw_object.then(|| members.join("|"))
}

/// The class a `new` expression always instantiates: a named class, or the
/// parent an anonymous class extends.
fn new_class_name(expr: &Node<'_>) -> Option<String> {
    let Node::ExprNew(new) = expr else {
        return None;
    };
    match new.class.as_ref()? {
        Node::StmtClass(anonymous) => class_name(anonymous.extends.as_ref()?),
        class => class_name(class),
    }
}

/// A `?T` type spelled as the `T|null` union.
fn as_union(type_name: &str) -> String {
    match type_name.strip_prefix('?') {
        Some(rest) => format!("{rest}|null"),
        None => type_name.to_string(),
    }
}

/// Whether a `new` instantiates a class named by an expression, which PHPStan
/// types as `object`.
fn is_dynamic_new(expr: &Node<'_>) -> bool {
    let Node::ExprNew(new) = expr else {
        return false;
    };
    matches!(
        new.class,
        Some(Node::ExprVariable(_) | Node::ExprPropertyFetch(_) | Node::ExprStaticPropertyFetch(_))
    )
}

/// The literal type of each constant the class declares, by name.
fn own_constant_types(class: &StmtClass<'_>) -> HashMap<String, &'static str> {
    let mut types = HashMap::new();
    for statement in class.stmts.iter().flatten() {
        let Node::StmtClassConstList(list) = statement else {
            continue;
        };
        for constant in list.consts.iter().flatten() {
            if let Node::StmtConstant(constant) = constant
                && let Some(name) = identifier_name(constant.name.as_ref())
                && let Some(type_name) = constant.expr.as_ref().and_then(classify_literal)
            {
                types.insert(name.to_string(), type_name);
            }
        }
    }
    types
}

/// The literal type of a `self::NAME` constant this class declares.
fn self_constant_type(expr: &Node<'_>, constant_types: &HashMap<String, &'static str>) -> Option<&'static str> {
    let Node::ExprClassConstFetch(fetch) = expr else {
        return None;
    };
    let Some(class @ Node::Name(_)) = fetch.class.as_ref() else {
        return None;
    };
    if !name_text(class).eq_ignore_ascii_case("self") {
        return None;
    }
    constant_types.get(identifier_name(fetch.r#const.as_ref())?).copied()
}

/// The single, optionally nullable, return type each method of the class
/// declares, by lowercased name.
fn own_method_types(class: &StmtClass<'_>) -> HashMap<String, String> {
    let mut types = HashMap::new();
    for statement in class.stmts.iter().flatten() {
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        let Some(name) = identifier_name(method.name.as_ref()) else {
            continue;
        };
        let type_name = match method.return_type.as_ref() {
            Some(Node::Nullable(wrapped)) => wrapped
                .expr
                .as_ref()
                .and_then(parameter_type_name)
                .map(|type_name| format!("?{type_name}")),
            Some(type_node) => parameter_type_name(type_node),
            None => None,
        };
        if let Some(type_name) = type_name {
            types.insert(name.to_lowercase(), type_name);
        }
    }
    types
}

/// Writes out the `= null` an untyped property without a default implicitly
/// has, since a typed one would start uninitialized instead.
fn add_missing_null_default<'a>(arena: &'a Arena, property: &mut StmtProperty<'a>) {
    if property.expr.is_some() {
        return;
    }
    let (equal, null) = null_default(arena);
    property.equal_tkn = Some(equal);
    property.expr = Some(null);
}

fn is_null(expr: &Node<'_>) -> bool {
    let Node::ExprConstFetch(fetch) = expr else {
        return false;
    };
    let Some(Node::Name(name)) = &fetch.r#const else {
        return false;
    };
    matches!(name.parts.as_deref(), Some([Node::NamePart(part)]) if text(part.value).eq_ignore_ascii_case("null"))
}

/// The type of a non-null literal whose type its syntax fixes.
fn classify_literal(expr: &Node<'_>) -> Option<&'static str> {
    match expr {
        Node::ScalarLnumber(_) => Some("int"),
        Node::ScalarDnumber(_) => Some("float"),
        Node::ScalarString(_) => Some("string"),
        Node::ExprArray(_) => Some("array"),
        Node::ExprConstFetch(fetch) if is_boolean_constant(fetch) => Some("bool"),
        _ => None,
    }
}

/// Drops a bare `@var <type>` line that only restates the type just declared,
/// and the whole docblock when nothing else is left in it. A class name
/// written short counts when the class body spells it the same way.
fn remove_redundant_var_tag<'a>(
    arena: &'a Arena,
    list: &mut StmtPropertyList<'a>,
    type_name: &str,
    spellings: &HashMap<String, String>,
) {
    let Some(carrier) = docblock::property_leading_token_mut(list) else {
        return;
    };
    let free_floating = carrier.free_floating.unwrap_or_default();
    let Some(doc_index) = docblock::comment_index(free_floating) else {
        return;
    };
    let mut removed = false;
    let kept: Vec<&str> = text(free_floating[doc_index].value)
        .split('\n')
        .filter(|line| {
            if !removed && is_bare_var_line(line, type_name, spellings) {
                removed = true;
                return false;
            }
            true
        })
        .collect();
    if !removed {
        return;
    }
    let new_value = docblock::tidy(&kept.join("\n"));
    let trivia = if docblock::is_empty(&new_value) {
        docblock::remove_comment(free_floating, doc_index)
    } else {
        let mut trivia = free_floating.to_vec();
        trivia[doc_index] = *tokens::with_value(arena, &trivia[doc_index], &new_value);
        collapse_comment_gaps(arena, &mut trivia);
        trivia
    };
    let trivia: tokens::Trivia<'a> = (!trivia.is_empty()).then(|| &*arena.alloc_slice_copy(&trivia));
    *carrier = tokens::with_trivia(arena, carrier, trivia);
}

/// Drops the blank lines between consecutive comments, as Rector reprints the
/// comments of a node whose docblock it changed one per line.
fn collapse_comment_gaps<'a>(arena: &'a Arena, free_floating: &mut [Token<'a>]) {
    for index in 1..free_floating.len().saturating_sub(1) {
        let (previous, gap, next) = (free_floating[index - 1], free_floating[index], free_floating[index + 1]);
        if gap.id != TokenId::T_WHITESPACE || !is_comment(&previous) || !is_comment(&next) {
            continue;
        }
        let gap_text = text(gap.value);
        let indent = gap_text.rsplit_once('\n').map_or(gap_text, |(_, indent)| indent);
        let value = if text(previous.value).ends_with('\n') {
            indent.to_string()
        } else {
            format!("\n{indent}")
        };
        free_floating[index] = *tokens::with_value(arena, &gap, &value);
    }
}

fn is_comment(token: &Token<'_>) -> bool {
    token.id == TokenId::T_COMMENT || token.id == TokenId::T_DOC_COMMENT
}

/// Whether a docblock line is `@var <type>`, optionally followed by the
/// property variable, with the given type and nothing else. The nullable and
/// bare forms all match.
fn is_bare_var_line(line: &str, type_name: &str, spellings: &HashMap<String, String>) -> bool {
    let line = line.trim();
    let line = line.strip_prefix("/**").unwrap_or(line);
    let line = line.strip_suffix("*/").unwrap_or(line);
    let line = line.trim();
    let line = line.strip_prefix('*').unwrap_or(line);
    let fields: Vec<&str> = line.split_whitespace().collect();
    if fields.len() < 2 || fields.len() > 3 || fields[0] != "@var" {
        return false;
    }
    let mut doc_type = without_null(fields[1]);
    if let Some(resolved) = spellings.get(&doc_type.to_lowercase())
        && !doc_type.starts_with('\\')
    {
        doc_type = resolved;
    }
    if !doc_type.eq_ignore_ascii_case(type_name.strip_prefix('?').unwrap_or(type_name)) {
        return false;
    }
    fields.len() == 2 || fields[2].starts_with('$')
}

/// Strips the null from a `?T`, `T|null` or `null|T` docblock type.
fn without_null(doc_type: &str) -> &str {
    let lowered = doc_type.to_lowercase();
    if let Some(rest) = doc_type.strip_prefix('?') {
        return rest;
    }
    if lowered.ends_with("|null") {
        return &doc_type[..doc_type.len() - "|null".len()];
    }
    if lowered.starts_with("null|") {
        return &doc_type["null|".len()..];
    }
    doc_type
}

fn collect_property_usage(
    class_node: &Node<'_>,
    parameter_writes: &HashMap<usize, String>,
    constant_types: &HashMap<String, &'static str>,
) -> PropertyUsage {
    let Node::StmtClass(class) = class_node else {
        return PropertyUsage::default();
    };
    let collector = UsageCollector {
        parameter_writes,
        constant_types,
        method_types: own_method_types(class),
        locals: Types::new(FileTypes::alone(class_node), None),
        this_writes: this_writes(class),
        class_fqn: attributes_resolved_name(&class.attributes)
            .unwrap_or_default()
            .trim_start_matches('\\'),
        mocking: is_mocking_test_case(class),
        own_object_fetches: own_object_fetches(class_node),
    };
    let mut usage = PropertyUsage::default();
    inspect(class_node, &mut |node| {
        collector.visit(node, &mut usage);
        true
    });
    usage
}

struct UsageCollector<'w, 't> {
    parameter_writes: &'w HashMap<usize, String>,
    constant_types: &'w HashMap<String, &'static str>,
    /// The declared return type of each method of the class, by lowercased name
    method_types: HashMap<String, String>,
    locals: Types<'t>,
    this_writes: HashSet<usize>,
    class_fqn: &'w str,
    mocking: bool,
    /// The compound assigned fetches on another variable typed as the class, by address
    own_object_fetches: HashSet<usize>,
}

/// The addresses of the `$other->name` targets of compound assignments whose variable is typed as the class.
fn own_object_fetches(class_node: &Node<'_>) -> HashSet<usize> {
    let mut targets = HashSet::new();
    inspect(class_node, &mut |node| {
        let target = match node {
            Node::ExprAssignDiv(n) => n.var.as_ref(),
            Node::ExprAssignMinus(n) => n.var.as_ref(),
            Node::ExprAssignMul(n) => n.var.as_ref(),
            Node::ExprAssignPlus(n) => n.var.as_ref(),
            Node::ExprAssignPow(n) => n.var.as_ref(),
            _ => None,
        };
        if let Some(fetch @ Node::ExprPropertyFetch(_)) = target
            && this_property_name(target).is_none()
        {
            targets.insert(node_id(fetch));
        }
        true
    });
    let Node::StmtClass(class) = class_node else {
        return HashSet::new();
    };
    let Some(class_name) = attributes_resolved_name(&class.attributes) else {
        return HashSet::new();
    };
    if targets.is_empty() {
        return targets;
    }
    let resolver = Types::new(FileTypes::alone(class_node), None);
    let mut own = HashSet::new();
    scope::walk(class_node, &mut |node, scope| {
        if let Node::ExprPropertyFetch(fetch) = node
            && targets.contains(&node_id(node))
            && let Some(types) = fetch
                .var
                .as_ref()
                .and_then(|object| resolver.object_types(object, scope))
            && let [only] = &types[..]
            && only
                .trim_start_matches('\\')
                .eq_ignore_ascii_case(class_name.trim_start_matches('\\'))
        {
            own.insert(node_id(node));
        }
    });
    own
}

impl UsageCollector<'_, '_> {
    fn visit(&self, node: &Node<'_>, usage: &mut PropertyUsage) {
        match node {
            Node::ExprAssign(assign) => self.assign(node, assign.var.as_ref(), assign.expr.as_ref(), usage),
            // takes each element of the iterated value, whatever its type
            Node::StmtForeach(foreach) => {
                disqualify(foreach.key.as_ref(), usage);
                disqualify(foreach.var.as_ref(), usage);
                disqualify_destructured(foreach.var.as_ref(), usage);
            }
            // a write through the reference is invisible here
            Node::ExprArrayItem(item) if item.ampersand_tkn.is_some() => disqualify(item.val.as_ref(), usage),
            // a typed property reads as uninitialized after an unset and throws
            Node::StmtUnset(unset) => {
                for variable in unset.vars.iter().flatten() {
                    disqualify(Some(variable), usage);
                }
            }
            Node::ExprAssignReference(assign) => {
                disqualify(assign.var.as_ref(), usage);
                disqualify(assign.expr.as_ref(), usage);
            }
            Node::ExprAssignBitwiseAnd(n) => disqualify(n.var.as_ref(), usage),
            Node::ExprAssignBitwiseOr(n) => disqualify(n.var.as_ref(), usage),
            Node::ExprAssignBitwiseXor(n) => disqualify(n.var.as_ref(), usage),
            Node::ExprAssignCoalesce(n) => disqualify(n.var.as_ref(), usage),
            Node::ExprAssignConcat(n) => match self.own_property_name(n.var.as_ref()) {
                Some(name) => usage
                    .write_types
                    .entry(name.to_string())
                    .or_default()
                    .push("string".to_string()),
                None => disqualify(n.var.as_ref(), usage),
            },
            Node::ExprAssignDiv(n) => self.arithmetic(n.var.as_ref(), None, usage),
            Node::ExprAssignMinus(n) => self.arithmetic(n.var.as_ref(), n.expr.as_ref(), usage),
            Node::ExprAssignMod(n) => disqualify(n.var.as_ref(), usage),
            Node::ExprAssignMul(n) => self.arithmetic(n.var.as_ref(), n.expr.as_ref(), usage),
            Node::ExprAssignPlus(n) => self.arithmetic(n.var.as_ref(), n.expr.as_ref(), usage),
            Node::ExprAssignPow(n) => self.arithmetic(n.var.as_ref(), None, usage),
            Node::ExprAssignShiftLeft(n) => disqualify(n.var.as_ref(), usage),
            Node::ExprAssignShiftRight(n) => disqualify(n.var.as_ref(), usage),
            _ => {}
        }
    }

    /// Records an arithmetic compound assignment to an own property, which
    /// may make it a float unless an int operand keeps it an int; `/=` and
    /// `**=` pass no operand, as they may give a float from ints.
    fn arithmetic(&self, target: Option<&Node<'_>>, int_operand: Option<&Node<'_>>, usage: &mut PropertyUsage) {
        let Some(name) = self
            .own_property_name(target)
            .or_else(|| self.own_object_property_name(target))
        else {
            disqualify(target, usage);
            return;
        };
        let keeps_int = int_operand
            .is_some_and(|operand| classify_literal(operand) == Some("int") || self.locals.kind(operand) == Kind::Int);
        if !keeps_int {
            usage.float_compound.insert(name.to_string());
        }
    }

    /// Records a plain `$this->name = <value>` write: the value's type when it
    /// has one, otherwise a disqualification. A keyed dimension write leaves
    /// the type alone; an append records an array write.
    fn assign(&self, node: &Node<'_>, target: Option<&Node<'_>>, value: Option<&Node<'_>>, usage: &mut PropertyUsage) {
        if disqualify_destructured(target, usage) {
            return;
        }
        if let Some(name) = self.appended_property_name(target) {
            usage
                .write_types
                .entry(name.to_string())
                .or_default()
                .push("array".to_string());
            return;
        }
        let Some(name) = self.own_property_name(target) else {
            disqualify(target, usage);
            return;
        };
        let key = std::ptr::from_ref(node) as usize;
        let type_name = value.and_then(|value| {
            self.parameter_writes
                .get(&key)
                .cloned()
                .or_else(|| self.value_type(value))
        });
        let type_name = type_name.or_else(|| self.this_writes.contains(&key).then(|| "self".to_string()));
        match type_name {
            Some(type_name) => usage.write_types.entry(name.to_string()).or_default().push(type_name),
            None => {
                usage.disqualified.insert(name.to_string());
            }
        }
    }

    /// The type of an assigned value: a literal, a string built by
    /// concatenation or interpolation, a constant of this class, a `new`, a
    /// closure, a native function call, a `$this` method declaring its return
    /// type, a local holding one native type, or a ternary of such branches.
    fn value_type(&self, value: &Node<'_>) -> Option<String> {
        classify_literal(value)
            .map(str::to_string)
            .or_else(|| is_null(value).then(|| "null".to_string()))
            .or_else(|| {
                matches!(
                    value,
                    Node::ExprBinaryConcat(_) | Node::ScalarEncapsed(_) | Node::ScalarHeredoc(_)
                )
                .then(|| "string".to_string())
            })
            .or_else(|| self_constant_type(value, self.constant_types).map(str::to_string))
            .or_else(|| new_class_name(value))
            .or_else(|| is_dynamic_new(value).then(|| "object".to_string()))
            .or_else(|| closure_or_call_type(value))
            .or_else(|| (self.mocking && is_this_create_mock(value)).then(|| MOCK_OBJECT_TYPE.to_string()))
            .or_else(|| self.this_call_type(value))
            .or_else(|| self.ternary_type(value))
            .or_else(|| {
                matches!(value, Node::ExprVariable(_))
                    .then(|| self.local_type(value))
                    .flatten()
            })
    }

    /// The return type a `$this->name()` call to a method of this class declares.
    fn this_call_type(&self, value: &Node<'_>) -> Option<String> {
        let Node::ExprMethodCall(call) = value else {
            return None;
        };
        let Some(Node::ExprVariable(object)) = &call.var else {
            return None;
        };
        if identifier_name(object.name.as_ref()) != Some("$this") {
            return None;
        }
        let name = identifier_name(call.method.as_ref())?;
        self.method_types.get(&name.to_lowercase()).cloned()
    }

    /// Both branches of a full ternary joined, when each has a type.
    fn ternary_type(&self, value: &Node<'_>) -> Option<String> {
        let Node::ExprTernary(ternary) = value else {
            return None;
        };
        let if_true = self.value_type(ternary.if_true.as_ref()?)?;
        let if_false = self.value_type(ternary.if_false.as_ref()?)?;
        Some(format!("{}|{}", as_union(&if_true), as_union(&if_false)))
    }

    /// The native scalar or array type a local variable provably holds.
    fn local_type(&self, value: &Node<'_>) -> Option<String> {
        let type_name = match self.locals.kind(value) {
            Kind::Bool => "bool",
            Kind::Int => "int",
            Kind::Float => "float",
            Kind::String => "string",
            Kind::Array => "array",
            Kind::Object | Kind::Unknown => return None,
        };
        Some(type_name.to_string())
    }

    /// The bare name of a property of this class a write target names:
    /// `$this->name`, or `self::$name`, `static::$name` or `ClassName::$name`.
    /// The bare name of a compound assigned `$other->name` fetch on an object of the class.
    fn own_object_property_name<'a>(&self, node: Option<&Node<'a>>) -> Option<&'a str> {
        match node {
            Some(target @ Node::ExprPropertyFetch(fetch)) if self.own_object_fetches.contains(&node_id(target)) => {
                identifier_name(fetch.prop.as_ref())
            }
            _ => None,
        }
    }

    fn own_property_name<'a>(&self, node: Option<&Node<'a>>) -> Option<&'a str> {
        if let Some(name) = this_property_name(node) {
            return Some(name);
        }
        let Some(Node::ExprStaticPropertyFetch(fetch)) = node else {
            return None;
        };
        if !self.is_own_class(fetch.class.as_ref()) {
            return None;
        }
        property_name(fetch.prop.as_ref())
    }

    fn is_own_class(&self, class: Option<&Node<'_>>) -> bool {
        if let Some(Node::Identifier(keyword)) = class {
            return text(keyword.value).eq_ignore_ascii_case("static");
        }
        match last_name_part(class).to_lowercase().as_str() {
            "self" | "static" => matches!(class, Some(Node::Name(_))),
            "" | "parent" => false,
            _ => {
                !self.class_fqn.is_empty()
                    && class
                        .and_then(resolved_name)
                        .is_some_and(|resolved| resolved.trim_start_matches('\\').eq_ignore_ascii_case(self.class_fqn))
            }
        }
    }

    /// The bare name of the property a `$this->name[]` or `self::$name[]`
    /// append targets.
    fn appended_property_name<'a>(&self, node: Option<&Node<'a>>) -> Option<&'a str> {
        let Some(Node::ExprArrayDimFetch(dimension)) = node else {
            return None;
        };
        if dimension.dim.is_some() {
            return None;
        }
        self.own_property_name(dimension.var.as_ref())
    }
}

/// Disqualifies every property a `[$this->name] = ...` or `list(...)`
/// destructuring writes, reporting whether the target was one.
fn disqualify_destructured(target: Option<&Node<'_>>, usage: &mut PropertyUsage) -> bool {
    let items = match target {
        Some(Node::ExprList(list)) => list.items.as_deref(),
        Some(Node::ExprArray(array)) => array.items.as_deref(),
        _ => return false,
    };
    for item in items.unwrap_or_default() {
        if let Node::ExprArrayItem(item) = item {
            disqualify(item.val.as_ref(), usage);
            disqualify_destructured(item.val.as_ref(), usage);
        }
    }
    true
}

/// Disqualifies the property a write target names: a `$this->name` fetch, or
/// a static `X::$name` fetch on any class. A static fetch of a computed name
/// could be any static property.
fn disqualify(target: Option<&Node<'_>>, usage: &mut PropertyUsage) {
    if let Some(name) = this_property_name(target) {
        usage.disqualified.insert(name.to_string());
    }
    let Some(Node::ExprStaticPropertyFetch(fetch)) = target else {
        return;
    };
    match property_name(fetch.prop.as_ref()) {
        Some(name) => {
            usage.disqualified.insert(name.to_string());
        }
        None => usage.computed_static = true,
    }
}

/// The bare name of a `$this->name` property fetch.
fn this_property_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::ExprPropertyFetch(fetch)) = node else {
        return None;
    };
    let Some(Node::ExprVariable(object)) = &fetch.var else {
        return None;
    };
    if identifier_name(object.name.as_ref()) != Some("$this") {
        return None;
    }
    identifier_name(fetch.prop.as_ref())
}

/// A declaration variable's name without its leading `$`.
fn property_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::ExprVariable(variable)) = node else {
        return None;
    };
    identifier_name(variable.name.as_ref())?.strip_prefix('$')
}

/// Whether the property carries a Doctrine field mapping, as an attribute or a
/// docblock annotation.
fn is_doctrine_mapped_property(list: &StmtPropertyList<'_>) -> bool {
    if doctrine::has_attribute(list.attr_groups.as_deref(), &DOCTRINE_FIELD_MARKERS) {
        return true;
    }
    let Some(leading) = docblock::property_leading_token(list) else {
        return false;
    };
    let free_floating = leading.free_floating.unwrap_or_default();
    docblock::comment_index(free_floating).is_some_and(|doc_index| {
        doctrine::has_annotation(text(free_floating[doc_index].value), &DOCTRINE_FIELD_MARKERS)
    })
}

/// Types a written closure as `\Closure`, and a call to a native function by
/// the return type its signature declares: `parse_url()` with a `PHP_URL_*`
/// component gives that component's type.
fn closure_or_call_type(expr: &Node<'_>) -> Option<String> {
    match expr {
        Node::ExprClosure(_) | Node::ExprArrowFunction(_) => return Some("\\Closure".to_string()),
        Node::ExprFunctionCall(_) => {
            if let Some(type_name) = parse_url_type(expr) {
                return Some(type_name.to_string());
            }
        }
        _ => {}
    }
    nativefunction::return_type(expr)
        .or_else(|| nativefunction::union_return_type(expr))
        .map(str::to_string)
}

fn parse_url_type(expr: &Node<'_>) -> Option<&'static str> {
    let Node::ExprFunctionCall(call) = expr else {
        return None;
    };
    let part = single_name_part(call.function.as_ref())?;
    let arguments = call.args.as_deref().unwrap_or_default();
    if !text(part.value).eq_ignore_ascii_case("parse_url") || arguments.len() != 2 {
        return None;
    }
    let Node::Argument(argument) = &arguments[1] else {
        return None;
    };
    if argument.variadic_tkn.is_some() || argument.placeholder_tkn.is_some() {
        return None;
    }
    let Some(Node::ExprConstFetch(constant)) = &argument.expr else {
        return None;
    };
    match name_text(constant.r#const.as_ref()?).to_uppercase().as_str() {
        "PHP_URL_SCHEME" | "PHP_URL_HOST" | "PHP_URL_USER" | "PHP_URL_PASS" | "PHP_URL_PATH" | "PHP_URL_QUERY"
        | "PHP_URL_FRAGMENT" => Some("string|false|null"),
        "PHP_URL_PORT" => Some("int|false|null"),
        _ => None,
    }
}

/// Each `$this->name = $parameter` assignment in the class's methods, by
/// address, mapped to the parameter's type, when the parameter holds that type
/// for the whole call. With signatures, `$this->name = $parameter->property`
/// of a parameter typed with one class maps to the type that class declares
/// for the property.
fn parameter_writes(class: &StmtClass<'_>, signatures: Option<&Collector>) -> HashMap<usize, String> {
    let mut writes = HashMap::new();
    for statement in class.stmts.iter().flatten() {
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        let Some(body) = &method.stmt else {
            continue;
        };
        if has_hidden_access(body) {
            continue;
        }
        let mut types = typed_parameters(method.params.as_deref().unwrap_or_default());
        types.retain(|name, _| !is_written(body, name) && !is_passed_as_argument(body, name));
        writes.extend(guarded_parameter_writes(method));
        if types.is_empty() {
            continue;
        }
        inspect(body, &mut |inner| match inner {
            Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => false,
            Node::ExprAssign(assign) => {
                let key = std::ptr::from_ref(inner) as usize;
                if let Some(type_name) = variable_name(assign.expr.as_ref()).and_then(|name| types.get(name)) {
                    writes.insert(key, type_name.clone());
                }
                if let Some(type_name) = assign
                    .expr
                    .as_ref()
                    .and_then(|expr| fetched_property_type(expr, &types, signatures))
                {
                    writes.insert(key, type_name);
                }
                true
            }
            _ => true,
        });
    }
    writes
}

/// Each by-value, non-promoted parameter with a plain scalar, array, iterable,
/// object or class type mapped to that type, a class fully qualified, and a
/// nullable `?type` when it accepts null. A variadic one maps to `array`.
fn typed_parameters<'a>(parameters: &[Node<'a>]) -> HashMap<&'a str, String> {
    let mut types = HashMap::new();
    for parameter in parameters {
        let Node::Parameter(parameter) = parameter else {
            continue;
        };
        if parameter.ampersand_tkn.is_some()
            || parameter
                .modifiers
                .as_ref()
                .is_some_and(|modifiers| !modifiers.is_empty())
        {
            continue;
        }
        let Some(name) = variable_name(parameter.var.as_ref()) else {
            continue;
        };
        // a variadic parameter collects its arguments into an array, whatever their type
        if parameter.variadic_tkn.is_some() {
            types.insert(name, "array".to_string());
            continue;
        }
        let (mut nullable, type_node) = match &parameter.r#type {
            Some(Node::Nullable(wrapped)) => (true, wrapped.expr.as_ref()),
            type_node => (false, type_node.as_ref()),
        };
        let Some(mut type_name) = type_node.and_then(parameter_type_name) else {
            continue;
        };
        // an implicit `= null` default makes the parameter nullable
        if parameter.default_value.as_ref().is_some_and(is_null) {
            nullable = true;
        }
        if nullable {
            type_name = format!("?{type_name}");
        }
        types.insert(name, type_name);
    }
    types
}

/// The property type a single named parameter type gives: a lowercased
/// scalar, array, iterable or object type, or a fully qualified class name.
fn parameter_type_name(type_node: &Node<'_>) -> Option<String> {
    let lowered = type_text(type_node)?.to_lowercase();
    if PARAMETER_TYPES.contains(&lowered.as_str()) {
        return Some(lowered);
    }
    if RESERVED_TYPE_NAMES.contains(&lowered.as_str()) {
        return None;
    }
    class_name(type_node)
}

/// The fully qualified `\Name` a class name node resolves to.
fn class_name(name_node: &Node<'_>) -> Option<String> {
    if !matches!(
        name_node,
        Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_)
    ) {
        return None;
    }
    let resolved = resolved_name(name_node)?.trim_start_matches('\\');
    let lowered = resolved.to_lowercase();
    if resolved.is_empty()
        || RESERVED_TYPE_NAMES.contains(&lowered.as_str())
        || PARAMETER_TYPES.contains(&lowered.as_str())
    {
        return None;
    }
    Some(format!("\\{resolved}"))
}

/// The type an early-exit guard narrows a value passing its negated check to.
fn guard_type(function_name: &str) -> Option<&'static str> {
    Some(match function_name {
        "method_exists" => "object|string",
        "is_string" => "string",
        "is_int" => "int",
        "is_float" => "float",
        "is_bool" => "bool",
        "is_array" => "array",
        "is_object" => "object",
        _ => return None,
    })
}

/// Each `$this->name = $parameter` assignment of an untyped parameter, by
/// address, mapped to the type a top-level `if (! check($parameter, ...)) {
/// return; }` guard before it narrows the parameter to. The parameter must be
/// never rebound and handed to no call but the guard's check.
fn guarded_parameter_writes(method: &StmtClassMethod<'_>) -> HashMap<usize, String> {
    let mut writes = HashMap::new();
    let Some(body @ Node::StmtStmtList(statements)) = &method.stmt else {
        return writes;
    };
    let mut untyped = HashSet::new();
    for parameter in method.params.iter().flatten() {
        let Node::Parameter(parameter) = parameter else {
            continue;
        };
        if parameter.r#type.is_some()
            || parameter.ampersand_tkn.is_some()
            || parameter.variadic_tkn.is_some()
            || parameter
                .modifiers
                .as_ref()
                .is_some_and(|modifiers| !modifiers.is_empty())
        {
            continue;
        }
        if let Some(name) = variable_name(parameter.var.as_ref())
            && !is_written(body, name)
        {
            untyped.insert(name);
        }
    }
    if untyped.is_empty() {
        return writes;
    }

    let mut narrowed: HashMap<&str, &str> = HashMap::new();
    let mut check_arguments = HashSet::new();
    let mut written_names: HashMap<usize, &str> = HashMap::new();
    for statement in statements.stmts.iter().flatten() {
        if let Some((name, type_name, argument)) = guard_check(statement)
            && untyped.contains(name)
        {
            narrowed.insert(name, type_name);
            check_arguments.insert(argument);
            continue;
        }
        inspect(statement, &mut |inner| match inner {
            Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => false,
            Node::ExprAssign(assign) => {
                if let Some(name) = variable_name(assign.expr.as_ref())
                    && let Some(type_name) = narrowed.get(name)
                {
                    let key = std::ptr::from_ref(inner) as usize;
                    writes.insert(key, (*type_name).to_string());
                    written_names.insert(key, name);
                }
                true
            }
            _ => true,
        });
    }

    // a parameter handed to any other call may be rebound by reference
    writes.retain(|key, _| {
        let Some(name) = written_names.get(key) else {
            return true;
        };
        let mut passed = false;
        inspect(body, &mut |inner| {
            if let Node::Argument(argument) = inner
                && !check_arguments.contains(&(std::ptr::from_ref(inner) as usize))
                && variable_name(argument.expr.as_ref()) == Some(name)
            {
                passed = true;
            }
            true
        });
        !passed
    });
    writes
}

/// Reads `if (! check($name, ...)) { return; }` with no other branch: the
/// checked parameter, its narrowed type and the checked argument's address.
fn guard_check<'a>(statement: &Node<'a>) -> Option<(&'a str, &'static str, usize)> {
    let Node::StmtIf(if_statement) = statement else {
        return None;
    };
    if if_statement.r#else.is_some()
        || if_statement
            .else_if
            .as_ref()
            .is_some_and(|else_ifs| !else_ifs.is_empty())
    {
        return None;
    }
    let body = match if_statement.stmt.as_ref()? {
        Node::StmtStmtList(list) => match list.stmts.as_deref() {
            Some([only]) => only,
            _ => return None,
        },
        body => body,
    };
    if !matches!(body, Node::StmtReturn(_)) {
        return None;
    }
    let Some(Node::ExprBooleanNot(not)) = &if_statement.cond else {
        return None;
    };
    let Some(Node::ExprFunctionCall(call)) = &not.expr else {
        return None;
    };
    let argument_node = call.args.as_deref()?.first()?;
    let part = single_name_part(call.function.as_ref())?;
    let type_name = guard_type(&text(part.value).to_lowercase())?;
    let Node::Argument(argument) = argument_node else {
        return None;
    };
    if argument.name.is_some() || argument.variadic_tkn.is_some() {
        return None;
    }
    let name = variable_name(argument.expr.as_ref())?;
    Some((name, type_name, std::ptr::from_ref(argument_node) as usize))
}

fn is_passed_as_argument(body: &Node<'_>, name: &str) -> bool {
    let mut found = false;
    inspect(body, &mut |node| {
        if let Node::Argument(argument) = node
            && variable_name(argument.expr.as_ref()) == Some(name)
        {
            found = true;
        }
        !found
    });
    found
}

/// A variable's name, `$` included.
fn variable_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::ExprVariable(variable)) = node else {
        return None;
    };
    identifier_name(variable.name.as_ref())
}

/// Each assignment of `$this` itself, by address, made straight in an instance
/// method body, where `$this` is always an instance of the class.
fn this_writes(class: &StmtClass<'_>) -> HashSet<usize> {
    let mut writes = HashSet::new();
    for statement in class.stmts.iter().flatten() {
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        let Some(body) = &method.stmt else {
            continue;
        };
        if has_modifier(method.modifiers.as_deref(), "static") {
            continue;
        }
        inspect(body, &mut |inner| match inner {
            Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => false,
            Node::ExprAssign(assign) => {
                if variable_name(assign.expr.as_ref()) == Some("$this") {
                    writes.insert(std::ptr::from_ref(inner) as usize);
                }
                true
            }
            _ => true,
        });
    }
    writes
}

/// Types a `$parameter->property` read of a parameter typed with one class,
/// not nullable, from the property's declared single type.
fn fetched_property_type(
    expr: &Node<'_>,
    types: &HashMap<&str, String>,
    signatures: Option<&Collector>,
) -> Option<String> {
    let Node::ExprPropertyFetch(fetch) = expr else {
        return None;
    };
    let signatures = signatures?;
    let class_name = types.get(variable_name(fetch.var.as_ref())?)?;
    if !class_name.starts_with('\\') {
        return None;
    }
    let Some(Node::Identifier(property)) = &fetch.prop else {
        return None;
    };
    let declared = signatures.property_type(class_name, text(property.value), false)?;
    if declared.source.is_empty() || declared.source.contains(['|', '&', '(']) {
        return None;
    }
    Some(declared.source.clone())
}

/// Ports PropertyTypeFromStrictSetterGetterRector: a property a getter only
/// returns and a setter only assigns takes the getter's return type combined
/// with the setter's first parameter type. A constructor writing the property,
/// or a default of another type, leaves it to the assigns logic.
fn setter_getter_type(class: &StmtClass<'_>, name: &str, property: &StmtProperty<'_>) -> Option<String> {
    let getter_type = getter_return_type(class, name)?;
    let setter_type = setter_parameter_type(class, name)?;
    let getter_bare = getter_type.strip_prefix('?').unwrap_or(&getter_type);
    if !getter_bare.eq_ignore_ascii_case(setter_type.strip_prefix('?').unwrap_or(&setter_type)) {
        return None;
    }
    let type_name = if getter_type.starts_with('?') {
        getter_type.clone()
    } else {
        setter_type
    };
    if is_assigned_in_constructor(class, name) {
        return None;
    }
    if let Some(expr) = &property.expr
        && !is_null(expr)
    {
        let default_type = classify_literal(expr)?;
        if default_type != type_name.strip_prefix('?').unwrap_or(&type_name) || type_name.starts_with('?') {
            return None;
        }
    }
    Some(type_name)
}

/// The native return type of the first method that only returns the property.
fn getter_return_type(class: &StmtClass<'_>, name: &str) -> Option<String> {
    for statement in class.stmts.iter().flatten() {
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        let Some(Node::StmtReturn(return_statement)) = only_statement(method) else {
            continue;
        };
        let Some(Node::ExprPropertyFetch(fetch)) = &return_statement.expr else {
            continue;
        };
        if identifier_name(fetch.prop.as_ref()) != Some(name) {
            continue;
        }
        let Some(return_type) = &method.return_type else {
            continue;
        };
        return strict_type(return_type);
    }
    None
}

/// The first parameter type of the first method that only assigns the
/// property.
fn setter_parameter_type(class: &StmtClass<'_>, name: &str) -> Option<String> {
    for statement in class.stmts.iter().flatten() {
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        let Some(Node::StmtExpression(expression)) = only_statement(method) else {
            continue;
        };
        let Some(Node::ExprAssign(assign)) = &expression.expr else {
            continue;
        };
        if this_property_name(assign.var.as_ref()) != Some(name) {
            continue;
        }
        let Some(Node::Parameter(parameter)) = method.params.as_deref().and_then(<[Node<'_>]>::first) else {
            return None;
        };
        return strict_type(parameter.r#type.as_ref()?);
    }
    None
}

/// A single, optionally nullable, declared type in its property form. An
/// array type is left to a docblock, as Rector does.
fn strict_type(type_node: &Node<'_>) -> Option<String> {
    let (nullable, type_node) = match type_node {
        Node::Nullable(wrapped) => (true, wrapped.expr.as_ref()?),
        type_node => (false, type_node),
    };
    let type_name = parameter_type_name(type_node)?;
    if type_name == "array" || type_name == "iterable" {
        return None;
    }
    Some(if nullable { format!("?{type_name}") } else { type_name })
}

fn only_statement<'t, 'a>(method: &'t StmtClassMethod<'a>) -> Option<&'t Node<'a>> {
    let Some(Node::StmtStmtList(body)) = &method.stmt else {
        return None;
    };
    match body.stmts.as_deref() {
        Some([only]) => Some(only),
        _ => None,
    }
}

/// Whether the constructor assigns `$this->name` anywhere.
fn is_assigned_in_constructor(class: &StmtClass<'_>, name: &str) -> bool {
    let Some(body) = find_method(class, "__construct").and_then(|constructor| constructor.stmt.as_ref()) else {
        return false;
    };
    let mut found = false;
    inspect(body, &mut |node| {
        if let Node::ExprAssign(assign) = node
            && this_property_name(assign.var.as_ref()) == Some(name)
        {
            found = true;
        }
        !found
    });
    found
}

/// Sets the default Rector gives a property typed from its setter and getter:
/// a non-nullable int or float without one starts at zero and a string as an
/// empty string, a null default becomes an empty string for a string and goes
/// away otherwise, and a nullable type gets an explicit `= null`.
fn decorate_setter_getter_default<'a>(arena: &'a Arena, property: &mut StmtProperty<'a>, type_name: &str) {
    if type_name.starts_with('?') {
        add_missing_null_default(arena, property);
        return;
    }
    let space = || tokens::whitespace(arena, " ");
    match &property.expr {
        None => {
            let value = match type_name {
                "int" => {
                    let token = tokens::with_trivia(arena, tokens::token(arena, TokenId::T_LNUMBER, "0"), space());
                    ScalarLnumber {
                        number_tkn: Some(token),
                        value: token.value,
                        ..Default::default()
                    }
                    .node(arena)
                }
                "float" => {
                    let token = tokens::with_trivia(arena, tokens::token(arena, TokenId::T_DNUMBER, "0.0"), space());
                    ScalarDnumber {
                        number_tkn: Some(token),
                        value: token.value,
                        ..Default::default()
                    }
                    .node(arena)
                }
                "string" => empty_string(arena),
                _ => return,
            };
            set_default(arena, property, value);
        }
        Some(expr) if is_null(expr) => {
            if type_name == "string" {
                set_default(arena, property, empty_string(arena));
                return;
            }
            property.equal_tkn = None;
            property.expr = None;
        }
        Some(_) => {}
    }
}

fn empty_string(arena: &Arena) -> Node<'_> {
    let token = tokens::with_trivia(
        arena,
        tokens::token(arena, TokenId::T_CONSTANT_ENCAPSED_STRING, "''"),
        tokens::whitespace(arena, " "),
    );
    ScalarString {
        string_tkn: Some(token),
        value: token.value,
        ..Default::default()
    }
    .node(arena)
}

fn set_default<'a>(arena: &'a Arena, property: &mut StmtProperty<'a>, value: Node<'a>) {
    property.equal_tkn = Some(tokens::with_trivia(
        arena,
        tokens::char_token(arena, b'='),
        tokens::whitespace(arena, " "),
    ));
    property.expr = Some(value);
}

/// Whether `$this->createMock()` in the class is PHPUnit's: the class extends
/// a test case and declares no createMock() itself.
fn is_mocking_test_case(class: &StmtClass<'_>) -> bool {
    last_name_part(class.extends.as_ref()).ends_with("TestCase") && find_method(class, "createMock").is_none()
}

fn is_this_create_mock(expr: &Node<'_>) -> bool {
    let Node::ExprMethodCall(call) = expr else {
        return false;
    };
    variable_name(call.var.as_ref()) == Some("$this")
        && identifier_name(call.method.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("createMock"))
}

/// The properties a test case's `setUp()` fills up front: the leading run of
/// plain `$this->name = value;` statements and `parent::setUp();` calls, where
/// no value touches `$this` beyond a createMock() receiver. A class declaring
/// a constructor could read them before setUp() runs and gets nothing.
fn set_up_assigned(class: &StmtClass<'_>) -> Option<HashSet<String>> {
    let set_up = find_method(class, "setUp")?;
    if find_method(class, "__construct").is_some() {
        return None;
    }
    let Some(Node::StmtStmtList(body)) = &set_up.stmt else {
        return None;
    };
    let mut assigned = HashSet::new();
    for statement in body.stmts.iter().flatten() {
        let Node::StmtExpression(expression) = statement else {
            break;
        };
        if is_parent_set_up_call(expression.expr.as_ref()) {
            continue;
        }
        let Some(Node::ExprAssign(assign)) = &expression.expr else {
            break;
        };
        let Some(name) = this_property_name(assign.var.as_ref()) else {
            break;
        };
        if assign.expr.as_ref().is_some_and(mentions_this) {
            break;
        }
        assigned.insert(name.to_string());
    }
    Some(assigned)
}

/// Whether an expression uses `$this`, other than as the receiver of a
/// createMock() call.
fn mentions_this(expr: &Node<'_>) -> bool {
    let mut found = false;
    inspect(expr, &mut |node| {
        if found {
            return false;
        }
        if is_this_create_mock(node) {
            if let Node::ExprMethodCall(call) = node {
                for argument in call.args.iter().flatten() {
                    found = found || mentions_this(argument);
                }
            }
            return false;
        }
        if variable_name(Some(node)) == Some("$this") {
            found = true;
        }
        !found
    });
    found
}

fn is_parent_set_up_call(expr: Option<&Node<'_>>) -> bool {
    let Some(Node::ExprStaticCall(call)) = expr else {
        return false;
    };
    last_name_part(call.class.as_ref()).eq_ignore_ascii_case("parent")
        && identifier_name(call.call.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("setUp"))
}

fn find_method<'t, 'a>(class: &'t StmtClass<'a>, method_name: &str) -> Option<&'t StmtClassMethod<'a>> {
    class.stmts.iter().flatten().find_map(|statement| match statement {
        Node::StmtClassMethod(method)
            if identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case(method_name)) =>
        {
            Some(&**method)
        }
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::ast::Arena;
    use php_parser::version::Version;
    use php_parser::{Config, parse};

    use super::AddPrivatePropertyType;
    use rustor_base::classresolver::Registry;
    use rustor_base::classsignature::Collector;
    use rustor_base::rector::{FileContext, Rule};
    use rustor_base::testing::{apply_and_print, assert_rule, print, with_root};

    fn check(source: &str, expected: &str) {
        assert_rule(&AddPrivatePropertyType::new(None), source, expected);
    }

    fn check_with_signatures(source: &str, expected: &str) {
        let declarations =
            "<?php\nnamespace Lib;\nfinal class Data {\n    public string $name;\n    public $loose;\n}\n";
        let mut signatures = Collector::new();
        with_root(declarations, |_, root| signatures.collect(root));
        let rule = AddPrivatePropertyType::with_collector(Some(Version::new(8, 1)), None, Arc::new(signatures));
        assert_rule(&rule, source, expected);
    }

    fn check_guarded(guard: &str, expected: &str) {
        let source = format!(
            "<?php\nfinal class Loader\n{{\n    private $loader;\n\n    public function set($loader)\n    {{\n        {guard}\n\n        $this->loader = $loader;\n    }}\n}}"
        );
        let actual = apply_and_print(&AddPrivatePropertyType::new(None), &source);
        assert!(actual.contains(expected), "expected {expected}, got:\n{actual}");
    }

    fn setter(property: &str, parameter: &str) -> String {
        format!(
            "<?php
final class Person
{{
    {property}

    public function setName({parameter}): void
    {{
        $this->name = $name;
    }}
}}"
        )
    }

    fn constructed(class_keyword: &str, property: &str, body: &str) -> String {
        format!(
            "<?php
{class_keyword} Person
{{
    {property}

    public function __construct(string $name)
    {{
        {body}
    }}
}}"
        )
    }

    fn assigned(property: &str, value: &str) -> String {
        format!(
            "<?php
namespace Shop;

use Shop\\Model\\Entry;

final class Basket
{{
    {property}

    public function fill(): void
    {{
        $this->item = {value};
    }}
}}"
        )
    }

    #[test]
    fn skips_below_php_74() {
        let source = "<?php
class Counter
{
    private $count = 0;
}";
        let arena = Arena::new();
        let result = parse(
            &arena,
            source.as_bytes(),
            Config {
                version: Some(Version::new(7, 3)),
            },
        )
        .expect("supported version");
        let mut root = result.root.expect("root node");
        let context = FileContext::new(&arena, &mut root);
        assert!(!AddPrivatePropertyType::new(Some(Version::new(7, 3))).apply(&mut root, &context));
        assert_eq!(print(&root), source);
    }

    #[test]
    fn inline_public() {
        let source = r"<?php
final class Settings
{
    public $config = null;

    protected $name;

    public function run()
    {
        $this->config = new \stdClass();
        $this->name = 'settings';
    }
}";
        let expected = r"<?php
final class Settings
{
    public ?\stdClass $config = null;

    protected ?string $name = null;

    public function run()
    {
        $this->config = new \stdClass();
        $this->name = 'settings';
    }
}";
        let mut rule = AddPrivatePropertyType::new(None);
        rule.configure(r#"{"inline_public": true}"#).expect("configure");
        assert_rule(&rule, source, expected);
        check(source, source);
    }

    #[test]
    fn types_an_int_property_from_its_default() {
        check(
            r#"<?php
class Counter
{
    private $count = 0;
}"#,
            r#"<?php
class Counter
{
    private int $count = 0;
}"#,
        );
    }

    #[test]
    fn joins_the_comments_above_a_trimmed_docblock_line_by_line() {
        check(
            r#"<?php
class Counter
{
    // a note

    /**
     * Counts things
     *
     * @var int
     */
    private $count = 0;
}"#,
            r#"<?php
class Counter
{
    // a note
    /**
     * Counts things
     */
    private int $count = 0;
}"#,
        );
    }

    #[test]
    fn types_an_int_property_from_its_strict_setter_and_getter_starting_at_zero() {
        check(
            r#"<?php
final class Counter
{
    private $count;

    public function getCount(): int
    {
        return $this->count;
    }

    public function setCount(int $count): void
    {
        $this->count = $count;
    }
}"#,
            r#"<?php
final class Counter
{
    private int $count = 0;

    public function getCount(): int
    {
        return $this->count;
    }

    public function setCount(int $count): void
    {
        $this->count = $count;
    }
}"#,
        );
    }

    #[test]
    fn types_a_string_property_from_its_strict_setter_and_getter_starting_empty() {
        check(
            r#"<?php
final class ViewMeta
{
    private $title;

    public function getTitle(): string
    {
        return $this->title;
    }

    public function setTitle(string $title): void
    {
        $this->title = $title;
    }
}"#,
            r#"<?php
final class ViewMeta
{
    private string $title = '';

    public function getTitle(): string
    {
        return $this->title;
    }

    public function setTitle(string $title): void
    {
        $this->title = $title;
    }
}"#,
        );
    }

    #[test]
    fn replaces_a_null_default_of_a_strict_string_setter_and_getter_with_an_empty_string() {
        check(
            r#"<?php
final class Person
{
    private $name = null;

    public function setName(string $name): void
    {
        $this->name = $name;
    }

    public function getName(): string
    {
        return $this->name;
    }
}"#,
            r#"<?php
final class Person
{
    private string $name = '';

    public function setName(string $name): void
    {
        $this->name = $name;
    }

    public function getName(): string
    {
        return $this->name;
    }
}"#,
        );
    }

    fn check_for(rector_rule: &str, source: &str, expected: &str) {
        let mut rule = AddPrivatePropertyType::new(None);
        rule.only_rector_rules(&[rector_rule.to_string()]);
        assert_rule(&rule, source, expected);
    }

    #[test]
    fn types_from_the_writes_only_for_typed_property_from_assigns() {
        check_for(
            "TypedPropertyFromAssignsRector",
            r#"<?php
final class Person
{
    private $name = null;

    public function setName(string $name): void
    {
        $this->name = $name;
    }

    public function getName(): string
    {
        return $this->name;
    }
}"#,
            r#"<?php
final class Person
{
    private ?string $name = null;

    public function setName(string $name): void
    {
        $this->name = $name;
    }

    public function getName(): string
    {
        return $this->name;
    }
}"#,
        );
    }

    #[test]
    fn types_from_a_setter_and_getter_only_for_property_type_from_strict_setter_getter() {
        let source = r#"<?php
final class Lister
{
    private $listPath;

    public function __construct(string $listPath)
    {
        $this->listPath = $listPath;
    }
}"#;
        check_for("PropertyTypeFromStrictSetterGetterRector", source, source);
        check_for(
            "PropertyTypeFromStrictSetterGetterRector",
            r#"<?php
final class Person
{
    private $name = null;

    public function setName(string $name): void
    {
        $this->name = $name;
    }

    public function getName(): string
    {
        return $this->name;
    }
}"#,
            r#"<?php
final class Person
{
    private string $name = '';

    public function setName(string $name): void
    {
        $this->name = $name;
    }

    public function getName(): string
    {
        return $this->name;
    }
}"#,
        );
    }

    #[test]
    fn types_a_string_property_from_its_default() {
        check(
            r#"<?php
class Counter
{
    private $label = 'start';
}"#,
            r#"<?php
class Counter
{
    private string $label = 'start';
}"#,
        );
    }

    #[test]
    fn types_an_array_property_from_its_default() {
        check(
            r#"<?php
class Counter
{
    private $items = [];
}"#,
            r#"<?php
class Counter
{
    private array $items = [];
}"#,
        );
    }

    #[test]
    fn types_a_bool_property_from_its_default() {
        check(
            r#"<?php
class Counter
{
    private $enabled = false;
}"#,
            r#"<?php
class Counter
{
    private bool $enabled = false;
}"#,
        );
    }

    #[test]
    fn types_when_every_assignment_matches_the_default_type() {
        check(
            r#"<?php
class Counter
{
    private $count = 0;
    public function reset()
    {
        $this->count = 5;
    }
}"#,
            r#"<?php
class Counter
{
    private int $count = 0;
    public function reset()
    {
        $this->count = 5;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_property_assigned_a_differing_literal_type_untouched() {
        check(
            r#"<?php
class Counter
{
    private $count = 0;
    public function set()
    {
        $this->count = 'many';
    }
}"#,
            r#"<?php
class Counter
{
    private $count = 0;
    public function set()
    {
        $this->count = 'many';
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_property_assigned_a_non_literal_value_untouched() {
        check(
            r#"<?php
class Counter
{
    private $count = 0;
    public function set($value)
    {
        $this->count = $value;
    }
}"#,
            r#"<?php
class Counter
{
    private $count = 0;
    public function set($value)
    {
        $this->count = $value;
    }
}"#,
        );
    }

    #[test]
    fn types_an_int_property_with_an_int_compound_assignment() {
        check(
            r#"<?php
class Counter
{
    private $count = 0;
    public function bump()
    {
        $this->count += 1;
    }
}"#,
            r#"<?php
class Counter
{
    private int $count = 0;
    public function bump()
    {
        $this->count += 1;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_property_bound_by_reference_untouched() {
        check(
            r#"<?php
class Counter
{
    private $count = 0;
    public function alias()
    {
        $ref = &$this->count;
    }
}"#,
            r#"<?php
class Counter
{
    private $count = 0;
    public function alias()
    {
        $ref = &$this->count;
    }
}"#,
        );
    }

    #[test]
    fn types_when_only_a_dimension_write_touches_the_property() {
        check(
            r#"<?php
class Counter
{
    private $items = [];
    public function push($value)
    {
        $this->items[] = $value;
    }
}"#,
            r#"<?php
class Counter
{
    private array $items = [];
    public function push($value)
    {
        $this->items[] = $value;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_property_without_a_default_untouched() {
        check(
            r#"<?php
class Counter
{
    private $count;
}"#,
            r#"<?php
class Counter
{
    private $count;
}"#,
        );
    }

    #[test]
    fn leaves_a_null_default_untouched() {
        check(
            r#"<?php
class Counter
{
    private $count = null;
}"#,
            r#"<?php
class Counter
{
    private $count = null;
}"#,
        );
    }

    #[test]
    fn leaves_an_already_typed_property_untouched() {
        check(
            r#"<?php
class Counter
{
    private int $count = 0;
}"#,
            r#"<?php
class Counter
{
    private int $count = 0;
}"#,
        );
    }

    #[test]
    fn leaves_a_public_property_untouched() {
        check(
            r#"<?php
class Counter
{
    public $count = 0;
}"#,
            r#"<?php
class Counter
{
    public $count = 0;
}"#,
        );
    }

    #[test]
    fn leaves_a_protected_property_untouched() {
        check(
            r#"<?php
class Counter
{
    protected $count = 0;
}"#,
            r#"<?php
class Counter
{
    protected $count = 0;
}"#,
        );
    }

    #[test]
    fn types_a_static_property_from_its_default() {
        check(
            r#"<?php
class Counter
{
    private static $count = 0;
}"#,
            r#"<?php
class Counter
{
    private static int $count = 0;
}"#,
        );
    }

    #[test]
    fn types_a_static_property_assigned_this_as_nullable_self() {
        check(
            r#"<?php
final class Registry
{
    private static $instance = null;

    private function __construct()
    {
        static::$instance = $this;
    }
}"#,
            r#"<?php
final class Registry
{
    private static ?self $instance = null;

    private function __construct()
    {
        static::$instance = $this;
    }
}"#,
        );
    }

    #[test]
    fn types_a_static_property_written_through_its_class_name_and_self() {
        check(
            r#"<?php
namespace App;

class Registry
{
    private static $instance;

    public function register(): void
    {
        Registry::$instance = $this;
        self::$instance = null;
    }
}"#,
            r#"<?php
namespace App;

class Registry
{
    private static ?self $instance = null;

    public function register(): void
    {
        Registry::$instance = $this;
        self::$instance = null;
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_static_property_nullable_though_the_constructor_assigns_it() {
        check(
            r#"<?php
final class Registry
{
    private static $instance;

    public function __construct()
    {
        self::$instance = $this;
    }
}"#,
            r#"<?php
final class Registry
{
    private static ?self $instance = null;

    public function __construct()
    {
        self::$instance = $this;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_property_assigned_this_inside_a_closure_untouched() {
        check(
            r#"<?php
final class Registry
{
    private static $instance;

    public function register(): void
    {
        $callback = function () {
            self::$instance = $this;
        };
    }
}"#,
            r#"<?php
final class Registry
{
    private static $instance;

    public function register(): void
    {
        $callback = function () {
            self::$instance = $this;
        };
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_static_property_written_through_another_class_expression_untouched() {
        check(
            r#"<?php
final class Registry
{
    private static $count = 0;

    public function reset(string $className): void
    {
        $className::$count = 'none';
    }
}"#,
            r#"<?php
final class Registry
{
    private static $count = 0;

    public function reset(string $className): void
    {
        $className::$count = 'none';
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_static_property_untouched_when_a_computed_static_name_is_written() {
        check(
            r#"<?php
final class Registry
{
    private static $count = 0;

    public function reset(string $name): void
    {
        self::$$name = 'none';
    }
}"#,
            r#"<?php
final class Registry
{
    private static $count = 0;

    public function reset(string $name): void
    {
        self::$$name = 'none';
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_static_property_bound_by_reference_untouched() {
        check(
            r#"<?php
final class Registry
{
    private static $count = 0;

    public function bind(): void
    {
        $reference = &self::$count;
    }
}"#,
            r#"<?php
final class Registry
{
    private static $count = 0;

    public function bind(): void
    {
        $reference = &self::$count;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_multi_name_property_declaration_untouched() {
        check(
            r#"<?php
class Counter
{
    private $first = 0, $second = 1;
}"#,
            r#"<?php
class Counter
{
    private $first = 0, $second = 1;
}"#,
        );
    }

    #[test]
    fn drops_a_sole_var_tag_restating_the_added_type() {
        check(
            r#"<?php
class Counter
{
    /**
     * @var array
     */
    private $items = [];
}"#,
            r#"<?php
class Counter
{
    private array $items = [];
}"#,
        );
    }

    #[test]
    fn drops_a_single_line_var_tag_naming_the_property() {
        check(
            r#"<?php
class Counter
{
    /** @var int $count */
    private $count = 0;
}"#,
            r#"<?php
class Counter
{
    private int $count = 0;
}"#,
        );
    }

    #[test]
    fn drops_the_var_tag_but_keeps_the_description() {
        check(
            r#"<?php
class Counter
{
    /**
     * The key is queue ID.
     *
     * @var array
     */
    private $items = [];
}"#,
            r#"<?php
class Counter
{
    /**
     * The key is queue ID.
     */
    private array $items = [];
}"#,
        );
    }

    #[test]
    fn keeps_a_var_tag_more_specific_than_the_added_type() {
        check(
            r#"<?php
class Counter
{
    /**
     * @var array<string, int>
     */
    private $items = [];
}"#,
            r#"<?php
class Counter
{
    /**
     * @var array<string, int>
     */
    private array $items = [];
}"#,
        );
    }

    #[test]
    fn leaves_a_property_with_a_doctrine_column_annotation_alone() {
        check(
            r#"<?php
final class User
{
    /**
     * @ORM\Column(name="userID", type="integer")
     */
    private $id = '0';
}"#,
            r#"<?php
final class User
{
    /**
     * @ORM\Column(name="userID", type="integer")
     */
    private $id = '0';
}"#,
        );
    }

    #[test]
    fn leaves_a_property_with_a_doctrine_association_attribute_alone() {
        check(
            r#"<?php
final class User
{
    #[ORM\ManyToMany(targetEntity: Group::class)]
    private $groups = [];
}"#,
            r#"<?php
final class User
{
    #[ORM\ManyToMany(targetEntity: Group::class)]
    private $groups = [];
}"#,
        );
    }

    #[test]
    fn leaves_every_property_of_a_doctrine_entity_alone() {
        check(
            r#"<?php
#[ORM\Entity]
final class User
{
    private $name = '';
}"#,
            r#"<?php
#[ORM\Entity]
final class User
{
    private $name = '';
}"#,
        );
    }

    #[test]
    fn still_types_a_property_whose_docblock_maps_nothing() {
        check(
            r#"<?php
final class User
{
    /**
     * Display name, see @link https://example.com/Column
     */
    private $name = '';
}"#,
            r#"<?php
final class User
{
    /**
     * Display name, see @link https://example.com/Column
     */
    private string $name = '';
}"#,
        );
    }

    #[test]
    fn types_a_property_a_setter_fills_from_a_typed_parameter() {
        check(
            &setter("private $name = 'John';", "string $name"),
            &setter("private string $name = 'John';", "string $name"),
        );
    }

    #[test]
    fn types_a_null_default_as_nullable_from_a_setter() {
        check(
            &setter("private $name = null;", "string $name"),
            &setter("private ?string $name = null;", "string $name"),
        );
    }

    #[test]
    fn types_a_null_default_as_nullable_from_a_nullable_setter() {
        check(
            &setter("private $name = null;", "?string $name"),
            &setter("private ?string $name = null;", "?string $name"),
        );
    }

    #[test]
    fn types_a_property_without_default_as_nullable_spelling_out_its_null_default() {
        check(
            &setter("private $name;", "string $name"),
            &setter("private ?string $name = null;", "string $name"),
        );
    }

    #[test]
    fn drops_a_var_tag_the_nullable_type_covers() {
        check(
            &setter("/** @var string */\n    private $name;", "string $name"),
            &setter("private ?string $name = null;", "string $name"),
        );
    }

    #[test]
    fn types_a_property_the_constructor_assigns_first_as_not_nullable() {
        check(
            &constructed("final class", "private $name;", "$this->name = $name;"),
            &constructed("final class", "private string $name;", "$this->name = $name;"),
        );
    }

    #[test]
    fn types_a_property_both_constructor_branches_assign_as_not_nullable() {
        check(
            &constructed(
                "final class",
                "private $name;",
                "if (rand(0, 1)) {\n            $this->name = 'a';\n        } else {\n            $this->name = $name;\n        }",
            ),
            &constructed(
                "final class",
                "private string $name;",
                "if (rand(0, 1)) {\n            $this->name = 'a';\n        } else {\n            $this->name = $name;\n        }",
            ),
        );
    }

    #[test]
    fn keeps_nullable_when_one_constructor_branch_skips_the_assign() {
        check(
            &constructed(
                "final class",
                "private $name;",
                "if (rand(0, 1)) {\n            $this->name = 'a';\n        }",
            ),
            &constructed(
                "final class",
                "private ?string $name = null;",
                "if (rand(0, 1)) {\n            $this->name = 'a';\n        }",
            ),
        );
    }

    #[test]
    fn keeps_nullable_when_the_constructor_can_return_early() {
        check(
            &constructed(
                "final class",
                "private $name;",
                "if ($name === '') {\n            return;\n        }\n        $this->name = $name;",
            ),
            &constructed(
                "final class",
                "private ?string $name = null;",
                "if ($name === '') {\n            return;\n        }\n        $this->name = $name;",
            ),
        );
    }

    #[test]
    fn keeps_nullable_when_the_constructor_reaches_the_object_first() {
        check(
            &constructed(
                "final class",
                "private $name;",
                "$this->boot();\n        $this->name = $name;",
            ),
            &constructed(
                "final class",
                "private ?string $name = null;",
                "$this->boot();\n        $this->name = $name;",
            ),
        );
    }

    #[test]
    fn types_a_property_assigned_after_the_object_is_stored_as_not_nullable() {
        check(
            &constructed(
                "final class",
                "private static $instance;\n    private $name;",
                "self::$instance = $this;\n        $this->name = $name;",
            ),
            &constructed(
                "final class",
                "private static ?self $instance = null;\n    private string $name;",
                "self::$instance = $this;\n        $this->name = $name;",
            ),
        );
    }

    #[test]
    fn keeps_nullable_when_project_code_runs_after_the_object_is_stored() {
        check(
            &constructed(
                "final class",
                "private static $instance;\n    private $name;",
                "self::$instance = $this;\n        boot();\n        $this->name = $name;",
            ),
            &constructed(
                "final class",
                "private static ?self $instance = null;\n    private ?string $name = null;",
                "self::$instance = $this;\n        boot();\n        $this->name = $name;",
            ),
        );
    }

    #[test]
    fn keeps_nullable_in_a_class_a_child_could_extend() {
        check(
            &constructed("class", "private $name;", "$this->name = $name;"),
            &constructed("class", "private ?string $name = null;", "$this->name = $name;"),
        );
    }

    fn check_in_project(project: &str, source: &str, expected: &str) {
        let mut registry = Registry::new();
        with_root(source, |_, root| registry.collect(root));
        with_root(project, |_, root| registry.collect(root));
        let rule = AddPrivatePropertyType::with_collector(None, Some(Arc::new(registry)), Arc::new(Collector::new()));
        assert_rule(&rule, source, expected);
    }

    #[test]
    fn types_a_property_of_a_class_no_scanned_class_extends_as_not_nullable() {
        check_in_project(
            "<?php\nclass Other {}",
            &constructed("class", "private $name;", "$this->name = $name;"),
            &constructed("class", "private string $name;", "$this->name = $name;"),
        );
    }

    #[test]
    fn keeps_nullable_in_a_class_a_scanned_class_extends() {
        check_in_project(
            "<?php\nclass Child extends Person\n{\n    public function __construct()\n    {\n    }\n}",
            &constructed("class", "private $name;", "$this->name = $name;"),
            &constructed("class", "private ?string $name = null;", "$this->name = $name;"),
        );
    }

    #[test]
    fn keeps_nullable_in_an_abstract_class() {
        check_in_project(
            "<?php\nclass Other {}",
            &constructed("abstract class", "private $name;", "$this->name = $name;"),
            &constructed(
                "abstract class",
                "private ?string $name = null;",
                "$this->name = $name;",
            ),
        );
    }

    #[test]
    fn keeps_nullable_for_a_parameter_that_accepts_null() {
        check(
            &constructed("final class", "private $name;", "$this->name = $name;").replacen(
                "(string $name)",
                "(?string $name)",
                1,
            ),
            &constructed("final class", "private ?string $name = null;", "$this->name = $name;").replacen(
                "(string $name)",
                "(?string $name)",
                1,
            ),
        );
    }

    #[test]
    fn types_a_property_of_a_class_using_a_trait() {
        check(
            &setter("use SomeTrait;\n\n    private $name = '';", "string $name"),
            &setter("use SomeTrait;\n\n    private string $name = '';", "string $name"),
        );
    }

    #[test]
    fn leaves_a_property_a_used_trait_declares_untouched() {
        let source = "<?php
trait Named
{
    private $name = '';
}

final class Person
{
    use Named;

    private $name = '';

    private $count = 0;
}";
        check(source, &source.replace("private $count", "private int $count"));
    }

    #[test]
    fn leaves_a_property_a_used_trait_writes_untouched() {
        let source = "<?php
trait Naming
{
    public function rename()
    {
        $this->name = new stdClass;
    }
}

final class Person
{
    use Naming;

    private $name = 'John';

    private $count = 0;

    public function setName(string $name): void
    {
        $this->name = $name;
    }

    public function getName(): string
    {
        return $this->name;
    }
}";
        check(source, &source.replace("private $count", "private int $count"));
    }

    #[test]
    fn types_a_nullable_setter_of_a_non_null_default_as_nullable_as_rector_does() {
        check(
            &setter("private $name = '';", "?string $name"),
            &setter("private ?string $name = '';", "?string $name"),
        );
    }

    #[test]
    fn leaves_a_setter_of_another_type_untouched() {
        check(
            &setter("private $name = 0;", "string $name"),
            &setter("private $name = 0;", "string $name"),
        );
    }

    #[test]
    fn types_a_property_assigned_a_variadic_parameter_as_array() {
        let source = "<?php
namespace humhub\\helpers;

use yii\\base\\StaticInstanceTrait;

class ConfigHelper implements StaticInstanceInterface
{
    use StaticInstanceTrait;

    private $humhub = [];
    private $dynamic = [];

    public function setHumhub(array ...$config): static
    {
        $this->humhub = $config;

        return $this;
    }

    public function setDynamic(...$config): static
    {
        $this->dynamic = $config;

        return $this;
    }
}";
        check(
            source,
            &source
                .replace("private $humhub", "private array $humhub")
                .replace("private $dynamic", "private array $dynamic"),
        );
    }

    #[test]
    fn leaves_a_property_assigned_a_rebound_variadic_parameter_untouched() {
        let source = "<?php
final class Config
{
    private $items = [];

    public function set(string ...$items): void
    {
        $items = implode(',', $items);
        $this->items = $items;
    }
}";
        check(source, source);
    }

    #[test]
    fn types_a_property_assigned_a_concatenation_as_string() {
        let source = "<?php
class ExportResult extends BaseObject
{
    /**
     * @var string temporary files directory name
     */
    private $tempFileName;

    public function getTempFileName()
    {
        if ($this->tempFileName === null) {
            $basePath = Yii::getAlias('@runtime/export');
            $this->tempFileName = $basePath . DIRECTORY_SEPARATOR . uniqid(time(), true);
        }
        return $this->tempFileName;
    }
}";
        check(
            source,
            &source.replace("private $tempFileName;", "private ?string $tempFileName = null;"),
        );
    }

    #[test]
    fn leaves_a_property_assigned_a_concatenation_and_an_int_union_typed_on_php_74() {
        let source = "<?php
final class Label
{
    private $text;

    public function set(string $prefix, int $count): void
    {
        $this->text = $prefix . $count;
        $this->text = $count;
    }
}";
        assert_rule(&AddPrivatePropertyType::new(Some(Version::new(7, 4))), source, source);
    }

    #[test]
    fn leaves_an_untyped_setter_untouched() {
        check(
            &setter("private $name = '';", "$name"),
            &setter("private $name = '';", "$name"),
        );
    }

    #[test]
    fn types_a_property_filled_with_a_new_object_by_its_imported_class() {
        check(
            &assigned("private $item;", "new Entry(1)"),
            &assigned("private ?\\Shop\\Model\\Entry $item = null;", "new Entry(1)"),
        );
    }

    #[test]
    fn types_a_property_filled_with_a_new_object_by_a_namespace_relative_name() {
        check(
            &assigned("private $item;", "new Model\\Entry(1)"),
            &assigned("private ?\\Shop\\Model\\Entry $item = null;", "new Model\\Entry(1)"),
        );
    }

    #[test]
    fn types_a_property_filled_with_an_anonymous_class_as_its_parent() {
        check(
            &assigned("private $item;", "new class extends Entry {}"),
            &assigned(
                "private ?\\Shop\\Model\\Entry $item = null;",
                "new class extends Entry {}",
            ),
        );
    }

    #[test]
    fn drops_a_short_var_tag_naming_the_class_the_body_spells_the_same_way() {
        check(
            &assigned("/** @var Entry|null */\n    private $item;", "new Entry(1)"),
            &assigned("private ?\\Shop\\Model\\Entry $item = null;", "new Entry(1)"),
        );
    }

    #[test]
    fn types_a_property_a_setter_fills_from_a_class_typed_parameter() {
        check(
            &setter("private $name;", "\\Closure $name"),
            &setter("private ?\\Closure $name = null;", "\\Closure $name"),
        );
    }

    #[test]
    fn types_a_property_a_setter_fills_from_an_iterable_parameter() {
        check(
            &setter("private $name;", "iterable $name"),
            &setter("private ?iterable $name = null;", "iterable $name"),
        );
    }

    #[test]
    fn leaves_a_property_filled_with_objects_of_different_classes_untouched() {
        check(
            &assigned(
                "private $item;",
                "new Entry(1);\n        $this->item = new \\DateTime()",
            ),
            &assigned(
                "private $item;",
                "new Entry(1);\n        $this->item = new \\DateTime()",
            ),
        );
    }

    #[test]
    fn leaves_a_property_filled_with_new_self_or_new_static_untouched() {
        check(
            &assigned("private $item;", "new static()"),
            &assigned("private $item;", "new static()"),
        );
    }

    #[test]
    fn leaves_a_property_filled_with_an_anonymous_class_without_parent_untouched() {
        check(
            &assigned("private $item;", "new class {}"),
            &assigned("private $item;", "new class {}"),
        );
    }

    #[test]
    fn leaves_a_property_filled_with_a_new_object_and_a_literal_default_untouched() {
        check(
            &assigned("private $item = false;", "new Entry(1)"),
            &assigned("private $item = false;", "new Entry(1)"),
        );
    }

    #[test]
    fn leaves_a_property_a_setter_fills_from_a_callable_parameter_untouched() {
        check(
            &setter("private $name;", "callable $name"),
            &setter("private $name;", "callable $name"),
        );
    }

    #[test]
    fn types_a_null_default_as_a_nullable_array_from_an_append() {
        check(
            &assigned("private $item = null;", "null;\n        $this->item[] = 1"),
            &assigned("private ?array $item = null;", "null;\n        $this->item[] = 1"),
        );
    }

    #[test]
    fn joins_writes_of_different_types_into_a_union() {
        check(
            &assigned("private $item = 'none';", "1;\n        $this->item = 'one'"),
            &assigned("private int|string $item = 'none';", "1;\n        $this->item = 'one'"),
        );
    }

    #[test]
    fn types_a_closure_write_as_closure_and_widens_false_to_bool() {
        check(
            &assigned("private $item;", "function () {};\n        $this->item = false"),
            &assigned(
                "private \\Closure|bool|null $item = null;",
                "function () {};\n        $this->item = false",
            ),
        );
    }

    #[test]
    fn types_parse_url_with_a_component_by_that_component() {
        check(
            &assigned("private $item = null;", "parse_url('', PHP_URL_HOST)"),
            &assigned("private string|bool|null $item = null;", "parse_url('', PHP_URL_HOST)"),
        );
    }

    #[test]
    fn types_an_appended_property_filled_with_an_object_as_a_union_with_array_as_rector_does() {
        check(
            &assigned("private $item;", "new \\ArrayObject();\n        $this->item[] = 1"),
            &assigned(
                "private \\ArrayObject|array|null $item = null;",
                "new \\ArrayObject();\n        $this->item[] = 1",
            ),
        );
    }

    #[test]
    fn leaves_a_property_only_written_under_a_key_untouched() {
        check(
            &assigned("private $item = null;", "null;\n        $this->item['key'] = 1"),
            &assigned("private $item = null;", "null;\n        $this->item['key'] = 1"),
        );
    }

    #[test]
    fn leaves_a_rebound_parameter_untouched() {
        check(
            r#"<?php
final class Person
{
    private $name = '';

    public function setName(string $name): void
    {
        $name = trim($name) ?: null;
        $this->name = $name;
    }
}"#,
            r#"<?php
final class Person
{
    private $name = '';

    public function setName(string $name): void
    {
        $name = trim($name) ?: null;
        $this->name = $name;
    }
}"#,
        );
    }

    #[test]
    fn leaves_an_unset_property_untouched() {
        check(
            r#"<?php
final class Person
{
    private $name = '';

    public function reset(): void
    {
        unset($this->name);
    }
}"#,
            r#"<?php
final class Person
{
    private $name = '';

    public function reset(): void
    {
        unset($this->name);
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_property_written_by_destructuring_untouched() {
        check(
            r#"<?php
final class Person
{
    private $name = '';

    public function fill(array $values, string $field): void
    {
        [$this->name, $other] = $values;
    }
}"#,
            r#"<?php
final class Person
{
    private $name = '';

    public function fill(array $values, string $field): void
    {
        [$this->name, $other] = $values;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_property_written_by_nested_list_destructuring_untouched() {
        check(
            r#"<?php
final class Person
{
    private $name = '';

    public function fill(array $values, string $field): void
    {
        list($first, list($this->name)) = $values;
    }
}"#,
            r#"<?php
final class Person
{
    private $name = '';

    public function fill(array $values, string $field): void
    {
        list($first, list($this->name)) = $values;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_foreach_value_target_property_untouched() {
        check(
            r#"<?php
final class Person
{
    private $name = '';

    public function fill(array $values, string $field): void
    {
        foreach ($values as $this->name) {
        }
    }
}"#,
            r#"<?php
final class Person
{
    private $name = '';

    public function fill(array $values, string $field): void
    {
        foreach ($values as $this->name) {
        }
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_foreach_key_target_property_untouched() {
        check(
            r#"<?php
final class Person
{
    private $name = '';

    public function fill(array $values, string $field): void
    {
        foreach ($values as $this->name => $value) {
        }
    }
}"#,
            r#"<?php
final class Person
{
    private $name = '';

    public function fill(array $values, string $field): void
    {
        foreach ($values as $this->name => $value) {
        }
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_property_bound_by_reference_in_an_array_untouched() {
        check(
            r#"<?php
final class Person
{
    private $name = '';

    public function fill(array $values, string $field): void
    {
        $references = [&$this->name];
    }
}"#,
            r#"<?php
final class Person
{
    private $name = '';

    public function fill(array $values, string $field): void
    {
        $references = [&$this->name];
    }
}"#,
        );
    }

    #[test]
    fn leaves_every_property_untouched_when_a_computed_name_is_written() {
        check(
            r#"<?php
final class Person
{
    private $name = '';

    public function fill(array $values, string $field): void
    {
        $this->$field = 5;
    }
}"#,
            r#"<?php
final class Person
{
    private $name = '';

    public function fill(array $values, string $field): void
    {
        $this->$field = 5;
    }
}"#,
        );
    }

    #[test]
    fn types_a_createmock_assignment_in_a_test_as_a_nullable_mock_object() {
        check(
            r#"<?php
use PHPUnit\Framework\TestCase;

class ServiceTest extends TestCase
{
    private $mock;

    public function testRun(): void
    {
        $this->mock = $this->createMock(Service::class);
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;

class ServiceTest extends TestCase
{
    private ?\PHPUnit\Framework\MockObject\MockObject $mock = null;

    public function testRun(): void
    {
        $this->mock = $this->createMock(Service::class);
    }
}"#,
        );
    }

    #[test]
    fn types_a_property_setup_fills_in_a_final_test_case_as_a_non_nullable_mock_object() {
        check(
            r#"<?php
use PHPUnit\Framework\TestCase;

final class ServiceTest extends TestCase
{
    private $mock;

    protected function setUp(): void
    {
        $this->mock = $this->createMock(Service::class);
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;

final class ServiceTest extends TestCase
{
    private \PHPUnit\Framework\MockObject\MockObject $mock;

    protected function setUp(): void
    {
        $this->mock = $this->createMock(Service::class);
    }
}"#,
        );
    }

    #[test]
    fn types_a_property_setup_fills_after_parent_setup_as_non_nullable() {
        check(
            r#"<?php
use PHPUnit\Framework\TestCase;

final class ServiceTest extends TestCase
{
    private $mock;

    protected function setUp(): void
    {
        parent::setUp();
        $this->mock = $this->createMock(Service::class);
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;

final class ServiceTest extends TestCase
{
    private \PHPUnit\Framework\MockObject\MockObject $mock;

    protected function setUp(): void
    {
        parent::setUp();
        $this->mock = $this->createMock(Service::class);
    }
}"#,
        );
    }

    #[test]
    fn types_a_property_setup_fills_in_a_test_case_no_subclass_extends_as_non_nullable() {
        check(
            r#"<?php
use PHPUnit\Framework\TestCase;

class ServiceTest extends TestCase
{
    private $mock;

    protected function setUp(): void
    {
        $this->mock = $this->createMock(Service::class);
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;

class ServiceTest extends TestCase
{
    private \PHPUnit\Framework\MockObject\MockObject $mock;

    protected function setUp(): void
    {
        $this->mock = $this->createMock(Service::class);
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_property_nullable_when_a_subclass_replaces_setup() {
        check(
            r#"<?php
use PHPUnit\Framework\TestCase;

class ServiceTest extends TestCase
{
    private $mock;

    protected function setUp(): void
    {
        $this->mock = $this->createMock(Service::class);
    }
}

final class ChildServiceTest extends ServiceTest
{
    protected function setUp(): void
    {
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;

class ServiceTest extends TestCase
{
    private ?\PHPUnit\Framework\MockObject\MockObject $mock = null;

    protected function setUp(): void
    {
        $this->mock = $this->createMock(Service::class);
    }
}

final class ChildServiceTest extends ServiceTest
{
    protected function setUp(): void
    {
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_property_nullable_when_setup_could_read_it_before_assigning_it() {
        check(
            r#"<?php
use PHPUnit\Framework\TestCase;

final class ServiceTest extends TestCase
{
    private $mock;

    protected function setUp(): void
    {
        $this->prepare();
        $this->mock = $this->createMock(Service::class);
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;

final class ServiceTest extends TestCase
{
    private ?\PHPUnit\Framework\MockObject\MockObject $mock = null;

    protected function setUp(): void
    {
        $this->prepare();
        $this->mock = $this->createMock(Service::class);
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_property_nullable_when_the_test_case_declares_a_constructor() {
        check(
            r#"<?php
use PHPUnit\Framework\TestCase;

final class ServiceTest extends TestCase
{
    private $mock;

    public function __construct()
    {
        parent::__construct('test');
    }

    protected function setUp(): void
    {
        $this->mock = $this->createMock(Service::class);
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;

final class ServiceTest extends TestCase
{
    private ?\PHPUnit\Framework\MockObject\MockObject $mock = null;

    public function __construct()
    {
        parent::__construct('test');
    }

    protected function setUp(): void
    {
        $this->mock = $this->createMock(Service::class);
    }
}"#,
        );
    }

    #[test]
    fn keeps_a_property_nullable_when_another_method_writes_null() {
        check(
            r#"<?php
use PHPUnit\Framework\TestCase;

final class ServiceTest extends TestCase
{
    private $mock;

    protected function setUp(): void
    {
        $this->mock = $this->createMock(Service::class);
    }

    protected function tearDown(): void
    {
        $this->mock = null;
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;

final class ServiceTest extends TestCase
{
    private ?\PHPUnit\Framework\MockObject\MockObject $mock = null;

    protected function setUp(): void
    {
        $this->mock = $this->createMock(Service::class);
    }

    protected function tearDown(): void
    {
        $this->mock = null;
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_createmock_assignment_outside_a_test_case_untouched() {
        check(
            r#"<?php
use PHPUnit\Framework\TestCase;

final class Service extends Base
{
    private $mock;

    protected function setUp(): void
    {
        $this->mock = $this->createMock(Service::class);
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;

final class Service extends Base
{
    private $mock;

    protected function setUp(): void
    {
        $this->mock = $this->createMock(Service::class);
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_createmock_assignment_untouched_when_the_class_declares_createmock() {
        check(
            r#"<?php
use PHPUnit\Framework\TestCase;

final class ServiceTest extends TestCase
{
    private $mock;

    protected function setUp(): void
    {
        $this->mock = $this->createMock(Service::class);
    }

    private function createMock(string $className)
    {
        return null;
    }
}"#,
            r#"<?php
use PHPUnit\Framework\TestCase;

final class ServiceTest extends TestCase
{
    private $mock;

    protected function setUp(): void
    {
        $this->mock = $this->createMock(Service::class);
    }

    private function createMock(string $className)
    {
        return null;
    }
}"#,
        );
    }

    #[test]
    fn copies_the_type_of_the_fetched_property_from_signatures() {
        check_with_signatures(
            "<?php\nfinal class Handler\n{\n    private $name;\n\n    public function __construct(\\Lib\\Data $data)\n    {\n        $this->name = $data->name;\n    }\n}",
            "<?php\nfinal class Handler\n{\n    private string $name;\n\n    public function __construct(\\Lib\\Data $data)\n    {\n        $this->name = $data->name;\n    }\n}",
        );
    }

    #[test]
    fn leaves_an_untyped_fetched_property_untouched_from_signatures() {
        check_with_signatures(
            "<?php\nfinal class Handler\n{\n    private $name;\n\n    public function __construct(\\Lib\\Data $data)\n    {\n        $this->name = $data->loose;\n    }\n}",
            "<?php\nfinal class Handler\n{\n    private $name;\n\n    public function __construct(\\Lib\\Data $data)\n    {\n        $this->name = $data->loose;\n    }\n}",
        );
    }

    #[test]
    fn types_from_a_method_exists_guard() {
        check_guarded(
            "if (! method_exists($loader, 'load')) {\n            return;\n        }",
            "private object|string|null $loader = null;",
        );
    }

    #[test]
    fn types_from_an_is_string_guard() {
        check_guarded(
            "if (! is_string($loader)) {\n            return;\n        }",
            "private ?string $loader = null;",
        );
    }

    #[test]
    fn types_a_parameter_handed_to_a_call_by_value() {
        check_guarded(
            "if (! is_string($loader)) {\n            return;\n        }\n        trim($loader);",
            "private ?string $loader = null;",
        );
    }

    #[test]
    fn keeps_a_guard_that_does_not_exit() {
        check_guarded(
            "if (! is_string($loader)) {\n            echo 1;\n        }",
            "private $loader;",
        );
    }
    #[test]
    fn types_a_property_assigned_an_interpolated_string() {
        check(
            r#"<?php
class FiderBridge
{
    private $posturi;
    public function collect($num)
    {
        $this->posturi = "$this->instance/posts/$num";
    }
}"#,
            r#"<?php
class FiderBridge
{
    private ?string $posturi = null;
    public function collect($num)
    {
        $this->posturi = "$this->instance/posts/$num";
    }
}"#,
        );
    }

    #[test]
    fn types_a_property_from_own_class_constants() {
        check(
            r#"<?php
class ReutersBridge
{
    const NAME = 'Reuters';
    const VERSION = '1.0';
    private $feedName = self::NAME;
    private $version;
    public function collect($section)
    {
        $this->feedName = $section . ' | Reuters';
        $this->version = self::VERSION;
    }
}"#,
            r#"<?php
class ReutersBridge
{
    const NAME = 'Reuters';
    const VERSION = '1.0';
    private string $feedName = self::NAME;
    private ?string $version = null;
    public function collect($section)
    {
        $this->feedName = $section . ' | Reuters';
        $this->version = self::VERSION;
    }
}"#,
        );
    }

    #[test]
    fn types_a_property_assigned_a_local_string() {
        check(
            r#"<?php
class IKWYDBridge
{
    private $uri;
    public function collect($ip)
    {
        $root = self::URI . 'en/peer/?ip=' . $ip;
        $this->uri = $root;
    }
}"#,
            r#"<?php
class IKWYDBridge
{
    private ?string $uri = null;
    public function collect($ip)
    {
        $root = self::URI . 'en/peer/?ip=' . $ip;
        $this->uri = $root;
    }
}"#,
        );
    }

    #[test]
    fn types_a_property_assigned_a_ternary_and_a_this_method_call() {
        check(
            r#"<?php
class VkVideoBridge
{
    private $feedName;
    public function collect(array $gallery, string $html)
    {
        if ($gallery) {
            $this->feedName = isset($gallery['name']) ? html_entity_decode($gallery['name']) : null;
        } else {
            $this->feedName = $this->extractPageTitle($html);
        }
    }
    private function extractPageTitle(string $html): ?string
    {
        return null;
    }
}"#,
            r#"<?php
class VkVideoBridge
{
    private ?string $feedName = null;
    public function collect(array $gallery, string $html)
    {
        if ($gallery) {
            $this->feedName = isset($gallery['name']) ? html_entity_decode($gallery['name']) : null;
        } else {
            $this->feedName = $this->extractPageTitle($html);
        }
    }
    private function extractPageTitle(string $html): ?string
    {
        return null;
    }
}"#,
        );
    }

    #[test]
    fn types_a_property_assigned_a_dynamic_new_as_object() {
        check(
            r#"<?php
class FormatImplementationTest
{
    private $obj;
    private function setFormat($path): void
    {
        $this->obj = new $this->class();
    }
}"#,
            r#"<?php
class FormatImplementationTest
{
    private ?object $obj = null;
    private function setFormat($path): void
    {
        $this->obj = new $this->class();
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_property_assigned_a_parent_constant_or_an_undeclared_method_untouched() {
        let source = r#"<?php
class Bridge extends BaseBridge
{
    private $name;
    private $uri;
    public function collect()
    {
        $this->name = self::PARENT_NAME;
        $this->uri = $this->inherited();
    }
}"#;
        check(source, source);
    }

    #[test]
    fn adds_float_to_an_int_property_with_a_compound_assignment_to_float() {
        check(
            r#"<?php
final class CompoundAssignToFloat
{
    private $total = 0;

    private $ratio = 10;

    private $count = 0;

    private $name = '';

    public function add(float $price, int $count, string $name)
    {
        $this->total += $price;
        $this->ratio /= 4;
        $this->count += $count;
        $this->name .= $name;
    }
}"#,
            r#"<?php
final class CompoundAssignToFloat
{
    private int|float $total = 0;

    private int|float $ratio = 10;

    private int $count = 0;

    private string $name = '';

    public function add(float $price, int $count, string $name)
    {
        $this->total += $price;
        $this->ratio /= 4;
        $this->count += $count;
        $this->name .= $name;
    }
}"#,
        );
    }

    #[test]
    fn adds_float_for_a_compound_assignment_after_a_constructor_assignment() {
        check(
            r#"<?php
final class CompoundAssignAfterConstructorAssign
{
    private $total;

    public function __construct()
    {
        $this->total = 0;
    }

    public function add(float $price)
    {
        $this->total += $price;
    }
}"#,
            r#"<?php
final class CompoundAssignAfterConstructorAssign
{
    private int|float $total;

    public function __construct()
    {
        $this->total = 0;
    }

    public function add(float $price)
    {
        $this->total += $price;
    }
}"#,
        );
    }

    #[test]
    fn keeps_float_for_a_compound_assignment_on_a_float_property() {
        check(
            r#"<?php
final class CompoundAssignOnFloatKeepsFloat
{
    private $total = 0.0;

    public function add(int $amount)
    {
        $this->total += $amount;
    }
}"#,
            r#"<?php
final class CompoundAssignOnFloatKeepsFloat
{
    private float $total = 0.0;

    public function add(int $amount)
    {
        $this->total += $amount;
    }
}"#,
        );
    }

    #[test]
    fn keeps_int_for_a_compound_assignment_on_another_class() {
        check(
            r#"<?php
final class CompoundAssignOnOtherClassKeepsInt
{
    private $total = 0;

    public function add(\stdClass $other)
    {
        $other->total += 1.5;
    }
}"#,
            r#"<?php
final class CompoundAssignOnOtherClassKeepsInt
{
    private int $total = 0;

    public function add(\stdClass $other)
    {
        $other->total += 1.5;
    }
}"#,
        );
    }

    #[test]
    fn adds_float_for_pow_and_minus_compound_assignments() {
        check(
            r#"<?php
final class CompoundAssignPowAndMinus
{
    private $power = 2;

    private $diff = 10;

    private $product = 1;

    public function run(int $exponent, int $factor)
    {
        $this->power **= $exponent;
        $this->diff -= 1.5;
        $this->product *= $factor;
    }
}"#,
            r#"<?php
final class CompoundAssignPowAndMinus
{
    private int|float $power = 2;

    private int|float $diff = 10;

    private int $product = 1;

    public function run(int $exponent, int $factor)
    {
        $this->power **= $exponent;
        $this->diff -= 1.5;
        $this->product *= $factor;
    }
}"#,
        );
    }

    #[test]
    fn adds_float_for_a_compound_assignment_to_a_static_property() {
        check(
            r#"<?php
final class CompoundAssignStaticProperty
{
    private static $sum = 0;

    public static function add()
    {
        self::$sum += 0.5;
    }
}"#,
            r#"<?php
final class CompoundAssignStaticProperty
{
    private static int|float $sum = 0;

    public static function add()
    {
        self::$sum += 0.5;
    }
}"#,
        );
    }

    #[test]
    fn adds_float_for_a_compound_assignment_of_an_untyped_operand() {
        check(
            r#"<?php
final class CompoundAssignUntypedOperand
{
    private $total = 0;

    public function add($value)
    {
        $this->total += $value;
    }
}"#,
            r#"<?php
final class CompoundAssignUntypedOperand
{
    private int|float $total = 0;

    public function add($value)
    {
        $this->total += $value;
    }
}"#,
        );
    }

    #[test]
    fn skips_a_compound_assignment_to_float_on_php_74() {
        let source = r#"<?php
final class SkipCompoundAssignToFloatOnPhp74
{
    private $total = 0;

    public function add(float $price)
    {
        $this->total += $price;
    }
}"#;
        assert_rule(&AddPrivatePropertyType::new(Some(Version::new(7, 4))), source, source);
    }

    #[test]
    fn adds_float_for_a_compound_assignment_on_another_object_of_the_class() {
        check(
            "<?php\nfinal class Foo\n{\n    private $total = 0;\n\n    public function add(self $other)\n    {\n        $other->total += 1.5;\n    }\n}",
            "<?php\nfinal class Foo\n{\n    private int|float $total = 0;\n\n    public function add(self $other)\n    {\n        $other->total += 1.5;\n    }\n}",
        );
    }
}
