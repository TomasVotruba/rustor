//! Adds a type to an untyped private property of a PHPUnit test case that
//! `setUp()` fills, read from the assigned value: a literal, `new` of a plainly
//! named class, or `$this->createMock()`, which gives `MockObject` and folds
//! the mocked class from a `@var` tag into an intersection there. Requires
//! PHP 7.4+. The property is typed only when `setUp()` assigns it up front,
//! nothing else writes it and no subclass can replace `setUp()`.
//!
//! The add-mock-object-property-type variant ports
//! TypedPropertyFromCreateMockAssignRector: a property of any visibility the
//! class only ever writes a `$this->createMock()` or null to becomes
//! `MockObject`, nullable with `= null` when a write stores null or nothing
//! assigns it up front.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{Arena, IntoNode, Node, StmtClass, StmtClassMethod, StmtPropertyList};
use php_parser::token::{Token, TokenId};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::jmspropertytype::null_default;
use rustor_base::rule::internal::localcallee::is_this;
use rustor_base::rule::internal::methodreturn::file_registry;
use rustor_base::rule::internal::nodeutil::{identifier_name, is_boolean_constant, name_text, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};
use rustor_base::rule::internal::phpunit::TestClasses;
use rustor_base::rule::internal::propertyinit::has_modifier;
use rustor_base::rule::internal::propertywrite;
use rustor_base::rule::internal::setupvartype::add_property_type;
use rustor_base::rule::internal::tokens;

const MOCK_OBJECT_TYPE: &str = "\\PHPUnit\\Framework\\MockObject\\MockObject";
const MOCK_OBJECT_CLASS: &str = "PHPUnit\\Framework\\MockObject\\MockObject";

/// Types test properties from what `setUp()` assigns them.
#[derive(Default)]
pub struct AddPrivatePropertySetupType {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
    mock_object: bool,
}

impl AddPrivatePropertySetupType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddPrivatePropertySetupType {
            php_version,
            class_registry: None,
            mock_object: false,
        }
    }

    /// Resolves subclasses against project-wide data, so a subclass `setUp()`
    /// declared in another file is seen and blocks the change.
    pub fn with_registry(php_version: Option<Version>, class_registry: Arc<Registry>) -> Self {
        AddPrivatePropertySetupType {
            php_version,
            class_registry: Some(class_registry),
            mock_object: false,
        }
    }

    /// Types only the properties the class only ever writes a
    /// `$this->createMock()` or null to, as `MockObject`. A plain MockObject
    /// type loses the mocked class, so it belongs to the phpunit set.
    pub fn mock_object(php_version: Option<Version>) -> Self {
        AddPrivatePropertySetupType {
            php_version,
            class_registry: None,
            mock_object: true,
        }
    }

    /// [`Self::mock_object`] with project-wide subclasses.
    pub fn mock_object_with_registry(php_version: Option<Version>, class_registry: Arc<Registry>) -> Self {
        AddPrivatePropertySetupType {
            php_version,
            class_registry: Some(class_registry),
            mock_object: true,
        }
    }
}

impl Rule for AddPrivatePropertySetupType {
    fn name(&self) -> &'static str {
        if self.mock_object {
            return "add-mock-object-property-type";
        }
        "add-private-property-setup-type"
    }

    fn needles(&self) -> &'static [&'static str] {
        if self.mock_object { &["createmock"] } else { &["setup"] }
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
        let test_classes = TestClasses::with_class_registry(root, self.class_registry.as_deref());
        let arena = context.arena;
        let mock_object = self.mock_object;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if matches!(node, Node::StmtClass(class) if class.name.is_some() && test_classes.is_test_case(class)) {
                if mock_object {
                    changed |= type_mock_properties(arena, node);
                } else {
                    changed |= type_set_up_properties(arena, node, class_registry);
                }
            }
            true
        });
        changed
    }
}

/// A `setUp()` property to type: its statement index, the type and the
/// rewritten docblock, when the `@var` tag folds into an intersection.
struct SetUpTyping {
    index: usize,
    type_name: String,
    docblock: Option<(usize, String)>,
}

