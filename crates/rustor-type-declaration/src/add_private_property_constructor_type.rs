//! Adds a type to an untyped private property the constructor fills straight
//! from a typed parameter, copying the parameter's type. A property with a
//! literal default the constructor overwrites takes the default's type when
//! every write stores a value of that type - a literal, or on PHP 8.0+ a native
//! function call - and drops the default when the constructor writes a literal
//! up front. A property without a default takes the type of the literal the
//! constructor writes up front, when every write stores that type. With the
//! project-wide signatures, a property filled from a typed property of a
//! parameter typed with one class takes that property's declared type.
//! Requires PHP 7.4+.
//!
//! The property is typed only when the constructor assigns it before anything
//! can read it, nothing else writes it and no subclass can skip the
//! constructor. A private static property filled with `self::$name =
//! $parameter;` is typed too. A public property gets a `@var` tag instead. A
//! class using a trait is handled only when every trait is scanned.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Arena, Node, Parameter, StmtClass, StmtClassMethod, StmtProperty, StmtPropertyList};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::docclass::{self, Imports};
use rustor_base::rule::internal::methodreturn::{file_registry, type_text};
use rustor_base::rule::internal::nativefunction;
use rustor_base::rule::internal::nodeutil::{identifier_name, is_boolean_constant, name_text, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::propertyinit::has_modifier;
use rustor_base::rule::internal::propertywrite;
use rustor_base::rule::internal::setupvartype::add_property_type;
use rustor_base::rule::internal::tokens;

/// Types private properties the constructor fills.
#[derive(Default)]
pub struct AddPrivatePropertyConstructorType {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
    signatures: Option<Arc<Collector>>,
}

impl AddPrivatePropertyConstructorType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddPrivatePropertyConstructorType {
            php_version,
            ..Default::default()
        }
    }

    /// Resolves subclasses against project-wide data, so a subclass
    /// constructor declared in another file is seen and blocks the change.
    pub fn with_registry(php_version: Option<Version>, class_registry: Arc<Registry>) -> Self {
        AddPrivatePropertyConstructorType {
            php_version,
            class_registry: Some(class_registry),
            signatures: None,
        }
    }

    /// Also reads the declared types of the scanned classes' properties, and
    /// what the scanned traits touch, from signatures.
    pub fn with_collector(
        php_version: Option<Version>,
        class_registry: Option<Arc<Registry>>,
        signatures: Arc<Collector>,
    ) -> Self {
        AddPrivatePropertyConstructorType {
            php_version,
            class_registry,
            signatures: Some(signatures),
        }
    }
}

impl Rule for AddPrivatePropertyConstructorType {
    fn name(&self) -> &'static str {
        "add-private-property-constructor-type"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["__construct"]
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
            imports: docclass::collect(root),
            signatures: self.signatures.as_deref(),
            // PHP 7 array and string functions return null on a bad argument
            native_calls: self
                .php_version
                .is_none_or(|version| !version.less(&Version::new(8, 0))),
        };
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if matches!(node, Node::StmtClass(_))
                && let Some(plan) = typer.plan(node)
            {
                changed |= !plan.docs.is_empty() || !plan.typings.is_empty();
                apply_plan(arena, node, plan);
            }
            true
        });
        changed
    }
}

struct Typer<'r> {
    class_registry: &'r Registry,
    imports: Imports,
    signatures: Option<&'r Collector>,
    native_calls: bool,
}

/// The edits to one class, by property list statement index.
#[derive(Default)]
struct Plan {
    /// `@var` tags for public properties.
    docs: Vec<(usize, String)>,
    typings: Vec<Typing>,
}

struct Typing {
    index: usize,
    type_name: String,
    drop_default: bool,
    /// The type a bare `@var` line restating it is dropped for.
    redundant_var: Option<String>,
}

/// A `$parameter->name` read of a constructor parameter.
struct ParameterFetch<'t, 'a> {
    parameter: &'t Parameter<'a>,
    property_name: &'a str,
}

/// A plain `$this->name = value;` whose value has a known type.
struct ValueWrite {
    type_name: String,
    in_constructor: bool,
}

