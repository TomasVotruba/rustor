//! Moves container lookups of a class to constructor injection, the way Rector's ClassDependencyManipulator adds
//! dependencies.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{
    Arena, ExprMethodCall, ExprPropertyFetch, ExprVariable, IntoNode, Node, StmtClass, StmtClassMethod,
};
use php_parser::token::TokenId;
use php_parser::version::Version;

use super::argumentvalue::positional_argument;
use super::autowirednarrow::variable_name;
use super::logoutsubscriber::member_indent;
use super::name::{is_class_name, is_identifier};
use crate::rule::internal::classmember::parse_members;
use crate::rule::internal::doctrine::node_address;
use crate::rule::internal::localcallee::is_this;
use crate::rule::internal::nodeutil::{self, has_attribute, has_modifier, identifier_name};
use crate::rule::internal::nodewalk::{
    indentation, inspect, leading_token, replace, set_leading_trivia, token_comments,
};
use crate::rule::internal::tokens;

const CONTROLLER_CLASS: &str = "Symfony\\Bundle\\FrameworkBundle\\Controller\\Controller";
const CONTAINER_AWARE_COMMAND_CLASS: &str = "Symfony\\Bundle\\FrameworkBundle\\Command\\ContainerAwareCommand";
const AUTOWIRE_ATTRIBUTES: &[&str] = &[
    "Symfony\\Contracts\\Service\\Attribute\\Required",
    "Nette\\DI\\Attributes\\Inject",
];

const PHP_74: Version = Version::new(7, 4);
const PHP_80: Version = Version::new(8, 0);
const PHP_81: Version = Version::new(8, 1);

/// A service a class gets injected, and the property holding it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dependency {
    pub property_name: String,
    pub class_name: String,
}

/// Names the property of an injected service the way Rector's PropertyNaming::fqnToVariableName() does:
/// `ValidatorInterface` becomes `validator`. Empty when nothing is left of the name.
pub fn service_property_name(class_name: &str) -> String {
    let short_name = class_name.rsplit('\\').next().unwrap_or(class_name);
    let mut name = strip_affix(&strip_affix(short_name, "interface"), "abstract").replace('_', "");
    if (name == "Factory" || name == "Repository")
        && !class_name.ends_with("Repository")
        && !class_name.ends_with("Factory")
    {
        let parts: Vec<&str> = class_name.split('\\').collect();
        if parts.len() >= 2 {
            name = format!("{}{name}", parts[parts.len() - 2]);
        }
    }
    let mut characters = name.chars();
    match characters.next() {
        Some(first) => first.to_lowercase().chain(characters).collect(),
        None => String::new(),
    }
}

fn strip_affix(name: &str, affix: &str) -> String {
    let length = affix.len();
    if name.len() >= length {
        let split = name.len() - length;
        if name.is_char_boundary(split) && name[split..].eq_ignore_ascii_case(affix) {
            return name[..split].to_string();
        }
        if name.is_char_boundary(length) && name[..length].eq_ignore_ascii_case(affix) {
            return name[length..].to_string();
        }
    }
    let bytes = name.as_bytes();
    if bytes.len() >= 2 && bytes[0] == b'I' && bytes[1].is_ascii_uppercase() {
        return name[1..].to_string();
    }
    name.to_string()
}

/// The single argument of a container lookup: `$this->get(...)`, `$this->container->get(...)` or
/// `...->getContainer()->get(...)`.
pub fn container_get_argument<'t, 'a>(call: &'t ExprMethodCall<'a>) -> Option<&'t Node<'a>> {
    let arguments = call.args.as_deref().unwrap_or_default();
    if !is_identifier(call.method.as_ref(), "get") || arguments.len() != 1 {
        return None;
    }
    match call.var.as_ref()? {
        Node::ExprMethodCall(receiver) => {
            if !is_identifier(receiver.method.as_ref(), "getContainer") {
                return None;
            }
        }
        receiver @ Node::ExprVariable(_) => {
            if !is_this(Some(receiver)) {
                return None;
            }
        }
        Node::ExprPropertyFetch(receiver) => {
            if !is_this(receiver.var.as_ref()) || !is_identifier(receiver.prop.as_ref(), "container") {
                return None;
            }
        }
        _ => return None,
    }
    positional_argument(arguments, 0)?.expr.as_ref()
}

