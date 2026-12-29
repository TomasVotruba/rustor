//! Adds a class return type to a private method when every path returns an
//! object of the same concrete class, or a union of the classes from PHP 8.0
//! when the paths return different ones. An anonymous class declares the one
//! interface it implements, or `object` from PHP 7.2, as does an anonymous
//! class returned next to any other class. `new self()` declares `self`, and
//! `new static()` declares `static` from PHP 8.0 and `self` before it.
//! Requires PHP 7.0+.
//!
//! [`AddPrivateMethodExactClassReturnType::public_protected`] types public and
//! protected methods no override or unknown ancestor blocks, and
//! [`AddPrivateMethodExactClassReturnType::function`] types functions.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use php_parser::ast::{Node, StmtClass, StmtClassMethod, StmtReturn};
use php_parser::typescope::{self, Scopes};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docclass::{self, ClassHierarchy, Imports};
use rustor_base::rule::internal::flow::{Atom, TypeMap};
use rustor_base::rule::internal::funccall::single_name_part;
use rustor_base::rule::internal::methodreturn::{
    self, add_types, always_returns, collect_returns, contains_yield, file_registry, type_identifier, type_text,
    write_count_in,
};
use rustor_base::rule::internal::nodeutil::{has_modifier, identifier_name, node_id, text};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut};

const RESPONSE_CLASS: &str = "Symfony\\Component\\HttpFoundation\\Response";

const CONTROLLER_CLASSES: [&str; 2] = [
    "Symfony\\Bundle\\FrameworkBundle\\Controller\\Controller",
    "Symfony\\Bundle\\FrameworkBundle\\Controller\\AbstractController",
];

#[derive(Default, Clone, Copy, PartialEq)]
enum Mode {
    #[default]
    Private,
    PublicProtected,
    Function,
}

/// Types methods, or functions, returning objects of known classes.
#[derive(Default)]
pub struct AddPrivateMethodExactClassReturnType {
    php_version: Option<Version>,
    mode: Mode,
    class_registry: Option<Arc<Registry>>,
}

impl AddPrivateMethodExactClassReturnType {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_version(php_version: Option<Version>) -> Self {
        AddPrivateMethodExactClassReturnType {
            php_version,
            ..Self::default()
        }
    }

    /// Types public and protected methods, resolving the hierarchy against the
    /// registry so a parent declared in another file is read.
    /// Without a registry only same-file classes are visible.
    pub fn public_protected(php_version: Option<Version>, class_registry: Option<Arc<Registry>>) -> Self {
        AddPrivateMethodExactClassReturnType {
            php_version,
            mode: Mode::PublicProtected,
            class_registry,
        }
    }

    /// Types functions instead of methods.
    pub fn function(php_version: Option<Version>) -> Self {
        AddPrivateMethodExactClassReturnType {
            php_version,
            mode: Mode::Function,
            ..Self::default()
        }
    }

    fn below(&self, major: u64, minor: u64) -> bool {
        self.php_version
            .is_some_and(|version| version.less(&Version::new(major, minor)))
    }