impl Typer<'_> {
    fn plan(&self, class_node: &Node<'_>) -> Option<Plan> {
        let Node::StmtClass(class) = class_node else {
            return None;
        };
        let constructor = find_method(class, "__construct")?;
        if !self.constructor_always_runs(class) {
            return None;
        }
        // Doctrine's static mapping fills properties without calling the constructor
        if find_method(class, "loadMetadata").is_some() {
            return None;
        }
        // a used trait body runs inside the class and may declare or write a
        // property, as only a scanned trait can show it does not
        let trait_touched = self.trait_touched_properties(class)?;
        let Some(Node::StmtStmtList(constructor_body)) = &constructor.stmt else {
            return None;
        };
        let writes = propertywrite::collect(class_node);
        if writes.computed {
            return None;
        }
        let write_count = |name: &str| writes.counts.get(name).copied().unwrap_or_default();
        let constructor_statements = constructor_body.stmts.as_deref().unwrap_or_default();
        let parameters = parameters_by_name(constructor);

        let mut plan = Plan::default();
        self.document_public_properties(class, constructor, &parameters, &write_count, &trait_touched, &mut plan);
        self.type_static_properties(class, constructor_statements, &parameters, &trait_touched, &mut plan);

        let (assignments, fetch_assignments, literal_assigned) =
            leading_assignments(constructor_statements, &parameters);
        let value_writes = self.collect_value_writes(class_node, constructor);

        for (index, statement) in class.stmts.iter().flatten().enumerate() {
            let Node::StmtPropertyList(list) = statement else {
                continue;
            };
            let Some((property, name)) = typeable_property(list) else {
                continue;
            };
            if trait_touched.contains(name) {
                continue;
            }

            if let Some(parameter) = assignments.get(name)
                && write_count(name) == 1
            {
                if let Some(type_name) = parameter_type(parameter)
                    && reconciles_default(property)
                {
                    plan.typings.push(Typing {
                        index,
                        type_name: self.imports.qualify_type(&type_name),
                        drop_default: property.expr.is_some(),
                        redundant_var: Some(type_name),
                    });
                }
                continue;
            }

            if let Some(fetch) = fetch_assignments.get(name)
                && write_count(name) == 1
            {
                if let Some(type_name) = self.fetched_property_type(fetch)
                    && reconciles_default(property)
                {
                    plan.typings.push(Typing {
                        index,
                        type_name,
                        drop_default: property.expr.is_some(),
                        redundant_var: None,
                    });
                }
                continue;
            }

            let property_writes = value_writes.get(name).map(Vec::as_slice).unwrap_or_default();
            let Some(type_name) = default_type_kept(property, property_writes, write_count(name)).or_else(|| {
                // without a default, the literal the constructor writes up front gives the type
                (property.expr.is_none() && literal_assigned.contains(name))
                    .then(|| written_type(property_writes, write_count(name)))
                    .flatten()
            }) else {
                continue;
            };
            plan.typings.push(Typing {
                index,
                type_name: self.imports.qualify_type(&type_name),
                // the constructor overwrites the default before anything reads it
                drop_default: literal_assigned.contains(name),
                redundant_var: Some(type_name),
            });
        }
        Some(plan)
    }

    /// The properties the traits a class uses declare or write. None when a
    /// trait is not scanned, or the signatures are unknown.
    fn trait_touched_properties(&self, class: &StmtClass<'_>) -> Option<HashSet<String>> {
        let mut touched = HashSet::new();
        for statement in class.stmts.iter().flatten() {
            let Node::StmtTraitUse(trait_use) = statement else {
                continue;
            };
            let signatures = self.signatures?;
            for trait_name in trait_use.traits.iter().flatten() {
                let trait_fqn = resolved_name(trait_name)?;
                for property_name in declared_property_names(class) {
                    let (touches, known) = signatures.trait_touches_property(trait_fqn, property_name);
                    if !known {
                        return None;
                    }
                    if touches {
                        touched.insert(property_name.to_string());
                    }
                }
            }
        }
        Some(touched)
    }

    /// Each property name mapped to the plain `$this->name = value` writes
    /// whose value has a type fixed by its syntax: a literal, or a call to a
    /// native function declaring one return type.
    fn collect_value_writes(
        &self,
        class_node: &Node<'_>,
        constructor: &StmtClassMethod<'_>,
    ) -> HashMap<String, Vec<ValueWrite>> {
        let mut in_constructor = HashSet::new();
        if let Some(body) = &constructor.stmt {
            inspect(body, &mut |node| {
                if matches!(node, Node::ExprAssign(_)) {
                    in_constructor.insert(std::ptr::from_ref(node) as usize);
                }
                true
            });
        }

        let mut value_writes: HashMap<String, Vec<ValueWrite>> = HashMap::new();
        inspect(class_node, &mut |node| {
            let Node::ExprAssign(assign) = node else {
                return true;
            };
            let Some(name) = this_property_name(assign.var.as_ref()) else {
                return true;
            };
            let Some(expr) = &assign.expr else {
                return true;
            };
            let type_name = literal_type_name(expr)
                .or_else(|| self.native_calls.then(|| nativefunction::return_type(expr)).flatten());
            if let Some(type_name) = type_name {
                value_writes.entry(name.to_string()).or_default().push(ValueWrite {
                    type_name: type_name.to_string(),
                    in_constructor: in_constructor.contains(&(std::ptr::from_ref(node) as usize)),
                });
            }
            true
        });
        value_writes
    }

    /// Whether no subclass can replace the constructor, leaving the property
    /// uninitialized: the class is final or anonymous, or no collected
    /// descendant declares a constructor of its own.
    fn constructor_always_runs(&self, class: &StmtClass<'_>) -> bool {
        if class.name.is_none() || has_modifier(class.modifiers.as_deref(), "final") {
            return true;
        }
        let Some(class_fqn) = attributes_resolved_name(&class.attributes) else {
            return false;
        };
        self.class_registry
            .descendant_overrides(class_fqn, "__construct")
            .is_some_and(|overrides| overrides.is_empty())
    }

    /// The declared type of the property a fetch reads, when the parameter is
    /// typed with one class, not nullable, and the scanned signatures know the
    /// property's type.
    fn fetched_property_type(&self, fetch: &ParameterFetch<'_, '_>) -> Option<String> {
        let signatures = self.signatures?;
        if fetch.parameter.default_value.is_some() || fetch.parameter.variadic_tkn.is_some() {
            return None;
        }
        let parameter_type = fetch.parameter.r#type.as_ref()?;
        if !matches!(parameter_type, Node::Name(_) | Node::NameFullyQualified(_)) {
            return None;
        }
        let class_name = resolved_name(parameter_type)?;
        if matches!(class_name.to_lowercase().as_str(), "self" | "static" | "parent") {
            return None;
        }
        let declared = signatures.property_type(class_name, fetch.property_name, false)?;
        if declared.source.is_empty() || mentions_callable(&declared.source) {
            return None;
        }
        Some(declared.source.clone())
    }

    /// Ports the public branch of TypedPropertyFromStrictConstructorRector: a
    /// public property gets a `@var` tag naming the type every constructor
    /// write gives it, when it has no `@var` yet and nothing else writes it.
    fn document_public_properties(
        &self,
        class: &StmtClass<'_>,
        constructor: &StmtClassMethod<'_>,
        parameters: &HashMap<&str, &Parameter<'_>>,
        write_count: &dyn Fn(&str) -> usize,
        trait_touched: &HashSet<String>,
        plan: &mut Plan,
    ) {
        for (index, statement) in class.stmts.iter().flatten().enumerate() {
            let Node::StmtPropertyList(list) = statement else {
                continue;
            };
            if list.r#type.is_some() || list.hooks.is_some() {
                continue;
            }
            let modifiers = list.modifiers.as_deref();
            if has_modifier(modifiers, "private")
                || has_modifier(modifiers, "protected")
                || has_modifier(modifiers, "static")
            {
                continue;
            }
            let Some([Node::StmtProperty(property)]) = list.props.as_deref() else {
                continue;
            };
            let Some(name) = variable_name(property.var.as_ref()) else {
                continue;
            };
            let Some((type_name, writes)) = self.constructor_write_type(constructor, name, parameters) else {
                continue;
            };
            if writes != write_count(name) || trait_touched.contains(name) {
                continue;
            }
            if let Some((_, comment)) = docblock::doc_comment(docblock::property_leading_token(list))
                && docblock::count_tags(comment, "@var") > 0
            {
                continue;
            }
            let mut doc_type = self.imports.qualify_type(&type_name);
            if let Some(rest) = doc_type.strip_prefix('?') {
                doc_type = format!("{rest}|null");
            }
            plan.docs.push((index, format!("@var {doc_type}")));
        }
    }

    /// The one type every `$this->name = value` write in the constructor gives
    /// the property - a `new` of a named class, a literal or a typed parameter
    /// - with the number of those writes.
    fn constructor_write_type(
        &self,
        constructor: &StmtClassMethod<'_>,
        name: &str,
        parameters: &HashMap<&str, &Parameter<'_>>,
    ) -> Option<(String, usize)> {
        let (mut type_name, mut writes, mut valid) = (String::new(), 0, true);
        if let Some(body) = &constructor.stmt {
            inspect(body, &mut |node| {
                let Node::ExprAssign(assign) = node else {
                    return valid;
                };
                if !valid {
                    return false;
                }
                if this_property_name(assign.var.as_ref()) != Some(name) {
                    return true;
                }
                let write_type = assign
                    .expr
                    .as_ref()
                    .and_then(|expr| written_value_type(expr, parameters));
                match write_type {
                    Some(write_type) if type_name.is_empty() || type_name.eq_ignore_ascii_case(&write_type) => {
                        type_name = write_type;
                        writes += 1;
                        true
                    }
                    _ => {
                        valid = false;
                        false
                    }
                }
            });
        }
        (valid && writes > 0).then_some((type_name, writes))
    }

    /// Types a private static property the constructor fills straight from a
    /// typed parameter with `self::$name = $parameter;` in its leading run of
    /// assignments, when nothing else writes it, as Rector does.
    fn type_static_properties(
        &self,
        class: &StmtClass<'_>,
        constructor_statements: &[Node<'_>],
        parameters: &HashMap<&str, &Parameter<'_>>,
        trait_touched: &HashSet<String>,
        plan: &mut Plan,
    ) {
        let mut assigned = HashMap::new();
        for statement in constructor_statements {
            let Node::StmtExpression(expression) = statement else {
                break;
            };
            let Some(Node::ExprAssign(assign)) = &expression.expr else {
                break;
            };
            if let Some(name) = own_static_property_name(assign.var.as_ref()) {
                if let Some(value_name) = variable_name(assign.expr.as_ref())
                    && let Some(parameter) = parameters.get(value_name)
                {
                    assigned.insert(name, *parameter);
                }
                continue;
            }
            if this_property_name(assign.var.as_ref()).is_none() {
                break;
            }
        }
        if assigned.is_empty() {
            return;
        }

        let static_writes = count_static_writes(class);
        for (index, statement) in class.stmts.iter().flatten().enumerate() {
            let Node::StmtPropertyList(list) = statement else {
                continue;
            };
            if list.r#type.is_some() || list.hooks.is_some() {
                continue;
            }
            let modifiers = list.modifiers.as_deref();
            if !has_modifier(modifiers, "private") || !has_modifier(modifiers, "static") {
                continue;
            }
            let Some([Node::StmtProperty(property)]) = list.props.as_deref() else {
                continue;
            };
            let Some(name) = variable_name(property.var.as_ref()) else {
                continue;
            };
            let Some(parameter) = assigned.get(name) else {
                continue;
            };
            if static_writes.get(name) != Some(&1) || trait_touched.contains(name) {
                continue;
            }
            if let Some(type_name) = parameter_type(parameter)
                && reconciles_default(property)
            {
                plan.typings.push(Typing {
                    index,
                    type_name: self.imports.qualify_type(&type_name),
                    drop_default: property.expr.is_some(),
                    redundant_var: Some(type_name),
                });
            }
        }
    }
}

