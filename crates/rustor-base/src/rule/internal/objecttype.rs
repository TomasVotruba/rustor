//! Proves which classes an expression's object is an instance of, without type
//! inference: `$this`, `self`/`static`/`parent`, a resolved class name, `new Foo()`,
//! a typed `$this->property`, and a local variable whose only definition is a typed
//! parameter or a single assignment of one of those, narrowed by an `instanceof` check or an assertion.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use php_parser::ast::{Node, is_reserved_type};
use php_parser::visitor::classresolver::Registry;
use php_parser::visitor::nsresolver::resolved_name;
use php_parser::visitor::walk::for_each_child;

use super::callarg::is_first_class_callable;
use super::classscope::Kind;
use super::funccall::is_constant;
use super::nodeutil::{identifier_name, name_text, text};
use super::nodewalk::inspect;
use super::variablescope::has_hidden_access;
use crate::classsignature::Collector;

mod narrowing;

/// Where a node sits.
#[derive(Clone, Default)]
pub struct Scope<'t, 'a> {
    pub kind: Kind,
    /// The enclosing class-like declaration, an anonymous class included.
    pub class_like: Option<&'t Node<'a>>,
    /// The fully qualified name of class_like, or a synthetic one for an anonymous class.
    pub class_name: String,
    /// The fully qualified name class_like extends, empty when none.
    pub parent_name: String,
    /// The nearest enclosing method, function or closure; none in top-level code.
    /// An arrow function shares the scope around it.
    pub function: Option<&'t Node<'a>>,
}

/// Calls visit for every node under root with the scope it sits in. A class-like
/// node is visited with its own scope.
pub fn walk<'t, 'a>(root: &'t Node<'a>, visit: &mut dyn FnMut(&'t Node<'a>, &Scope<'t, 'a>)) {
    walk_node(root, &Scope::default(), visit);
}

fn walk_node<'t, 'a>(node: &'t Node<'a>, scope: &Scope<'t, 'a>, visit: &mut dyn FnMut(&'t Node<'a>, &Scope<'t, 'a>)) {
    let statements = match node {
        Node::StmtClass(class) => {
            let inner = class_like_scope(node);
            visit(node, &inner);
            for argument in class.args.iter().flatten() {
                walk_node(argument, scope, visit);
            }
            for statement in class.stmts.iter().flatten() {
                walk_node(statement, &inner, visit);
            }
            return;
        }
        Node::StmtTrait(typed) => &typed.stmts,
        Node::StmtInterface(typed) => &typed.stmts,
        Node::StmtEnum(typed) => &typed.stmts,
        Node::StmtFunction(_) => {
            visit(node, scope);
            let inner = Scope {
                function: Some(node),
                ..Scope::default()
            };
            for_each_child(node, &mut |child| walk_node(child, &inner, visit));
            return;
        }
        Node::StmtClassMethod(_) | Node::ExprClosure(_) => {
            visit(node, scope);
            let inner = Scope {
                function: Some(node),
                ..scope.clone()
            };
            for_each_child(node, &mut |child| walk_node(child, &inner, visit));
            return;
        }
        _ => {
            visit(node, scope);
            for_each_child(node, &mut |child| walk_node(child, scope, visit));
            return;
        }
    };
    let inner = class_like_scope(node);
    visit(node, &inner);
    for statement in statements.iter().flatten() {
        walk_node(statement, &inner, visit);
    }
}

fn class_like_scope<'t, 'a>(node: &'t Node<'a>) -> Scope<'t, 'a> {
    let mut scope = Scope {
        class_like: Some(node),
        class_name: class_like_name(node),
        ..Scope::default()
    };
    scope.kind = match node {
        Node::StmtClass(class) => {
            if let Some(extends) = &class.extends {
                scope.parent_name = normalize(resolved_name(extends).unwrap_or_default()).to_string();
            }
            Kind::Class
        }
        Node::StmtTrait(_) => Kind::Trait,
        Node::StmtInterface(_) => Kind::Interface,
        Node::StmtEnum(_) => Kind::Enum,
        _ => Kind::None,
    };
    scope
}

/// The declaration's fully qualified name, or a name unique to the node for an
/// anonymous class.
pub fn class_like_name(node: &Node<'_>) -> String {
    match resolved_name(node) {
        Some(name) => normalize(name).to_string(),
        None => format!("class@anonymous{:p}", node.attributes()),
    }
}

fn normalize(name: &str) -> &str {
    name.strip_prefix('\\').unwrap_or(name)
}

/// Whether two references point at the same node.
fn same(left: &Node<'_>, right: &Node<'_>) -> bool {
    node_id(left) == node_id(right)
}

fn holds(slot: &Option<Node<'_>>, node: &Node<'_>) -> bool {
    slot.as_ref().is_some_and(|held| same(held, node))
}

/// PHP's own classes, lowercased, with the classes and interfaces they directly
/// extend or implement.
fn builtin_supertypes(name: &str) -> &'static [&'static str] {
    match name {
        "reflectionfunctionabstract" => &["reflector"],
        "reflectionfunction" | "reflectionmethod" => &["reflectionfunctionabstract"],
        "reflectionclass" => &["reflector"],
        "reflectionobject" | "reflectionenum" => &["reflectionclass"],
        "reflectionclassconstant" => &["reflector"],
        "reflectionenumunitcase" => &["reflectionclassconstant"],
        "reflectionenumbackedcase" => &["reflectionenumunitcase"],
        "reflectionproperty" | "reflectionparameter" => &["reflector"],
        "reflector" => &["stringable"],
        _ => &[],
    }
}

/// What the current file says about one class-like.
struct Declaration {
    supertypes: Vec<String>,
    traits: Vec<String>,
}

type SubtypeCheck<'r> = Box<dyn Fn(&str, &str) -> bool + 'r>;

/// The classes a variable resolved to, keyed by its function and name.
type VariableTypes = Option<Vec<String>>;