    /// The class every return resolves to, or their union, its class names
    /// fully qualified. A returned parameter keeps its type as written, as in
    /// Rector.
    fn resolve(
        &self,
        returns: &[&StmtReturn<'_>],
        parameters: Option<&[Node<'_>]>,
        body: Body<'_, '_>,
        reads: &Reads<'_, '_>,
        imports: &Imports,
        own_class: Option<&str>,
    ) -> Option<String> {
        // a generator's runtime return type is Generator, not what it returns
        if body.contains_yield() {
            return None;
        }
        if returns_native_object(returns, &reads.flow) {
            return (!self.below(7, 2)).then(|| "object".to_string());
        }
        let type_name = self.resolve_exact_class_return(returns, parameters, body, reads, own_class)?;
        if returns_parameter_of_type(returns, parameters, &type_name) {
            return Some(type_name);
        }
        Some(imports.qualify_type(&type_name))
    }

    fn resolve_exact_class_return(
        &self,
        returns: &[&StmtReturn<'_>],
        parameters: Option<&[Node<'_>]>,
        body: Body<'_, '_>,
        reads: &Reads<'_, '_>,
        own_class: Option<&str>,
    ) -> Option<String> {
        if !returns_created_variables_alike(returns, parameters, body) {
            return None;
        }
        let classes = returns
            .iter()
            .map(|return_node| self.resolve_returned_class(return_node, body, reads, own_class))
            .collect::<Option<Vec<_>>>()?;
        let first = &classes.first()?.type_name;
        let type_name = if classes.iter().any(|returned| &returned.type_name != first) {
            self.union_of(&classes)?
        } else {
            first.clone()
        };
        if type_name == "object" && self.below(7, 2) {
            return None;
        }
        Some(type_name)
    }

    fn resolve_returned_class(
        &self,
        return_node: &StmtReturn<'_>,
        body: Body<'_, '_>,
        reads: &Reads<'_, '_>,
        own_class: Option<&str>,
    ) -> Option<ReturnedClass> {
        let expr = return_node.expr.as_ref()?;
        // Rector reads the method through PHPStan's reflection of the parsed file, without the types added since
        if let Node::ExprMethodCall(call) = expr
            && identifier_name(call.method.as_ref()).is_some_and(|name| reads.added.contains(&name.to_lowercase()))
        {
            return None;
        }
        if let Some(type_name) = self.resolve_self_or_static(expr) {
            // `self` is the enclosing class, so a union does not name it twice
            let qualified_name = own_class
                .filter(|_| type_name == "self")
                .unwrap_or_default()
                .to_lowercase();
            return Some(ReturnedClass {
                type_name,
                qualified_name,
                ..ReturnedClass::default()
            });
        }
        if let Some((parent, only_extends, type_name)) = anonymous_class(return_node, body) {
            // one that only extends is typed as its parent, as PHPStan reads it
            if let Some(parent) = parent.clone().filter(|_| only_extends) {
                return Some(ReturnedClass {
                    type_name: format!("\\{parent}"),
                    qualified_name: parent.to_lowercase(),
                    ..ReturnedClass::default()
                });
            }
            return Some(ReturnedClass {
                type_name,
                anonymous: true,
                parent,
                ..ReturnedClass::default()
            });
        }
        let type_name = reads.scopes.resolve_class(expr, return_node.position.as_ref())?;
        let qualified_name = match expr {
            Node::ExprNew(new_expr) => new_expr
                .class
                .as_ref()
                .and_then(resolved_name)
                .unwrap_or_default()
                .to_lowercase(),
            _ => String::new(),
        };
        Some(ReturnedClass {
            type_name,
            qualified_name,
            ..ReturnedClass::default()
        })
    }

    /// Joins different classes into a PHP 8.0 union, in order of appearance.
    /// Only classes with a known fully qualified name are joined, so two
    /// spellings of one class collapse into one member.
    fn union_of(&self, classes: &[ReturnedClass]) -> Option<String> {
        // an anonymous class extending nothing has no name to join, yet every member is an object
        if classes
            .iter()
            .any(|returned| returned.anonymous && returned.parent.is_none())
        {
            return Some("object".to_string());
        }
        if self.below(8, 0) {
            return None;
        }
        let mut members = Vec::new();
        let mut seen = Vec::new();
        for returned in classes {
            let (type_name, qualified_name) = match &returned.parent {
                Some(parent) => (format!("\\{parent}"), parent.to_lowercase()),
                None => (returned.type_name.clone(), returned.qualified_name.clone()),
            };
            if qualified_name.is_empty() {
                return None;
            }
            match seen.iter().position(|seen_name| *seen_name == qualified_name) {
                // `self` wins over the name of the enclosing class
                Some(position) if type_name == "self" => members[position] = type_name,
                Some(_) => {}
                None => {
                    seen.push(qualified_name);
                    members.push(type_name);
                }
            }
        }
        // `self` next to another class is left to the union rule
        if members.len() > 1 && members.iter().any(|member| member == "self") {
            return None;
        }
        Some(members.join("|"))
    }

    /// Types `new self()` as `self`, and `new static()` as `static` - or `self`
    /// before PHP 8.0, which has no `static` return type yet still accepts
    /// `self`, as a late static binding always yields a subclass.
    fn resolve_self_or_static(&self, expr: &Node<'_>) -> Option<String> {
        let Node::ExprNew(new_expr) = expr else {
            return None;
        };
        // the parser keeps `static` as an identifier, as it is a keyword, not a name
        let class_name = match new_expr.class.as_ref()? {
            Node::Identifier(identifier) => text(identifier.value),
            class @ Node::Name(_) => text(single_name_part(Some(class))?.value),
            _ => return None,
        };
        match class_name.to_lowercase().as_str() {
            "self" => Some("self".to_string()),
            "static" if self.below(8, 0) => Some("self".to_string()),
            "static" => Some("static".to_string()),
            _ => None,
        }
    }

    fn type_functions<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut types: HashMap<usize, String> = HashMap::new();
        {
            let reads = Reads {
                scopes: typescope::collect(root),
                added: methods_typed_this_run(root),
                flow: context.file_types_alone(root),
            };
            let imports = docclass::collect(root);
            inspect(root, &mut |node| {
                let Node::StmtFunction(function) = node else {
                    return true;
                };
                if function.return_type.is_some() {
                    return true;
                }
                let statements = function.stmts.as_deref().unwrap_or_default();
                let returns: Vec<_> = statements.iter().flat_map(collect_returns).collect();
                if returns.is_empty() || !statements.last().is_some_and(always_returns) {
                    return true;
                }
                // outside a class `self` and `static` name no class
                if let Some(type_name) = self.resolve(
                    &returns,
                    function.params.as_deref(),
                    Body::Statements(statements),
                    &reads,
                    &imports,
                    None,
                ) && type_name != "self"
                    && type_name != "static"
                {
                    types.insert(node_id(node), type_name);
                }
                true
            });
        }
        if types.is_empty() {
            return false;
        }
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let node_address = node_id(node);
            if let Node::StmtFunction(function) = node
                && let Some(type_name) = types.get(&node_address)
            {
                function.return_type = Some(type_identifier(context.arena, type_name));
                changed = true;
            }
            true
        });
        changed
    }
}

impl Rule for AddPrivateMethodExactClassReturnType {
    fn name(&self) -> &'static str {
        match self.mode {
            Mode::Function => "add-function-exact-class-return-type",
            Mode::PublicProtected => "add-public-protected-method-exact-class-return-type",
            Mode::Private => "add-private-method-exact-class-return-type",
        }
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self.below(7, 0) {
            return false;
        }
        if self.mode == Mode::Function {
            return self.type_functions(root, context);
        }