fn apply_plan<'a>(arena: &'a Arena, class_node: &mut Node<'a>, plan: Plan) {
    let Node::StmtClass(class) = class_node else {
        return;
    };
    let Some(statements) = class.stmts.as_mut() else {
        return;
    };
    for (index, tag) in plan.docs {
        if let Some(Node::StmtPropertyList(list)) = statements.get_mut(index) {
            docblock::add_tags(arena, docblock::property_leading_token_mut(list), &[tag]);
        }
    }
    for typing in plan.typings {
        let Some(Node::StmtPropertyList(list)) = statements.get_mut(typing.index) else {
            continue;
        };
        if typing.drop_default
            && let Some(Node::StmtProperty(property)) = list.props.as_mut().and_then(|props| props.first_mut())
        {
            property.equal_tkn = None;
            property.expr = None;
        }
        add_property_type(arena, list, &typing.type_name);
        if let Some(type_name) = &typing.redundant_var {
            remove_redundant_var_tag(arena, list, type_name);
        }
    }
}

fn parameters_by_name<'t, 'a>(method: &'t StmtClassMethod<'a>) -> HashMap<&'a str, &'t Parameter<'a>> {
    let mut parameters = HashMap::new();
    for parameter in method.params.iter().flatten() {
        if let Node::Parameter(parameter) = parameter
            && let Some(name) = variable_name(parameter.var.as_ref())
        {
            parameters.insert(name, &**parameter);
        }
    }
    parameters
}