/// Answers type questions for one file.
pub struct Resolver<'t, 'a, 'r> {
    root: &'t Node<'a>,
    registry: Option<SubtypeCheck<'r>>,
    /// The project-wide class hierarchy, for members declared in other files.
    class_registry: Option<&'r crate::classresolver::Registry>,
    declarations: HashMap<String, Declaration>,
    variables: RefCell<HashMap<(usize, String), VariableTypes>>,
    /// The classes an `instanceof` check or an assertion narrows each variable read to, by node id
    narrowed: HashMap<usize, Vec<String>>,
    /// The project-wide signatures answering the class a method call returns
    signatures: Option<&'r Collector>,
}

impl<'t, 'a, 'r> Resolver<'t, 'a, 'r> {
    /// Reads the class-likes root declares; the registry answers for the rest of the project.
    pub fn new(root: &'t Node<'a>, registry: Option<&'r Registry<'_, '_>>) -> Self {
        let mut declarations = HashMap::new();
        inspect(root, &mut |node| {
            let (supertypes, statements): (Vec<&Node<'_>>, _) = match node {
                Node::StmtClass(class) => (
                    class.extends.iter().chain(class.implements.iter().flatten()).collect(),
                    &class.stmts,
                ),
                Node::StmtInterface(interface) => (interface.extends.iter().flatten().collect(), &None),
                Node::StmtEnum(declaration) => (declaration.implements.iter().flatten().collect(), &declaration.stmts),
                Node::StmtTrait(declaration) => (Vec::new(), &declaration.stmts),
                _ => return true,
            };
            let traits = statements
                .iter()
                .flatten()
                .filter_map(|statement| match statement {
                    Node::StmtTraitUse(trait_use) => Some(names(trait_use.traits.iter().flatten())),
                    _ => None,
                })
                .flatten()
                .collect();
            declarations.insert(
                class_like_name(node).to_lowercase(),
                Declaration {
                    supertypes: names(supertypes.into_iter()),
                    traits,
                },
            );
            true
        });
        Resolver {
            root,
            registry: registry.map(|registry| {
                Box::new(move |name: &str, target: &str| registry.is_subtype_of(name, target)) as SubtypeCheck<'r>
            }),
            class_registry: None,
            declarations,
            variables: RefCell::new(HashMap::new()),
            narrowed: narrowing::narrowings(root),
            signatures: None,
        }
    }

    /// Also resolves a method or static call on a resolved class to the classes every method it may reach declares as
    /// its return type. An override returns a subtype, so it holds for any subclass.
    pub fn with_signatures(mut self, signatures: &'r Collector) -> Self {
        self.signatures = Some(signatures);
        self
    }

    /// Whether name is target, extends or implements it, or uses it as a trait, as
    /// far as the file and the registry prove. False means "not proven".
    pub fn is_subtype(&self, name: &str, target: &str) -> bool {
        self.is_subtype_seen(name, normalize(target), &mut HashSet::new())
    }

    fn is_subtype_seen(&self, name: &str, target: &str, seen: &mut HashSet<String>) -> bool {
        if name.eq_ignore_ascii_case(target) {
            return true;
        }
        let key = name.to_lowercase();
        if !seen.insert(key.clone()) {
            return false;
        }
        if let Some(found) = self.declarations.get(&key) {
            if found
                .traits
                .iter()
                .any(|trait_name| trait_name.eq_ignore_ascii_case(target))
            {
                return true;
            }
            if found
                .supertypes
                .iter()
                .any(|supertype| self.is_subtype_seen(supertype, target, seen))
            {
                return true;
            }
        }
        if builtin_supertypes(normalize(&key))
            .iter()
            .any(|supertype| self.is_subtype_seen(supertype, target, seen))
        {
            return true;
        }
        self.registry.as_ref().is_some_and(|registry| registry(name, target))
    }

    /// Whether names is not empty and every one is a subtype of target, the union case included.
    pub fn all_subtypes(&self, names: &[String], target: &str) -> bool {
        !names.is_empty() && names.iter().all(|name| self.is_subtype(name, target))
    }

    /// Resolves a class name node, `self`, `static` and `parent` included; the
    /// parser reads `static` as an identifier.
    fn class_name(&self, name_node: &Node<'_>, scope: &Scope<'t, 'a>) -> Option<Vec<String>> {
        let name = match name_node {
            Node::Identifier(identifier) => {
                let value = text(identifier.value);
                if !value.eq_ignore_ascii_case("static") {
                    return None;
                }
                value
            }
            _ => resolved_name(name_node)?,
        };
        match name.to_lowercase().as_str() {
            "self" | "static" => {
                scope.class_like?;
                return Some(vec![scope.class_name.clone()]);
            }
            "parent" => {
                if scope.parent_name.is_empty() {
                    return None;
                }
                return Some(vec![scope.parent_name.clone()]);
            }
            _ => {}
        }
        if is_reserved_type(name) {
            return None;
        }
        Some(vec![normalize(name).to_string()])
    }

    /// Resolves the classes an object expression may be an instance of; the object
    /// is an instance of one of them. None means unknown.
    pub fn object_types(&self, expr: &Node<'_>, scope: &Scope<'t, 'a>) -> Option<Vec<String>> {
        self.object_types_seen(expr, scope, &HashSet::new())
    }