/// Ports TypedPropertyFromStrictSetUpRector.
fn type_set_up_properties<'a>(arena: &'a Arena, class_node: &mut Node<'a>, class_registry: &Registry) -> bool {
    let typings = set_up_typings(class_node, class_registry);
    let Node::StmtClass(class) = class_node else {
        return false;
    };
    let Some(statements) = class.stmts.as_mut() else {
        return false;
    };
    let mut changed = false;
    for typing in typings {
        let Some(Node::StmtPropertyList(list)) = statements.get_mut(typing.index) else {
            continue;
        };
        if let Some((doc_index, value)) = &typing.docblock
            && let Some(carrier) = docblock::property_leading_token_mut(list)
        {
            docblock::update(arena, carrier, *doc_index, value);
        }
        add_property_type(arena, list, &typing.type_name);
        changed = true;
    }
    changed
}

fn set_up_typings(class_node: &Node<'_>, class_registry: &Registry) -> Vec<SetUpTyping> {
    let mut typings = Vec::new();
    let Node::StmtClass(class) = class_node else {
        return typings;
    };
    let Some(set_up) = find_method(class, "setUp") else {
        return typings;
    };
    if !set_up_always_runs(class, class_registry) {
        return typings;
    }
    let statements = class.stmts.as_deref().unwrap_or_default();
    // a used trait body runs inside the class and may write any property
    if statements
        .iter()
        .any(|statement| matches!(statement, Node::StmtTraitUse(_)))
    {
        return typings;
    }
    let Some(Node::StmtStmtList(set_up_body)) = &set_up.stmt else {
        return typings;
    };
    let writes = propertywrite::collect(class_node);
    if writes.computed {
        return typings;
    }
    let assignments = leading_assignments(set_up_body.stmts.as_deref().unwrap_or_default());

    for (index, statement) in statements.iter().enumerate() {
        let Node::StmtPropertyList(list) = statement else {
            continue;
        };
        let Some(name) = typeable_property(list) else {
            continue;
        };
        if writes.counts.get(name) != Some(&1) {
            continue;
        }
        let Some(value) = assignments.get(name) else {
            continue;
        };
        let Some(type_name) = value_type(value) else {
            continue;
        };
        let mut docblock = None;
        if type_name == MOCK_OBJECT_TYPE {
            match intersect_var_tag(list) {
                Some(rewritten) => docblock = rewritten,
                None => continue,
            }
        }
        typings.push(SetUpTyping {
            index,
            type_name,
            docblock,
        });
    }
    typings
}

/// Whether no subclass can replace `setUp()`.
fn set_up_always_runs(class: &StmtClass<'_>, class_registry: &Registry) -> bool {
    if has_modifier(class.modifiers.as_deref(), "final") {
        return true;
    }
    let Some(class_fqn) = attributes_resolved_name(&class.attributes) else {
        return false;
    };
    class_registry
        .descendant_overrides(class_fqn, "setUp")
        .is_some_and(|overrides| overrides.is_empty())
}

/// Each property `setUp()` fills with a plain `$this->name = value;`, mapped
/// to that value. Only the leading run of such statements and
/// `parent::setUp();` calls counts: anything else could read a property before
/// it is assigned.
fn leading_assignments<'t, 'a>(statements: &'t [Node<'a>]) -> HashMap<&'a str, &'t Node<'a>> {
    let mut assignments = HashMap::new();
    for statement in statements {
        let Node::StmtExpression(expression) = statement else {
            break;
        };
        if is_parent_set_up_call(expression.expr.as_ref()) {
            continue;
        }
        let Some(Node::ExprAssign(assign)) = &expression.expr else {
            break;
        };
        let Some(property_name) = this_property_name(assign.var.as_ref()) else {
            break;
        };
        if let Some(value) = &assign.expr {
            assignments.insert(property_name, value);
        }
    }
    assignments
}

fn is_parent_set_up_call(expr: Option<&Node<'_>>) -> bool {
    let Some(Node::ExprStaticCall(call)) = expr else {
        return false;
    };
    let Some(Node::Name(class_name)) = &call.class else {
        return false;
    };
    let Some([Node::NamePart(part)]) = class_name.parts.as_deref() else {
        return false;
    };
    text(part.value).eq_ignore_ascii_case("parent")
        && identifier_name(call.call.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("setUp"))
}

