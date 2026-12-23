//! Proves an expression holds a Doctrine Collection, as Rector's CollectionTypeDetector asks PHPStan.

use std::collections::HashSet;

use php_parser::ast::{ExprPropertyFetch, Node, StmtPropertyList};
use php_parser::visitor::nsresolver::resolved_name;
use php_parser::visitor::walk::for_each_child;

use super::doc_type::{split_type, unwrap_parentheses, var_tag_type};
use super::mapping::is_to_many;
use super::property::{DeclaredProperty, find_property, writes_only_collections};
use super::type_node::is_null_type;
use super::{COLLECTION_CLASS, is_subtype};
use crate::classresolver::Registry;
use crate::rector::FileContext;
use crate::rule::internal::docclass::{self, Imports};
use crate::rule::internal::funccall::is_constant;
use crate::rule::internal::localcallee::is_this;
use crate::rule::internal::localvalue::{self, sole_definition};
use crate::rule::internal::nodeutil::{identifier_name, name_text};
use crate::rule::internal::nodewalk::{inspect, leading_token};
use crate::rule::internal::propertyinit::{assigned_on_every_path, has_hooks, is_mapped};
use crate::rule::internal::scope::Scope;
use crate::rule::internal::types::Types;
use crate::rule::internal::variablescope::has_hidden_access;

const READABLE_COLLECTION_CLASS: &str = "Doctrine\\Common\\Collections\\ReadableCollection";

/// Proves an expression holds a Collection from the evidence local to the class: a typed parameter, `new`, a
/// `$this->property` typed natively or by its `@var` tag, a typed `$this->method()`, and a local whose sole
/// definition is one of those. Each question a rule asks has its own method, since they differ in what null and an
/// uninitialized property mean to them.
pub struct CollectionTypes<'t, 'a, 'r> {
    root: &'t Node<'a>,
    resolver: Types<'r>,
    imports: Imports,
}

/// What the evidence says about an expression's value.
#[derive(Debug, Default, Clone, Copy)]
pub struct CollectionValue {
    /// The value is a Collection, or null.
    pub is_collection: bool,
    /// The declared type admits null.
    pub nullable: bool,
    /// The value is set before any read: a parameter, a `new`, or a property the constructor assigns on every path.
    pub initialized: bool,
    /// A native type declares it, so no other value can be stored.
    pub native: bool,
    /// A property typed by its `@var` tag alone, with no default but null, that every write in the class fills with
    /// a Collection: it holds a Collection, or null when never set.
    pub collection_writes: bool,
}