    fn object_types_seen(&self, expr: &Node<'_>, scope: &Scope<'t, 'a>, seen: &HashSet<String>) -> Option<Vec<String>> {
        match expr {
            Node::ExprBrackets(brackets) => self.object_types_seen(brackets.expr.as_ref()?, scope, seen),
            Node::ExprNew(new) => match new.class.as_ref()? {
                class @ Node::StmtClass(_) => Some(vec![class_like_name(class)]),
                class @ (Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_) | Node::Identifier(_)) => {
                    self.class_name(class, scope)
                }
                _ => None,
            },
            Node::ExprVariable(variable) => {
                let name = identifier_name(variable.name.as_ref())?;
                if name == "$this" {
                    if scope.class_like.is_none() || scope.kind == Kind::Interface {
                        return None;
                    }
                    return Some(vec![scope.class_name.clone()]);
                }
                if let Some(narrowed) = self.narrowed.get(&node_id(expr)) {
                    return Some(narrowed.clone());
                }
                self.variable_types(name, scope, seen)
            }
            Node::ExprPropertyFetch(fetch) => {
                if variable_name_of(fetch.var.as_ref()) != "$this" {
                    return None;
                }
                let property = identifier_name(fetch.prop.as_ref())?;
                let type_node = declared_property_type(scope.class_like, &format!("${property}"))?;
                self.type_names(type_node, scope)
            }
            Node::ExprMethodCall(call) => {
                let class_names = self.object_types_seen(call.var.as_ref()?, scope, seen)?;
                self.returned_types(&class_names, call.method.as_ref())
            }
            Node::ExprStaticCall(call) => {
                let class = call.class.as_ref()?;
                if !matches!(
                    class,
                    Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_) | Node::Identifier(_)
                ) {
                    return None;
                }
                self.returned_types(&self.class_types(class, scope)?, call.call.as_ref())
            }
            _ => None,
        }
    }

    /// The classes the method returns, called on an instance of one of the classes.
    fn returned_types(&self, class_names: &[String], method: Option<&Node<'_>>) -> Option<Vec<String>> {
        let signatures = self.signatures?;
        let method_name = identifier_name(method)?;
        let mut names: Vec<String> = Vec::new();
        for class_name in class_names {
            let method = signatures.declared_method(class_name, method_name)?;
            if method.by_reference_return {
                return None;
            }
            let (name, _) = nullable_class_of(&method.return_type.source)?;
            if !names.contains(&name) {
                names.push(name);
            }
        }
        (!names.is_empty()).then_some(names)
    }

    /// Reads the classes a declared type allows: a class name, a nullable one, or a
    /// union of them with null. Any other member fails the whole type.
    pub fn type_names(&self, type_node: &Node<'_>, scope: &Scope<'t, 'a>) -> Option<Vec<String>> {
        match type_node {
            Node::Nullable(nullable) => self.type_names(nullable.expr.as_ref()?, scope),
            Node::Union(union) => {
                let mut names = Vec::new();
                for member in union.types.iter().flatten() {
                    if is_null_type(member) {
                        continue;
                    }
                    names.extend(self.type_names(member, scope)?);
                }
                (!names.is_empty()).then_some(names)
            }
            Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_) => self.class_name(type_node, scope),
            _ => None,
        }
    }

    /// Resolves a local variable whose only definition in its scope is a typed
    /// parameter or a single assignment of a resolvable value.
    fn variable_types(&self, name: &str, scope: &Scope<'t, 'a>, seen: &HashSet<String>) -> Option<Vec<String>> {
        if seen.contains(name) {
            return None;
        }
        let key = (scope.function.map_or(0, node_id), name.to_string());
        if let Some(cached) = self.variables.borrow().get(&key) {
            return cached.clone();
        }
        let mut next_seen = seen.clone();
        next_seen.insert(name.to_string());
        let resolved = self.resolve_variable(name, scope, &next_seen);
        self.variables.borrow_mut().insert(key, resolved.clone());
        resolved
    }

    fn resolve_variable(&self, name: &str, scope: &Scope<'t, 'a>, seen: &HashSet<String>) -> Option<Vec<String>> {
        let (body, parameters) = self.function_body(scope.function, name)?;
        if body.has_hidden_access() {
            return None;
        }
        let (values, written) = body.assigned_values(name);
        if written {
            return None;
        }
        if let Some(parameter) = find_parameter(parameters, name) {
            let Node::Parameter(parameter) = parameter else {
                return None;
            };
            if !values.is_empty() || parameter.ampersand_tkn.is_some() || parameter.variadic_tkn.is_some() {
                return None;
            }
            return self.type_names(parameter.r#type.as_ref()?, scope);
        }
        let [value] = values.as_slice() else {
            return None;
        };
        self.object_types_seen(value, scope, seen)
    }

    /// The statements a variable lives in and the parameters that define it.
    /// Top-level code counts only when nothing in the file can reach a global from
    /// elsewhere. A closure importing the variable is declined.
    fn function_body(&self, function: Option<&'t Node<'a>>, name: &str) -> Option<(Body<'t, 'a>, &'t [Node<'a>])> {
        match function {
            Some(Node::StmtClassMethod(method)) => Some((
                Body::Node(method.stmt.as_ref()?),
                method.params.as_deref().unwrap_or_default(),
            )),
            Some(Node::StmtFunction(function)) => Some((
                Body::Statements(function.stmts.as_deref().unwrap_or_default()),
                function.params.as_deref().unwrap_or_default(),
            )),
            Some(Node::ExprClosure(closure)) => {
                let imports = closure.uses.iter().flatten().any(
                    |closure_use| {
                        matches!(closure_use, Node::ExprClosureUse(used) if variable_name_of(used.var.as_ref()) == name)
                    },
                );
                if imports {
                    return None;
                }
                Some((
                    Body::Statements(closure.stmts.as_deref().unwrap_or_default()),
                    closure.params.as_deref().unwrap_or_default(),
                ))
            }
            None if !reaches_globals(self.root) => Some((Body::Node(self.root), &[])),
            _ => None,
        }
    }

    /// Resolves the single class an expression's value is an instance of, or null:
    /// a typed parameter (reassigned only to null), a single assignment of such a
    /// value, a typed `$this->property`, a `$this->method()` declaring its return
    /// type, or an assignment of one of those. The flag tells whether the declared
    /// type admits null.
    pub fn nullable_object_type(&self, expr: &Node<'_>, scope: &Scope<'t, 'a>) -> Option<(String, bool)> {
        self.nullable_object_type_seen(expr, scope, &mut HashSet::new())
    }

    fn nullable_object_type_seen(
        &self,
        expr: &Node<'_>,
        scope: &Scope<'t, 'a>,
        seen: &mut HashSet<String>,
    ) -> Option<(String, bool)> {
        match expr {
            Node::ExprBrackets(brackets) => self.nullable_object_type_seen(brackets.expr.as_ref()?, scope, seen),
            Node::ExprAssign(assign) => self.nullable_object_type_seen(assign.expr.as_ref()?, scope, seen),
            Node::ExprAssignCoalesce(assign) => {
                // `$a ??= $b` is $a when it is not null, $b otherwise; each side is resolved on its own, as
                // both may read the same variable
                let (name, _) = self.nullable_object_type_seen(assign.var.as_ref()?, scope, &mut seen.clone())?;
                let (value_name, value_nullable) =
                    self.nullable_object_type_seen(assign.expr.as_ref()?, scope, &mut seen.clone())?;
                name.eq_ignore_ascii_case(&value_name).then_some((name, value_nullable))
            }
            Node::ExprVariable(variable) => {
                let name = identifier_name(variable.name.as_ref())?;
                if name == "$this" || !seen.insert(name.to_string()) {
                    return None;
                }
                self.nullable_variable(name, scope, seen)
            }
            Node::ExprPropertyFetch(fetch) => {
                if variable_name_of(fetch.var.as_ref()) != "$this" {
                    return None;
                }
                let property = identifier_name(fetch.prop.as_ref())?;
                match declared_property_type(scope.class_like, &format!("${property}")) {
                    Some(type_node) => self.nullable_type_name(type_node, false, scope),
                    // declared in a parent class, possibly in another file
                    None => nullable_class_of(self.class_registry?.property_type(&scope.class_name, property)?),
                }
            }
            Node::ExprStaticPropertyFetch(fetch) => {
                if !is_self_or_static(fetch.class.as_ref()?) {
                    return None;
                }
                let type_node = declared_property_type(scope.class_like, variable_name_of(fetch.prop.as_ref()))?;
                self.nullable_type_name(type_node, false, scope)
            }
            Node::ExprMethodCall(call) => {
                if is_first_class_callable(call.args.as_deref().unwrap_or_default()) {
                    return None;
                }
                let method_name = identifier_name(call.method.as_ref())?;
                if variable_name_of(call.var.as_ref()) != "$this" {
                    let (receiver_name, receiver_nullable) =
                        self.nullable_object_type_seen(call.var.as_ref()?, scope, &mut seen.clone())?;
                    if receiver_nullable {
                        return None;
                    }
                    if let Some(returned) = native_method_class(&receiver_name, method_name) {
                        return Some((returned, false));
                    }
                    // a method of a project class, possibly declared in another file
                    let declared = self.class_registry?.inherited_override(&receiver_name, method_name)?;
                    return nullable_class_of(&declared.method.return_type.source);
                }
                let return_type = declared_return_type(scope.class_like, method_name)?;
                self.nullable_type_name(return_type, false, scope)
            }
            _ => None,
        }
    }

    fn nullable_variable(
        &self,
        name: &str,
        scope: &Scope<'t, 'a>,
        seen: &mut HashSet<String>,
    ) -> Option<(String, bool)> {
        let (body, parameters) = self.function_body(scope.function, name)?;
        if body.has_hidden_access() {
            return None;
        }
        // a parameter holds a value before any `??=`, which then keeps or replaces it
        let (values, written) = body.collect_assigned_values(name, true);
        if written {
            return None;
        }
        if let Some(parameter) = find_parameter(parameters, name) {
            let Node::Parameter(parameter) = parameter else {
                return None;
            };
            if parameter.ampersand_tkn.is_some() || parameter.variadic_tkn.is_some() {
                return None;
            }
            let null_default = parameter
                .default_value
                .as_ref()
                .is_some_and(|default| is_constant(default, "null"));
            let (type_name, mut nullable) = self.nullable_type_name(parameter.r#type.as_ref()?, null_default, scope)?;
            // a value assigned later must be the same class, or null
            for value in values {
                if is_constant(value, "null") {
                    nullable = true;
                    continue;
                }
                let mut resolved = self.nullable_object_type_seen(value, scope, seen);
                // `$x = $x->method()` keeps the class when the method returns it
                if let Node::ExprMethodCall(call) = value
                    && variable_name_of(call.var.as_ref()) == name
                    && !is_first_class_callable(call.args.as_deref().unwrap_or_default())
                    && let Some(method_name) = identifier_name(call.method.as_ref())
                {
                    resolved = native_method_class(&type_name, method_name).map(|returned| (returned, false));
                }
                let (value_name, value_nullable) = resolved?;
                if !value_name.eq_ignore_ascii_case(&type_name) {
                    return None;
                }
                nullable = nullable || value_nullable;
            }
            return Some((type_name, nullable));
        }
        let (values, _) = body.assigned_values(name);
        let [value] = values.as_slice() else {
            return None;
        };
        self.nullable_object_type_seen(value, scope, seen)
    }

    /// Reads a declared type naming one class, alone, nullable or in a union with
    /// null. `self`, `static` and `parent` are declined.
    fn nullable_type_name(
        &self,
        type_node: &Node<'_>,
        null_default: bool,
        scope: &Scope<'t, 'a>,
    ) -> Option<(String, bool)> {
        let (type_node, nullable) = match type_node {
            Node::Nullable(nullable) => (nullable.expr.as_ref()?, true),
            Node::Union(union) => match union.types.as_deref()? {
                [first, second] if is_null_type(first) => (second, true),
                [first, second] if is_null_type(second) => (first, true),
                _ => return None,
            },
            _ => (type_node, null_default),
        };
        self.single_class_name(type_node, scope).map(|name| (name, nullable))
    }

    /// The one class a plain name node resolves to, `self`, `static` and `parent` declined.
    fn single_class_name(&self, name_node: &Node<'_>, scope: &Scope<'t, 'a>) -> Option<String> {
        if !matches!(
            name_node,
            Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_)
        ) {
            return None;
        }
        let resolved = resolved_name(name_node)?;
        if matches!(
            normalize(resolved).to_lowercase().as_str(),
            "self" | "static" | "parent"
        ) {
            return None;
        }
        match self.class_name(name_node, scope)?.as_mut_slice() {
            [name] => Some(std::mem::take(name)),
            _ => None,
        }
    }

    /// Resolves the single class an expression holds an instance of, or null,
    /// reaching past [`Resolver::nullable_object_type`] to `new Foo`, `null`, a
    /// ternary choosing between them, and a local whose every assignment is one of
    /// those. The flag tells whether the value may be null.
    pub fn nullable_instance(&self, expr: &Node<'_>, scope: &Scope<'t, 'a>) -> Option<(String, bool)> {
        if let Some(found) = self.nullable_object_type(expr, scope) {
            return Some(found);
        }
        self.nullable_instance_seen(expr, scope, &mut HashSet::new())
            .filter(|(name, _)| !name.is_empty())
    }

    /// Gives an empty name for a value that is always null.
    fn nullable_instance_seen(
        &self,
        expr: &Node<'_>,
        scope: &Scope<'t, 'a>,
        seen: &mut HashSet<String>,
    ) -> Option<(String, bool)> {
        match expr {
            Node::ExprBrackets(brackets) => self.nullable_instance_seen(brackets.expr.as_ref()?, scope, seen),
            Node::ExprConstFetch(_) => is_constant(expr, "null").then(|| (String::new(), true)),
            Node::ExprNew(new) => self
                .single_class_name(new.class.as_ref()?, scope)
                .map(|name| (name, false)),
            Node::ExprTernary(ternary) => {
                let values = [ternary.if_true.as_ref()?, ternary.if_false.as_ref()?];
                self.merge_instances(&values, scope, seen)
            }
            Node::ExprVariable(variable) => {
                let name = identifier_name(variable.name.as_ref())?;
                if name == "$this" || !seen.insert(name.to_string()) {
                    return None;
                }
                let (body, parameters) = self.function_body(scope.function, name)?;
                if body.has_hidden_access() || find_parameter(parameters, name).is_some() {
                    return None;
                }
                let (values, written) = body.assigned_values(name);
                if written || values.is_empty() {
                    return None;
                }
                self.merge_instances(&values, scope, seen)
            }
            _ => None,
        }
    }

    /// Joins the values one expression may take: all of them must be the same
    /// class or null.
    fn merge_instances(
        &self,
        values: &[&Node<'_>],
        scope: &Scope<'t, 'a>,
        seen: &mut HashSet<String>,
    ) -> Option<(String, bool)> {
        let mut merged = String::new();
        let mut nullable = false;
        for value in values {
            let (name, value_nullable) = self.nullable_instance_seen(value, scope, seen)?;
            if !name.is_empty() {
                if !merged.is_empty() && !merged.eq_ignore_ascii_case(&name) {
                    return None;
                }
                merged = name;
            }
            nullable = nullable || value_nullable;
        }
        Some((merged, nullable))
    }
}