/// The type an assigned value's syntax fixes.
fn value_type(expr: &Node<'_>) -> Option<String> {
    let type_name = match expr {
        Node::ScalarLnumber(_) => "int",
        Node::ScalarDnumber(_) => "float",
        Node::ScalarString(_) | Node::ScalarEncapsed(_) | Node::ScalarHeredoc(_) => "string",
        Node::ExprArray(_) => "array",
        Node::ExprConstFetch(fetch) if is_boolean_constant(fetch) => "bool",
        Node::ExprNew(new) => return new_class_name(new.class.as_ref()),
        Node::ExprMethodCall(_) if is_this_create_mock(expr) => MOCK_OBJECT_TYPE,
        _ => return None,
    };
    Some(type_name.to_string())
}

/// `Foo` from `new Foo()`; a single-part name resolves the same in a property
/// type. `self`, `static`, `parent`, qualified, dynamic and anonymous classes
/// are unresolved.
fn new_class_name(class: Option<&Node<'_>>) -> Option<String> {
    let Some(Node::Name(name)) = class else {
        return None;
    };
    let Some([Node::NamePart(part)]) = name.parts.as_deref() else {
        return None;
    };
    let value = text(part.value);
    if matches!(value.to_lowercase().as_str(), "self" | "static" | "parent") {
        return None;
    }
    Some(value.to_string())
}

fn is_this_create_mock(expr: &Node<'_>) -> bool {
    let Node::ExprMethodCall(call) = expr else {
        return false;
    };
    is_this(call.var.as_ref())
        && identifier_name(call.method.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("createMock"))
}

/// Folds a mocked class named by the property's `@var` tag into
/// `MockObject&Class`, the type the mock really has: the docblock index and
/// its new text, or none to keep it. None overall when the tag is too complex
/// to fold, leaving the property untyped.
fn intersect_var_tag(list: &StmtPropertyList<'_>) -> Option<Option<(usize, String)>> {
    let Some(leading) = docblock::property_leading_token(list) else {
        return Some(None);
    };
    let free_floating = leading.free_floating.unwrap_or_default();
    let Some(doc_index) = docblock::comment_index(free_floating) else {
        return Some(None);
    };
    let value = text(free_floating[doc_index].value);
    let matches = var_tag_types(value);
    let &[(type_start, type_end)] = matches.as_slice() else {
        return if matches.is_empty() { Some(None) } else { None };
    };
    let var_type = &value[type_start..type_end];
    if var_type.contains("MockObject") {
        return Some(None);
    }
    if !is_class_name(var_type) {
        return None;
    }
    Some(Some((
        doc_index,
        format!(
            "{}{MOCK_OBJECT_TYPE}&{var_type}{}",
            &value[..type_start],
            &value[type_end..]
        ),
    )))
}

/// The byte ranges of the types every `@var\s+(\S+)` match captures.
fn var_tag_types(value: &str) -> Vec<(usize, usize)> {
    let bytes = value.as_bytes();
    let is_space = |byte: u8| matches!(byte, b'\t' | b'\n' | b'\x0c' | b'\r' | b' ');
    let mut matches = Vec::new();
    let mut position = 0;
    while let Some(offset) = value[position..].find("@var") {
        let tag_end = position + offset + "@var".len();
        let mut type_start = tag_end;
        while type_start < bytes.len() && is_space(bytes[type_start]) {
            type_start += 1;
        }
        let mut type_end = type_start;
        while type_end < bytes.len() && !is_space(bytes[type_end]) {
            type_end += 1;
        }
        if type_start == tag_end || type_end == type_start {
            position = position + offset + 1;
            continue;
        }
        matches.push((type_start, type_end));
        position = type_end;
    }
    matches
}

/// Whether the text is `\\?[A-Za-z_][A-Za-z0-9_]*(\\[A-Za-z_][A-Za-z0-9_]*)*`.
fn is_class_name(name: &str) -> bool {
    let name = name.strip_prefix('\\').unwrap_or(name);
    name.split('\\').all(|segment| {
        let mut characters = segment.chars();
        characters
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
            && characters.all(|character| character.is_ascii_alphanumeric() || character == '_')
    })
}