        let types = {
            let own_registry;
            let class_registry = match &self.class_registry {
                Some(class_registry) => class_registry.as_ref(),
                None => {
                    own_registry = file_registry(root);
                    &own_registry
                }
            };
            let reads = Reads {
                scopes: typescope::collect(root),
                added: methods_typed_this_run(root),
                flow: match class_registry.signatures() {
                    Some(signatures) => context.types(root, Some(signatures)),
                    None => context.file_types_alone(root),
                },
            };
            let imports = docclass::collect(root);
            let public_protected = self.mode == Mode::PublicProtected;
            let accept: Box<dyn Fn(&StmtClassMethod<'a>) -> bool + '_> = if public_protected {
                Box::new(methodreturn::public_protected_gate(root, class_registry))
            } else {
                Box::new(|method: &StmtClassMethod<'a>| has_modifier(method, "private"))
            };
            let controller_methods = if public_protected {
                controller_methods(root, class_registry)
            } else {
                HashSet::new()
            };

            let own_classes = own_classes(root);
            let mut types = HashMap::new();
            inspect(root, &mut |node| {
                let Node::StmtClassMethod(method) = node else {
                    return true;
                };
                if method.return_type.is_some() || !accept(method) {
                    return true;
                }
                let Some(body) = &method.stmt else {
                    return true;
                };
                let returns = collect_returns(body);
                if returns.is_empty() {
                    return true;
                }
                // Rector leaves a controller action returning a response to the Symfony rule
                if controller_methods.contains(&node_id(node)) && returns_new_response(&returns, class_registry) {
                    return true;
                }
                if let Some(type_name) = self.resolve(
                    &returns,
                    method.params.as_deref(),
                    Body::Statement(body),
                    &reads,
                    &imports,
                    own_classes.get(&node_id(node)).copied(),
                ) && always_returns(body)
                {
                    types.insert(node_id(node), type_name);
                }
                true
            });
            types
        };
        if types.is_empty() {
            return false;
        }
        add_types(context.arena, root, &types);
        true
    }
}

/// The name of the class declaring each method, by node address.
fn own_classes<'a>(root: &Node<'a>) -> HashMap<usize, &'a str> {
    let mut classes = HashMap::new();
    inspect(root, &mut |node| {
        if let (Node::StmtClass(class), Some(class_fqn)) = (node, resolved_name(node)) {
            for statement in class.stmts.iter().flatten() {
                if matches!(statement, Node::StmtClassMethod(_)) {
                    classes.insert(node_id(statement), class_fqn);
                }
            }
        }
        true
    });
    classes
}

/// The methods of Symfony controllers, by node address.
fn controller_methods(root: &Node<'_>, class_registry: &Registry) -> HashSet<usize> {
    let mut methods = HashSet::new();
    inspect(root, &mut |node| {
        let Node::StmtClass(class) = node else {
            return true;
        };
        let class_fqn = resolved_name(node).unwrap_or_default();
        if !CONTROLLER_CLASSES
            .iter()
            .any(|controller| class_registry.is_subtype_of(class_fqn, controller))
        {
            return true;
        }
        for statement in class.stmts.iter().flatten() {
            if matches!(statement, Node::StmtClassMethod(_)) {
                methods.insert(node_id(statement));
            }
        }
        true
    });
    methods
}