fn names<'t, 'a: 't>(nodes: impl Iterator<Item = &'t Node<'a>>) -> Vec<String> {
    nodes
        .filter_map(resolved_name)
        .map(|name| normalize(name).to_string())
        .collect()
}

fn node_id(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

/// The last parameter declaring the variable, as PHP lets it shadow earlier ones.
/// The class a native class's method always returns.
fn native_method_class(class_name: &str, method_name: &str) -> Option<String> {
    let class_name = class_name.strip_prefix('\\').unwrap_or(class_name);
    (class_name.eq_ignore_ascii_case("ReflectionMethod") && method_name.eq_ignore_ascii_case("getPrototype"))
        .then(|| "ReflectionMethod".to_string())
}

fn find_parameter<'t, 'a>(parameters: &'t [Node<'a>], name: &str) -> Option<&'t Node<'a>> {
    parameters.iter().rev().find(
        |candidate| matches!(candidate, Node::Parameter(parameter) if variable_name_of(parameter.var.as_ref()) == name),
    )
}

/// Finds the type a class-like declares a property with, as a property statement
/// or a promoted constructor parameter.
/// Whether the class of a static access is `self` or `static`; the parser reads `static` as an identifier.
fn is_self_or_static(class: &Node<'_>) -> bool {
    match class {
        Node::Identifier(identifier) => text(identifier.value).eq_ignore_ascii_case("static"),
        Node::Name(_) => name_text(class).eq_ignore_ascii_case("self"),
        _ => false,
    }
}

