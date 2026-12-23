//! Turns `isset($object->property)` into `$object->property !== null`, or into `property_exists($object,
//! 'property') && $object->property !== null` when the class does not declare the property. The class must
//! be declared in the same file without `__isset()` - with a parent or traits only for a declared property
//! read inside it - or in another scanned file with a known chain of parents, none using a trait or
//! declaring `__isset()`, so nothing unseen can declare the property or answer isset. A negated `!isset($a->x, $a->y)` becomes `$a->x === null || $a->y ===
//! null`. A property the file or another scanned file unsets is skipped, as reading it after the unset throws or
//! warns.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{
    Arena, ExprBinaryBooleanAnd, ExprBinaryBooleanOr, ExprBinaryIdentical, ExprBinaryNotIdentical, ExprBooleanNot,
    ExprConstFetch, ExprIsset, ExprPropertyFetch, IntoNode, Name, Node, ScalarString, StmtClass, Vec as ArenaVec,
};
use php_parser::token::{Token, TokenId};
use php_parser::visitor::nsresolver::resolved_name;
use php_parser::visitor::walk::for_each_child;

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::arraydoc;
use rustor_base::rule::internal::classscope::Kind;
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::docclass::{self, Imports};
use rustor_base::rule::internal::flow::Atom;
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nodeutil::{self, identifier_name, name_text, text};
use rustor_base::rule::internal::nodewalk;
use rustor_base::rule::internal::precedence;
use rustor_base::rule::internal::scope::{self, Scope};
use rustor_base::rule::internal::tokens::{self, Trivia};
use rustor_base::rule::internal::types::Types;

/// Replaces isset on a property fetch with an explicit null check.
#[derive(Default)]
pub struct IssetOnPropertyObjectToPropertyExists {
    signatures: Option<Arc<Collector>>,
}

impl IssetOnPropertyObjectToPropertyExists {
    /// Reads the classes declared in other scanned files from their signatures.
    pub fn with_collector(signatures: Arc<Collector>) -> Self {
        IssetOnPropertyObjectToPropertyExists {
            signatures: Some(signatures),
        }
    }
}

/// How one isset var turns into a null check.
struct Check<'t, 'a> {
    fetch: &'t Node<'a>,
    property: String,
    /// Set when the class declares the property, so no property_exists() guard is needed.
    declared: bool,
}

/// One operand of the replacement: a null check, or the isset vars next to each other that stay checked by isset.
enum Part<'t, 'a> {
    Check(Check<'t, 'a>),
    Kept(Vec<&'t Node<'a>>),
}

impl Rule for IssetOnPropertyObjectToPropertyExists {
    fn name(&self) -> &'static str {
        "isset-on-property-object-to-property-exists"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut replacements = {
            let tree: &Node<'a> = root;
            let resolver = context.file_object_types(tree);
            let imports = docclass::collect(tree);
            let mut classes = HashMap::new();
            let mut unset_properties = HashSet::new();
            nodewalk::inspect(tree, &mut |node| {
                if let Node::StmtUnset(unset) = node {
                    unset_properties.extend(unset.vars.iter().flatten().filter_map(property_name));
                }
                if let Node::StmtClass(class) = node
                    && let Some(name) = resolved_name(node)
                {
                    classes.insert(name.strip_prefix('\\').unwrap_or(name).to_lowercase(), &**class);
                }
                true
            });
            let mut checks = HashMap::new();
            scope::walk(tree, &mut |node, scope| {
                let Node::ExprIsset(isset) = node else {
                    return;
                };
                let mut parts = Vec::new();
                for variable in isset.vars.iter().flatten() {
                    let check = if property_name(variable).is_some_and(|name| {
                        unset_properties.contains(name)
                            || self
                                .signatures
                                .as_ref()
                                .is_some_and(|signatures| signatures.unsets_property(name))
                    }) {
                        None
                    } else {
                        self.resolve_check(variable, scope, &resolver, &imports, &classes)
                    };
                    match (check, parts.last_mut()) {
                        (Some(check), _) => parts.push(Part::Check(check)),
                        (None, Some(Part::Kept(kept))) => kept.push(variable),
                        (None, _) => parts.push(Part::Kept(vec![variable])),
                    }
                }
                if parts.iter().any(|part| matches!(part, Part::Check(_))) {
                    checks.insert(address(node), parts);
                }
            });
            if checks.is_empty() {
                return false;
            }
            let mut replacements = HashMap::new();
            collect_replacements(arena, tree, &mut checks, &mut replacements);
            replacements
        };
        let mut changed = false;
        nodewalk::replace(root, &mut |node| {
            let replacement = replacements.remove(&address(node));
            changed |= replacement.is_some();
            replacement
        });
        changed
    }
}

