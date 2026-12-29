//! Marks a class declaring `__toString()` as implementing `\Stringable` and gives the method its `: string`
//! return type. It requires PHP 8.0+, where the interface exists. Like Rector, a method that may return
//! something other than a string has each such return wrapped in a `(string)` cast.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{
    Arena, ExprCastString, ExprMethodCall, IntoNode, Node, ScalarString, StmtClass, StmtClassMethod, StmtReturn,
};
use php_parser::token::{Token, TokenId};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use rustor_base::classsignature::{Collector, Method};
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::{doc_comment, method_leading_token, parse, property_leading_token};
use rustor_base::rule::internal::docclass::{self, Imports};
use rustor_base::rule::internal::flow::{Atom, Kind, TypeMap};
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, identifier_name, name_text, text};
use rustor_base::rule::internal::nodewalk::{
    indentation, inspect, inspect_mut, leading_token, set_leading_trivia, token_comments,
};
use rustor_base::rule::internal::scope;
use rustor_base::rule::internal::tokens::{self, Trivia};
use rustor_base::rule::internal::types::Types;
use rustor_base::rule::internal::{methodreturn, nativefunction, precedence};

/// Adds `\Stringable` and the `: string` return type to `__toString()` classes.
#[derive(Default)]
pub struct StringableForToString {
    php_version: Option<Version>,
    signatures: Option<Arc<Collector>>,
}

impl StringableForToString {
    pub fn new(php_version: Option<Version>) -> Self {
        StringableForToString {
            php_version,
            signatures: None,
        }
    }

    /// Reads the scanned interfaces, so a class whose interface already extends Stringable does not list it
    /// again.
    pub fn with_collector(php_version: Option<Version>, signatures: Arc<Collector>) -> Self {
        StringableForToString {
            php_version,
            signatures: Some(signatures),
        }
    }
}

/// What to change in one class.
#[derive(Default)]
struct Plan {
    /// Return statements whose value gets a `(string)` cast.
    casts: HashSet<usize>,
    add_interface: bool,
    method_indent: String,
}

impl Rule for StringableForToString {
    fn name(&self) -> &'static str {
        "stringable-for-to-string"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 0)))
        {
            return false;
        }
        let own_signatures;
        let signatures = match &self.signatures {
            Some(signatures) => signatures.as_ref(),
            None => {
                let mut collector = Collector::new();
                collector.collect(root);
                own_signatures = collector;
                &own_signatures
            }
        };

        let mut plans: HashMap<usize, Plan> = HashMap::new();
        {
            let tree = &*root;
            let kinds = context.file_object_types(tree);
            let members = member_strings(tree, &context.object_types(tree, Some(signatures)), signatures);
            let flow = context.types(tree, Some(signatures));
            let imports = docclass::collect(tree);
            inspect(tree, &mut |node| {
                if let Node::StmtClass(class) = node
                    && class.name.is_some()
                    && let Some(method_node) = class.stmts.iter().flatten().find(|statement| is_to_string(statement))
                    && let Node::StmtClassMethod(method) = method_node
                {
                    let mut plan = Plan {
                        casts: non_string_returns(
                            method,
                            &Context {
                                kinds: &kinds,
                                string_methods: string_methods(class),
                                members: &members,
                                signatures,
                                flow: &flow,
                                doc_classes: doc_classes(class, &imports),
                            },
                        ),
                        method_indent: indentation(method_node),
                        ..Default::default()
                    };
                    // A parent may already implement Stringable, and only reflection could tell, so a class
                    // that extends anything but known classes without `__toString()` keeps its interface list.
                    plan.add_interface = (class.extends.is_none() || has_no_stringable_ancestor(class, signatures))
                        && !implements_stringable(class)
                        && !inherits_stringable(class, signatures);
                    plans.insert(class_address(class), plan);
                }
                true
            });
        }

        if plans.is_empty() {
            return false;
        }
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClass(class) = node
                && let Some(plan) = plans.get(&class_address(class))
            {
                if let Some(method) = to_string_method_mut(class) {
                    changed |= apply_to_method(arena, method, plan);
                }
                if plan.add_interface {
                    add_stringable_interface(arena, class);
                    changed = true;
                }
            }
            true
        });
        changed
    }
}

fn class_address(class: &StmtClass<'_>) -> usize {
    std::ptr::from_ref(class) as usize
}

fn return_address(statement: &StmtReturn<'_>) -> usize {
    std::ptr::from_ref(statement) as usize
}

fn is_to_string(statement: &Node<'_>) -> bool {
    matches!(statement, Node::StmtClassMethod(method)
        if matches!(&method.name, Some(Node::Identifier(identifier))
            if text(identifier.value).eq_ignore_ascii_case("__toString")))
}

/// The class's own `__toString()` declaration.
fn to_string_method_mut<'t, 'a>(class: &'t mut StmtClass<'a>) -> Option<&'t mut StmtClassMethod<'a>> {
    match class
        .stmts
        .iter_mut()
        .flatten()
        .find(|statement| is_to_string(statement))?
    {
        Node::StmtClassMethod(method) => Some(method),
        _ => None,
    }
}

/// Picks every return value not known to be a string, in a body that cannot fall off its end, whether or
/// not the method already declares `: string`, as Rector's StringableForToStringRector does.
fn non_string_returns(method: &StmtClassMethod<'_>, context: &Context<'_, '_>) -> HashSet<usize> {
    let Some(stmt @ Node::StmtStmtList(_)) = &method.stmt else {
        return HashSet::new();
    };
    if !methodreturn::always_terminates(stmt) {
        return HashSet::new();
    }
    methodreturn::collect_returns(stmt)
        .into_iter()
        .filter(|statement| statement.expr.as_ref().is_some_and(|expr| !is_string(expr, context)))
        .map(return_address)
        .collect()
}

/// Casts the planned returns and declares `: string`, reporting whether anything changed.
fn apply_to_method<'a>(arena: &'a Arena, method: &mut StmtClassMethod<'a>, plan: &Plan) -> bool {
    let mut changed = false;
    if !plan.casts.is_empty()
        && let Some(body) = method.stmt.as_mut()
    {
        inspect_mut(body, &mut |node| {
            if let Node::StmtReturn(statement) = node
                && plan.casts.contains(&return_address(statement))
            {
                cast_to_string(arena, statement);
                changed = true;
            }
            true
        });
    }
    if can_declare_string_return(arena, method, &plan.method_indent) {
        methodreturn::add_type(arena, method, "string");
        changed = true;
    }
    changed
}