/// The container lookups found, by node address, with the dependencies they map to in order.
pub type ContainerLookups = (Vec<Dependency>, HashMap<usize, Dependency>);

/// Finds the container lookups the dependency function maps to a service, with the dependencies in order. Nested
/// classes are left out: their `$this` is another object. None when nothing matches or two services would share one
/// property name.
pub fn container_gets(
    class: &StmtClass<'_>,
    dependency: &dyn Fn(&Node<'_>) -> Option<Dependency>,
) -> Option<ContainerLookups> {
    let mut matched = HashMap::new();
    let mut dependencies: Vec<Dependency> = Vec::new();
    let mut by_name: HashMap<String, String> = HashMap::new();
    let mut conflict = false;
    for statement in class.stmts.iter().flatten() {
        inspect(statement, &mut |node| {
            match node {
                Node::StmtClass(_) => return false,
                Node::ExprMethodCall(call) => {
                    let Some(found) = container_get_argument(call).and_then(dependency) else {
                        return true;
                    };
                    match by_name.get(&found.property_name) {
                        Some(class_name) => conflict = conflict || *class_name != found.class_name,
                        None => {
                            by_name.insert(found.property_name.clone(), found.class_name.clone());
                            dependencies.push(found.clone());
                        }
                    }
                    matched.insert(node_address(node), found);
                }
                _ => {}
            }
            true
        });
    }
    if dependencies.is_empty() || conflict {
        return None;
    }
    Some((dependencies, matched))
}

/// Swaps each found lookup for `$this->property`.
pub fn replace_container_gets<'a>(arena: &'a Arena, class: &mut StmtClass<'a>, lookups: &HashMap<usize, Dependency>) {
    for statement in class.stmts.iter_mut().flatten() {
        replace(statement, &mut |node| {
            let dependency = lookups.get(&node_address(node))?;
            Some(this_property_fetch(arena, &dependency.property_name, Some(node)))
        });
    }
}

/// Adds constructor dependencies to a class the way Rector's ClassDependencyManipulator does: into a public
/// `@required` method when the class has one, else as promoted properties of its own constructor or a new one. It
/// is planned first and declines what it cannot do safely.
pub struct Injection {
    dependencies: Vec<Dependency>,
    php_version: Version,
    /// The lowercased name of the `@required` method.
    autowire: Option<String>,
    has_constructor: bool,
    parent_call: bool,
}

impl Injection {
    /// Checks the dependencies can be added: no property or constructor parameter already takes a name, no trait may
    /// declare one, and without an own constructor the class extends Symfony's Controller or ContainerAwareCommand
    /// directly, so no parent constructor is bypassed.
    pub fn plan(class: &StmtClass<'_>, dependencies: Vec<Dependency>, php_version: Option<Version>) -> Option<Self> {
        let mut injection = Injection {
            dependencies,
            php_version: php_version.unwrap_or(PHP_81),
            autowire: None,
            has_constructor: false,
            parent_call: false,
        };
        let mut taken = HashSet::new();
        let mut constructor = None;
        let mut autowire = None;
        for statement in class.stmts.iter().flatten() {
            match statement {
                Node::StmtTraitUse(_) => return None,
                Node::StmtPropertyList(list) => {
                    for property in list.props.iter().flatten() {
                        if let Node::StmtProperty(property) = property
                            && let Some(name) = variable_name(property.var.as_ref())
                        {
                            taken.insert(name.strip_prefix('$').unwrap_or(name).to_string());
                        }
                    }
                }
                Node::StmtClassMethod(method) => {
                    let name = identifier_name(method.name.as_ref()).unwrap_or_default();
                    if name.eq_ignore_ascii_case("__construct") {
                        constructor = Some(&**method);
                        taken.extend(parameter_names(method));
                    } else if autowire.is_none() && is_autowire_method(statement, method) {
                        autowire = Some(&**method);
                    }
                }
                _ => {}
            }
        }
        injection.has_constructor = constructor.is_some();
        if injection
            .dependencies
            .iter()
            .any(|dependency| taken.contains(&dependency.property_name))
        {
            return None;
        }

        if let Some(autowire) = autowire {
            if !matches!(autowire.stmt, Some(Node::StmtStmtList(_))) || injection.php_version.less(&PHP_74) {
                return None;
            }
            let parameters = parameter_names(autowire);
            if injection
                .dependencies
                .iter()
                .any(|dependency| parameters.contains(&dependency.property_name))
            {
                return None;
            }
            injection.autowire = identifier_name(autowire.name.as_ref()).map(str::to_lowercase);
            return Some(injection);
        }
        if injection.php_version.less(&PHP_80) {
            return None;
        }
        if let Some(constructor) = constructor {
            return matches!(constructor.stmt, Some(Node::StmtStmtList(_))).then_some(injection);
        }
        let Some(extends) = class.extends.as_ref() else {
            return Some(injection);
        };
        if is_class_name(extends, CONTROLLER_CLASS) {
            return Some(injection);
        }
        if is_class_name(extends, CONTAINER_AWARE_COMMAND_CLASS) {
            injection.parent_call = true;
            return Some(injection);
        }
        None
    }