impl IssetOnPropertyObjectToPropertyExists {
    /// Proves one isset var is a property fetch on a class this file declares in full.
    fn resolve_check<'t, 'a>(
        &self,
        variable: &'t Node<'a>,
        scope: &Scope<'t, 'a>,
        resolver: &Types<'_>,
        imports: &Imports,
        classes: &HashMap<String, &'t StmtClass<'a>>,
    ) -> Option<Check<'t, 'a>> {
        let Node::ExprPropertyFetch(fetch) = variable else {
            return None;
        };
        let property = identifier_name(fetch.prop.as_ref())?.to_string();
        let object = fetch.var.as_ref()?;
        if !is_plain_object(object, scope) && !is_proven_object(object, resolver) {
            return None;
        }
        let Some(class) = object_class(object, scope, resolver, classes) else {
            return self.resolve_scanned_check(variable, fetch, property, scope, resolver);
        };
        // the @param class narrows the native type, as PHPStan reads it
        let class = doc_param_class(object, scope, imports, classes).unwrap_or(class);
        let inherits = class.extends.is_some() || uses_trait(class);
        if declares_isset(class) || (inherits && self.inherits_isset(class, scope)) {
            return None;
        }
        let Some(declaration) = find_property(class, &format!("${property}")) else {
            if inherits {
                return self.resolve_inherited_check(variable, property, scope);
            }
            return Some(Check {
                fetch: variable,
                property,
                declared: false,
            });
        };
        if !declaration.nullable || declaration.is_static {
            return None;
        }
        // a private or protected property read from outside answers isset through __isset() rather than its value
        let inside = scope
            .class_like
            .is_some_and(|class_like| matches!(class_like, Node::StmtClass(own) if std::ptr::eq(&**own, class)));
        if (inherits || !declaration.public) && !inside {
            return None;
        }
        Some(Check {
            fetch: variable,
            property,
            declared: true,
        })
    }

    /// Whether a scanned parent, or a trait the class uses, is known to declare `__isset()`.
    fn inherits_isset(&self, class: &StmtClass<'_>, scope: &Scope<'_, '_>) -> bool {
        let Some(signatures) = self.signatures.as_ref() else {
            return false;
        };
        let used_traits = class.stmts.iter().flatten().filter_map(|statement| match statement {
            Node::StmtTraitUse(used) => used.traits.as_deref(),
            _ => None,
        });
        !signatures.ancestor_methods(&scope.class_name, "__isset").0.is_empty()
            || used_traits
                .flatten()
                .filter_map(resolved_name)
                .any(|name| signatures.method(name, "__isset").is_some())
    }

    /// Proves `$this->name` reads an untyped property a scanned parent declares.
    fn resolve_inherited_check<'t, 'a>(
        &self,
        variable: &'t Node<'a>,
        property: String,
        scope: &Scope<'t, 'a>,
    ) -> Option<Check<'t, 'a>> {
        let declared_type = self
            .signatures
            .as_ref()?
            .find_property(&scope.class_name, &property)??;
        declared_type.text.is_empty().then_some(Check {
            fetch: variable,
            property,
            declared: true,
        })
    }

    /// Proves one isset var is a property fetch on a class another scanned file declares, with a known chain
    /// of parents. A declared property must be untyped, so it may hold null.
    fn resolve_scanned_check<'t, 'a>(
        &self,
        variable: &'t Node<'a>,
        fetch: &ExprPropertyFetch<'a>,
        property: String,
        scope: &Scope<'t, 'a>,
        resolver: &Types<'_>,
    ) -> Option<Check<'t, 'a>> {
        let signatures = self.signatures.as_ref()?;
        if variable_name(fetch.var.as_ref()) == "$this" {
            return None;
        }
        let names = resolver.object_types(fetch.var.as_ref()?, scope)?;
        let [name] = names.as_slice() else {
            return None;
        };
        if signatures.method(name, "__isset").is_some() {
            return None;
        }
        let declared = match signatures.find_property(name, &property)? {
            None => false,
            Some(declared_type) if declared_type.text.is_empty() => true,
            Some(_) => return None,
        };
        Some(Check {
            fetch: variable,
            property,
            declared,
        })
    }
}