impl<'t: 'r, 'a, 'r> CollectionTypes<'t, 'a, 'r> {
    /// Reads the file under root; the registry answers for the rest of the project.
    pub fn new(context: &FileContext<'_>, root: &'t Node<'a>, class_registry: Option<&'r Registry>) -> Self {
        CollectionTypes {
            root,
            resolver: context.object_types(root, class_registry),
            imports: docclass::collect(root),
        }
    }

    /// The object type resolver the checks run on.
    pub fn resolver(&self) -> &Types<'r> {
        &self.resolver
    }

    /// Whether the class is Collection or proven to implement it.
    pub fn is_collection_class(&self, name: &str) -> bool {
        is_subtype(&self.resolver, name, COLLECTION_CLASS)
    }

    /// Whether the file under root names a Collection class: a class name or a property `@var` tag resolving to
    /// one. Every proof starts from such a name, so without one no expression is proven a Collection.
    pub fn names_collection_class(&self, root: &Node<'_>) -> bool {
        // the one class a native method call resolves to without a name in the file
        let mut found = self.is_collection_class("ReflectionMethod");
        let mut checked = HashSet::new();
        inspect(root, &mut |node| {
            if found {
                return false;
            }
            match node {
                Node::Name(_)
                | Node::NameFullyQualified(_)
                | Node::NameRelative(_)
                | Node::StmtClass(_)
                | Node::StmtInterface(_)
                | Node::StmtTrait(_)
                | Node::StmtEnum(_) => {
                    let name = match resolved_name(node) {
                        Some(name) => name.to_string(),
                        None if matches!(
                            node,
                            Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_)
                        ) =>
                        {
                            name_text(node)
                        }
                        None => return true,
                    };
                    let name = name.strip_prefix('\\').unwrap_or(&name);
                    if checked.insert(name.to_string()) {
                        found = self.is_collection_class(name);
                    }
                }
                Node::StmtPropertyList(_) => found = self.doc_collection(&var_tag_type(leading_token(node))).1,
                _ => {}
            }
            !found
        });
        found
    }

    fn all_collections(&self, names: &[String]) -> bool {
        !names.is_empty() && names.iter().all(|name| self.is_collection_class(name))
    }

    /// Whether the expression is `$expr instanceof Collection` on an expr
    /// proven a Collection that is never null, so the check always holds.
    pub fn is_collection_instanceof(&self, expr: &Node<'_>, scope: &Scope<'t, 'a>) -> bool {
        let mut expr = expr;
        while let Node::ExprBrackets(brackets) = expr {
            let Some(inner) = brackets.expr.as_ref() else {
                return false;
            };
            expr = inner;
        }
        let Node::ExprInstanceOf(instance_of) = expr else {
            return false;
        };
        let class_name = instance_of.class.as_ref().and_then(resolved_name).unwrap_or_default();
        let class_name = class_name.strip_prefix('\\').unwrap_or(class_name);
        if !class_name.eq_ignore_ascii_case(COLLECTION_CLASS)
            && !class_name.eq_ignore_ascii_case(READABLE_COLLECTION_CLASS)
        {
            return false;
        }
        instance_of
            .expr
            .as_ref()
            .is_some_and(|inner| self.non_null_collection(inner, scope))
    }

    /// Whether expr is proven a Collection, with whether it may also be null when read. A typed property counts as
    /// non-null even when it may be uninitialized, since reading it then throws instead.
    pub fn collection(&self, expr: &Node<'_>, scope: &Scope<'t, 'a>) -> (bool, bool) {
        self.collection_seen(expr, scope, &mut HashSet::new())
    }

    /// Whether expr is proven a Collection that is never null when read.
    pub fn non_null_collection(&self, expr: &Node<'_>, scope: &Scope<'t, 'a>) -> bool {
        let (nullable, ok) = self.collection(expr, scope);
        ok && !nullable
    }

    fn collection_seen(&self, expr: &Node<'_>, scope: &Scope<'t, 'a>, seen: &mut HashSet<String>) -> (bool, bool) {
        match expr {
            Node::ExprBrackets(brackets) => {
                return match brackets.expr.as_ref() {
                    Some(inner) => self.collection_seen(inner, scope, seen),
                    None => (false, false),
                };
            }
            Node::ExprPropertyFetch(fetch) => {
                if let Some(found) = self.declared_property(fetch, scope) {
                    return found;
                }
            }
            _ => {}
        }
        if let Some((name, nullable)) = self.resolver.nullable_object_type(expr, scope) {
            return (nullable, self.is_collection_class(&name));
        }
        if let Some(names) = self.resolver.object_types(expr, scope) {
            // a union type leaves nullability unknown
            return (true, self.all_collections(&names));
        }
        let Some(name) = local_variable_name(expr) else {
            return (false, false);
        };
        if !seen.insert(name.to_string()) {
            return (false, false);
        }
        match self.single_assigned_value(expr, scope) {
            Some(value) => self.collection_seen(value, scope, seen),
            None => (false, false),
        }
    }

    /// Reads a `$this->property` the enclosing class-like declares, from its native type and its `@var` tag; none
    /// when the class does not declare it.
    fn declared_property(&self, fetch: &ExprPropertyFetch<'_>, scope: &Scope<'t, 'a>) -> Option<(bool, bool)> {
        let property = self.this_property(fetch, scope)?;
        let (doc_nullable, doc_ok) = self.doc_collection(&property.doc_type);
        let Some(type_node) = property.r#type else {
            return Some((doc_nullable, doc_ok));
        };
        if !self
            .resolver
            .type_names(type_node, scope)
            .is_some_and(|names| self.all_collections(&names))
        {
            return Some((false, false));
        }
        // a non-null `@var` narrows a nullable native type, as PHPStan reads it
        Some((admits_null(type_node) && (!doc_ok || doc_nullable), true))
    }

    /// Resolves the expression in its scope, telling apart a value proven set before any read, which `empty()` and
    /// `??=` need since an uninitialized property reads as null to them.
    pub fn value(&self, expr: &Node<'_>, scope: &Scope<'t, 'a>) -> CollectionValue {
        self.value_seen(expr, scope, &mut HashSet::new())
    }

    fn value_seen(&self, expr: &Node<'_>, scope: &Scope<'t, 'a>, seen: &mut HashSet<String>) -> CollectionValue {
        match expr {
            Node::ExprBrackets(brackets) => match brackets.expr.as_ref() {
                Some(inner) => self.value_seen(inner, scope, seen),
                None => CollectionValue::default(),
            },
            Node::ExprNew(_) => CollectionValue {
                is_collection: self
                    .resolver
                    .object_types(expr, scope)
                    .is_some_and(|names| self.all_collections(&names)),
                initialized: true,
                native: true,
                ..Default::default()
            },
            Node::ExprVariable(_) => {
                let Some(name) = local_variable_name(expr) else {
                    return CollectionValue::default();
                };
                if !seen.insert(name.to_string()) {
                    return CollectionValue::default();
                }
                match sole_definition(self.root, name, scope) {
                    None => CollectionValue::default(),
                    Some((_, Some(Node::Parameter(parameter)))) => {
                        let mut result = self.native_type(parameter.r#type.as_ref(), scope);
                        if parameter
                            .default_value
                            .as_ref()
                            .is_some_and(|default| is_constant(default, "null"))
                        {
                            result.nullable = true;
                        }
                        result.initialized = true;
                        result
                    }
                    Some((Some(value), _)) => self.value_seen(value, scope, seen),
                    Some(_) => CollectionValue::default(),
                }
            }
            Node::ExprPropertyFetch(fetch) => self.property_value(fetch, scope),
            _ => CollectionValue::default(),
        }
    }

    fn property_value(&self, fetch: &ExprPropertyFetch<'_>, scope: &Scope<'t, 'a>) -> CollectionValue {
        let Some(property) = self.this_property(fetch, scope) else {
            return CollectionValue::default();
        };
        let Some((list_node, list)) = property.list else {
            let mut result = self.native_type(property.r#type, scope);
            result.initialized = true;
            return result;
        };
        let props = list.props.as_deref().unwrap_or_default();
        if props.len() != 1 {
            return CollectionValue::default();
        }
        let mut result = match property.r#type {
            Some(_) => self.native_type(property.r#type, scope),
            None => {
                let (nullable, ok) = self.doc_collection(&property.doc_type);
                CollectionValue {
                    is_collection: ok,
                    nullable,
                    ..Default::default()
                }
            }
        };
        result.initialized = self.initialized(scope.class_like, list_node, list, &property.name);
        if property.r#type.is_none() {
            let collection_writes = match scope.class_like {
                Some(Node::StmtClass(class)) => writes_only_collections(class, &property.name),
                _ => false,
            };
            if result.initialized {
                result.initialized = collection_writes;
            }
            if let Node::StmtProperty(declared) = &props[0]
                && declared.expr.as_ref().is_none_or(|expr| is_constant(expr, "null"))
            {
                result.collection_writes = result.is_collection && collection_writes;
            }
        }
        result
    }

    /// Reads a declared type naming Collection classes, alone, nullable or in a union with null.
    fn native_type(&self, type_node: Option<&Node<'_>>, scope: &Scope<'t, 'a>) -> CollectionValue {
        let Some(type_node) = type_node else {
            return CollectionValue::default();
        };
        if !self
            .resolver
            .type_names(type_node, scope)
            .is_some_and(|names| self.all_collections(&names))
        {
            return CollectionValue::default();
        }
        CollectionValue {
            is_collection: true,
            nullable: admits_null(type_node),
            native: true,
            ..Default::default()
        }
    }

    /// Whether the constructor assigns the property on every path, and a mapper filling the object without its
    /// constructor fills it too.
    fn initialized(
        &self,
        class_like: Option<&Node<'_>>,
        list_node: &Node<'_>,
        list: &StmtPropertyList<'_>,
        name: &str,
    ) -> bool {
        let Some(class_node @ Node::StmtClass(class)) = class_like else {
            return false;
        };
        if has_hooks(class) || !assigned_on_every_path(class).contains(name) {
            return false;
        }
        !is_mapped(class_node) || is_to_many(list_node, list, &self.imports)
    }

    /// Whether expr is a Collection, or null: its native type says so, it is a `$this->property` with no native type
    /// whose @var does, or a local variable assigned once from one of those. Unlike [`CollectionTypes::collection`],
    /// a local stays a Collection through `$variable[...]` writes, which call ArrayAccess on the object and never
    /// rebind it.
    pub fn is_collection_or_null(&self, expr: &'t Node<'a>, scope: &Scope<'t, 'a>) -> bool {
        self.collection_or_null_seen(expr, scope, &mut HashSet::new())
    }

    fn collection_or_null_seen(&self, expr: &'t Node<'a>, scope: &Scope<'t, 'a>, seen: &mut HashSet<String>) -> bool {
        if let Some(names) = self.resolver.object_types(expr, scope) {
            return self.all_collections(&names);
        }
        if let Some((name, _)) = self.resolver.nullable_object_type(expr, scope) {
            return self.is_collection_class(&name);
        }
        match expr {
            Node::ExprVariable(_) => self.variable_collection(expr, scope, seen),
            Node::ExprPropertyFetch(fetch) => self.this_property(fetch, scope).is_some_and(|property| {
                property.list.is_some() && property.r#type.is_none() && self.doc_collection(&property.doc_type).1
            }),
            _ => false,
        }
    }

    /// The Collection class of a `$this->property` whose native type or, untyped, whose @var is a single Collection
    /// that excludes null.
    pub fn non_nullable_collection_property(&self, expr: &Node<'_>, scope: &Scope<'t, 'a>) -> Option<String> {
        let Node::ExprPropertyFetch(fetch) = expr else {
            return None;
        };
        let property = self.this_property(fetch, scope)?;
        property.list?;
        match property.r#type {
            None => {
                let members = split_type(&property.doc_type, b'|');
                let [member] = members.as_slice() else {
                    return None;
                };
                split_type(member, b'&').iter().find_map(|part| {
                    let base = part.split('<').next().unwrap_or_default();
                    self.imports
                        .resolve(base.trim())
                        .filter(|name| self.is_collection_class(name))
                })
            }
            Some(type_node @ (Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_))) => {
                let names = self.resolver.type_names(type_node, scope)?;
                match names.as_slice() {
                    [name] if self.is_collection_class(name) => Some(name.clone()),
                    _ => None,
                }
            }
            Some(_) => None,
        }
    }

    /// The one value a local variable, which is no parameter, is assigned in its scope.
    pub fn single_assigned_value(&self, variable: &Node<'_>, scope: &Scope<'t, 'a>) -> Option<&'t Node<'a>> {
        let name = local_variable_name(variable)?;
        sole_definition(self.root, name, scope)?.0
    }

    fn this_property(&self, fetch: &ExprPropertyFetch<'_>, scope: &Scope<'t, 'a>) -> Option<DeclaredProperty<'t, 'a>> {
        if !is_this(fetch.var.as_ref()) {
            return None;
        }
        let name = identifier_name(fetch.prop.as_ref())?;
        find_property(scope.class_like, name)
    }

    /// Reads a docblock type: every union member a Collection, or an intersection with one, `null` allowed alongside.
    /// Answers whether it is nullable and whether it is a Collection.
    fn doc_collection(&self, type_text: &str) -> (bool, bool) {
        let type_text = type_text.trim();
        if type_text.is_empty() {
            return (false, false);
        }
        if let Some(bare) = type_text.strip_prefix('?') {
            return (true, self.doc_collection(bare).1);
        }
        let members = split_type(unwrap_parentheses(type_text), b'|');
        if members.len() > 1 {
            let mut nullable = false;
            let mut found = false;
            for member in &members {
                if member.trim().eq_ignore_ascii_case("null") {
                    nullable = true;
                    continue;
                }
                if !self.doc_collection(member).1 {
                    return (false, false);
                }
                found = true;
            }
            return (nullable, found);
        }
        let intersected = split_type(unwrap_parentheses(type_text), b'&');
        if intersected.len() > 1 {
            let found = intersected.iter().any(|member| self.doc_collection(member).1);
            return (false, found);
        }
        let name = type_text.split('<').next().unwrap_or_default();
        match self.imports.resolve(name) {
            Some(resolved) => (false, self.is_collection_class(&resolved)),
            None => (false, false),
        }
    }

    /// Resolves a local variable assigned once from a collection. Unlike [`Types::sole_definition`] it lets
    /// `$variable[...]` reads and writes through, which call ArrayAccess on an object and never rebind the variable.
    fn variable_collection(&self, variable: &Node<'_>, scope: &Scope<'t, 'a>, seen: &mut HashSet<String>) -> bool {
        let Some(name) = local_variable_name(variable) else {
            return false;
        };
        // `$a = $b; $b = $a;` would resolve forever
        if !seen.insert(name.to_string()) {
            return false;
        }
        let (statements, parameters): (&'t [Node<'a>], _) = match scope.function {
            Some(Node::StmtClassMethod(method)) => match method.stmt.as_ref() {
                Some(body) => (std::slice::from_ref(body), method.params.as_deref()),
                None => return false,
            },
            Some(Node::StmtFunction(function)) => (
                function.stmts.as_deref().unwrap_or_default(),
                function.params.as_deref(),
            ),
            _ => return false,
        };
        if statements.iter().any(has_hidden_access) {
            return false;
        }
        if parameters.unwrap_or_default().iter().any(|parameter| {
            matches!(parameter, Node::Parameter(parameter) if parameter.var.as_ref().is_some_and(|var| is_named(var, name)))
        }) {
            return false;
        }
        let mut values = Vec::new();
        let mut written = false;
        for statement in statements {
            visit_variable(statement, None, name, &mut values, &mut written);
        }
        !written
            && match values.as_slice() {
                [value] => self.collection_or_null_seen(value, scope, seen),
                _ => false,
            }
    }
}