fn declared_property_type<'t, 'a>(class_like: Option<&'t Node<'a>>, variable_name: &str) -> Option<&'t Node<'a>> {
    for statement in class_like_statements(class_like) {
        match statement {
            Node::StmtPropertyList(list) => {
                let declares = list.props.iter().flatten().any(|property| {
                    matches!(property, Node::StmtProperty(declared)
                            if variable_name_of(declared.var.as_ref()) == variable_name)
                });
                if declares {
                    return list.r#type.as_ref();
                }
            }
            Node::StmtClassMethod(method) => {
                if !identifier_name(method.name.as_ref())
                    .unwrap_or_default()
                    .eq_ignore_ascii_case("__construct")
                {
                    continue;
                }
                for parameter in method.params.iter().flatten() {
                    let Node::Parameter(promoted) = parameter else {
                        continue;
                    };
                    if promoted.modifiers.as_ref().is_none_or(|modifiers| modifiers.is_empty()) {
                        continue;
                    }
                    if variable_name_of(promoted.var.as_ref()) == variable_name {
                        return promoted.r#type.as_ref();
                    }
                }
            }
            _ => {}
        }
    }
    None
}

/// Finds the return type a class-like declares a method with.
fn declared_return_type<'t, 'a>(class_like: Option<&'t Node<'a>>, method_name: &str) -> Option<&'t Node<'a>> {
    class_like_statements(class_like)
        .iter()
        .find_map(|statement| match statement {
            Node::StmtClassMethod(method)
                if identifier_name(method.name.as_ref())
                    .unwrap_or_default()
                    .eq_ignore_ascii_case(method_name) =>
            {
                Some(method.return_type.as_ref())
            }
            _ => None,
        })?
}

fn class_like_statements<'t, 'a>(class_like: Option<&'t Node<'a>>) -> &'t [Node<'a>] {
    match class_like {
        Some(Node::StmtClass(class)) => class.stmts.as_deref().unwrap_or_default(),
        Some(Node::StmtTrait(declaration)) => declaration.stmts.as_deref().unwrap_or_default(),
        _ => &[],
    }
}