fn declared_property_names<'a>(class: &StmtClass<'a>) -> Vec<&'a str> {
    let mut names = Vec::new();
    for statement in class.stmts.iter().flatten() {
        let Node::StmtPropertyList(list) = statement else {
            continue;
        };
        for property in list.props.iter().flatten() {
            if let Node::StmtProperty(property) = property
                && let Some(name) = variable_name(property.var.as_ref())
            {
                names.push(name);
            }
        }
    }
    names
}

/// The type of a property's literal default when every write the class makes
/// to the property stores a value of that same type, and the constructor
/// makes at least one of them.
fn default_type_kept(property: &StmtProperty<'_>, value_writes: &[ValueWrite], write_count: usize) -> Option<String> {
    let type_name = literal_type_name(property.expr.as_ref()?)?;
    written_type(value_writes, write_count).filter(|written| written.eq_ignore_ascii_case(type_name))
}

/// The one type every write the class makes to a property stores, the constructor making at least one of them.
fn written_type(value_writes: &[ValueWrite], write_count: usize) -> Option<String> {
    let first = value_writes.first()?;
    if value_writes.len() != write_count
        || value_writes
            .iter()
            .any(|write| !write.type_name.eq_ignore_ascii_case(&first.type_name))
    {
        return None;
    }
    value_writes
        .iter()
        .any(|write| write.in_constructor)
        .then(|| first.type_name.clone())
}

type Assignments<'t, 'a> = (
    HashMap<&'a str, &'t Parameter<'a>>,
    HashMap<&'a str, ParameterFetch<'t, 'a>>,
    HashSet<&'a str>,
);

/// Each property the constructor fills with a plain `$this->name =
/// $parameter;` mapped to that parameter, each it fills with `$this->name =
/// $parameter->property;` mapped to that fetch, and each it fills with a
/// literal. Only the leading run of such statements counts.
fn leading_assignments<'t, 'a>(
    statements: &'t [Node<'a>],
    parameters: &HashMap<&'a str, &'t Parameter<'a>>,
) -> Assignments<'t, 'a> {
    let mut assignments = HashMap::new();
    let mut fetch_assignments = HashMap::new();
    let mut literal_assigned = HashSet::new();
    for statement in statements {
        let Node::StmtExpression(expression) = statement else {
            break;
        };
        let Some(Node::ExprAssign(assign)) = &expression.expr else {
            break;
        };
        let Some(property_name) = this_property_name(assign.var.as_ref()) else {
            break;
        };
        if assign.expr.as_ref().and_then(literal_type_name).is_some() {
            literal_assigned.insert(property_name);
            continue;
        }
        if let Some(Node::ExprPropertyFetch(fetch)) = &assign.expr {
            let parameter = variable_name(fetch.var.as_ref()).and_then(|name| parameters.get(name));
            let (Some(parameter), Some(Node::Identifier(fetched_name))) = (parameter, &fetch.prop) else {
                break;
            };
            fetch_assignments.insert(
                property_name,
                ParameterFetch {
                    parameter,
                    property_name: text(fetched_name.value),
                },
            );
            continue;
        }
        let Some(value_name) = variable_name(assign.expr.as_ref()) else {
            break;
        };
        if let Some(parameter) = parameters.get(value_name) {
            assignments.insert(property_name, *parameter);
        }
    }
    (assignments, fetch_assignments, literal_assigned)
}

/// The single private, non-static, untyped property a list declares, with its
/// name.
fn typeable_property<'t, 'a>(list: &'t StmtPropertyList<'a>) -> Option<(&'t StmtProperty<'a>, &'a str)> {
    if list.r#type.is_some() || list.hooks.is_some() {
        return None;
    }
    let modifiers = list.modifiers.as_deref();
    if !has_modifier(modifiers, "private") || has_modifier(modifiers, "static") {
        return None;
    }
    let [Node::StmtProperty(property)] = list.props.as_deref()? else {
        return None;
    };
    Some((property, variable_name(property.var.as_ref())?))
}

/// The property type a parameter's value always fits. A variadic parameter
/// collects an array; a `= null` default makes a plain type implicitly
/// nullable.
fn parameter_type(parameter: &Parameter<'_>) -> Option<String> {
    if parameter.variadic_tkn.is_some() {
        return Some("array".to_string());
    }
    let parameter_type = parameter.r#type.as_ref()?;
    let type_name = type_text(parameter_type)?;
    if mentions_callable(&type_name) {
        return None;
    }
    if !admits_null(&type_name) && parameter.default_value.as_ref().is_some_and(is_null_constant) {
        // only a single named type can be made nullable with a `?`
        return matches!(
            parameter_type,
            Node::Identifier(_) | Node::Name(_) | Node::NameFullyQualified(_)
        )
        .then(|| format!("?{type_name}"));
    }
    Some(type_name)
}

/// Whether a type has a `callable` member, which a property cannot declare.
fn mentions_callable(type_name: &str) -> bool {
    type_name
        .to_lowercase()
        .split(['?', '|', '&', '(', ')'])
        .any(|member| member == "callable")
}