fn visit_variable<'t, 'a>(
    node: &'t Node<'a>,
    parent: Option<&'t Node<'a>>,
    name: &str,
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
        | Node::StmtEnum(_)
        | Node::ExprArrowFunction(_) => return,
        Node::ExprClosure(closure) => {
            if closure.uses.iter().flatten().any(|closure_use| {
                matches!(closure_use, Node::ExprClosureUse(used) if used.var.as_ref().is_some_and(|var| is_named(var, name)))
            }) {
                *written = true;
            }
            return;
        }
        Node::ExprAssign(assign) if localvalue::destructures(assign.var.as_ref(), name) => {
            *written = true;
            return;
        }
        Node::StmtForeach(foreach) if localvalue::destructures(foreach.var.as_ref(), name) => {
            *written = true;
            return;
        }
        Node::ExprVariable(_) => {
            if !is_named(node, name) {
                return;
            }
            if let Some(Node::ExprAssign(assign)) = parent
                && assign.var.as_ref().is_some_and(|var| std::ptr::eq(var, node))
            {
                values.extend(assign.expr.as_ref());
                return;
            }
            *written = rebinds(node, parent);
            return;
        }
        _ => {}
    }
    for_each_child(node, &mut |child| {
        visit_variable(child, Some(node), name, values, written)
    });
}