/// The name, without `$`, of the single private, non-static, untyped property
/// without a default that a list declares.
fn typeable_property<'a>(list: &StmtPropertyList<'a>) -> Option<&'a str> {
    if list.r#type.is_some() || list.hooks.is_some() {
        return None;
    }
    if !has_modifier(list.modifiers.as_deref(), "private") || has_modifier(list.modifiers.as_deref(), "static") {
        return None;
    }
    let [Node::StmtProperty(property)] = list.props.as_deref()? else {
        return None;
    };
    if property.expr.is_some() {
        return None;
    }
    let Some(Node::ExprVariable(variable)) = &property.var else {
        return None;
    };
    identifier_name(variable.name.as_ref())?.strip_prefix('$')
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
    if !is_this(fetch.var.as_ref()) {
        return None;
    }
    identifier_name(fetch.prop.as_ref())
}

/// How to type one mock property: its statement index, the type and whether
/// it gets a null default.
struct MockTyping {
    index: usize,
    type_name: String,
    null_default: bool,
}

/// Ports TypedPropertyFromCreateMockAssignRector: a property of any visibility
/// the class only ever writes a `$this->createMock()` or null to is typed
/// `MockObject`, replacing a declared type other than MockObject or an
/// intersection. It turns nullable when a write stores null, or when no
/// constructor or `setUp()` assigns it up front and it has no default; the
/// nullable form then gets an explicit `= null` default.
fn type_mock_properties<'a>(arena: &'a Arena, class_node: &mut Node<'a>) -> bool {
    let typings = mock_typings(class_node);
    let Node::StmtClass(class) = class_node else {
        return false;
    };
    let Some(statements) = class.stmts.as_mut() else {
        return false;
    };
    let mut changed = false;
    for typing in typings {
        let Some(Node::StmtPropertyList(list)) = statements.get_mut(typing.index) else {
            continue;
        };
        if typing.null_default
            && let Some(Node::StmtProperty(property)) = list.props.as_mut().and_then(|props| props.first_mut())
        {
            let (equal, null) = null_default(arena);
            property.equal_tkn = Some(equal);
            property.expr = Some(null);
        }
        set_property_type(arena, list, &typing.type_name);
        changed = true;
    }
    changed
}

fn mock_typings(class_node: &Node<'_>) -> Vec<MockTyping> {
    let mut typings = Vec::new();
    let Node::StmtClass(class) = class_node else {
        return typings;
    };
    if has_dynamic_property_write(class_node) {
        return typings;
    }
    for (index, statement) in class.stmts.iter().flatten().enumerate() {
        let Node::StmtPropertyList(list) = statement else {
            continue;
        };
        if list.hooks.is_some() || is_typed_with_mock_object(list.r#type.as_ref()) {
            continue;
        }
        let Some([Node::StmtProperty(property)]) = list.props.as_deref() else {
            continue;
        };
        let Some(Node::ExprVariable(variable)) = &property.var else {
            continue;
        };
        let Some(name) = identifier_name(variable.name.as_ref()).and_then(|name| name.strip_prefix('$')) else {
            continue;
        };
        let Some((mock_writes, null_writes)) = mock_write_counts(class_node, name) else {
            continue;
        };
        if mock_writes == 0 {
            continue;
        }
        let has_default = property.expr.is_some();
        if property.expr.as_ref().is_some_and(|expr| !is_null_constant(expr)) {
            continue;
        }

        let assigned_up_front = is_assigned_up_front(class, name);
        let nullable = null_writes > 0 || (!assigned_up_front && !has_default);
        if !assigned_up_front && !nullable {
            continue;
        }
        let type_name = if nullable {
            format!("?{MOCK_OBJECT_TYPE}")
        } else {
            MOCK_OBJECT_TYPE.to_string()
        };
        typings.push(MockTyping {
            index,
            type_name,
            null_default: !assigned_up_front,
        });
    }
    typings
}

/// Whether a declared type is already MockObject, or an intersection, which is
/// used on purpose.
fn is_typed_with_mock_object(type_node: Option<&Node<'_>>) -> bool {
    let type_node = match type_node {
        Some(Node::Nullable(nullable)) => nullable.expr.as_ref(),
        type_node => type_node,
    };
    match type_node {
        Some(Node::Intersection(_)) => true,
        Some(name @ (Node::Name(_) | Node::NameFullyQualified(_))) => resolved_name(name).is_some_and(|resolved| {
            resolved
                .trim_start_matches('\\')
                .eq_ignore_ascii_case(MOCK_OBJECT_CLASS)
        }),
        _ => false,
    }
}