/// The name of a fetched property, `None` for a dynamic one or another node.
fn property_name<'a>(node: &Node<'a>) -> Option<&'a str> {
    match node {
        Node::ExprPropertyFetch(fetch) => identifier_name(fetch.prop.as_ref()),
        _ => None,
    }
}

/// The key a node to replace is held by.
fn address(node: &Node<'_>) -> usize {
    match node {
        Node::ExprIsset(isset) => std::ptr::from_ref(&**isset) as *const () as usize,
        Node::ExprBooleanNot(not) => std::ptr::from_ref(&**not) as *const () as usize,
        _ => 0,
    }
}

/// Builds the replacement of each isset with checks, or of the `!` negating it, keyed by [`address`].
fn collect_replacements<'t, 'a>(
    arena: &'a Arena,
    node: &'t Node<'a>,
    checks: &mut HashMap<usize, Vec<Part<'t, 'a>>>,
    replacements: &mut HashMap<usize, Node<'a>>,
) {
    for_each_child(node, &mut |child| {
        match child {
            Node::ExprBooleanNot(not) => {
                if let Some(isset @ Node::ExprIsset(_)) = not.expr.as_ref()
                    && let Some(isset_checks) = checks.remove(&address(isset))
                {
                    let replacement = build(arena, &isset_checks, true);
                    replacements.insert(address(child), finish(arena, replacement, not.exclamation_tkn, node));
                    return;
                }
            }
            Node::ExprIsset(isset) => {
                if let Some(isset_checks) = checks.remove(&address(child)) {
                    let replacement = build(arena, &isset_checks, false);
                    replacements.insert(address(child), finish(arena, replacement, isset.isset_tkn, node));
                    return;
                }
            }
            _ => {}
        }
        collect_replacements(arena, child, checks, replacements);
    });
}