/// Whether `: string` may be added: the method has no return type yet and is no generator. A bare `return;`
/// or a reachable end of the body does not compile under `: string`, so those paths are made to return an
/// empty string, as Rector does - the original returned null there, which PHP already rejects when the
/// object is cast to string.
fn can_declare_string_return<'a>(arena: &'a Arena, method: &mut StmtClassMethod<'a>, method_indent: &str) -> bool {
    if method.return_type.is_some() || method.ampersand_tkn.is_some() {
        return false;
    }
    let Some(stmt) = method.stmt.as_mut() else {
        return false;
    };
    if methodreturn::contains_yield(stmt) {
        return false;
    }
    if !matches!(stmt, Node::StmtStmtList(_)) {
        // an abstract method has no body to return from
        return true;
    }

    let bare_returns: HashSet<usize> = methodreturn::collect_returns(stmt)
        .into_iter()
        .filter(|statement| statement.expr.is_none())
        .map(return_address)
        .collect();
    set_bare_returns(arena, stmt, &bare_returns, true);

    let append_return = !methodreturn::always_terminates(stmt);
    let Node::StmtStmtList(body) = stmt else {
        return false;
    };
    // a comment before the closing brace would end up above the new return
    if append_return && !token_comments(body.close_curly_bracket_tkn).is_empty() {
        set_bare_returns(arena, stmt, &bare_returns, false);
        return false;
    }
    if append_return {
        let return_tkn = tokens::with_trivia(
            arena,
            tokens::token(arena, TokenId::T_RETURN, "return"),
            tokens::whitespace(arena, &format!("\n{method_indent}    ")),
        );
        let statement = StmtReturn {
            return_tkn: Some(return_tkn),
            expr: Some(empty_string(arena)),
            semi_colon_tkn: Some(tokens::char_token(arena, b';')),
            ..Default::default()
        }
        .node(arena);
        body.stmts
            .get_or_insert_with(|| php_parser::ast::Vec::new_in(arena))
            .push(statement);
    }
    true
}

/// Gives the bare returns an empty string, or takes it back.
fn set_bare_returns<'a>(arena: &'a Arena, body: &mut Node<'a>, bare_returns: &HashSet<usize>, filled: bool) {
    if bare_returns.is_empty() {
        return;
    }
    inspect_mut(body, &mut |node| {
        if let Node::StmtReturn(statement) = node
            && bare_returns.contains(&return_address(statement))
        {
            statement.expr = filled.then(|| empty_string(arena));
        }
        true
    });
}

fn cast_to_string<'a>(arena: &'a Arena, statement: &mut StmtReturn<'a>) {
    if let Some(expr) = statement.expr.take() {
        statement.expr = Some(string_cast(arena, expr));
    }
}

/// Casts the expression as Rector's printer does: inside the parentheses around it, and without new ones
/// around a prefix operation such as an assignment or `!`, which takes in all that follows it. An `instanceof`
/// keeps them, as the cast would bind tighter.
fn string_cast<'a>(arena: &'a Arena, mut expr: Node<'a>) -> Node<'a> {
    if let Node::ExprBrackets(brackets) = &mut expr
        && let Some(inner) = brackets.expr.take()
    {
        brackets.expr = Some(string_cast(arena, inner));
        return expr;
    }
    let mut cast_token = tokens::token(arena, TokenId::T_STRING_CAST, "(string)");
    if let Some(leading) = leading_token(&expr) {
        cast_token = tokens::with_trivia(arena, cast_token, leading.free_floating);
        set_leading_trivia(arena, &mut expr, tokens::whitespace(arena, " "));
    }
    let level = precedence::level(&expr);
    let is_prefix_operation = matches!(
        level,
        precedence::THROW
            | precedence::ARROW_FUNCTION
            | precedence::INCLUDE
            | precedence::PRINT
            | precedence::YIELD
            | precedence::YIELD_FROM
            | precedence::ASSIGN
            | precedence::BOOLEAN_NOT
    );
    if level < precedence::UNARY && !is_prefix_operation {
        expr = precedence::wrap(arena, expr);
        set_leading_trivia(arena, &mut expr, tokens::whitespace(arena, " "));
    }
    ExprCastString {
        cast_tkn: Some(cast_token),
        expr: Some(expr),
        ..Default::default()
    }
    .node(arena)
}

/// Whether a value is known to be a string: a string literal, cast, concatenation or typed variable, or a
/// call to a native function or own method declaring a string return.
/// What tells a return value is a string: the resolved native kinds and the class's own methods declaring
/// `: string`.
struct Context<'k, 'r> {
    kinds: &'k Types<'r>,
    string_methods: HashSet<String>,
    members: &'k HashMap<usize, Member>,
    signatures: &'k Collector,
    /// The types the flow pass proves, narrowed by the checks before each return, with the `@var` of properties.
    flow: &'k TypeMap,
    /// The class named by the `@var` of each natively typed property, PHPStan reads it as the narrower type.
    doc_classes: HashMap<String, String>,
}

/// The class each property of the class, a promoted one included, documents in its `@var`, by property name.
fn doc_classes(class: &StmtClass<'_>, imports: &Imports) -> HashMap<String, String> {
    let mut classes = HashMap::new();
    let mut record = |carrier, names: Vec<&str>| {
        let Some((_, comment)) = doc_comment(carrier) else {
            return;
        };
        let Some(class_name) = imports.resolve(parse(comment).var_type.trim()) else {
            return;
        };
        for name in names {
            classes.insert(name.trim_start_matches('$').to_string(), class_name.clone());
        }
    };
    for statement in class.stmts.iter().flatten() {
        match statement {
            Node::StmtPropertyList(list) if list.r#type.is_some() => {
                let names = list
                    .props
                    .iter()
                    .flatten()
                    .filter_map(|property| match property {
                        Node::StmtProperty(property) => match property.var.as_ref() {
                            Some(Node::ExprVariable(variable)) => identifier_name(variable.name.as_ref()),
                            _ => None,
                        },
                        _ => None,
                    })
                    .collect();
                record(property_leading_token(list), names);
            }
            Node::StmtClassMethod(method)
                if identifier_name(method.name.as_ref())
                    .is_some_and(|name| name.eq_ignore_ascii_case("__construct")) =>
            {
                for parameter_node in method.params.iter().flatten() {
                    if let Node::Parameter(parameter) = parameter_node
                        && parameter
                            .modifiers
                            .as_ref()
                            .is_some_and(|modifiers| !modifiers.is_empty())
                        && parameter.r#type.is_some()
                        && let Some(Node::ExprVariable(variable)) = parameter.var.as_ref()
                        && let Some(name) = identifier_name(variable.name.as_ref())
                    {
                        record(leading_token(parameter_node), vec![name]);
                    }
                }
            }
            _ => {}
        }
    }
    classes
}