/// The `$this->createMock()` and null writes of a property; none for any
/// other write.
fn mock_write_counts(class_node: &Node<'_>, name: &str) -> Option<(usize, usize)> {
    let (mut mock_writes, mut null_writes, mut valid) = (0, 0, true);
    inspect(class_node, &mut |node| {
        let Node::ExprAssign(assign) = node else {
            return valid;
        };
        if let Some(Node::ExprArrayDimFetch(dimension)) = &assign.var {
            if is_local_property_fetch(dimension.var.as_ref(), name) {
                valid = false;
            }
            return valid;
        }
        if !is_local_property_fetch(assign.var.as_ref(), name) {
            return valid;
        }
        match &assign.expr {
            Some(expr) if is_null_constant(expr) => null_writes += 1,
            Some(expr) if is_this_create_mock(expr) => mock_writes += 1,
            _ => valid = false,
        }
        valid
    });
    valid.then_some((mock_writes, null_writes))
}

/// Whether a node is `$this->name`, `self::$name` or `static::$name`.
fn is_local_property_fetch(node: Option<&Node<'_>>, name: &str) -> bool {
    if let Some(fetched_name) = this_property_name(node) {
        return fetched_name == name;
    }
    let Some(Node::ExprStaticPropertyFetch(fetch)) = node else {
        return false;
    };
    if !fetch
        .class
        .as_ref()
        .is_some_and(|class| matches!(name_text(class).to_lowercase().as_str(), "self" | "static"))
    {
        return false;
    }
    let Some(Node::ExprVariable(variable)) = &fetch.prop else {
        return false;
    };
    identifier_name(variable.name.as_ref()).and_then(|fetched| fetched.strip_prefix('$')) == Some(name)
}

/// Whether the class writes a `$this->{$name}` property, which could be any.
fn has_dynamic_property_write(class_node: &Node<'_>) -> bool {
    let mut found = false;
    inspect(class_node, &mut |node| {
        if let Node::ExprAssign(assign) = node
            && let Some(Node::ExprPropertyFetch(fetch)) = &assign.var
            && is_this(fetch.var.as_ref())
            && !matches!(fetch.prop, Some(Node::Identifier(_)))
        {
            found = true;
        }
        !found
    });
    found
}

/// Ports Rector's ConstructorAssignDetector: the constructor, `setUp()` or
/// `setUpBeforeClass()` assigns the property as a statement of its own body,
/// or in both branches of a top-level if/else.
fn is_assigned_up_front(class: &StmtClass<'_>, name: &str) -> bool {
    for method_name in ["__construct", "setUp", "setUpBeforeClass"] {
        let Some(method) = find_method(class, method_name) else {
            continue;
        };
        let Some(Node::StmtStmtList(body)) = &method.stmt else {
            continue;
        };
        for statement in body.stmts.iter().flatten() {
            if is_if_else_assign(statement, name) {
                return true;
            }
            let Node::StmtExpression(expression) = statement else {
                continue;
            };
            let Some(Node::ExprAssign(assign)) = &expression.expr else {
                continue;
            };
            if !is_local_property_fetch(assign.var.as_ref(), name) {
                continue;
            }
            if !assign.expr.as_ref().is_some_and(|expr| reads_property(expr, name)) {
                return true;
            }
            break;
        }
    }
    false
}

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

/// Whether a branch made only of expression statements assigns the property.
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
            && is_local_property_fetch(assign.var.as_ref(), name)
        {
            assigned = true;
        }
    }
    assigned
}

fn reads_property(expr: &Node<'_>, name: &str) -> bool {
    let mut found = false;
    inspect(expr, &mut |node| {
        if this_property_name(Some(node)) == Some(name) {
            found = true;
        }
        !found
    });
    found
}

fn is_null_constant(expr: &Node<'_>) -> bool {
    match expr {
        Node::ExprConstFetch(fetch) => fetch
            .r#const
            .as_ref()
            .is_some_and(|name| name_text(name).eq_ignore_ascii_case("null")),
        _ => false,
    }
}