fn admits_null(type_name: &str) -> bool {
    let lowered = type_name.to_lowercase();
    lowered.starts_with('?')
        || lowered == "mixed"
        || lowered == "null"
        || lowered.split('|').any(|member| member == "null")
}

/// Whether a default allows typing: none, `= null` or a literal, which the
/// constructor always overwrites before anything reads it.
fn reconciles_default(property: &StmtProperty<'_>) -> bool {
    property
        .expr
        .as_ref()
        .is_none_or(|expr| is_null_constant(expr) || literal_type_name(expr).is_some())
}

/// The type a literal's syntax fixes.
fn literal_type_name(expr: &Node<'_>) -> Option<&'static str> {
    match expr {
        Node::ScalarLnumber(_) => Some("int"),
        Node::ScalarDnumber(_) => Some("float"),
        Node::ScalarString(_) => Some("string"),
        Node::ExprArray(_) => Some("array"),
        Node::ExprConstFetch(fetch) if is_boolean_constant(fetch) => Some("bool"),
        _ => None,
    }
}

fn is_null_constant(node: &Node<'_>) -> bool {
    let Node::ExprConstFetch(fetch) = node else {
        return false;
    };
    let Some(Node::Name(name)) = &fetch.r#const else {
        return false;
    };
    matches!(name.parts.as_deref(), Some([Node::NamePart(part)]) if text(part.value).eq_ignore_ascii_case("null"))
}

/// Drops a bare `@var` line that only restates the declared type, and the
/// whole docblock when nothing else is left in it.
fn remove_redundant_var_tag<'a>(arena: &'a Arena, list: &mut StmtPropertyList<'a>, type_name: &str) {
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
            if !removed && is_bare_var_line(line, type_name) {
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
    if docblock::is_empty(&new_value) {
        let trivia = docblock::remove_comment(free_floating, doc_index);
        let trivia: tokens::Trivia<'a> = (!trivia.is_empty()).then(|| &*arena.alloc_slice_copy(&trivia));
        *carrier = tokens::with_trivia(arena, carrier, trivia);
        return;
    }
    docblock::update(arena, carrier, doc_index, &new_value);
}

/// Whether a docblock line is `@var <type>`, optionally followed by the
/// property variable, naming the declared type and nothing else.
fn is_bare_var_line(line: &str, type_name: &str) -> bool {
    let line = line.trim();
    let line = line.strip_prefix("/**").unwrap_or(line);
    let line = line.strip_suffix("*/").unwrap_or(line);
    let line = line.trim();
    let line = line.strip_prefix('*').unwrap_or(line);
    let fields: Vec<&str> = line.split_whitespace().collect();
    if fields.len() < 2 || fields.len() > 3 || fields[0] != "@var" {
        return false;
    }
    if !docblock::canonical_type(fields[1]).eq_ignore_ascii_case(&docblock::canonical_type(type_name)) {
        return false;
    }
    fields.len() == 2 || fields[2].starts_with('$')
}

fn written_value_type(expr: &Node<'_>, parameters: &HashMap<&str, &Parameter<'_>>) -> Option<String> {
    if let Some(type_name) = literal_type_name(expr) {
        return Some(type_name.to_string());
    }
    if let Node::ExprNew(new) = expr {
        let class = new.class.as_ref()?;
        if !matches!(class, Node::Name(_) | Node::NameFullyQualified(_)) {
            return None;
        }
        let resolved = resolved_name(class)?;
        if matches!(resolved.to_lowercase().as_str(), "self" | "static" | "parent") {
            return None;
        }
        return Some(format!("\\{}", resolved.trim_start_matches('\\')));
    }
    let parameter = parameters.get(variable_name(Some(expr))?)?;
    parameter_type(parameter)
}

/// The name of a `self::$name` or `static::$name` fetch.
fn own_static_property_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::ExprStaticPropertyFetch(fetch)) = node else {
        return None;
    };
    match &fetch.class {
        Some(Node::Identifier(class)) if text(class.value).eq_ignore_ascii_case("static") => {}
        Some(class @ Node::Name(_)) => {
            let class_name = name_text(class);
            if !class_name.eq_ignore_ascii_case("self") && !class_name.eq_ignore_ascii_case("static") {
                return None;
            }
        }
        _ => return None,
    }
    variable_name(fetch.prop.as_ref())
}