/// Whether the call is a `$this->property->method()` whose property documents a class declaring `: string`.
fn is_doc_class_string_call(call: &ExprMethodCall<'_>, context: &Context<'_, '_>) -> bool {
    let Some(Node::ExprPropertyFetch(fetch)) = call.var.as_ref() else {
        return false;
    };
    let (Some(property_name), Some(method_name)) = (
        identifier_name(fetch.prop.as_ref()),
        identifier_name(call.method.as_ref()),
    ) else {
        return false;
    };
    if !is_this(fetch.var.as_ref()) {
        return false;
    }
    let Some(class_name) = context.doc_classes.get(property_name) else {
        return false;
    };
    method_member(context.signatures, class_name, method_name) == Some(Member::String)
}

/// What a method call or property fetch on a proven object returns, as all its classes declare it.
#[derive(Clone, Copy, PartialEq)]
enum Member {
    String,
    NullableString,
}

/// What a method of the class returns: its native type, or, without one, its `@return` - PHPStan reads that tag.
fn method_member(signatures: &Collector, class_name: &str, method_name: &str) -> Option<Member> {
    match signatures.declared_method(class_name, method_name) {
        Some(method) if !method.by_reference_return => declared_member(method),
        Some(_) => None,
        None => nativefunction::method_return_type(class_name, method_name).and_then(member_of),
    }
}

fn declared_member(method: &Method) -> Option<Member> {
    if method.return_type.text.is_empty() {
        return member_of(&method.doc_return_type);
    }
    member_of(&method.return_type.source)
}

/// The member a declared type tells, or none for any other type.
fn member_of(type_text: &str) -> Option<Member> {
    match type_text.trim().to_ascii_lowercase().as_str() {
        "string" => Some(Member::String),
        "?string" | "string|null" | "null|string" => Some(Member::NullableString),
        _ => None,
    }
}

/// The method calls and property fetches, by address, whose object is proven to be of classes that all declare
/// the same string or nullable string type, as PHPStan reads them for Rector. An override declares that type too,
/// and property types are invariant, so it holds for any subclass.
fn member_strings(root: &Node<'_>, objects: &Types<'_>, signatures: &Collector) -> HashMap<usize, Member> {
    let mut members = HashMap::new();
    scope::walk(root, &mut |node, scope| {
        let (object, name, is_call) = match node {
            Node::ExprMethodCall(call) => (call.var.as_ref(), identifier_name(call.method.as_ref()), true),
            Node::ExprPropertyFetch(fetch) => (fetch.var.as_ref(), identifier_name(fetch.prop.as_ref()), false),
            _ => return,
        };
        let (Some(object), Some(name)) = (object, name) else {
            return;
        };
        let Some(class_names) = objects.object_types(object, scope) else {
            return;
        };
        let mut found = None;
        for class_name in &class_names {
            let member = if is_call {
                method_member(signatures, class_name, name)
            } else {
                signatures
                    .property_type(class_name, name, false)
                    .and_then(|declared| member_of(&declared.source))
            };
            match (member, found) {
                (Some(member), None) => found = Some(member),
                (Some(member), Some(previous)) if member == previous => {}
                _ => return,
            }
        }
        if let Some(member) = found {
            members.insert(node_address(node), member);
        }
    });
    members
}

fn node_address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

/// Whether a value is known to be a string or null.
fn is_nullable_string(expr: &Node<'_>, context: &Context<'_, '_>) -> bool {
    is_string(expr, context)
        || context.members.get(&node_address(expr)) == Some(&Member::NullableString)
        || context.flow.documented(expr).is_some_and(|known| {
            !known.is_never()
                && known
                    .atoms()
                    .iter()
                    .all(|atom| matches!(atom, Atom::String | Atom::Null))
        })
}

/// Lowercased names of the class's methods that declare a plain `: string` return type.
fn string_methods(class: &StmtClass<'_>) -> HashSet<String> {
    class
        .stmts
        .iter()
        .flatten()
        .filter_map(|statement| match statement {
            Node::StmtClassMethod(method) if returns_string(method) => {
                identifier_name(method.name.as_ref()).map(str::to_ascii_lowercase)
            }
            _ => None,
        })
        .collect()
}