/// Accepts `$this`, a parameter typed with a non-nullable type and a function local whose only assignment is
/// `new`, so the object is never null.
fn is_plain_object(object: &Node<'_>, scope: &Scope<'_, '_>) -> bool {
    let Node::ExprVariable(variable) = object else {
        return false;
    };
    let Some(name) = identifier_name(variable.name.as_ref()) else {
        return false;
    };
    if name == "$this" {
        return true;
    }
    let (parameters, body): (_, &[Node<'_>]) = match scope.function {
        Some(Node::StmtClassMethod(method)) => (method.params.as_deref(), method.stmt.as_slice()),
        Some(Node::StmtFunction(function)) => (
            function.params.as_deref(),
            function.stmts.as_deref().unwrap_or_default(),
        ),
        Some(Node::ExprClosure(closure)) => (closure.params.as_deref(), closure.stmts.as_deref().unwrap_or_default()),
        _ => return false,
    };
    for parameter in parameters.unwrap_or_default() {
        let Node::Parameter(parameter) = parameter else {
            continue;
        };
        if variable_name(parameter.var.as_ref()) != name {
            continue;
        }
        return parameter.default_value.is_none() && !is_nullable_type(parameter.r#type.as_ref());
    }

    let mut assignments = 0;
    let mut all_new = true;
    for statement in body {
        nodewalk::inspect(statement, &mut |node| match node {
            Node::StmtFunction(_) | Node::StmtClass(_) | Node::ExprClosure(_) | Node::ExprArrowFunction(_) => false,
            Node::ExprAssign(assign) => {
                if variable_name(assign.var.as_ref()) == name {
                    assignments += 1;
                    if !matches!(assign.expr, Some(Node::ExprNew(_))) {
                        all_new = false;
                    }
                }
                true
            }
            _ => true,
        });
    }
    assignments == 1 && all_new
}

/// The class this file declares that the `@param` tag of the enclosing method or function gives the parameter.
fn doc_param_class<'t, 'a>(
    object: &Node<'_>,
    scope: &Scope<'t, 'a>,
    imports: &Imports,
    classes: &HashMap<String, &'t StmtClass<'a>>,
) -> Option<&'t StmtClass<'a>> {
    let name = variable_name(Some(object));
    if name.is_empty() || name == "$this" {
        return None;
    }
    let carrier = match scope.function? {
        Node::StmtClassMethod(method) => docblock::method_leading_token(method),
        Node::StmtFunction(function) => docblock::function_leading_token(function),
        _ => None,
    };
    let doc_type = arraydoc::tag_type(carrier, "@param", name)?;
    let class_name = imports.resolve(&doc_type)?;
    classes.get(&class_name.to_lowercase()).copied()
}

/// Whether the flow pass proves the object is an instance of a class, not null.
fn is_proven_object(object: &Node<'_>, resolver: &Types<'_>) -> bool {
    resolver
        .get(object)
        .is_some_and(|known| !known.atoms().is_empty() && known.atoms().iter().all(Atom::is_object))
}

fn is_nullable_type(type_node: Option<&Node<'_>>) -> bool {
    match type_node {
        Some(Node::Nullable(_)) => true,
        Some(Node::Union(union)) => union.types.iter().flatten().any(is_null_name),
        Some(node @ Node::Name(_)) => is_null_name(node) || name_text(node).eq_ignore_ascii_case("mixed"),
        Some(Node::Identifier(identifier)) => text(identifier.value).eq_ignore_ascii_case("mixed"),
        _ => false,
    }
}

fn is_null_name(type_node: &Node<'_>) -> bool {
    matches!(type_node, Node::Name(_)) && name_text(type_node).eq_ignore_ascii_case("null")
}

/// The declaration of the single class the object is proven an instance of.
fn object_class<'t, 'a>(
    object: &Node<'_>,
    scope: &Scope<'t, 'a>,
    resolver: &Types<'_>,
    classes: &HashMap<String, &'t StmtClass<'a>>,
) -> Option<&'t StmtClass<'a>> {
    if variable_name(Some(object)) == "$this" {
        return match scope.class_like {
            Some(Node::StmtClass(class)) if scope.kind == Kind::Class => Some(&**class),
            _ => None,
        };
    }
    let names = resolver.object_types(object, scope)?;
    let [name] = names.as_slice() else {
        return None;
    };
    classes.get(&name.to_lowercase()).copied()
}

fn uses_trait(class: &StmtClass<'_>) -> bool {
    class
        .stmts
        .iter()
        .flatten()
        .any(|statement| matches!(statement, Node::StmtTraitUse(_)))
}

fn declares_isset(class: &StmtClass<'_>) -> bool {
    class.stmts.iter().flatten().any(|statement| {
        matches!(statement, Node::StmtClassMethod(method)
            if identifier_name(method.name.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("__isset")))
    })
}

struct PropertyDeclaration {
    /// Set when the property may hold null: untyped, or a nullable type with a null default.
    nullable: bool,
    public: bool,
    is_static: bool,
}

/// Looks the property up among the class's declarations and promoted constructor parameters.
fn find_property(class: &StmtClass<'_>, variable: &str) -> Option<PropertyDeclaration> {
    for statement in class.stmts.iter().flatten() {
        match statement {
            Node::StmtPropertyList(list) => {
                for property in list.props.iter().flatten() {
                    let Node::StmtProperty(property) = property else {
                        continue;
                    };
                    if variable_name(property.var.as_ref()) != variable {
                        continue;
                    }
                    let nullable = list.r#type.is_none()
                        || (is_nullable_type(list.r#type.as_ref())
                            && property.expr.as_ref().is_some_and(is_null_constant));
                    let modifiers = list.modifiers.as_deref().unwrap_or_default();
                    return Some(PropertyDeclaration {
                        nullable: nullable && list.hooks.is_none(),
                        public: is_public(modifiers),
                        is_static: has_modifier(modifiers, "static"),
                    });
                }
            }
            Node::StmtClassMethod(method)
                if identifier_name(method.name.as_ref())
                    .is_some_and(|name| name.eq_ignore_ascii_case("__construct")) =>
            {
                for parameter in method.params.iter().flatten() {
                    let Node::Parameter(parameter) = parameter else {
                        continue;
                    };
                    let modifiers = parameter.modifiers.as_deref().unwrap_or_default();
                    if modifiers.is_empty() || variable_name(parameter.var.as_ref()) != variable {
                        continue;
                    }
                    return Some(PropertyDeclaration {
                        nullable: parameter.r#type.is_none() && parameter.hooks.is_none(),
                        public: is_public(modifiers),
                        is_static: false,
                    });
                }
            }
            _ => {}
        }
    }
    None
}

fn is_null_constant(expr: &Node<'_>) -> bool {
    matches!(expr, Node::ExprConstFetch(constant)
        if constant.r#const.as_ref().is_some_and(|name| matches!(name, Node::Name(_)) && name_text(name).eq_ignore_ascii_case("null")))
}

fn is_public(modifiers: &[Node<'_>]) -> bool {
    !has_modifier(modifiers, "private") && !has_modifier(modifiers, "protected")
}

fn has_modifier(modifiers: &[Node<'_>], wanted: &str) -> bool {
    modifiers
        .iter()
        .any(|modifier| identifier_name(Some(modifier)).is_some_and(|name| name.eq_ignore_ascii_case(wanted)))
}

fn variable_name<'a>(node: Option<&Node<'a>>) -> &'a str {
    match node {
        Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()).unwrap_or_default(),
        _ => "",
    }
}

/// Joins the null checks with `&&`; negated, each check flips to `=== null`, guarded by `!property_exists()
/// ||`, and they join with `||`.
fn build<'a>(arena: &'a Arena, parts: &[Part<'_, 'a>], negated: bool) -> Node<'a> {
    let mut result: Option<Node<'a>> = None;
    for part in parts {
        let mut null_check = match part {
            Part::Check(check) => build_one(arena, check, negated),
            Part::Kept(variables) => build_isset(arena, variables, negated),
        };
        let Some(left) = result.take() else {
            result = Some(null_check);
            continue;
        };
        nodewalk::set_leading_trivia(arena, &mut null_check, space(arena));
        result = Some(if negated {
            // a guarded check is itself an `||`, bracketed on the right as Rector prints it
            if matches!(null_check, Node::ExprBinaryBooleanOr(_)) {
                null_check = precedence::wrap(arena, null_check);
            }
            boolean_or(arena, left, null_check)
        } else {
            ExprBinaryBooleanAnd {
                left: Some(left),
                op_tkn: Some(operator(arena, TokenId::T_BOOLEAN_AND, "&&")),
                right: Some(null_check),
                ..Default::default()
            }
            .node(arena)
        });
    }
    result.unwrap_or_else(|| null_fetch(arena))
}

/// `isset()` of the kept vars, `!isset()` when negated.
fn build_isset<'a>(arena: &'a Arena, variables: &[&Node<'a>], negated: bool) -> Node<'a> {
    let mut vars = ArenaVec::new_in(arena);
    let mut separators = ArenaVec::new_in(arena);
    for (index, variable) in variables.iter().enumerate() {
        let mut variable = nodewalk::clone(arena, variable);
        if index > 0 {
            separators.push(tokens::char_token(arena, b','));
        }
        nodewalk::set_leading_trivia(arena, &mut variable, if index > 0 { space(arena) } else { None });
        vars.push(variable);
    }
    let isset = ExprIsset {
        isset_tkn: Some(tokens::token(arena, TokenId::T_ISSET, "isset")),
        open_parenthesis_tkn: Some(tokens::char_token(arena, b'(')),
        vars: Some(vars),
        separator_tkns: Some(separators),
        close_parenthesis_tkn: Some(tokens::char_token(arena, b')')),
        ..Default::default()
    }
    .node(arena);
    if !negated {
        return isset;
    }
    ExprBooleanNot {
        exclamation_tkn: Some(tokens::char_token(arena, b'!')),
        expr: Some(isset),
        ..Default::default()
    }
    .node(arena)
}

fn build_one<'a>(arena: &'a Arena, check: &Check<'_, 'a>, negated: bool) -> Node<'a> {
    let mut fetch = nodewalk::clone(arena, check.fetch);
    nodewalk::set_leading_trivia(arena, &mut fetch, None);
    let property_exists = (!check.declared).then(|| {
        let mut object = match &fetch {
            Node::ExprPropertyFetch(fetch) => fetch.var.as_ref().map(|var| nodewalk::clone(arena, var)),
            _ => None,
        }
        .unwrap_or_else(|| null_fetch(arena));
        nodewalk::set_leading_trivia(arena, &mut object, None);
        let quoted = tokens::token(
            arena,
            TokenId::T_CONSTANT_ENCAPSED_STRING,
            &format!("'{}'", check.property),
        );
        let property = ScalarString {
            string_tkn: Some(quoted),
            value: quoted.value,
            ..Default::default()
        }
        .node(arena);
        nodewalk::set_leading_trivia(arena, &mut fetch, space(arena));
        funccall::new(arena, "property_exists", vec![object, property])
    });
    let null_check = if negated {
        ExprBinaryIdentical {
            left: Some(fetch),
            op_tkn: Some(operator(arena, TokenId::T_IS_IDENTICAL, "===")),
            right: Some(null_fetch(arena)),
            ..Default::default()
        }
        .node(arena)
    } else {
        ExprBinaryNotIdentical {
            left: Some(fetch),
            op_tkn: Some(operator(arena, TokenId::T_IS_NOT_IDENTICAL, "!==")),
            right: Some(null_fetch(arena)),
            ..Default::default()
        }
        .node(arena)
    };
    let Some(property_exists) = property_exists else {
        return null_check;
    };
    if negated {
        let not = ExprBooleanNot {
            exclamation_tkn: Some(tokens::char_token(arena, b'!')),
            expr: Some(property_exists),
            ..Default::default()
        }
        .node(arena);
        return boolean_or(arena, not, null_check);
    }
    ExprBinaryBooleanAnd {
        left: Some(property_exists),
        op_tkn: Some(operator(arena, TokenId::T_BOOLEAN_AND, "&&")),
        right: Some(null_check),
        ..Default::default()
    }
    .node(arena)
}