fn is_null_type(type_node: &Node<'_>) -> bool {
    matches!(type_node, Node::Name(_)) && name_text(type_node).eq_ignore_ascii_case("null")
}

fn variable_name_of<'a>(node: Option<&Node<'a>>) -> &'a str {
    match node {
        Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()).unwrap_or_default(),
        _ => "",
    }
}

/// The one class a type source, as the class registry renders it, names, with whether null is allowed:
/// `\Foo`, `?\Foo`, `\Foo|null` or `null|\Foo`.
fn nullable_class_of(source: &str) -> Option<(String, bool)> {
    let (class, nullable) = if let Some(class) = source.strip_prefix('?') {
        (class, true)
    } else {
        match source.split_once('|') {
            Some((class, null)) | Some((null, class)) if null.eq_ignore_ascii_case("null") && !class.contains('|') => {
                (class, true)
            }
            Some(_) => return None,
            None => (source, false),
        }
    };
    // class names are fully qualified with a leading backslash, keywords are not
    let class = class.strip_prefix('\\')?;
    (!class.is_empty() && !class.contains(['(', '&'])).then(|| (class.to_string(), nullable))
}

/// Whether the file names a `global` or `$GLOBALS`, so a top-level variable may
/// be written from inside a function.
fn reaches_globals(root: &Node<'_>) -> bool {
    let mut found = false;
    inspect(root, &mut |node| {
        match node {
            Node::StmtGlobal(_) => found = true,
            Node::ExprVariable(_) if variable_name_of(Some(node)) == "$GLOBALS" => found = true,
            _ => {}
        }
        !found
    });
    found
}

/// The code a local variable lives in: a statement node, or a function's statement list.
enum Body<'t, 'a> {
    Node(&'t Node<'a>),
    Statements(&'t [Node<'a>]),
}

impl<'t, 'a> Body<'t, 'a> {
    fn has_hidden_access(&self) -> bool {
        match self {
            Body::Node(node) => has_hidden_access(node),
            Body::Statements(statements) => statements.iter().any(has_hidden_access),
        }
    }

    fn assigned_values(&self, name: &str) -> (Vec<&'t Node<'a>>, bool) {
        self.collect_assigned_values(name, false)
    }

    /// Like [`Body::assigned_values`], also counting the right-hand side of a `??=` to the variable as a
    /// value it may take when with_coalesce is set.
    fn collect_assigned_values(&self, name: &str, with_coalesce: bool) -> (Vec<&'t Node<'a>>, bool) {
        let mut values = Vec::new();
        let mut written = false;
        match self {
            Body::Node(root) => for_each_child(root, &mut |child| {
                collect_assigned(child, Some(root), name, with_coalesce, &mut values, &mut written)
            }),
            Body::Statements(statements) => {
                for statement in statements.iter() {
                    collect_assigned(statement, None, name, with_coalesce, &mut values, &mut written);
                }
            }
        }
        (values, written)
    }
}

/// The right-hand sides of the plain assignments to the variable (named with its
/// `$`) within body, and whether it is also written any other way - by reference,
/// as a parameter, in a list() and the like.
pub fn assigned_values<'t, 'a>(body: &'t Node<'a>, name: &str) -> (Vec<&'t Node<'a>>, bool) {
    Body::Node(body).assigned_values(name)
}

/// Like [`assigned_values`], over a function's statement list.
pub fn assigned_values_in<'t, 'a>(statements: &'t [Node<'a>], name: &str) -> (Vec<&'t Node<'a>>, bool) {
    Body::Statements(statements).assigned_values(name)
}

/// Nested functions, closures and classes are their own scopes and are skipped,
/// except that a closure importing the variable by reference writes it.
fn collect_assigned<'t, 'a>(
    node: &'t Node<'a>,
    parent: Option<&'t Node<'a>>,
    name: &str,
    with_coalesce: bool,
    values: &mut Vec<&'t Node<'a>>,
    written: &mut bool,
) {
    if *written {
        return;
    }
    match node {
        Node::StmtFunction(_)
        | Node::StmtClass(_)
        | Node::StmtTrait(_)
        | Node::StmtInterface(_)
        | Node::StmtEnum(_) => {
            return;
        }
        Node::ExprClosure(closure) => {
            *written = closure.uses.iter().flatten().any(|closure_use| {
                matches!(closure_use, Node::ExprClosureUse(used)
                    if used.ampersand_tkn.is_some() && variable_name_of(used.var.as_ref()) == name)
            });
            return;
        }
        // a parameter of the same name shadows the variable in the whole arrow function
        Node::ExprArrowFunction(arrow)
            if arrow.params.iter().flatten().any(
                |parameter| matches!(parameter, Node::Parameter(declared) if variable_name_of(declared.var.as_ref()) == name),
            ) =>
        {
            return;
        }
        Node::ExprAssign(assign) if destructures(assign.var.as_ref(), name) => {
            *written = true;
            return;
        }
        Node::StmtForeach(foreach) if destructures(foreach.var.as_ref(), name) => {
            *written = true;
            return;
        }
        Node::ExprVariable(variable) if identifier_name(variable.name.as_ref()) == Some(name) => match parent {
            Some(Node::ExprAssign(assign)) if holds(&assign.var, node) => values.extend(assign.expr.as_ref()),
            Some(Node::ExprAssignCoalesce(assign)) if with_coalesce && holds(&assign.var, node) => {
                values.extend(assign.expr.as_ref())
            }
            _ => *written = writes(node, parent),
        },
        _ => {}
    }
    for_each_child(node, &mut |child| {
        collect_assigned(child, Some(node), name, with_coalesce, values, written)
    });
}

/// Whether the `[...]` or `list()` destructuring target binds the variable, nested patterns included.
pub(crate) fn destructures(target: Option<&Node<'_>>, name: &str) -> bool {
    let items = match target {
        Some(Node::ExprArray(array)) => array.items.as_deref(),
        Some(Node::ExprList(list)) => list.items.as_deref(),
        _ => return false,
    };
    items.unwrap_or_default().iter().any(|item| match item {
        Node::ExprArrayItem(item) => {
            variable_name_of(item.val.as_ref()) == name || destructures(item.val.as_ref(), name)
        }
        _ => false,
    })
}