/// Whether the method declares `: string`, or, without a native type, documents `@return string` - PHPStan
/// reads that tag, so Rector leaves calls to such a method uncast.
fn returns_string(method: &StmtClassMethod<'_>) -> bool {
    let return_type = match method.return_type.as_ref() {
        Some(return_type) => methodreturn::type_text(return_type),
        None => doc_comment(method_leading_token(method))
            .and_then(|(_, comment)| parse(comment).return_tag)
            .map(|tag| tag.r#type),
    };
    return_type.is_some_and(|type_text| type_text.eq_ignore_ascii_case("string"))
}

fn is_string(expr: &Node<'_>, context: &Context<'_, '_>) -> bool {
    if context.kinds.kind(expr) == Kind::String {
        return true;
    }
    if context
        .flow
        .documented(expr)
        .is_some_and(|known| !known.is_never() && known.atoms().iter().all(|atom| *atom == Atom::String))
    {
        return true;
    }
    if context.members.get(&node_address(expr)) == Some(&Member::String) {
        return true;
    }
    if nativefunction::return_type(expr) == Some("string") {
        return true;
    }
    match expr {
        Node::ExprTernary(ternary) => {
            // `$a ?: $b` returns `$a` itself when it is truthy
            let if_true = ternary.if_true.as_ref().or(ternary.cond.as_ref());
            if_true.is_some_and(|branch| is_string(branch, context))
                && ternary
                    .if_false
                    .as_ref()
                    .is_some_and(|branch| is_string(branch, context))
        }
        // `$a ?? $b` is `$a` without null, or `$b`
        Node::ExprBinaryCoalesce(coalesce) => {
            coalesce
                .left
                .as_ref()
                .is_some_and(|left| is_nullable_string(left, context))
                && coalesce.right.as_ref().is_some_and(|right| is_string(right, context))
        }
        Node::ExprBrackets(brackets) => brackets.expr.as_ref().is_some_and(|inner| is_string(inner, context)),
        Node::ExprClassConstFetch(fetch) => {
            identifier_name(fetch.r#const.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("class"))
        }
        Node::ExprMethodCall(call) => {
            let Some(method_name) = identifier_name(call.method.as_ref()) else {
                return false;
            };
            method_name.eq_ignore_ascii_case("__toString")
                || (is_this(call.var.as_ref()) && context.string_methods.contains(&method_name.to_ascii_lowercase()))
                || is_doc_class_string_call(call, context)
        }
        Node::ExprStaticCall(call) => {
            let Some(method_name) = identifier_name(call.call.as_ref()) else {
                return false;
            };
            let class_name = call.class.as_ref().map(name_text).unwrap_or_default();
            let is_own = ["self", "static"]
                .iter()
                .any(|own| class_name.eq_ignore_ascii_case(own));
            method_name.eq_ignore_ascii_case("__toString")
                || (is_own && context.string_methods.contains(&method_name.to_ascii_lowercase()))
                || (!is_own
                    && call.class.as_ref().and_then(resolved_name).is_some_and(|resolved| {
                        method_member(context.signatures, resolved, method_name) == Some(Member::String)
                    }))
        }
        _ => false,
    }
}

fn is_this(node: Option<&Node<'_>>) -> bool {
    matches!(node, Some(Node::ExprVariable(variable)) if identifier_name(variable.name.as_ref()) == Some("$this"))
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

/// Whether the class already lists an interface named Stringable, in whatever form or namespace - erring on
/// the side of not adding a duplicate.
fn implements_stringable(class: &StmtClass<'_>) -> bool {
    class
        .implements
        .iter()
        .flatten()
        .any(|implemented| last_name_part(implemented).eq_ignore_ascii_case("Stringable"))
}

/// Whether every class and interface above the class is known, none is Stringable and none declares `__toString()`,
/// which makes a class Stringable for reflection.
fn has_no_stringable_ancestor(class: &StmtClass<'_>, signatures: &Collector) -> bool {
    attributes_resolved_name(&class.attributes).is_some_and(|class_fqn| {
        signatures
            .ancestry(class_fqn)
            .is_some_and(|ancestry| !ancestry.contains("stringable"))
            && signatures.ancestor_declares_method(class_fqn, "__toString") == Some(false)
    })
}

/// Whether an implemented interface is known to extend Stringable.
fn inherits_stringable(class: &StmtClass<'_>, signatures: &Collector) -> bool {
    class.implements.iter().flatten().any(|implemented| {
        resolved_name(implemented)
            .and_then(|interface_name| signatures.ancestry(interface_name))
            .is_some_and(|ancestry| ancestry.contains("stringable"))
    })
}

/// The final segment of a name node.
fn last_name_part<'a>(node: &Node<'a>) -> &'a str {
    let parts = match node {
        Node::Name(name) => name.parts.as_deref(),
        Node::NameFullyQualified(name) => name.parts.as_deref(),
        Node::NameRelative(name) => name.parts.as_deref(),
        _ => None,
    };
    match parts.unwrap_or_default().last() {
        Some(Node::NamePart(part)) => text(part.value),
        _ => "",
    }
}

/// Appends `\Stringable` to the implements list, opening the list when the class has none. The whitespace
/// before `{` stays on the brace, so the declaration keeps its brace placement.
fn add_stringable_interface<'a>(arena: &'a Arena, class: &mut StmtClass<'a>) {
    let implements = class
        .implements
        .get_or_insert_with(|| php_parser::ast::Vec::new_in(arena));
    if implements.is_empty() {
        class.implements_tkn = Some(tokens::with_trivia(
            arena,
            tokens::token(arena, TokenId::T_IMPLEMENTS, "implements"),
            tokens::whitespace(arena, " "),
        ));
        implements.push(fully_qualified_name(
            arena,
            "Stringable",
            tokens::whitespace(arena, " "),
        ));
        class.implements_separator_tkns = None;
        return;
    }

    // the new name takes the indentation of the last one, so a list written one interface per line stays
    // that way
    let mut leading: Trivia<'a> = tokens::whitespace(arena, " ");
    if let Some(last_leading) = implements.last().and_then(leading_token)
        && is_whitespace_only(last_leading.free_floating)
    {
        let value: String = last_leading
            .free_floating
            .unwrap_or_default()
            .iter()
            .map(|item| String::from_utf8_lossy(item.bytes()).into_owned())
            .collect();
        leading = tokens::whitespace(arena, &value);
    }
    implements.push(fully_qualified_name(arena, "Stringable", leading));
    class
        .implements_separator_tkns
        .get_or_insert_with(|| php_parser::ast::Vec::new_in(arena))
        .push(tokens::char_token(arena, b','));
}