fn boolean_or<'a>(arena: &'a Arena, left: Node<'a>, right: Node<'a>) -> Node<'a> {
    ExprBinaryBooleanOr {
        left: Some(left),
        op_tkn: Some(operator(arena, TokenId::T_BOOLEAN_OR, "||")),
        right: Some(right),
        ..Default::default()
    }
    .node(arena)
}

/// A `null` constant fetch led by a space.
fn null_fetch(arena: &Arena) -> Node<'_> {
    let mut parts = ArenaVec::new_in(arena);
    parts.push(nodeutil::name_part(arena, "null", space(arena)));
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

/// Hands the replaced token's leading trivia to the new expression and brackets it where the surrounding
/// operator would regroup it.
fn finish<'a>(
    arena: &'a Arena,
    mut replacement: Node<'a>,
    replaced: Option<&Token<'a>>,
    parent: &Node<'_>,
) -> Node<'a> {
    nodewalk::set_leading_trivia(arena, &mut replacement, replaced.and_then(|token| token.free_floating));
    if precedence::needs_brackets(parent, precedence::level(&replacement)) {
        return precedence::wrap(arena, replacement);
    }
    replacement
}

fn operator<'a>(arena: &'a Arena, id: TokenId, value: &str) -> &'a Token<'a> {
    tokens::with_trivia(arena, tokens::token(arena, id, value), space(arena))
}