/// Whether parent may write the variable node it holds; an array item only by reference, destructuring is
/// caught at its assignment.
fn writes(node: &Node<'_>, parent: Option<&Node<'_>>) -> bool {
    let Some(parent) = parent else {
        return false;
    };
    match parent {
        Node::ExprAssignReference(_)
        | Node::ExprPreInc(_)
        | Node::ExprPreDec(_)
        | Node::ExprPostInc(_)
        | Node::ExprPostDec(_)
        | Node::ExprList(_)
        | Node::StmtUnset(_)
        | Node::StmtGlobal(_)
        | Node::StmtStaticVar(_)
        | Node::Parameter(_)
        | Node::ExprClosureUse(_) => true,
        Node::ExprArrayItem(item) => item.ampersand_tkn.is_some(),
        Node::ExprAssignBitwiseAnd(typed) => holds(&typed.var, node),
        Node::ExprAssignBitwiseOr(typed) => holds(&typed.var, node),
        Node::ExprAssignBitwiseXor(typed) => holds(&typed.var, node),
        Node::ExprAssignCoalesce(typed) => holds(&typed.var, node),
        Node::ExprAssignConcat(typed) => holds(&typed.var, node),
        Node::ExprAssignDiv(typed) => holds(&typed.var, node),
        Node::ExprAssignMinus(typed) => holds(&typed.var, node),
        Node::ExprAssignMod(typed) => holds(&typed.var, node),
        Node::ExprAssignMul(typed) => holds(&typed.var, node),
        Node::ExprAssignPlus(typed) => holds(&typed.var, node),
        Node::ExprAssignPow(typed) => holds(&typed.var, node),
        Node::ExprAssignShiftLeft(typed) => holds(&typed.var, node),
        Node::ExprAssignShiftRight(typed) => holds(&typed.var, node),
        Node::ExprArrayDimFetch(typed) => holds(&typed.var, node),
        Node::StmtForeach(typed) => holds(&typed.key, node) || holds(&typed.var, node),
        Node::StmtCatch(typed) => holds(&typed.var, node),
        Node::Argument(argument) => argument.ampersand_tkn.is_some(),
        _ => false,
    }
}

impl<'t, 'a, 'r> Resolver<'t, 'a, 'r> {
    /// Like [`Resolver::new`], with the project-wide class hierarchy answering
    /// for the rest of the project.
    pub fn with_class_registry(root: &'t Node<'a>, registry: Option<&'r crate::classresolver::Registry>) -> Self {
        let mut resolver = Resolver::new(root, None);
        resolver.class_registry = registry;
        resolver.registry = registry.map(|registry| {
            Box::new(move |name: &str, target: &str| registry.is_subtype_of(name, target)) as SubtypeCheck<'r>
        });
        resolver
    }
}

impl<'t, 'a, 'r> Resolver<'t, 'a, 'r> {
    /// Resolves the class part of a static call, a static property fetch or a
    /// class constant fetch: a name, `self`/`static`/`parent`, or an object
    /// expression.
    pub fn class_types(&self, class: &Node<'_>, scope: &Scope<'t, 'a>) -> Option<Vec<String>> {
        match class {
            // a fully qualified name an earlier rule wrote in names itself
            Node::NameFullyQualified(_) if resolved_name(class).is_none() => {
                let name = name_text(class);
                if is_reserved_type(&name) {
                    return None;
                }
                Some(vec![normalize(&name).to_string()])
            }
            Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_) | Node::Identifier(_) => {
                self.class_name(class, scope)
            }
            _ => self.object_types(class, scope),
        }
    }
}

/// The definition a local variable gets: the value of its one plain assignment, or the parameter declaring it
/// when it is never assigned.
pub type SoleDefinition<'t, 'a> = (Option<&'t Node<'a>>, Option<&'t Node<'a>>);

impl<'t, 'a, 'r> Resolver<'t, 'a, 'r> {
    /// The only definition of the variable (named with its `$`) in its scope, none when it is written any
    /// other way or the scope hides access to it.
    pub fn sole_definition(&self, name: &str, scope: &Scope<'t, 'a>) -> Option<SoleDefinition<'t, 'a>> {
        let (body, parameters) = self.function_body(scope.function, name)?;
        if body.has_hidden_access() {
            return None;
        }
        let (values, written) = body.assigned_values(name);
        if written {
            return None;
        }
        if let Some(parameter) = find_parameter(parameters, name) {
            let Node::Parameter(typed) = parameter else {
                return None;
            };
            if !values.is_empty() || typed.ampersand_tkn.is_some() || typed.variadic_tkn.is_some() {
                return None;
            }
            return Some((None, Some(parameter)));
        }
        let [value] = values.as_slice() else {
            return None;
        };
        Some((Some(*value), None))
    }
}

#[cfg(test)]
mod tests {
    use php_parser::ast::Node;

    use super::*;
    use crate::rule::internal::funccall::single_name_part;
    use crate::testing::with_root;