    /// Writes the planned dependencies into the class.
    pub fn apply<'a>(&self, arena: &'a Arena, class: &mut StmtClass<'a>) -> bool {
        let indent = member_indent(class);
        if let Some(autowire) = &self.autowire {
            for dependency in &self.dependencies {
                let class_name = &dependency.class_name;
                let property_name = &dependency.property_name;
                let Some(property) = parse_member(arena, &indent, &format!("private \\{class_name} ${property_name};"))
                else {
                    return false;
                };
                insert_member(arena, class, property);
                let Some(method) = method_mut(class, autowire) else {
                    return false;
                };
                if !append_parameter(arena, method, &format!("\\{class_name} ${property_name}")) {
                    return false;
                }
                let Some(method) = method_mut(class, autowire) else {
                    return false;
                };
                if !append_body_statement(arena, method, &format!("$this->{property_name} = ${property_name};")) {
                    return false;
                }
            }
            return true;
        }

        let modifiers = if self.php_version.less(&PHP_81) {
            "private "
        } else {
            "private readonly "
        };
        let parameters: Vec<String> = self
            .dependencies
            .iter()
            .map(|dependency| format!("{modifiers}\\{} ${}", dependency.class_name, dependency.property_name))
            .collect();
        if self.has_constructor {
            for parameter in &parameters {
                let Some(constructor) = method_mut(class, "__construct") else {
                    return false;
                };
                if !append_parameter(arena, constructor, parameter) {
                    return false;
                }
            }
            return true;
        }

        let mut body = format!("\n{indent}{{\n");
        if self.parent_call {
            body.push_str(&format!("{indent}    parent::__construct();\n"));
        }
        let code = format!("public function __construct({}){body}{indent}}}", parameters.join(", "));
        let Some(constructor) = parse_member(arena, &indent, &code) else {
            return false;
        };
        insert_member(arena, class, constructor);
        true
    }

    /// Adds `parent::__construct();` to an own constructor left without statements, as rector-symfony's
    /// CommandConstructorDecorator does.
    pub fn add_parent_constructor_call<'a>(&self, arena: &'a Arena, class: &mut StmtClass<'a>) -> bool {
        if !self.has_constructor {
            return true;
        }
        let Some(constructor) = method_mut(class, "__construct") else {
            return false;
        };
        let Some(Node::StmtStmtList(body)) = constructor.stmt.as_ref() else {
            return false;
        };
        if body.stmts.as_ref().is_some_and(|statements| !statements.is_empty()) {
            return true;
        }
        append_body_statement(arena, constructor, "parent::__construct();")
    }
}

fn parameter_names(method: &StmtClassMethod<'_>) -> Vec<String> {
    method
        .params
        .iter()
        .flatten()
        .filter_map(|parameter| match parameter {
            Node::Parameter(parameter) => variable_name(parameter.var.as_ref()),
            _ => None,
        })
        .map(|name| name.strip_prefix('$').unwrap_or(name).to_string())
        .collect()
}