/// Whether parent may give the variable node a new value.
fn rebinds(node: &Node<'_>, parent: Option<&Node<'_>>) -> bool {
    let target = node as *const Node<'_> as usize;
    let holds = |slot: &Option<Node<'_>>| {
        slot.as_ref()
            .is_some_and(|held| held as *const Node<'_> as usize == target)
    };
    match parent {
        Some(
            Node::ExprAssignReference(_)
            | Node::ExprPreInc(_)
            | Node::ExprPreDec(_)
            | Node::ExprPostInc(_)
            | Node::ExprPostDec(_)
            | Node::ExprList(_)
            | Node::StmtUnset(_)
            | Node::StmtGlobal(_)
            | Node::StmtStaticVar(_)
            | Node::ExprClosureUse(_)
            | Node::ExprAssignBitwiseAnd(_)
            | Node::ExprAssignBitwiseOr(_)
            | Node::ExprAssignBitwiseXor(_)
            | Node::ExprAssignCoalesce(_)
            | Node::ExprAssignConcat(_)
            | Node::ExprAssignDiv(_)
            | Node::ExprAssignMinus(_)
            | Node::ExprAssignMod(_)
            | Node::ExprAssignMul(_)
            | Node::ExprAssignPlus(_)
            | Node::ExprAssignPow(_)
            | Node::ExprAssignShiftLeft(_)
            | Node::ExprAssignShiftRight(_),
        ) => true,
        Some(Node::StmtForeach(foreach)) => holds(&foreach.key) || holds(&foreach.var),
        Some(Node::StmtCatch(catch)) => holds(&catch.var),
        Some(Node::ExprArrayItem(item)) => item.ampersand_tkn.is_some(),
        Some(Node::Argument(argument)) => argument.ampersand_tkn.is_some(),
        _ => false,
    }
}

fn is_named(node: &Node<'_>, name: &str) -> bool {
    matches!(node, Node::ExprVariable(variable) if identifier_name(variable.name.as_ref()) == Some(name))
}

/// The name, `$` included, of a variable other than `$this`.
fn local_variable_name<'a>(node: &Node<'a>) -> Option<&'a str> {
    let Node::ExprVariable(variable) = node else {
        return None;
    };
    identifier_name(variable.name.as_ref()).filter(|name| *name != "$this")
}

fn admits_null(type_node: &Node<'_>) -> bool {
    match type_node {
        Node::Nullable(_) => true,
        Node::Union(union) => union.types.iter().flatten().any(is_null_type),
        _ => false,
    }
}