/// Declares or replaces the property list's type.
fn set_property_type<'a>(arena: &'a Arena, list: &mut StmtPropertyList<'a>, type_name: &str) {
    let Some(type_node) = &list.r#type else {
        add_property_type(arena, list, type_name);
        return;
    };
    let leading = first_token_free_floating(arena, type_node);
    let type_token = tokens::with_trivia(arena, tokens::token(arena, TokenId::T_STRING, type_name), leading);
    list.r#type = Some(
        php_parser::ast::Identifier {
            identifier_tkn: Some(type_token),
            value: type_token.value,
            ..Default::default()
        }
        .node(arena),
    );
}

/// The whitespace ahead of a declared type.
fn first_token_free_floating<'a>(arena: &'a Arena, type_node: &Node<'a>) -> tokens::Trivia<'a> {
    let token: Option<&Token<'a>> = match type_node {
        Node::Identifier(node) => node.identifier_tkn,
        Node::Nullable(node) => node.question_tkn,
        Node::Name(node) => match node.parts.as_deref().and_then(<[Node<'a>]>::first) {
            Some(Node::NamePart(part)) => part.string_tkn,
            _ => return None,
        },
        Node::NameFullyQualified(node) => node.ns_separator_tkn,
        _ => return tokens::whitespace(arena, " "),
    };
    token.and_then(|token| token.free_floating)
}

#[cfg(test)]
mod tests {
    use php_parser::ast::Arena;
    use php_parser::version::Version;
    use php_parser::{Config, parse};

    use super::AddPrivatePropertySetupType;
    use rustor_base::rector::{FileContext, Rule};
    use rustor_base::testing::{apply_and_print, print};

    fn test_case(modifier: &str, property: &str, set_up_body: &str) -> String {
        let modifier = if modifier.is_empty() {
            String::new()
        } else {
            format!("{modifier} ")
        };
        format!(
            "<?php
use PHPUnit\\Framework\\TestCase;
{modifier}class CalculatorTest extends TestCase
{{
{property}

    protected function setUp(): void
    {{
        {set_up_body}
    }}
}}"
        )
    }

    /// Both rules together, as the types and phpunit sets run them.
    fn check(source: &str, expected: &str) {
        let set_up = apply_and_print(&AddPrivatePropertySetupType::default(), source);
        let actual = apply_and_print(&AddPrivatePropertySetupType::mock_object(None), &set_up);
        assert_eq!(actual, expected);
    }

    #[test]
    fn mock_object_only_in_its_own_rule() {
        let mock_source = "<?php
use PHPUnit\\Framework\\TestCase;
final class CalculatorTest extends TestCase
{
    private $value;

    public function testValue(): void
    {
        $this->value = $this->createMock(\\stdClass::class);
    }
}";
        let literal_source = test_case("final", "    private $value;", "$this->value = 1000;");

        assert_eq!(
            apply_and_print(&AddPrivatePropertySetupType::default(), mock_source),
            mock_source
        );
        assert_eq!(
            apply_and_print(&AddPrivatePropertySetupType::mock_object(None), &literal_source),
            literal_source
        );
    }

    #[test]
    fn types_int_from_a_literal_assigned_in_set_up() {
        check(
            &test_case("final", "    private $value;", "$this->value = 1000;"),
            &test_case("final", "    private int $value;", "$this->value = 1000;"),
        );
    }

    #[test]
    fn types_a_class_after_parent_set_up() {
        let body = "parent::setUp();\n        $this->value = new Calculator();";
        check(
            &test_case("final", "    private $value;", body),
            &test_case("final", "    private Calculator $value;", body),
        );
    }

    #[test]
    fn types_mock_object_from_create_mock() {
        let body = "$this->value = $this->createMock(\\stdClass::class);";
        check(
            &test_case("final", "    private $value;", body),
            &test_case(
                "final",
                "    private \\PHPUnit\\Framework\\MockObject\\MockObject $value;",
                body,
            ),
        );
    }