/// The writes of every static property name made through any class; a
/// computed name counts twice under the empty name.
fn count_static_writes(class: &StmtClass<'_>) -> HashMap<String, usize> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    let mut record = |target: Option<&Node<'_>>| {
        let mut target = target;
        while let Some(Node::ExprArrayDimFetch(dimension)) = target {
            target = dimension.var.as_ref();
        }
        let Some(Node::ExprStaticPropertyFetch(fetch)) = target else {
            return;
        };
        match variable_name(fetch.prop.as_ref()) {
            Some(name) => *counts.entry(name.to_string()).or_default() += 1,
            None => *counts.entry(String::new()).or_default() += 2,
        }
    };
    for statement in class.stmts.iter().flatten() {
        inspect(statement, &mut |node| {
            match node {
                Node::ExprAssign(n) => record(n.var.as_ref()),
                Node::ExprAssignReference(n) => {
                    record(n.var.as_ref());
                    record(n.expr.as_ref());
                }
                Node::ExprAssignCoalesce(n) => record(n.var.as_ref()),
                Node::ExprAssignConcat(n) => record(n.var.as_ref()),
                Node::ExprAssignPlus(n) => record(n.var.as_ref()),
                Node::ExprAssignMinus(n) => record(n.var.as_ref()),
                Node::ExprAssignMul(n) => record(n.var.as_ref()),
                Node::ExprAssignDiv(n) => record(n.var.as_ref()),
                Node::ExprAssignMod(n) => record(n.var.as_ref()),
                Node::ExprAssignPow(n) => record(n.var.as_ref()),
                Node::ExprAssignBitwiseAnd(n) => record(n.var.as_ref()),
                Node::ExprAssignBitwiseOr(n) => record(n.var.as_ref()),
                Node::ExprAssignBitwiseXor(n) => record(n.var.as_ref()),
                Node::ExprAssignShiftLeft(n) => record(n.var.as_ref()),
                Node::ExprAssignShiftRight(n) => record(n.var.as_ref()),
                Node::ExprPreInc(n) => record(n.var.as_ref()),
                Node::ExprPreDec(n) => record(n.var.as_ref()),
                Node::ExprPostInc(n) => record(n.var.as_ref()),
                Node::ExprPostDec(n) => record(n.var.as_ref()),
                Node::StmtUnset(n) => {
                    for variable in n.vars.iter().flatten() {
                        record(Some(variable));
                    }
                }
                Node::StmtForeach(n) => {
                    record(n.key.as_ref());
                    record(n.var.as_ref());
                }
                _ => {}
            }
            true
        });
    }
    counts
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

/// The name of a `$this->name` fetch.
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

/// A variable's name without its leading `$`.
fn variable_name<'a>(node: Option<&Node<'a>>) -> Option<&'a str> {
    let Some(Node::ExprVariable(variable)) = node else {
        return None;
    };
    identifier_name(variable.name.as_ref())?.strip_prefix('$')
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::version::Version;

    use super::AddPrivatePropertyConstructorType;
    use rustor_base::testing::{apply_and_print_as, assert_rule, collector};

    const DATA_DECLARATIONS: &str =
        "<?php\nnamespace Lib;\nfinal class Data {\n    public string $name;\n    public $loose;\n}\n";
    const TRAIT_DECLARATIONS: &str = "<?php\nnamespace Lib;\ntrait Reads {\n    public function run() { $this->items->flush(); }\n}\ntrait Writes {\n    public function reset() { $this->items = null; }\n}\n";

    fn check(source: &str, expected: &str) {
        assert_rule(&AddPrivatePropertyConstructorType::new(None), source, expected);
    }

    fn check_with_signatures(declarations: &str, source: &str, expected: &str) {
        let signatures = Arc::new(collector(&[declarations]));
        let rule = AddPrivatePropertyConstructorType::with_collector(Some(Version::new(8, 1)), None, signatures);
        assert_rule(&rule, source, expected);
    }

    fn apply_on(source: &str, version: Version) -> String {
        apply_and_print_as(&AddPrivatePropertyConstructorType::new(Some(version)), source, version)
    }

    #[test]
    fn skips_below_php_74() {
        let source = r#"<?php
final class Handler
{
    private $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#;
        assert_eq!(apply_on(source, Version::new(7, 3)), source);
    }

    #[test]
    fn leaves_native_function_writes_below_php_80() {
        let source = r#"<?php
final class Handler
{
    private $options = [];

    public function __construct(array $options)
    {
        $this->options = array_merge($this->options, $options);
    }
}"#;
        assert_eq!(apply_on(source, Version::new(7, 4)), source);
    }

    #[test]
    fn types_a_property_from_the_constructor_parameter_and_drops_the_restated_var() {
        check(
            r#"<?php
final class Handler
{
    /**
     * @var string
     */
    private $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }
}"#,
            r#"<?php
final class Handler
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
    fn copies_a_nullable_class_type_and_drops_the_null_default_the_constructor_overwrites() {
        check(
            r#"<?php
final class Handler
{
    /**
     * @var stdClass|null
     */
    private $object = null;

    public function __construct(?stdClass $object)
    {
        $this->object = $object;
    }
}"#,
            r#"<?php
final class Handler
{
    private ?\stdClass $object;

    public function __construct(?stdClass $object)
    {
        $this->object = $object;
    }
}"#,
        );
    }

    #[test]
    fn drops_a_null_default_a_non_nullable_type_rejects() {
        check(
            r#"<?php
final class Handler
{
    private $object = null;

    public function __construct(stdClass $object)
    {
        $this->object = $object;
    }
}"#,
            r#"<?php
final class Handler
{
    private \stdClass $object;

    public function __construct(stdClass $object)
    {
        $this->object = $object;
    }
}"#,
        );
    }

    #[test]
    fn drops_a_literal_default_the_parameter_type_rejects() {
        check(
            r#"<?php
final class Handler
{
    private $object = false;

    public function __construct(stdClass $object)
    {
        $this->object = $object;
    }
}"#,
            r#"<?php
final class Handler
{
    private \stdClass $object;

    public function __construct(stdClass $object)
    {
        $this->object = $object;
    }
}"#,
        );
    }

    #[test]
    fn makes_a_parameter_with_a_null_default_nullable() {
        check(
            r#"<?php
final class Handler
{
    private $name;

    public function __construct(string $name = null)
    {
        $this->name = $name;
    }
}"#,
            r#"<?php
final class Handler
{
    private ?string $name;

    public function __construct(string $name = null)
    {
        $this->name = $name;
    }
}"#,
        );
    }

    #[test]
    fn types_a_variadic_parameter_as_array_and_drops_the_default_the_constructor_overwrites() {
        check(
            r#"<?php
final class Handler
{
    /**
     * @var DateTime[]
     */
    private $dates = [];

    public function __construct(DateTime ...$dates)
    {
        $this->dates = $dates;
    }
}"#,
            r#"<?php
final class Handler
{
    /**
     * @var DateTime[]
     */
    private array $dates;

    public function __construct(DateTime ...$dates)
    {
        $this->dates = $dates;
    }
}"#,
        );
    }

    #[test]
    fn types_a_non_final_class_no_subclass_constructor_can_bypass() {
        check(
            r#"<?php
class Handler
{
    private $items;

    public function __construct(array $items)
    {
        $this->items = $items;
    }
}

class ChildHandler extends Handler
{
}"#,
            r#"<?php
class Handler
{
    private array $items;

    public function __construct(array $items)
    {
        $this->items = $items;
    }
}

class ChildHandler extends Handler
{
}"#,
        );
    }

    #[test]
    fn types_a_property_from_its_literal_default_the_constructor_conditionally_overwrites_keeping_the_default() {
        check(
            r#"<?php
final class Handler
{
    /**
     * @var string
     */
    private $view = 'index';

    public function __construct(array $options)
    {
        if ($options !== []) {
            $this->view = 'admin';
        }
    }
}"#,
            r#"<?php
final class Handler
{
    private string $view = 'index';

    public function __construct(array $options)
    {
        if ($options !== []) {
            $this->view = 'admin';
        }
    }
}"#,
        );
    }

    #[test]
    fn types_a_property_from_its_literal_default_the_constructor_fills_from_a_native_function() {
        check(
            r#"<?php
final class Handler
{
    private $options = [];

    public function __construct(array $options)
    {
        $this->options = array_merge($this->options, $options);
    }
}"#,
            r#"<?php
final class Handler
{
    private array $options = [];

    public function __construct(array $options)
    {
        $this->options = array_merge($this->options, $options);
    }
}"#,
        );
    }

    #[test]
    fn drops_a_literal_default_the_constructor_overwrites_up_front_with_a_literal() {
        check(
            r#"<?php
final class Handler
{
    private $view = 'index';

    public function __construct(array $options)
    {
        $this->view = 'admin';
    }

    public function run()
    {
        $this->view = 'other';
    }
}"#,
            r#"<?php
final class Handler
{
    private string $view;

    public function __construct(array $options)
    {
        $this->view = 'admin';
    }

    public function run()
    {
        $this->view = 'other';
    }
}"#,
        );
    }

    #[test]
    fn leaves_a_property_another_method_writes() {
        let source = r#"<?php
final class Handler
{
    private $name;

    public function __construct(string $name)
    {
        $this->name = $name;
    }

    public function reset()
    {
        $this->name = null;
    }
}"#;
        check(source, source);
    }

    #[test]
    fn leaves_a_property_assigned_after_a_statement_that_could_read_it() {
        let source = r#"<?php
final class Handler
{
    private $name;

    public function __construct(string $name)
    {
        $this->boot();
        $this->name = $name;
    }
}"#;
        check(source, source);
    }

    #[test]
    fn leaves_a_property_assigned_under_a_condition() {
        let source = r#"<?php
final class Handler
{
    private $name;

    public function __construct(string $name)
    {
        if ($name !== '') {
            $this->name = $name;
        }
    }
}"#;
        check(source, source);
    }

    #[test]
    fn leaves_a_property_filled_from_an_untyped_parameter() {
        let source = r#"<?php
final class Handler
{
    private $name;

    public function __construct($name)
    {
        $this->name = $name;
    }
}"#;
        check(source, source);
    }

    #[test]
    fn leaves_a_callable_parameter_which_a_property_cannot_declare() {
        let source = r#"<?php
final class Handler
{
    private $callback;

    public function __construct(callable $callback)
    {
        $this->callback = $callback;
    }
}"#;
        check(source, source);
    }

    #[test]
    fn leaves_a_default_the_constructor_overwrites_with_a_non_literal() {
        let source = r#"<?php
final class Handler
{
    private $object = self::NONE;

    public function __construct(stdClass $object)
    {
        $this->object = $object;
    }
}"#;
        check(source, source);
    }

    #[test]
    fn leaves_a_static_property_written_elsewhere_a_protected_or_an_already_typed_property() {
        let source = r#"<?php
final class Handler
{
    private static $first;
    protected $second;
    private string $third;

    public function __construct(array $first, array $second, string $third)
    {
        self::$first = $first;
        static::$first[] = 1;
        $this->second = $second;
        $this->third = $third;
    }
}"#;
        check(source, source);
    }

    #[test]
    fn leaves_a_class_whose_subclass_declares_its_own_constructor() {
        let source = r#"<?php
class Handler
{
    private $items;

    public function __construct(array $items)
    {
        $this->items = $items;
    }
}

class ChildHandler extends Handler
{
    public function __construct()
    {
    }
}"#;
        check(source, source);
    }

    #[test]
    fn leaves_a_class_using_a_trait_that_is_not_scanned_whose_body_may_write_the_property() {
        let source = r#"<?php
final class Handler
{
    use SomeTrait;

    private $items;

    public function __construct(array $items)
    {
        $this->items = $items;
    }
}"#;
        check(source, source);
    }

    #[test]
    fn leaves_a_property_unset_elsewhere() {
        let source = r#"<?php
final class Handler
{
    private $items;

    public function __construct(array $items)
    {
        $this->items = $items;
    }

    public function clear()
    {
        unset($this->items);
    }
}"#;
        check(source, source);
    }

    #[test]
    fn leaves_a_class_with_doctrine_static_mapping() {
        let source = r#"<?php
final class Handler
{
    private $items;

    public function __construct(array $items)
    {
        $this->items = $items;
    }

    public static function loadMetadata($metadata)
    {
    }
}"#;
        check(source, source);
    }

    #[test]
    fn leaves_a_literal_default_another_method_overwrites_with_another_type() {
        let source = r#"<?php
final class Handler
{
    private $view = 'index';

    public function __construct(array $options)
    {
        $this->view = 'admin';
    }

    public function run()
    {
        $this->view = 5;
    }
}"#;
        check(source, source);
    }

    #[test]
    fn leaves_a_literal_default_another_method_overwrites_with_an_unknown_value() {
        let source = r#"<?php
final class Handler
{
    private $view = 'index';

    public function __construct(array $options)
    {
        $this->view = 'admin';
    }

    public function run($value)
    {
        $this->view = $value;
    }
}"#;
        check(source, source);
    }

    #[test]
    fn leaves_a_literal_default_written_through_another_object() {
        let source = r#"<?php
final class Handler
{
    private $view = 'index';

    public function __construct(array $options)
    {
        $this->view = 'admin';
    }

    public function copy(self $other)
    {
        $other->view = 5;
    }
}"#;
        check(source, source);
    }

    #[test]
    fn leaves_a_literal_default_the_constructor_never_writes() {
        let source = r#"<?php
final class Handler
{
    private $view = 'index';

    public function __construct(array $options)
    {
        $this->options = $options;
    }

    public function run()
    {
        $this->view = 'other';
    }
}"#;
        check(source, source);
    }

    #[test]
    fn leaves_a_literal_default_the_constructor_overwrites_with_another_type() {
        let source = r#"<?php
final class Handler
{
    private $view = 'index';

    public function __construct(array $options)
    {
        $this->view = count($options);
    }
}"#;
        check(source, source);
    }

    #[test]
    fn copies_the_type_of_the_fetched_property() {
        check_with_signatures(
            DATA_DECLARATIONS,
            "<?php\nfinal class Handler\n{\n    private $name;\n\n    public function __construct(\\Lib\\Data $data)\n    {\n        $this->name = $data->name;\n    }\n}",
            "<?php\nfinal class Handler\n{\n    private string $name;\n\n    public function __construct(\\Lib\\Data $data)\n    {\n        $this->name = $data->name;\n    }\n}",
        );
    }

    #[test]
    fn leaves_an_untyped_fetched_property_untouched() {
        check_with_signatures(
            DATA_DECLARATIONS,
            "<?php\nfinal class Handler\n{\n    private $name;\n\n    public function __construct(\\Lib\\Data $data)\n    {\n        $this->name = $data->loose;\n    }\n}",
            "<?php\nfinal class Handler\n{\n    private $name;\n\n    public function __construct(\\Lib\\Data $data)\n    {\n        $this->name = $data->loose;\n    }\n}",
        );
    }

    #[test]
    fn leaves_a_fetch_from_a_nullable_parameter_untouched() {
        check_with_signatures(
            DATA_DECLARATIONS,
            "<?php\nfinal class Handler\n{\n    private $name;\n\n    public function __construct(?\\Lib\\Data $data)\n    {\n        $this->name = $data->name;\n    }\n}",
            "<?php\nfinal class Handler\n{\n    private $name;\n\n    public function __construct(?\\Lib\\Data $data)\n    {\n        $this->name = $data->name;\n    }\n}",
        );
    }

    #[test]
    fn types_a_property_a_scanned_trait_only_reads() {
        check_with_signatures(
            TRAIT_DECLARATIONS,
            "<?php\nfinal class Handler\n{\n    use \\Lib\\Reads;\n\n    private $items;\n\n    public function __construct(array $items)\n    {\n        $this->items = $items;\n    }\n}",
            "<?php\nfinal class Handler\n{\n    use \\Lib\\Reads;\n\n    private array $items;\n\n    public function __construct(array $items)\n    {\n        $this->items = $items;\n    }\n}",
        );
    }

    #[test]
    fn leaves_a_property_a_scanned_trait_writes_untouched() {
        check_with_signatures(
            TRAIT_DECLARATIONS,
            "<?php\nfinal class Handler\n{\n    use \\Lib\\Writes;\n\n    private $items;\n\n    public function __construct(array $items)\n    {\n        $this->items = $items;\n    }\n}",
            "<?php\nfinal class Handler\n{\n    use \\Lib\\Writes;\n\n    private $items;\n\n    public function __construct(array $items)\n    {\n        $this->items = $items;\n    }\n}",
        );
    }

    #[test]
    fn types_a_static_property_the_constructor_fills_from_a_parameter() {
        check_with_signatures(
            TRAIT_DECLARATIONS,
            "<?php\nfinal class Handler\n{\n    private static $items;\n\n    public function __construct(?array $items)\n    {\n        self::$items = $items;\n    }\n}",
            "<?php\nfinal class Handler\n{\n    private static ?array $items;\n\n    public function __construct(?array $items)\n    {\n        self::$items = $items;\n    }\n}",
        );
    }

    #[test]
    fn documents_a_public_property_with_a_var_tag() {
        check_with_signatures(
            TRAIT_DECLARATIONS,
            "<?php\nfinal class Handler\n{\n    public $config;\n\n    public function __construct()\n    {\n        $this->config = new \\stdClass();\n    }\n}",
            "<?php\nfinal class Handler\n{\n    /**\n     * @var \\stdClass\n     */\n    public $config;\n\n    public function __construct()\n    {\n        $this->config = new \\stdClass();\n    }\n}",
        );
    }

    #[test]
    fn types_a_property_without_default_by_the_literal_the_constructor_writes() {
        check(
            "<?php\nfinal class Page\n{\n    private $url;\n\n    public function __construct()\n    {\n        $this->url = 'https://website.tld';\n    }\n}",
            "<?php\nfinal class Page\n{\n    private string $url;\n\n    public function __construct()\n    {\n        $this->url = 'https://website.tld';\n    }\n}",
        );
    }

    #[test]
    fn leaves_a_property_without_default_another_method_writes_another_type() {
        let source = "<?php\nfinal class Page\n{\n    private $url;\n\n    public function __construct()\n    {\n        $this->url = 'https://website.tld';\n    }\n\n    public function reset()\n    {\n        $this->url = 5;\n    }\n}";
        check(source, source);
    }
}