/// Whether a public, non-magic method is marked `@required` or `@inject`, or carries the Required or Inject
/// attribute.
fn is_autowire_method(node: &Node<'_>, method: &StmtClassMethod<'_>) -> bool {
    let name = identifier_name(method.name.as_ref()).unwrap_or_default();
    if name.starts_with("__") || has_modifier(method, "private") || has_modifier(method, "protected") {
        return false;
    }
    if has_autowire_tag(&token_comments(leading_token(node))) {
        return true;
    }
    let groups = method.attr_groups.as_deref().unwrap_or_default();
    AUTOWIRE_ATTRIBUTES
        .iter()
        .any(|attribute| has_attribute(groups, attribute))
}

/// Matches `(?i)@(required|inject)\b` by hand.
fn has_autowire_tag(comments: &str) -> bool {
    let lowered = comments.to_ascii_lowercase();
    lowered.match_indices('@').any(|(index, _)| {
        let rest = &lowered[index + 1..];
        ["required", "inject"].iter().any(|tag| {
            rest.strip_prefix(tag).is_some_and(|after| {
                after
                    .bytes()
                    .next()
                    .is_none_or(|next| !(next.is_ascii_alphanumeric() || next == b'_'))
            })
        })
    })
}

/// The method the class declares under the lowercased name.
fn method_mut<'t, 'a>(class: &'t mut StmtClass<'a>, name: &str) -> Option<&'t mut StmtClassMethod<'a>> {
    class.stmts.iter_mut().flatten().find_map(|statement| match statement {
        Node::StmtClassMethod(method)
            if identifier_name(method.name.as_ref()).is_some_and(|own| own.eq_ignore_ascii_case(name)) =>
        {
            Some(&mut **method)
        }
        _ => None,
    })
}

/// Places a member as Rector's ClassInsertManipulator does: before the first method or right after the first run of
/// properties, whichever comes first, else first in the class.
fn insert_member<'a>(arena: &'a Arena, class: &mut StmtClass<'a>, member: Node<'a>) {
    let statements = class.stmts.get_or_insert_with(|| php_parser::ast::Vec::new_in(arena));
    let mut position = 0;
    for (index, statement) in statements.iter().enumerate() {
        if matches!(statement, Node::StmtClassMethod(_)) {
            position = index;
            break;
        }
        if matches!(statement, Node::StmtPropertyList(_))
            && !matches!(statements.get(index + 1), Some(Node::StmtPropertyList(_)))
        {
            position = index + 1;
            break;
        }
    }
    statements.insert(position, member);
}

/// Parses one class member written at the given indentation.
fn parse_member<'a>(arena: &'a Arena, indent: &str, code: &str) -> Option<Node<'a>> {
    let mut members = parse_members(arena, &format!("\n{indent}{code}"))?;
    if members.len() != 1 {
        return None;
    }
    members.pop()
}

/// Adds a parameter after the last one, keeping a trailing comma.
fn append_parameter<'a>(arena: &'a Arena, method: &mut StmtClassMethod<'a>, code: &str) -> bool {
    let Some(Node::StmtClassMethod(parsed)) = parse_member(arena, "", &format!("function method({code}) {{}}")) else {
        return false;
    };
    let Some(mut parameter) = parsed
        .params
        .take()
        .and_then(|mut params| (!params.is_empty()).then(|| params.remove(0)))
    else {
        return false;
    };
    let params = method.params.get_or_insert_with(|| php_parser::ast::Vec::new_in(arena));
    if params.is_empty() {
        set_leading_trivia(arena, &mut parameter, None);
        params.push(parameter);
        return true;
    }
    set_leading_trivia(arena, &mut parameter, tokens::whitespace(arena, " "));
    let count = params.len();
    let separators = method
        .separator_tkns
        .get_or_insert_with(|| php_parser::ast::Vec::new_in(arena));
    separators.insert((count - 1).min(separators.len()), tokens::char_token(arena, b','));
    params.push(parameter);
    true
}