    #[test]
    fn folds_the_mocked_class_from_var_into_an_intersection() {
        let body = "$this->value = $this->createMock(\\DateTime::class);";
        check(
            &test_case("final", "    /** @var \\DateTime */\n    private $value;", body),
            &test_case(
                "final",
                "    /** @var \\PHPUnit\\Framework\\MockObject\\MockObject&\\DateTime */\n    private \\PHPUnit\\Framework\\MockObject\\MockObject $value;",
                body,
            ),
        );
    }

    #[test]
    fn types_a_public_mock_property_with_mock_object() {
        let body = "$this->value = $this->createMock(\\stdClass::class);";
        check(
            &test_case("", "    public $value;", body),
            &test_case(
                "",
                "    public \\PHPUnit\\Framework\\MockObject\\MockObject $value;",
                body,
            ),
        );
    }

    #[test]
    fn replaces_a_mocked_class_type_with_mock_object() {
        let body = "$this->value = $this->createMock(\\DateTime::class);";
        check(
            &test_case("final", "    protected \\DateTime $value;", body),
            &test_case(
                "final",
                "    protected \\PHPUnit\\Framework\\MockObject\\MockObject $value;",
                body,
            ),
        );
    }

    #[test]
    fn types_a_mock_property_filled_outside_set_up_as_nullable_with_a_null_default() {
        let body = "\n    }\n\n    private function build(): void\n    {\n        $this->value = $this->createMock(\\stdClass::class);";
        check(
            &test_case("", "    protected $value;", body),
            &test_case(
                "",
                "    protected ?\\PHPUnit\\Framework\\MockObject\\MockObject $value = null;",
                body,
            ),
        );
    }

    #[test]
    fn types_a_non_final_test_case_no_subclass_extends() {
        check(
            &test_case("", "    private $value;", "$this->value = 'name';"),
            &test_case("", "    private string $value;", "$this->value = 'name';"),
        );
    }

    #[test]
    fn leaves_a_property_written_elsewhere_untouched() {
        let source = test_case(
            "final",
            "    private $value;",
            "$this->value = 1;\n    }\n\n    public function testValue(): void\n    {\n        $this->value = 'x';",
        );
        check(&source, &source);
    }

    #[test]
    fn leaves_an_assignment_after_another_statement_untouched() {
        let source = test_case(
            "final",
            "    private $value;",
            "$this->boot();\n        $this->value = 1;",
        );
        check(&source, &source);
    }

    #[test]
    fn leaves_a_property_with_a_default_untouched() {
        let source = test_case("final", "    private $value = null;", "$this->value = 1;");
        check(&source, &source);
    }

    #[test]
    fn leaves_a_protected_property_untouched() {
        let source = test_case("final", "    protected $value;", "$this->value = 1;");
        check(&source, &source);
    }

    #[test]
    fn leaves_an_unknown_value_untouched() {
        let source = test_case("final", "    private $value;", "$this->value = $this->build();");
        check(&source, &source);
    }

    #[test]
    fn leaves_a_class_that_is_no_test_case_untouched() {
        let source = "<?php
final class Calculator
{
    private $value;

    public function setUp()
    {
        $this->value = 1000;
    }
}";
        check(source, source);
    }

    #[test]
    fn leaves_a_test_case_whose_subclass_replaces_set_up_untouched() {
        let source = "<?php
use PHPUnit\\Framework\\TestCase;
class CalculatorTest extends TestCase
{
    private $value;

    protected function setUp(): void
    {
        $this->value = 1000;
    }
}
final class SpecialCalculatorTest extends CalculatorTest
{
    protected function setUp(): void
    {
    }
}";
        check(source, source);
    }

    #[test]
    fn skips_below_php_74() {
        let source = test_case("final", "    private $value;", "$this->value = 1000;");
        let arena = Arena::new();
        let result = parse(
            &arena,
            source.as_bytes(),
            Config {
                version: Some(Version::new(8, 1)),
            },
        )
        .expect("supported version");
        let mut root = result.root.expect("root node");
        let context = FileContext::new(&arena, &mut root);
        assert!(!AddPrivatePropertySetupType::new(Some(Version::new(7, 3))).apply(&mut root, &context));
        assert!(!AddPrivatePropertySetupType::mock_object(Some(Version::new(7, 3))).apply(&mut root, &context));
        assert_eq!(print(&root), source);
    }
}