fn is_whitespace_only(trivia: Option<&[Token<'_>]>) -> bool {
    let trivia = trivia.unwrap_or_default();
    !trivia.is_empty() && trivia.iter().all(|item| item.id == TokenId::T_WHITESPACE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&StringableForToString::default(), source, expected);
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php class SomeClass { public function __toString() { return 'a'; } }";
        assert_rule(&StringableForToString::new(Some(Version::new(7, 4))), source, source);
    }

    #[test]
    fn adds_the_interface_and_the_return_type() {
        check(
            "<?php\nclass SomeClass\n{\n    public function __toString()\n    {\n        return 'I can stringz';\n    }\n}",
            "<?php\nclass SomeClass implements \\Stringable\n{\n    public function __toString(): string\n    {\n        return 'I can stringz';\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_brace_on_the_same_line() {
        check(
            "<?php class SomeClass { public function __toString() { return 'a'; } }",
            "<?php class SomeClass implements \\Stringable { public function __toString(): string { return 'a'; } }",
        );
    }

    #[test]
    fn appends_to_an_existing_implements_list() {
        check(
            "<?php class SomeClass implements Countable { public function __toString() { return 'a'; } }",
            "<?php class SomeClass implements Countable, \\Stringable { public function __toString(): string { return 'a'; } }",
        );
    }

    #[test]
    fn keeps_a_one_interface_per_line_list() {
        check(
            "<?php\nclass SomeClass implements\n    Countable,\n    JsonSerializable\n{\n    public function __toString() { return 'a'; }\n}",
            "<?php\nclass SomeClass implements\n    Countable,\n    JsonSerializable,\n    \\Stringable\n{\n    public function __toString(): string { return 'a'; }\n}",
        );
    }

    #[test]
    fn only_adds_the_return_type_when_the_interface_is_already_listed() {
        check(
            r"<?php class SomeClass implements \Stringable { public function __toString() { return 'a'; } }",
            r"<?php class SomeClass implements \Stringable { public function __toString(): string { return 'a'; } }",
        );
    }

    #[test]
    fn only_adds_the_interface_when_the_return_type_is_declared() {
        check(
            r"<?php class SomeClass { public function __toString(): string { return 'a'; } }",
            r"<?php class SomeClass implements \Stringable { public function __toString(): string { return 'a'; } }",
        );
    }

    #[test]
    fn types_an_abstract_method() {
        check(
            r"<?php abstract class SomeClass { public abstract function __toString(); }",
            r"<?php abstract class SomeClass implements \Stringable { public abstract function __toString(): string; }",
        );
    }

    #[test]
    fn matches_the_method_name_in_any_case() {
        check(
            r"<?php class SomeClass { public function __tostring() { return 'a'; } }",
            r"<?php class SomeClass implements \Stringable { public function __tostring(): string { return 'a'; } }",
        );
    }

    #[test]
    fn only_adds_the_return_type_on_a_class_that_extends() {
        check(
            r"<?php class Child extends Base { public function __toString() { return 'a'; } }",
            r"<?php class Child extends Base { public function __toString(): string { return 'a'; } }",
        );
    }

    #[test]
    fn ignores_a_return_inside_a_nested_closure() {
        check(
            r"<?php class SomeClass { public function __toString() { $f = function () { return; }; return 'a'; } }",
            r"<?php class SomeClass implements \Stringable { public function __toString(): string { $f = function () { return; }; return 'a'; } }",
        );
    }

    #[test]
    fn returns_an_empty_string_from_a_bare_return() {
        check(
            r"<?php class SomeClass { public function __toString() { if ($a) { return; } return 'a'; } }",
            r"<?php class SomeClass implements \Stringable { public function __toString(): string { if ($a) { return ''; } return 'a'; } }",
        );
    }

    #[test]
    fn closes_a_body_whose_end_is_reachable_with_an_empty_string_return() {
        check(
            "<?php\nclass SomeClass\n{\n    public function __toString()\n    {\n        if ($a) {\n            return 'a';\n        }\n    }\n}",
            "<?php\nclass SomeClass implements \\Stringable\n{\n    public function __toString(): string\n    {\n        if ($a) {\n            return 'a';\n        }\n        return '';\n    }\n}",
        );
    }

    #[test]
    fn returns_an_empty_string_from_an_empty_body() {
        check(
            "<?php\nclass SomeClass\n{\n    public function __toString()\n    {\n    }\n}",
            "<?php\nclass SomeClass implements \\Stringable\n{\n    public function __toString(): string\n    {\n        return '';\n    }\n}",
        );
    }

    #[test]
    fn adds_no_closing_return_after_a_trailing_bare_return() {
        check(
            r"<?php class SomeClass { public function __toString() { do_something(); return; } }",
            r"<?php class SomeClass implements \Stringable { public function __toString(): string { do_something(); return ''; } }",
        );
    }

    #[test]
    fn leaves_the_return_type_off_when_a_comment_precedes_the_closing_brace() {
        check(
            "<?php class SomeClass { public function __toString() { if ($a) { return; } // done\n} }",
            "<?php class SomeClass implements \\Stringable { public function __toString() { if ($a) { return; } // done\n} }",
        );
    }

    #[test]
    fn leaves_the_return_type_off_a_generator() {
        check(
            r"<?php class SomeClass { public function __toString() { yield 'a'; } }",
            r"<?php class SomeClass implements \Stringable { public function __toString() { yield 'a'; } }",
        );
    }

    #[test]
    fn leaves_a_typed_class_implementing_stringable_untouched() {
        check(
            r"<?php use Stringable; class SomeClass implements Stringable { public function __toString(): string { return 'a'; } }",
            r"<?php use Stringable; class SomeClass implements Stringable { public function __toString(): string { return 'a'; } }",
        );
    }

    #[test]
    fn types_the_method_but_keeps_the_interfaces_when_one_extends_stringable() {
        check(
            r"<?php interface Printable extends \Stringable {} final class SomeClass implements Printable { public function __toString() { return 'a'; } }",
            r"<?php interface Printable extends \Stringable {} final class SomeClass implements Printable { public function __toString(): string { return 'a'; } }",
        );
    }

    #[test]
    fn leaves_an_anonymous_class_untouched() {
        check(
            r"<?php $object = new class { public function __toString() { return 'a'; } };",
            r"<?php $object = new class { public function __toString() { return 'a'; } };",
        );
    }

    #[test]
    fn leaves_a_class_without_tostring_untouched() {
        check(
            r"<?php class SomeClass { public function run() { return 'a'; } }",
            r"<?php class SomeClass { public function run() { return 'a'; } }",
        );
    }

    #[test]
    fn casts_a_return_that_may_not_be_a_string_as_rector_does() {
        check(
            r"<?php class A { public function __toString() { if ($this->flag) { return strtoupper('a'); } return $this->value; } }",
            r"<?php class A implements \Stringable { public function __toString(): string { if ($this->flag) { return strtoupper('a'); } return (string) $this->value; } }",
        );
    }

    #[test]
    fn casts_a_return_of_a_method_already_declaring_string_as_rector_does() {
        check(
            r"<?php class A implements \Stringable { public function __toString(): string { return 10; } }",
            r"<?php class A implements \Stringable { public function __toString(): string { return (string) 10; } }",
        );
    }

    #[test]
    fn wraps_a_loose_expression_in_the_cast() {
        check(
            r"<?php class A { public function __toString() { return $this->a ?? $this->b; } }",
            r"<?php class A implements \Stringable { public function __toString(): string { return (string) ($this->a ?? $this->b); } }",
        );
    }

    #[test]
    fn casts_a_prefix_operation_without_parentheses() {
        check(
            r"<?php class A { private $v; public function __toString() { return $this->v = ($this->v)(); } }",
            r"<?php class A implements \Stringable { private $v; public function __toString(): string { return (string) $this->v = ($this->v)(); } }",
        );
        check(
            r"<?php class A { private $v; public function __toString() { return !$this->v; } }",
            r"<?php class A implements \Stringable { private $v; public function __toString(): string { return (string) !$this->v; } }",
        );
        check(
            r"<?php class A { private $v; public function __toString() { return $this->v ??= foo(); } }",
            r"<?php class A implements \Stringable { private $v; public function __toString(): string { return (string) $this->v ??= foo(); } }",
        );
        check(
            r"<?php class A { public function __toString() { return include 'x.php'; } }",
            r"<?php class A implements \Stringable { public function __toString(): string { return (string) include 'x.php'; } }",
        );
        check(
            r"<?php class A { public function __toString() { return print 'x'; } }",
            r"<?php class A implements \Stringable { public function __toString(): string { return (string) print 'x'; } }",
        );
    }

    #[test]
    fn casts_inside_the_parentheses_around_the_value() {
        check(
            r"<?php class A { private $v; public function __toString() { return ($this->v = ($this->v)()); } }",
            r"<?php class A implements \Stringable { private $v; public function __toString(): string { return ((string) $this->v = ($this->v)()); } }",
        );
        check(
            r"<?php class A { private $v; public function __toString() { return ($this->v ?: 'x'); } }",
            r"<?php class A implements \Stringable { private $v; public function __toString(): string { return ((string) ($this->v ?: 'x')); } }",
        );
        check(
            r"<?php class A { private $v; public function __toString() { return ((($this->v = 1))); } }",
            r"<?php class A implements \Stringable { private $v; public function __toString(): string { return ((((string) $this->v = 1))); } }",
        );
        check(
            r"<?php class A { private $v; public function __toString() { return ( $this->v ); } }",
            r"<?php class A implements \Stringable { private $v; public function __toString(): string { return ( (string) $this->v ); } }",
        );
    }

    #[test]
    fn keeps_an_instanceof_check_in_parentheses() {
        // Rector prints `(string) $this->v instanceof Foo`, which checks the string
        check(
            r"<?php class A { private $v; public function __toString() { return $this->v instanceof Foo; } }",
            r"<?php class A implements \Stringable { private $v; public function __toString(): string { return (string) ($this->v instanceof Foo); } }",
        );
    }

    #[test]
    fn keeps_a_class_name_uncast() {
        check(
            r"<?php class A implements \Stringable { public function __toString(): string { return self::class; } }",
            r"<?php class A implements \Stringable { public function __toString(): string { return self::class; } }",
        );
    }

    #[test]
    fn keeps_a_short_ternary_of_strings_uncast() {
        check(
            r"<?php class A implements \Stringable { public function __toString(): string { return (string)$this->handle ?: static::class; } }",
            r"<?php class A implements \Stringable { public function __toString(): string { return (string)$this->handle ?: static::class; } }",
        );
    }

    #[test]
    fn keeps_a_parent_to_string_call_uncast() {
        check(
            r"<?php class A extends B { public function __toString(): string { return parent::__toString(); } }",
            r"<?php class A extends B { public function __toString(): string { return parent::__toString(); } }",
        );
    }

    #[test]
    fn keeps_a_call_to_an_own_method_documenting_string_uncast() {
        check(
            "<?php class A implements \\Stringable { /**\n * @return string\n */\npublic function getName() { return $this->name; } public function __toString(): string { return $this->getName(); } }",
            "<?php class A implements \\Stringable { /**\n * @return string\n */\npublic function getName() { return $this->name; } public function __toString(): string { return $this->getName(); } }",
        );
    }

    #[test]
    fn casts_a_call_to_an_own_method_documenting_nullable_string() {
        check(
            "<?php class A implements \\Stringable { /**\n * @return string|null\n */\npublic function getName() { return $this->name; } public function __toString(): string { return $this->getName(); } }",
            "<?php class A implements \\Stringable { /**\n * @return string|null\n */\npublic function getName() { return $this->name; } public function __toString(): string { return (string) $this->getName(); } }",
        );
    }

    #[test]
    fn keeps_a_call_to_an_own_string_method_uncast() {
        check(
            r"<?php class A implements \Stringable { public function getUiLabel(): string { return 'a'; } public function __toString(): string { return $this->getUiLabel() ?: static::class; } }",
            r"<?php class A implements \Stringable { public function getUiLabel(): string { return 'a'; } public function __toString(): string { return $this->getUiLabel() ?: static::class; } }",
        );
    }

    #[test]
    fn casts_a_short_ternary_with_an_unknown_value() {
        check(
            r"<?php class A implements \Stringable { public function __toString(): string { return $this->name ?: static::class; } }",
            r"<?php class A implements \Stringable { public function __toString(): string { return (string) ($this->name ?: static::class); } }",
        );
    }

    #[test]
    fn keeps_a_promoted_string_property_uncast() {
        check(
            "<?php\nclass ActionName implements Stringable\n{\n    public function __construct(protected string $name) {}\n\n    public function __toString(): string\n    {\n        return $this->name;\n    }\n}",
            "<?php\nclass ActionName implements Stringable\n{\n    public function __construct(protected string $name) {}\n\n    public function __toString(): string\n    {\n        return $this->name;\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_typed_string_property_uncast() {
        check(
            r"<?php class A implements \Stringable { private string $name = 'a'; public function __toString(): string { return $this->name; } }",
            r"<?php class A implements \Stringable { private string $name = 'a'; public function __toString(): string { return $this->name; } }",
        );
    }

    #[test]
    fn casts_a_nullable_string_property() {
        check(
            r"<?php class A implements \Stringable { public function __construct(private ?string $name) {} public function __toString(): string { return $this->name; } }",
            r"<?php class A implements \Stringable { public function __construct(private ?string $name) {} public function __toString(): string { return (string) $this->name; } }",
        );
    }

    #[test]
    fn keeps_a_local_seeded_with_a_class_name_and_concatenated_uncast() {
        let source = "<?php abstract class A implements \\Stringable { public function __toString(): string { $string = static::class; if ($this->id) { $string .= ' #'.$this->id; } return $string; } }";
        check(source, source);
    }

    #[test]
    fn keeps_the_interfaces_when_an_autoloaded_vendor_interface_extends_stringable() {
        let root = std::env::temp_dir().join(format!("rustor-stringable-vendor-{}", std::process::id()));
        let files = [
            (
                "vendor/composer/autoload_classmap.php",
                "<?php\n\n$vendorDir = dirname(__DIR__);\n$baseDir = dirname($vendorDir);\n\nreturn array(\n);\n",
            ),
            (
                "vendor/composer/autoload_psr4.php",
                "<?php\n\n$vendorDir = dirname(__DIR__);\n$baseDir = dirname($vendorDir);\n\nreturn array(\n    'Mailer\\\\' => array($vendorDir . '/mailer'),\n);\n",
            ),
            (
                "vendor/mailer/TransportInterface.php",
                "<?php namespace Mailer; interface TransportInterface extends BaseTransportInterface {}",
            ),
            (
                "vendor/mailer/BaseTransportInterface.php",
                "<?php namespace Mailer; interface BaseTransportInterface extends \\Stringable {}",
            ),
        ];
        for (path, content) in files {
            let file = root.join(path);
            std::fs::create_dir_all(file.parent().expect("parent")).expect("create dir");
            std::fs::write(file, content).expect("write");
        }
        let mut collector = Collector::new();
        collector.autoload_vendor(&root);
        let rule = StringableForToString::with_collector(None, Arc::new(collector));
        let source = "<?php use Mailer\\TransportInterface; final class Transport implements TransportInterface { public function __toString(): string { return 'a'; } }";
        assert_rule(&rule, source, source);
        std::fs::remove_dir_all(&root).expect("remove dir");
    }

    #[test]
    fn casts_a_call_to_an_own_nullable_string_method() {
        check(
            r"<?php class A implements \Stringable { public function name(): ?string { return null; } public function __toString(): string { return $this->name(); } }",
            r"<?php class A implements \Stringable { public function name(): ?string { return null; } public function __toString(): string { return (string) $this->name(); } }",
        );
    }

    const DTO: &str = "<?php\nnamespace App;\n\nfinal class ActionDto\n{\n    public function getName(): string\n    {\n        return '';\n    }\n\n    public function getLabel(): ?string\n    {\n        return null;\n    }\n}";

    fn check_with_signatures(source: &str, expected: &str) {
        let mut signatures = Collector::new();
        rustor_base::testing::with_root(DTO, |_, root| signatures.collect(root));
        rustor_base::testing::with_root(source, |_, root| signatures.collect(root));
        let rule = StringableForToString::with_collector(None, Arc::new(signatures));
        assert_rule(&rule, source, expected);
    }

    #[test]
    fn keeps_a_call_to_a_project_string_function_uncast() {
        let source = "<?php\nnamespace App;\n\nfunction e($value): string\n{\n    return '';\n}\n\nfinal class Action implements \\Stringable\n{\n    public function __toString(): string\n    {\n        return rand() ? e(1) : (string) $this->render();\n    }\n}";
        check_with_signatures(source, source);
    }

    #[test]
    fn keeps_a_coalesce_of_a_documented_nullable_string_property_uncast() {
        let source = "<?php\nclass A implements \\Stringable\n{\n    /**\n     * @var string\n     */\n    protected $string;\n\n    /**\n     * @var string|null\n     */\n    protected $translation;\n\n    public function __toString(): string\n    {\n        return $this->translation ?? $this->string;\n    }\n}";
        check_with_signatures(source, source);
    }

    #[test]
    fn adds_the_interface_below_known_parents_without_to_string() {
        let source = "<?php\nnamespace App;\n\nclass Schema\n{\n}\n\nabstract class Type extends Schema\n{\n    public function __toString(): string\n    {\n        return 'type';\n    }\n}\n\nclass StringType extends Type\n{\n    public function __toString(): string\n    {\n        return 'string';\n    }\n}\n\nclass Unknown extends Missing\n{\n    public function __toString(): string\n    {\n        return 'unknown';\n    }\n}";
        check_with_signatures(
            source,
            &source.replace("Type extends Schema\n", "Type extends Schema implements \\Stringable\n"),
        );
    }

    #[test]
    fn keeps_a_call_to_another_class_string_method() {
        let source = "<?php\nnamespace App;\n\nfinal class Action implements \\Stringable\n{\n    public function __construct(private ActionDto $dto)\n    {\n    }\n\n    public function __toString(): string\n    {\n        return $this->dto->getName();\n    }\n}";
        check_with_signatures(source, source);
    }

    #[test]
    fn casts_a_call_to_another_class_nullable_string_method() {
        let source = "<?php\nnamespace App;\n\nfinal class Action implements \\Stringable\n{\n    public function __construct(private ActionDto $dto)\n    {\n    }\n\n    public function __toString(): string\n    {\n        return $this->dto->getLabel();\n    }\n}";
        check_with_signatures(
            source,
            &source.replace("return $this->dto", "return (string) $this->dto"),
        );
    }

    #[test]
    fn keeps_a_nullable_string_property_coalesced_to_a_string() {
        let source = "<?php\nnamespace App;\n\nclass Entity implements \\Stringable\n{\n    private ?string $name = null;\n\n    public function __toString(): string\n    {\n        return $this->name ?? '';\n    }\n}";
        check_with_signatures(source, source);
    }

    #[test]
    fn casts_a_nullable_string_property_coalesced_to_an_int() {
        let source = "<?php\nnamespace App;\n\nclass Entity implements \\Stringable\n{\n    private ?string $name = null;\n\n    public function __toString(): string\n    {\n        return $this->name ?? 1;\n    }\n}";
        check_with_signatures(
            source,
            &source.replace("return $this->name ?? 1", "return (string) ($this->name ?? 1)"),
        );
    }

    #[test]
    fn keeps_a_call_on_a_property_documented_as_a_string_class() {
        let source = "<?php\nnamespace App;\n\nfinal class Message implements \\Stringable\n{\n    public function __construct(\n        /**\n         * @var ActionDto\n         */\n        private \\Countable $dto,\n    ) {\n    }\n\n    public function __toString(): string\n    {\n        return $this->dto->getName();\n    }\n}";
        check_with_signatures(source, source);
    }

    #[test]
    fn casts_a_call_on_a_property_documented_as_a_nullable_string_class() {
        let source = "<?php\nnamespace App;\n\nfinal class Message implements \\Stringable\n{\n    /**\n     * @var ActionDto\n     */\n    private \\Countable $dto;\n\n    public function __toString(): string\n    {\n        return $this->dto->getLabel();\n    }\n}";
        check_with_signatures(
            source,
            &source.replace("return $this->dto", "return (string) $this->dto"),
        );
    }

    /// craftcms/cms `Element::__toString()`: PHPStan narrows the nullable property by the checks before the return.
    #[test]
    fn keeps_a_nullable_property_narrowed_by_isset_and_a_comparison_uncast() {
        let source = "<?php class Element implements \\Stringable { public ?string $title = null; public function __toString(): string { if (isset($this->title) && $this->title !== '') { return $this->title; } return 'a'; } }";
        check(source, source);
    }

    /// craftcms/cms `Element::__toString()`, the property comes from `ElementTrait`, next to a vendor trait.
    #[test]
    fn keeps_a_nullable_trait_property_narrowed_by_isset_and_a_comparison_uncast() {
        let source = "<?php trait ElementTrait { public ?string $title = null; } class Element implements \\Stringable { use ElementTrait; use \\yii\\ArrayableTrait { toArray as traitToArray; } public function __toString(): string { if (isset($this->title) && $this->title !== '') { return $this->title; } return 'a'; } }";
        check_with_translator(source, source);
    }

    /// craftcms/cms `GlobalSet::__toString()`
    #[test]
    fn keeps_a_nullable_property_narrowed_by_a_truthy_check_uncast() {
        let source = "<?php class GlobalSet implements \\Stringable { public ?string $name = null; public function __toString(): string { if ($this->name) { return $this->name; } return 'a'; } }";
        check(source, source);
    }

    /// craftcms/cms `Asset::__toString()`
    #[test]
    fn keeps_a_nullable_local_narrowed_by_a_truthy_check_uncast() {
        let source = "<?php class Asset implements \\Stringable { public function getUrl(): ?string { return null; } public function __toString(): string { $url = $this->getUrl(); if ($url) { return $url; } return 'a'; } }";
        check(source, source);
    }

    #[test]
    fn casts_a_nullable_property_without_a_check() {
        let source = "<?php class GlobalSet implements \\Stringable { public ?string $name = null; public function __toString(): string { if ($this->id) { return $this->name; } return 'a'; } }";
        check(
            source,
            &source.replace("return $this->name", "return (string) $this->name"),
        );
    }

    const TRANSLATOR: &str = "<?php\nnamespace yii;\n\nclass BaseYii\n{\n    /**\n     * @return string the translated message.\n     */\n    public static function t($category, $message)\n    {\n        return $message;\n    }\n\n    /**\n     * @return string|null\n     */\n    public static function maybe($message)\n    {\n        return $message;\n    }\n}\n\nclass Yii extends \\yii\\BaseYii\n{\n}\n\nclass Craft extends Yii\n{\n}";

    fn check_with_translator(source: &str, expected: &str) {
        let mut signatures = Collector::new();
        rustor_base::testing::with_root(TRANSLATOR, |_, root| signatures.collect(root));
        rustor_base::testing::with_root(source, |_, root| signatures.collect(root));
        let rule = StringableForToString::with_collector(None, Arc::new(signatures));
        assert_rule(&rule, source, expected);
    }

    /// craftcms/cms `Field::__toString()`: `Craft::t()` is inherited from `BaseYii::t()`, documented `@return string`.
    #[test]
    fn keeps_a_static_call_documenting_a_string_return_uncast() {
        let source = "<?php\nnamespace app;\n\nuse yii\\Craft;\n\nclass Field implements \\Stringable\n{\n    public function __toString(): string\n    {\n        return Craft::t('site', $this->name) ?: static::class;\n    }\n}";
        check_with_translator(source, source);
    }

    #[test]
    fn casts_a_static_call_documenting_a_nullable_string_return() {
        let source = "<?php\nnamespace app;\n\nuse yii\\Craft;\n\nclass Field implements \\Stringable\n{\n    public function __toString(): string\n    {\n        return Craft::maybe($this->name);\n    }\n}";
        check_with_translator(source, &source.replace("return Craft", "return (string) Craft"));
    }

    /// danog/php-advanced-json-rpc `Message::__toString()`: the check before the return rules false out, as
    /// PHPStan reads it, so Rector adds no cast.
    #[test]
    fn skips_the_cast_of_a_value_checked_against_false() {
        let body = "        $encoded = json_encode($this);\n        if ($encoded === false) {\n            throw new Exception('no');\n        }\n        return $encoded;\n";
        check(
            &format!("<?php\nclass SomeClass\n{{\n    public function __toString(): string\n    {{\n{body}    }}\n}}"),
            &format!(
                "<?php\nclass SomeClass implements \\Stringable\n{{\n    public function __toString(): string\n    {{\n{body}    }}\n}}"
            ),
        );
    }

    #[test]
    fn skips_the_cast_in_the_branch_ruling_false_out() {
        check(
            "<?php class SomeClass { public function __toString(): string { $a = file_get_contents('a'); if ($a !== false) { return $a; } return ''; } }",
            "<?php class SomeClass implements \\Stringable { public function __toString(): string { $a = file_get_contents('a'); if ($a !== false) { return $a; } return ''; } }",
        );
    }

    #[test]
    fn casts_a_value_that_may_still_be_false() {
        let source = "<?php class SomeClass { public function __toString(): string { $a = json_encode($this); if ($a === false) { log('no'); } return $a; } }";
        check(
            source,
            &source
                .replace("class SomeClass", "class SomeClass implements \\Stringable")
                .replace("return $a", "return (string) $a"),
        );
    }

    #[test]
    fn skips_the_cast_of_a_property_documented_as_a_string() {
        check(
            "<?php\nclass SomeClass\n{\n    /** @var string */\n    private $name = '';\n\n    public function __toString()\n    {\n        return $this->name;\n    }\n}",
            "<?php\nclass SomeClass implements \\Stringable\n{\n    /** @var string */\n    private $name = '';\n\n    public function __toString(): string\n    {\n        return $this->name;\n    }\n}",
        );
    }
}