    /// Resolves the argument of every `check()` call in the source with f.
    fn check_arguments<R>(
        source: &str,
        f: impl for<'t, 'a> Fn(&Resolver<'t, 'a, '_>, &'t Node<'a>, &Scope<'t, 'a>) -> R,
    ) -> Vec<R> {
        with_root(source, |_, root| {
            let root = &*root;
            let resolver = Resolver::new(root, None);
            let mut results = Vec::new();
            walk(root, &mut |node, scope| {
                let Node::ExprFunctionCall(call) = node else {
                    return;
                };
                if single_name_part(call.function.as_ref()).is_none_or(|part| text(part.value) != "check") {
                    return;
                }
                if let Some(Node::Argument(argument)) = call.args.iter().flatten().next()
                    && let Some(expr) = argument.expr.as_ref()
                {
                    results.push(f(&resolver, expr, scope));
                }
            });
            results
        })
    }

    fn object_types(source: &str) -> Vec<Option<Vec<String>>> {
        check_arguments(source, |resolver, expr, scope| resolver.object_types(expr, scope))
    }

    fn nullable_instance(source: &str) -> Vec<Option<(String, bool)>> {
        check_arguments(source, |resolver, expr, scope| resolver.nullable_instance(expr, scope))
    }

    fn some(name: &str) -> Option<Vec<String>> {
        Some(vec![name.to_string()])
    }

    #[test]
    fn resolves_this_self_parent_and_new() {
        let source = r#"<?php
namespace App;
class Base {}
class Foo extends Base {
    public function run() {
        check($this);
        check(new self());
        check(new static());
        check(new parent());
        check(new \DateTime());
        check(new Bar());
    }
}
interface Contract {
    public function run() { check($this); }
}
check($this);
"#;
        assert_eq!(
            object_types(source),
            vec![
                some("App\\Foo"),
                some("App\\Foo"),
                some("App\\Foo"),
                some("App\\Base"),
                some("DateTime"),
                some("App\\Bar"),
                None,
                None
            ]
        );
    }

    #[test]
    fn resolves_typed_property_and_parameter() {
        let source = r#"<?php
use Some\Service;
class Foo {
    private ?Service $service;
    public function __construct(private Service|null $other) {}
    public function run(Service $param, &$ref, int $number, Service ...$many) {
        check($this->service);
        check($this->other);
        check($param);
        check($ref);
        check($number);
        check($many);
    }
}
"#;
        assert_eq!(
            object_types(source),
            vec![
                some("Some\\Service"),
                some("Some\\Service"),
                some("Some\\Service"),
                None,
                None,
                None
            ]
        );
    }

    #[test]
    fn resolves_single_assignment_only() {
        let source = r#"<?php
function run(\Foo $param) {
    $one = new \Bar();
    check($one);
    $alias = $param;
    check($alias);
    $twice = new \Bar();
    $twice = new \Bar();
    check($twice);
    $incremented = new \Bar();
    $incremented++;
    check($incremented);
    $param = new \Bar();
    check($param);
}
function hidden() {
    $object = new \Bar();
    extract([]);
    check($object);
}
function imported() {
    $object = new \Bar();
    $closure = function () use (&$object) {};
    check($object);
}
"#;
        assert_eq!(
            object_types(source),
            vec![some("Bar"), None, None, None, None, None, None]
        );
    }

    #[test]
    fn top_level_variable_declined_when_globals_are_reachable() {
        assert_eq!(object_types("<?php $a = new \\Foo(); check($a);"), vec![some("Foo")]);
        assert_eq!(
            object_types("<?php $a = new \\Foo(); check($a); function f() { global $a; }"),
            vec![None]
        );
    }

    #[test]
    fn resolves_nullable_instance() {
        let source = r#"<?php
class Foo {
    private ?\Bar $bar;
    public function make(): ?\Bar {}
    public function run(?\Bar $param, \Bar $defaulted = null) {
        check($this->bar);
        check($this->make());
        check($param);
        check($defaulted);
        $maybe = rand() ? new \Bar() : null;
        check($maybe);
        $later = null;
        $later = new \Bar();
        check($later);
        $mixed = rand() ? new \Bar() : new \Baz();
        check($mixed);
        $nothing = null;
        check($nothing);
        check(new \Bar());
    }
}
"#;
        let bar = |nullable| Some(("Bar".to_string(), nullable));
        assert_eq!(
            nullable_instance(source),
            vec![
                bar(true),
                bar(true),
                bar(true),
                bar(true),
                bar(true),
                bar(true),
                None,
                None,
                bar(false)
            ]
        );
    }

    #[test]
    fn checks_subtypes_through_file_and_builtins() {
        with_root(
            r#"<?php
namespace App;
interface Countable2 extends \Countable {}
trait Helper {}
class Base implements Countable2 {}
class Child extends Base { use Helper; }
"#,
            |_, root| {
                let resolver = Resolver::new(root, None);
                assert!(resolver.is_subtype("App\\Child", "\\Countable"));
                assert!(resolver.is_subtype("App\\Child", "App\\Helper"));
                assert!(resolver.is_subtype("ReflectionMethod", "Stringable"));
                assert!(!resolver.is_subtype("App\\Other", "Countable"));
                let names = vec!["App\\Child".to_string(), "App\\Base".to_string()];
                assert!(resolver.all_subtypes(&names, "Countable"));
                assert!(!resolver.all_subtypes(&[], "Countable"));
            },
        );
    }

    #[test]
    fn collects_assigned_values() {
        with_root("<?php function f() { $a = 1; $a = 2; $b = &$c; }", |_, root| {
            let Node::Root(file) = &*root else { panic!("root") };
            let Some(Node::StmtFunction(function)) = file.stmts.iter().flatten().next() else {
                panic!("function")
            };
            let Some(body) = function.stmts.as_deref() else {
                panic!("body")
            };
            let (values, written) = Body::Statements(body).assigned_values("$a");
            assert_eq!(values.len(), 2);
            assert!(!written);
            assert!(Body::Statements(body).assigned_values("$b").1);
        });
    }

    #[test]
    fn array_item_writes_only_by_reference_or_destructuring() {
        let code = "<?php function f() { $a = 1; $x = ['k' => $a, [$a]]; [$b, [, $c]] = g(); \
            list('k' => $d) = g(); foreach (g() as [$e]) {} $y = [&$h]; }";
        with_root(code, |_, root| {
            let Node::Root(file) = &*root else { panic!("root") };
            let Some(Node::StmtFunction(function)) = file.stmts.iter().flatten().next() else {
                panic!("function")
            };
            let Some(body) = function.stmts.as_deref() else {
                panic!("body")
            };
            let (values, written) = Body::Statements(body).assigned_values("$a");
            assert_eq!(values.len(), 1);
            assert!(!written);
            for name in ["$b", "$c", "$d", "$e", "$h"] {
                assert!(Body::Statements(body).assigned_values(name).1, "{name}");
            }
        });
    }
}