fn space(arena: &Arena) -> Trivia<'_> {
    tokens::whitespace(arena, " ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{assert_rule, with_root};

    fn check(source: &str, expected: &str) {
        assert_rule(&IssetOnPropertyObjectToPropertyExists::default(), source, expected);
    }

    #[test]
    fn declared_untyped_properties_on_this() {
        check(
            "<?php final class IssetOnProperty { private $x; private $y; public function run() { isset($this->x); isset($this->x) && isset($this->y); } }",
            "<?php final class IssetOnProperty { private $x; private $y; public function run() { $this->x !== null; $this->x !== null && $this->y !== null; } }",
        );
    }

    #[test]
    fn several_vars_join_with_and() {
        check(
            "<?php class MultipleProperties { private $x; private $y; public function run() { return isset($this->x, $this->y); } }",
            "<?php class MultipleProperties { private $x; private $y; public function run() { return $this->x !== null && $this->y !== null; } }",
        );
    }

    #[test]
    fn negated_several_vars_join_the_null_checks_with_or() {
        check(
            "<?php final class IssetOnManyProperties { private $x; private $y; public function run() { if (! isset($this->x, $this->y)) { return true; } } }",
            "<?php final class IssetOnManyProperties { private $x; private $y; public function run() { if ($this->x === null || $this->y === null) { return true; } } }",
        );
    }

    #[test]
    fn negated_several_vars_bracket_a_guarded_check() {
        check(
            "<?php final class C { private $x; public function run() { return ! isset($this->x, $this->y) && true; } }",
            "<?php final class C { private $x; public function run() { return ($this->x === null || (!property_exists($this, 'y') || $this->y === null)) && true; } }",
        );
    }

    #[test]
    fn nullable_typed_property_with_null_default() {
        check(
            "<?php final class IssetOnNullableTypedProperty { private ?int $age = null; public function run() { return isset($this->age); } }",
            "<?php final class IssetOnNullableTypedProperty { private ?int $age = null; public function run() { return $this->age !== null; } }",
        );
    }

    #[test]
    fn negated_undeclared_property_on_a_final_class() {
        check(
            "<?php final class NegatedIssetPropertyNotExists { public function run() { return ! isset($this->x); } }",
            "<?php final class NegatedIssetPropertyNotExists { public function run() { return !property_exists($this, 'x') || $this->x === null; } }",
        );
    }

    #[test]
    fn local_assigned_with_new() {
        check(
            "<?php final class PropertyAfterInstantiation { public $x; public function init() { $this->y = 'a'; } public function run() { $obj = new self(); isset($obj->x); isset($obj->y); } }",
            "<?php final class PropertyAfterInstantiation { public $x; public function init() { $this->y = 'a'; } public function run() { $obj = new self(); $obj->x !== null; property_exists($obj, 'y') && $obj->y !== null; } }",
        );
    }

    #[test]
    fn skips_a_typed_property_without_null() {
        let source = "<?php final class SkipTypedProperty { private ?int $age; private string $name; public function run() { return isset($this->age) || isset($this->name); } }";
        check(source, source);
    }

    #[test]
    fn skips_a_property_unset_in_the_file() {
        let source = "<?php final class SignedData { private ?Signer $signer = null; private $name; public function setSignature() { unset($this->signer, $this->name); } public function run() { return ! isset($this->signer) || isset($this->name); } }";
        check(source, source);
    }

    #[test]
    fn checks_a_property_whose_item_only_is_unset() {
        check(
            "<?php final class Some { private ?array $items = null; public function drop() { unset($this->items['a']); } public function run() { return isset($this->items); } }",
            "<?php final class Some { private ?array $items = null; public function drop() { unset($this->items['a']); } public function run() { return $this->items !== null; } }",
        );
    }

    #[test]
    fn keeps_isset_of_an_unset_property_next_to_a_checked_one() {
        check(
            "<?php final class Some { private $removed; private $kept; public function remove() { unset($this->removed); } public function run() { return isset($this->removed, $this->kept) || ! isset($this->removed, $this->kept); } }",
            "<?php final class Some { private $removed; private $kept; public function remove() { unset($this->removed); } public function run() { return isset($this->removed) && $this->kept !== null || (!isset($this->removed) || $this->kept === null); } }",
        );
    }

    #[test]
    fn keeps_isset_of_other_expressions() {
        check(
            "<?php final class Some { private $key; private array $map = []; public function run() { return isset($this->key, $this->map[$this->key]); } public function negated() { return ! isset($this->key, $this->map[$this->key]); } }",
            "<?php final class Some { private $key; private array $map = []; public function run() { return $this->key !== null && isset($this->map[$this->key]); } public function negated() { return $this->key === null || !isset($this->map[$this->key]); } }",
        );
    }

    #[test]
    fn keeps_neighboring_expressions_together() {
        check(
            "<?php final class Some { private $key; public function run(array $a, array $b) { isset($a['x'], $b['y'], $this->key); return isset($a['x'], $this->key, $b['y']); } public function negated(array $a, array $b) { return ! isset($a['x'], $b['y'], $this->key); } }",
            "<?php final class Some { private $key; public function run(array $a, array $b) { isset($a['x'], $b['y']) && $this->key !== null; return isset($a['x']) && $this->key !== null && isset($b['y']); } public function negated(array $a, array $b) { return !isset($a['x'], $b['y']) || $this->key === null; } }",
        );
    }

    #[test]
    fn skips_isset_without_a_checked_property() {
        let source = "<?php final class Some { private string $name; public function run(array $a) { return isset($a['x'], $this->name); } }";
        check(source, source);
    }

    #[test]
    fn a_nullable_parameter_checked_against_null_before() {
        check(
            "<?php final class Some { private $name; public function run(?Some $object) { if ($object === null) { return false; } return isset($object->name); } }",
            "<?php final class Some { private $name; public function run(?Some $object) { if ($object === null) { return false; } return $object->name !== null; } }",
        );
    }

    #[test]
    fn skips_a_nullable_parameter_not_checked() {
        let source = "<?php final class Some { private $name; public function run(?Some $object) { return isset($object->name) && isset($object->name); } }";
        check(source, source);
    }

    #[test]
    fn skips_a_class_with_magic_isset() {
        let source = "<?php final class Model { public function __isset($name) { return true; } public function run() { return isset($this->foo); } }";
        check(source, source);
    }

    #[test]
    fn skips_a_class_declared_elsewhere_std_class_and_a_parent_class() {
        let source = "<?php use Source\\SomeClass; final class A extends B { public $x; public function run(SomeClass $some, \\stdClass $value) { return isset($some->property) && isset($value->property) && isset($this->y); } } final class D { public function run(A $other) { return isset($other->x); } }";
        check(source, source);
    }

    #[test]
    fn checks_an_own_property_of_a_class_with_a_parent_and_traits() {
        check(
            "<?php class A extends B { use C; protected $x; public function run() { return isset($this->x); } }",
            "<?php class A extends B { use C; protected $x; public function run() { return $this->x !== null; } }",
        );
    }

    #[test]
    fn checks_an_untyped_property_of_a_scanned_parent() {
        let mut collector = Collector::new();
        with_root(
            "<?php class B { protected $x; protected ?int $typed = null; } class D { private $data; public function __isset($name) { return true; } }",
            |_, root| collector.collect(root),
        );
        let child = "<?php class A extends B { public function run() { return isset($this->x) || isset($this->typed) || isset($this->other); } }";
        let magic = "<?php class E extends D { protected $x; public function run() { return isset($this->x); } }";
        with_root(child, |_, root| collector.collect(root));
        with_root(magic, |_, root| collector.collect(root));
        let rule = IssetOnPropertyObjectToPropertyExists::with_collector(Arc::new(collector));
        assert_rule(
            &rule,
            child,
            "<?php class A extends B { public function run() { return $this->x !== null || isset($this->typed) || isset($this->other); } }",
        );
        assert_rule(&rule, magic, magic);
    }

    #[test]
    fn skips_a_property_another_scanned_file_unsets() {
        let mut collector = Collector::new();
        let source = "<?php final class Node { public ?array $decoded = null; public function run() { return isset($this->decoded); } }";
        with_root(source, |_, root| collector.collect(root));
        with_root(
            "<?php final class Reader { public function run(array $list) { unset($list[0]->decoded); } }",
            |_, root| collector.collect(root),
        );
        let rule = IssetOnPropertyObjectToPropertyExists::with_collector(Arc::new(collector));
        assert_rule(&rule, source, source);
    }

    #[test]
    fn guards_an_undeclared_property_on_a_non_final_class() {
        check(
            "<?php class C { public $x; public function run() { return isset($this->y); } }",
            "<?php class C { public $x; public function run() { return property_exists($this, 'y') && $this->y !== null; } }",
        );
    }

    #[test]
    fn skips_a_typed_property_of_the_param_tag_subclass() {
        let source = "<?php abstract class Base {} final class Child extends Base { public string $name; } final class A { /** @param Child $base */ public function run(Base $base) { return isset($base->name); } }";
        check(source, source);
    }

    #[test]
    fn skips_a_dynamic_name() {
        let source = "<?php class C { public $x; public function run($name) { return isset($this->$name); } }";
        check(source, source);
    }

    #[test]
    fn skips_a_nullable_parameter_and_a_private_property_read_from_outside() {
        let source = "<?php final class C { private $x; public $y; } final class D { public function run(?C $c, C $d) { return isset($c->y) && isset($d->x); } }";
        check(source, source);
    }

    #[test]
    fn a_typed_parameter_of_a_class_in_the_file() {
        check(
            "<?php final class C { public $y; } final class D { public function run(C $c) { return isset($c->y); } }",
            "<?php final class C { public $y; } final class D { public function run(C $c) { return $c->y !== null; } }",
        );
    }
}