/// Whether every return creates one and the same class, a Symfony response.
fn returns_new_response(returns: &[&StmtReturn<'_>], class_registry: &Registry) -> bool {
    let mut class_name = "";
    for return_node in returns {
        let Some(Node::ExprNew(new_expr)) = &return_node.expr else {
            return false;
        };
        let name = new_expr.class.as_ref().and_then(resolved_name).unwrap_or_default();
        if name.is_empty() || (!class_name.is_empty() && !name.eq_ignore_ascii_case(class_name)) {
            return false;
        }
        class_name = name;
    }
    !class_name.is_empty() && class_registry.is_subtype_of(class_name, RESPONSE_CLASS)
}

/// Whether every return is a parameter declared with the type.
fn returns_parameter_of_type(returns: &[&StmtReturn<'_>], parameters: Option<&[Node<'_>]>, type_name: &str) -> bool {
    !returns.is_empty()
        && returns.iter().all(|return_node| {
            let Some(returned) = variable_name(return_node.expr.as_ref()) else {
                return false;
            };
            parameters.unwrap_or_default().iter().any(|parameter| {
                matches!(parameter, Node::Parameter(parameter)
                if variable_name(parameter.var.as_ref()) == Some(returned)
                    && parameter.r#type.as_ref().and_then(type_text).as_deref() == Some(type_name))
            })
        })
}

/// Whether the returned variables are fit to type: each one a parameter, or assigned a `new` by the last statement
/// writing it at the top of the body - and then every return is such a variable, as Rector reads them.
fn returns_created_variables_alike(
    returns: &[&StmtReturn<'_>],
    parameters: Option<&[Node<'_>]>,
    body: Body<'_, '_>,
) -> bool {
    let mut created: HashMap<&str, bool> = HashMap::new();
    for statement in body.statements().unwrap_or_default() {
        if let Node::StmtExpression(expression) = statement
            && let Some(Node::ExprAssign(assign)) = &expression.expr
            && let Some(name) = variable_name(assign.var.as_ref())
        {
            created.insert(name, matches!(assign.expr, Some(Node::ExprNew(_))));
        }
    }
    let is_parameter = |name: &str| {
        parameters.unwrap_or_default().iter().any(
            |parameter| matches!(parameter, Node::Parameter(parameter) if variable_name(parameter.var.as_ref()) == Some(name)),
        )
    };
    let mut created_count = 0;
    for return_node in returns {
        let Some(name) = variable_name(return_node.expr.as_ref()) else {
            continue;
        };
        if is_parameter(name) {
            continue;
        }
        if created.get(name) != Some(&true) {
            return false;
        }
        created_count += 1;
    }
    created_count == 0 || created_count == returns.len()
}

/// What the returns are resolved with.
struct Reads<'t, 'a> {
    scopes: Scopes<'t, 'a>,
    /// The lowercased names of the methods a rule gave a return type in this run, which Rector reads untyped.
    added: HashSet<String>,
    flow: Rc<TypeMap>,
}

/// Whether every return is a variable whose native type is `object` of no class, which Rector declares as `object`.
fn returns_native_object(returns: &[&StmtReturn<'_>], flow: &TypeMap) -> bool {
    !returns.is_empty()
        && returns.iter().all(|return_node| {
            matches!(&return_node.expr, Some(expr @ Node::ExprVariable(_))
            if flow.get(expr).is_some_and(|known| known.atoms() == [Atom::Object]))
        })
}

/// The lowercased names of the methods a rule gave a return type in this run.
fn methods_typed_this_run(root: &Node<'_>) -> HashSet<String> {
    let mut added = HashSet::new();
    inspect(root, &mut |node| {
        if let Node::StmtClassMethod(method) = node
            && method.return_type.is_some()
            && methodreturn::declared_return_type(method.return_type.as_ref()).is_none()
            && let Some(name) = identifier_name(method.name.as_ref())
        {
            added.insert(name.to_lowercase());
        }
        true
    });
    added
}

fn variable_name<'a>(expr: Option<&Node<'a>>) -> Option<&'a str> {
    match expr? {
        Node::ExprVariable(variable) => identifier_name(variable.name.as_ref()),
        _ => None,
    }
}

/// The class one return yields: the type to declare as written, and its fully
/// qualified name, lowercased, when the return is a `new` of a resolved name.
#[derive(Default)]
struct ReturnedClass {
    type_name: String,
    qualified_name: String,
    anonymous: bool,
    /// The class an anonymous class extends, which a union names for it.
    parent: Option<String>,
}

/// A method body, or the statements of a function.
#[derive(Clone, Copy)]
enum Body<'t, 'a> {
    Statement(&'t Node<'a>),
    Statements(&'t [Node<'a>]),
}

impl<'t, 'a> Body<'t, 'a> {
    fn contains_yield(self) -> bool {
        match self {
            Body::Statement(statement) => contains_yield(statement),
            Body::Statements(statements) => statements.iter().any(contains_yield),
        }
    }

    fn write_count(self, name: &str) -> usize {
        match self {
            Body::Statement(statement) => write_count_in(statement, name),
            Body::Statements(statements) => statements.iter().map(|statement| write_count_in(statement, name)).sum(),
        }
    }

    /// The statements of a statement list body.
    fn statements(self) -> Option<&'t [Node<'a>]> {
        match self {
            Body::Statement(Node::StmtStmtList(list)) => Some(list.stmts.as_deref().unwrap_or_default()),
            Body::Statement(_) => None,
            Body::Statements(statements) => Some(statements),
        }
    }
}

/// The type of the anonymous class a return yields: `return new class {}`
/// directly, or a variable assigned one by a statement at the top of the body,
/// before the return and never written again.
/// The anonymous class returned: the class it extends, whether it implements nothing, and its type alone.
fn anonymous_class(return_node: &StmtReturn<'_>, body: Body<'_, '_>) -> Option<(Option<String>, bool, String)> {
    let expr = return_node.expr.as_ref()?;
    if let Some(class) = anonymous_class_from_new(expr) {
        return Some(anonymous_class_types(class));
    }
    let Node::ExprVariable(variable) = expr else {
        return None;
    };
    let Some(Node::Identifier(name)) = &variable.name else {
        return None;
    };
    if body.write_count(text(name.value)) != 1 {
        return None;
    }
    for statement in body.statements()? {
        let Node::StmtExpression(expression) = statement else {
            continue;
        };
        let Some(Node::ExprAssign(assign)) = &expression.expr else {
            continue;
        };
        let Some(Node::ExprVariable(target)) = &assign.var else {
            continue;
        };
        match &target.name {
            Some(Node::Identifier(target_name)) if target_name.value == name.value => {}
            _ => continue,
        }
        let statement_end = statement.position().map_or(0, |position| position.end_pos);
        let return_start = return_node.position.map_or(0, |position| position.start_pos);
        if statement_end > return_start {
            return None;
        }
        return anonymous_class_from_new(assign.expr.as_ref()?).map(anonymous_class_types);
    }
    None
}

fn anonymous_class_from_new<'t, 'a>(expr: &'t Node<'a>) -> Option<&'t StmtClass<'a>> {
    let Node::ExprNew(new_expr) = expr else {
        return None;
    };
    match new_expr.class.as_ref()? {
        Node::StmtClass(class) => Some(class),
        _ => None,
    }
}

/// Declares the one interface an anonymous class implements, and `object` for
/// any other anonymous class.
fn anonymous_class_types(class: &StmtClass<'_>) -> (Option<String>, bool, String) {
    let parent = class
        .extends
        .as_ref()
        .and_then(resolved_name)
        .map(|parent| parent.trim_start_matches('\\').to_string());
    (
        parent,
        class.implements.as_deref().is_none_or(<[_]>::is_empty),
        class_type(class),
    )
}

fn class_type(class: &StmtClass<'_>) -> String {
    if class.extends.is_none()
        && let Some([interface]) = class.implements.as_deref()
        && let Some(type_name) = type_text(interface)
    {
        return type_name;
    }
    "object".to_string()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::version::Version;

    use super::AddPrivateMethodExactClassReturnType;
    use crate::add_private_method_ternary_return_type::AddPrivateMethodTernaryReturnType;
    use rustor_base::classresolver::Registry;
    use rustor_base::rector::{Rector, Rule};
    use rustor_base::testing::{assert_rule, print, with_root};

    #[test]
    fn skips_a_call_of_a_method_another_rule_typed_in_this_run() {
        let source = "<?php\nclass Connector\n{\n    private function create($dsn)\n    {\n        return $dsn ? new \\PDO($dsn) : \\PDO::connect($dsn);\n    }\n\n    private function retry($dsn)\n    {\n        return $this->create($dsn);\n    }\n}";
        let expected = source.replacen("create($dsn)\n", "create($dsn): \\PDO\n", 1);
        let actual = with_root(source, |arena, root| {
            let rules: Vec<Box<dyn Rule>> = vec![
                Box::new(AddPrivateMethodTernaryReturnType::new()),
                Box::new(AddPrivateMethodExactClassReturnType::new()),
            ];
            Rector::new(rules).process(arena, root);
            print(root)
        });
        assert_eq!(actual, expected);
    }

    #[test]
    fn types_a_call_of_a_method_declaring_its_class() {
        let source = "<?php\nclass Connector\n{\n    private function create($dsn): \\PDO\n    {\n        return new \\PDO($dsn);\n    }\n\n    private function retry($dsn)\n    {\n        return $this->create($dsn);\n    }\n}";
        let expected = source.replacen("retry($dsn)\n", "retry($dsn): \\PDO\n", 1);
        check(source, &expected);
    }

    fn returns(body: &str) -> String {
        returns_typed(body, "")
    }

    fn returns_typed(body: &str, return_type: &str) -> String {
        format!(
            "<?php\nclass Repository\n{{\n    private function handle($x){return_type}\n    {{\n        {body}\n    }}\n}}"
        )
    }

    fn check(source: &str, expected: &str) {
        assert_rule(&AddPrivateMethodExactClassReturnType::new(), source, expected);
    }

    fn check_typed(body: &str, return_type: &str) {
        check(&returns(body), &returns_typed(body, return_type));
    }

    fn check_untouched(body: &str) {
        check(&returns(body), &returns(body));
    }

    #[test]
    fn types_from_a_new_expression_return() {
        check_typed("return new Money(1);", ": \\Money");
    }

    #[test]
    fn types_from_a_variable_traced_to_a_new_expression() {
        check_typed("$money = new Money(1);\n        return $money;", ": \\Money");
    }

    #[test]
    fn types_when_both_returns_are_the_same_class() {
        check_typed(
            "if ($x) { return new Money(1); }\n        return new Money(2);",
            ": \\Money",
        );
    }

    #[test]
    fn types_different_classes_as_a_union() {
        check_typed(
            "if ($x) { return new Money(1); }\n        return new Coupon();",
            ": \\Money|\\Coupon",
        );
    }

    #[test]
    fn joins_two_spellings_of_one_class_once() {
        let body =
            "if ($x) { return new Money(1); }\n        if ($y) { return new Cash(2); }\n        return new Coupon();";
        check(
            &format!("<?php\nuse Money as Cash;\n{}", &returns(body)[6..]),
            &format!(
                "<?php\nuse Money as Cash;\n{}",
                &returns_typed(body, ": \\Money|\\Coupon")[6..]
            ),
        );
    }

    #[test]
    fn types_an_anonymous_class_as_object() {
        check_typed("return new class {};", ": object");
    }

    #[test]
    fn types_an_anonymous_class_as_the_interface_it_implements() {
        check_typed("return new class implements Countable {};", ": \\Countable");
    }

    #[test]
    fn types_an_anonymous_class_implementing_two_interfaces_as_object() {
        check_typed("return new class implements Countable, Stringable {};", ": object");
    }

    #[test]
    fn types_an_anonymous_class_that_only_extends_as_its_parent() {
        check_typed("return new class extends Money {};", ": \\Money");
        check_typed(
            "if ($x) { return new class extends Money {}; }\n        return new Money(1);",
            ": \\Money",
        );
    }

    #[test]
    fn names_the_parent_of_an_anonymous_class_in_a_union() {
        check_typed(
            "if ($x) { return new class extends Money implements Countable {}; }\n        return new Money(1);",
            ": \\Money",
        );
        check_typed(
            "if ($x) { return new class extends Money implements Countable {}; }\n        return new Coupon();",
            ": \\Money|\\Coupon",
        );
        check_typed("return new class extends Money implements Countable {};", ": object");
    }

    #[test]
    fn names_self_once_next_to_an_anonymous_class_extending_the_class() {
        check_typed(
            "if ($x) { return new class extends Repository implements Countable {}; }\n        return new self();",
            ": self",
        );
    }

    #[test]
    fn types_a_variable_a_statement_of_the_body_creates() {
        check_typed(
            "$money = new Money(1);\n        $money->round();\n        return $money;",
            ": \\Money",
        );
    }

    #[test]
    fn leaves_a_variable_created_inside_another_expression_untouched() {
        check_untouched("$this->items[] = $money = new Money(1);\n        return $money;");
        check_untouched("if ($x) {\n            $money = new Money(1);\n        }\n        return $money;");
    }

    #[test]
    fn leaves_a_created_variable_next_to_a_returned_new_untouched() {
        check_untouched("if ($x) { return new Money(0); }\n        $money = new Money(1);\n        return $money;");
    }

    #[test]
    fn types_an_anonymous_class_next_to_another_class_as_object() {
        check_typed(
            "if ($x) { return new class {}; }\n        return new static();",
            ": object",
        );
    }

    #[test]
    fn types_a_variable_assigned_an_anonymous_class() {
        check_typed("$data = new class {};\n        return $data;", ": object");
    }

    #[test]
    fn leaves_a_variable_assigned_an_anonymous_class_only_on_one_path_untouched() {
        check_untouched("if ($x) { $data = new class {}; }\n        return $data;");
    }

    #[test]
    fn leaves_a_variable_reassigned_after_an_anonymous_class_untouched() {
        check_untouched("$data = new class {};\n        $data = null;\n        return $data;");
    }

    #[test]
    fn leaves_a_union_with_a_traced_variable_untouched() {
        check_untouched("$money = new Money(1);\n        if ($x) { return $money; }\n        return new Coupon();");
    }

    #[test]
    fn types_new_self_as_self() {
        check_typed("return new self();", ": self");
    }

    #[test]
    fn types_new_static_as_static() {
        check_typed("return new static();", ": static");
    }

    #[test]
    fn leaves_new_self_mixed_with_another_class_untouched() {
        check_untouched("if ($x) { return new self(); }\n        return new Money(1);");
    }

    #[test]
    fn leaves_a_public_method_to_the_public_protected_sibling() {
        let source =
            "<?php\nclass Repository\n{\n    public function handle()\n    {\n        return new Money(1);\n    }\n}";
        check(source, source);
    }

    #[test]
    fn leaves_a_generator_untouched() {
        check_untouched("yield 1;\n        return new Money(1);");
    }

    #[test]
    fn leaves_a_scalar_return_untouched() {
        check_untouched("return 5;");
    }

    #[test]
    fn leaves_untyped_when_a_path_falls_through() {
        check_untouched("if ($x) { return new Money(1); }");
    }

    #[test]
    fn types_from_a_this_method_return() {
        check(
            "<?php\nclass Repository\n{\n    private function handle($x)\n    {\n        return $this->getUser();\n    }\n    private function getUser(): User\n    {\n        return new User();\n    }\n}",
            "<?php\nclass Repository\n{\n    private function handle($x): \\User\n    {\n        return $this->getUser();\n    }\n    private function getUser(): User\n    {\n        return new User();\n    }\n}",
        );
    }

    #[test]
    fn new_static_before_php_80_is_self() {
        assert_rule(
            &AddPrivateMethodExactClassReturnType::with_version(Some(Version::new(7, 4))),
            &returns("return new static();"),
            &returns_typed("return new static();", ": self"),
        );
    }

    #[test]
    fn union_before_php_80_is_left_to_the_object_rule() {
        let source = returns("if ($x) { return new Money(1); }\n        return new Coupon();");
        assert_rule(
            &AddPrivateMethodExactClassReturnType::with_version(Some(Version::new(7, 4))),
            &source,
            &source,
        );
    }

    #[test]
    fn anonymous_class_before_php_72_is_untouched() {
        let source = returns("return new class {};");
        assert_rule(
            &AddPrivateMethodExactClassReturnType::with_version(Some(Version::new(7, 1))),
            &source,
            &source,
        );
    }

    fn check_public_protected(source: &str, expected: &str) {
        assert_rule(
            &AddPrivateMethodExactClassReturnType::public_protected(None, None),
            source,
            expected,
        );
    }

    #[test]
    fn public_protected_types_a_public_method_of_a_final_class() {
        check_public_protected(
            "<?php\nfinal class Factory\n{\n    public function create()\n    {\n        return new Money(1);\n    }\n}",
            "<?php\nfinal class Factory\n{\n    public function create(): \\Money\n    {\n        return new Money(1);\n    }\n}",
        );
    }

    #[test]
    fn public_protected_types_a_protected_method() {
        check_public_protected(
            "<?php\nclass Factory\n{\n    protected function create()\n    {\n        return new self();\n    }\n}",
            "<?php\nclass Factory\n{\n    protected function create(): self\n    {\n        return new self();\n    }\n}",
        );
    }

    #[test]
    fn public_protected_types_a_method_a_subclass_overrides() {
        check_public_protected(
            "<?php\nclass Factory\n{\n    public function create()\n    {\n        return new Money(1);\n    }\n}\nfinal class ChildFactory extends Factory\n{\n    public function create()\n    {\n        return new Coupon();\n    }\n}",
            "<?php\nclass Factory\n{\n    public function create(): \\Money\n    {\n        return new Money(1);\n    }\n}\nfinal class ChildFactory extends Factory\n{\n    public function create(): \\Coupon\n    {\n        return new Coupon();\n    }\n}",
        );
    }

    #[test]
    fn public_protected_leaves_a_method_of_a_class_using_an_unscanned_trait_untouched() {
        let source = "<?php\nfinal class Factory\n{\n    use VendorFactoryTrait;\n    public function create()\n    {\n        return new Money(1);\n    }\n}";
        check_public_protected(source, source);
    }

    #[test]
    fn public_protected_leaves_a_method_of_a_class_with_an_unknown_parent_untouched() {
        let source = "<?php\nfinal class Factory extends VendorFactory\n{\n    public function create()\n    {\n        return new Money(1);\n    }\n}";
        check_public_protected(source, source);
    }

    #[test]
    fn public_protected_leaves_a_private_method_to_the_private_sibling() {
        let source = "<?php\nfinal class Factory\n{\n    private function create()\n    {\n        return new Money(1);\n    }\n}";
        check_public_protected(source, source);
    }

    #[test]
    fn public_protected_skips_controller_response() {
        let scanned =
            "<?php\nnamespace Symfony\\Bundle\\FrameworkBundle\\Controller;\nabstract class AbstractController {}";
        let source = "<?php\nnamespace App;\nuse Symfony\\Component\\HttpFoundation\\Response;\nfinal class ShowController extends \\Symfony\\Bundle\\FrameworkBundle\\Controller\\AbstractController\n{\n    public function show()\n    {\n        return new Response();\n    }\n}";
        let mut registry = Registry::new();
        for code in [scanned, source] {
            with_root(code, |_, root| registry.collect(root));
        }
        assert_rule(
            &AddPrivateMethodExactClassReturnType::public_protected(None, Some(Arc::new(registry))),
            source,
            source,
        );
    }

    fn check_function(source: &str, expected: &str) {
        assert_rule(&AddPrivateMethodExactClassReturnType::function(None), source, expected);
    }

    #[test]
    fn function_types_a_function_returning_new() {
        check_function(
            "<?php\nfunction create()\n{\n    return new Money(1);\n}",
            "<?php\nfunction create(): \\Money\n{\n    return new Money(1);\n}",
        );
    }

    #[test]
    fn function_types_a_function_returning_an_anonymous_class() {
        check_function(
            "<?php\nfunction create()\n{\n    return new class {};\n}",
            "<?php\nfunction create(): object\n{\n    return new class {};\n}",
        );
    }

    #[test]
    fn function_leaves_a_function_that_may_fall_through_untouched() {
        let source = "<?php\nfunction create($x)\n{\n    if ($x) {\n        return new Money(1);\n    }\n}";
        check_function(source, source);
    }

    #[test]
    fn function_leaves_a_generator_function_untouched() {
        let source = "<?php\nfunction create()\n{\n    yield 1;\n    return new Money(1);\n}";
        check_function(source, source);
    }

    #[test]
    fn function_leaves_new_self_outside_a_class_untouched() {
        let source = "<?php\nfunction create()\n{\n    return new self();\n}";
        check_function(source, source);
    }

    #[test]
    fn function_types_a_returned_local_of_native_type_object() {
        // laravel/framework src/Illuminate/Reflection/helpers.php
        let body = "$reflection = new ReflectionClass($class);\n    $instance = $reflection->newLazyGhost(fn () => null);\n    foreach ($eager as $property => $value) {\n        $reflection->getProperty($property)->setRawValueWithoutLazyInitialization($instance, $value);\n    }\n    return $instance;";
        let source =
            |return_type: &str| format!("<?php\nfunction lazy($class, $eager = []){return_type}\n{{\n    {body}\n}}");
        check_function(&source(""), &source(": object"));
        let copied = |return_type: &str| {
            format!("<?php\nfunction copy(object $value){return_type}\n{{\n    $copy = $value;\n    return $copy;\n}}")
        };
        check_function(&copied(""), &copied(": object"));
    }

    #[test]
    fn function_leaves_a_local_of_object_and_a_class_untouched() {
        let source = "<?php\nfunction pick(object $value, \\Money $money)\n{\n    if ($value) {\n        return $value;\n    }\n    return $money;\n}";
        check_function(source, source);
    }

    #[test]
    fn function_leaves_a_method_to_the_method_siblings() {
        let source = "<?php\nfinal class Factory\n{\n    private function create()\n    {\n        return new Money(1);\n    }\n}";
        check_function(source, source);
    }

    #[test]
    fn keeps_the_written_type_of_a_returned_parameter() {
        assert_rule(
            &AddPrivateMethodExactClassReturnType::new(),
            "<?php\nnamespace App;\nclass A { private function add(Item $item) { return $item; } }",
            "<?php\nnamespace App;\nclass A { private function add(Item $item): Item { return $item; } }",
        );
    }
}