/// Adds a statement at the end of a method body.
fn append_body_statement<'a>(arena: &'a Arena, method: &mut StmtClassMethod<'a>, code: &str) -> bool {
    let method_indent = indentation_of_method(method);
    let Some(Node::StmtStmtList(body)) = method.stmt.as_mut() else {
        return false;
    };
    let mut indent = format!("{method_indent}    ");
    if let Some(last) = body.stmts.as_deref().and_then(<[Node<'a>]>::last) {
        let last_indent = indentation(last);
        if !last_indent.is_empty() {
            indent = last_indent;
        }
    }
    let Some(Node::StmtClassMethod(parsed)) =
        parse_member(arena, "", &format!("function method() {{\n{indent}{code}\n}}"))
    else {
        return false;
    };
    let Some(Node::StmtStmtList(parsed_body)) = parsed.stmt.as_mut() else {
        return false;
    };
    let Some(mut statements) = parsed_body.stmts.take() else {
        return false;
    };
    if statements.len() != 1 {
        return false;
    }
    let Some(statement) = statements.pop() else {
        return false;
    };
    body.stmts
        .get_or_insert_with(|| php_parser::ast::Vec::new_in(arena))
        .push(statement);
    true
}

/// The indentation of a method's first line, read off its first token.
pub(super) fn indentation_of_method(method: &StmtClassMethod<'_>) -> String {
    let leading = method
        .attr_groups
        .as_deref()
        .and_then(<[Node<'_>]>::first)
        .and_then(leading_token)
        .or_else(|| {
            method
                .modifiers
                .as_deref()
                .and_then(<[Node<'_>]>::first)
                .and_then(leading_token)
        })
        .or(method.function_tkn);
    let mut bytes = Vec::new();
    for trivia in leading.and_then(|token| token.free_floating).unwrap_or_default() {
        bytes.extend_from_slice(trivia.bytes());
    }
    let Some(newline) = bytes.iter().rposition(|&byte| byte == b'\n') else {
        return String::new();
    };
    let indent = &bytes[newline + 1..];
    if !indent.iter().all(|&byte| byte == b' ' || byte == b'\t') {
        return String::new();
    }
    String::from_utf8_lossy(indent).into_owned()
}

/// Builds `$this->name`, carrying replaced's leading trivia.
pub fn this_property_fetch<'a>(arena: &'a Arena, name: &str, replaced: Option<&Node<'a>>) -> Node<'a> {
    let trivia = replaced
        .and_then(leading_token)
        .and_then(|leading| leading.free_floating);
    let this_token = tokens::with_trivia(arena, tokens::token(arena, TokenId::T_VARIABLE, "$this"), trivia);
    let this = ExprVariable {
        name: Some(
            php_parser::ast::Identifier {
                identifier_tkn: Some(this_token),
                value: this_token.value,
                ..Default::default()
            }
            .node(arena),
        ),
        ..Default::default()
    }
    .node(arena);
    ExprPropertyFetch {
        var: Some(this),
        object_operator_tkn: Some(tokens::token(arena, TokenId::T_OBJECT_OPERATOR, "->")),
        prop: Some(nodeutil::identifier(arena, TokenId::T_STRING, name)),
        ..Default::default()
    }
    .node(arena)
}

#[cfg(test)]
mod tests {
    use super::service_property_name;

    #[test]
    fn names_service_properties() {
        for (class_name, expected) in [
            (
                "Symfony\\Component\\Validator\\Validator\\ValidatorInterface",
                "validator",
            ),
            (
                "Symfony\\Contracts\\EventDispatcher\\EventDispatcherInterface",
                "eventDispatcher",
            ),
            ("App\\SomeService", "someService"),
            ("App\\AbstractHandler", "handler"),
            ("App\\IStorage", "storage"),
            ("App\\Order\\FactoryInterface", "orderFactory"),
            ("App\\Some_Legacy_Service", "someLegacyService"),
            ("Doctrine\\Persistence\\ManagerRegistry", "managerRegistry"),
        ] {
            assert_eq!(service_property_name(class_name), expected, "{class_name}");
        }
    }
}
