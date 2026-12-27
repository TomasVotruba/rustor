//! Narrows a nullable or union return type to the members its returns can
//! produce, on a method no subclass can override or on a function, closure or
//! arrow function: `?Type` becomes `Type` when no return can yield null, and
//! `string|int|null` becomes `?string` when every return is a string or null.
//! Requires PHP 7.1+. A method's `@return` tag drops the same members, so it
//! never contradicts the narrowed type; a tag whose members cannot all be
//! matched to the native ones leaves the method alone.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Arena, IntoNode, Node, Nullable, StmtClassMethod, Union, Vec as NodeVec};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::byrefvariable::ByRefVariables;
use rustor_base::rule::internal::docblock::{self, method_leading_token, method_leading_token_mut};
use rustor_base::rule::internal::docclass::{self, Imports};
use rustor_base::rule::internal::downgrade::is_native_type_keyword;
use rustor_base::rule::internal::flow::{Atom, Kind, TypeMap};
use rustor_base::rule::internal::funccall::is_constant;
use rustor_base::rule::internal::methodreturn::{expression_type, type_text};
use rustor_base::rule::internal::narrowreturn::{Body, functions, methods_with_return_docblock};
use rustor_base::rule::internal::nativeclass;
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, identifier_name, is_boolean_constant, node_id};
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, leading_token, set_leading_trivia};
use rustor_base::rule::internal::tokens::{self, Trivia};
use rustor_base::rule::internal::types::Types;

/// Narrows nullable and union return types.
#[derive(Default)]
pub struct NarrowNullableReturnType {
    collector: Option<Arc<Collector>>,
}

impl NarrowNullableReturnType {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads the project's signatures, so a return calling a method another file declares is typed.
    pub fn with_collector(collector: Arc<Collector>) -> Self {
        NarrowNullableReturnType {
            collector: Some(collector),
        }
    }
}

/// How a return type changes.
enum Narrowing {
    /// `?Type` becomes `Type`.
    Unwrap,
    /// The union keeps the members at these indexes.
    Keep(Vec<usize>),
}

/// A narrowing, with the rewritten docblock when its `@return` tag changes.
struct Plan {
    narrowing: Narrowing,
    docblock: Option<(usize, String)>,
}

/// Decides whether a narrowing may go ahead: none to leave the type alone,
/// else the rewritten docblock if any. It gets every declared member,
/// lowercased and without a leading backslash, mapped to whether it goes.
type Allow<'f> = dyn FnMut(&HashMap<String, bool>) -> Option<Option<(usize, String)>> + 'f;

impl Rule for NarrowNullableReturnType {
    fn name(&self) -> &'static str {
        "narrow-nullable-return-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut plans: HashMap<usize, Plan> = HashMap::new();
        {
            let resolver = context.file_object_types(root);
            let flow = self
                .collector
                .as_deref()
                .map(|collector| context.types(root, Some(collector)));
            let narrower = Narrower {
                resolver: &resolver,
                flow: flow.as_deref(),
                by_ref_variables: ByRefVariables::collect(root),
            };
            let imports = docclass::collect(root);
            methods_with_return_docblock(root, &mut |node, method, returns| {
                let (Some(return_type), Some(body)) = (&method.return_type, &method.stmt) else {
                    return;
                };
                let mut allow = |members: &HashMap<String, bool>| narrow_return_tag(method, members, &imports);
                if let Some(plan) = narrower.narrow(return_type, returns, Some(Body::Statement(body)), &mut allow) {
                    plans.insert(node_id(node), plan);
                }
            });
            functions(root, &mut |node, return_type, returns, body| {
                if let Some(plan) = narrower.narrow(return_type, returns, body, &mut |_| Some(None)) {
                    plans.insert(node_id(node), plan);
                }
            });
        }
        if plans.is_empty() {
            return false;
        }

        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            let Some(plan) = plans.get(&node_id(node)) else {
                return true;
            };
            match node {
                Node::StmtClassMethod(method) => {
                    if let Some((doc_index, comment)) = &plan.docblock
                        && let Some(carrier) = method_leading_token_mut(method)
                    {
                        docblock::update(arena, carrier, *doc_index, comment);
                    }
                    apply_narrowing(arena, &mut method.return_type, &plan.narrowing);
                }
                Node::StmtFunction(function) => apply_narrowing(arena, &mut function.return_type, &plan.narrowing),
                Node::ExprClosure(function) => apply_narrowing(arena, &mut function.return_type, &plan.narrowing),
                Node::ExprArrowFunction(function) => {
                    apply_narrowing(arena, &mut function.return_type, &plan.narrowing);
                }
                _ => {}
            }
            true
        });
        true
    }
}

struct Narrower<'r, 't> {
    resolver: &'r Types<'t>,
    /// The types with the project's signatures, when the rule has them.
    flow: Option<&'r TypeMap>,
    by_ref_variables: ByRefVariables,
}

impl Narrower<'_, '_> {
    /// Narrows a return type once every return is accounted for. A body that
    /// can fall off the end counts as returning null, as Rector counts it, so
    /// null is kept there.
    fn narrow(
        &self,
        return_type: &Node<'_>,
        returns: &[Option<&Node<'_>>],
        body: Option<Body<'_, '_>>,
        allow: &mut Allow<'_>,
    ) -> Option<Plan> {
        // the value can be changed from outside, e.g. after a closure is created
        if returns
            .iter()
            .flatten()
            .any(|expr| self.by_ref_variables.mentioned_in(expr))
        {
            return None;
        }
        // PHPStan reads joining an array as an error, of no type it can rule out
        if returns.iter().flatten().any(|expr| self.joins_an_array(expr)) {
            return None;
        }
        let falls_through = body.is_some_and(|body| !body.always_terminates());
        match return_type {
            Node::Nullable(nullable) => {
                if falls_through
                    || !returns
                        .iter()
                        .all(|expr| expr.is_some_and(|expr| is_never_null(expr) || self.is_proven_not_null(expr)))
                {
                    return None;
                }
                let inner = nullable.expr.as_ref().and_then(member_name).unwrap_or_default();
                let members = HashMap::from([
                    ("null".to_string(), true),
                    (inner.strip_prefix('\\').unwrap_or(&inner).to_string(), false),
                ]);
                let docblock = allow(&members)?;
                Some(Plan {
                    narrowing: Narrowing::Unwrap,
                    docblock,
                })
            }
            Node::Union(union) => self.narrow_union(union, returns, falls_through, allow),
            _ => None,
        }
    }

    /// Whether a concatenation joins an operand whose native type may be an array, as `str_replace()` returns.
    fn joins_an_array(&self, expr: &Node<'_>) -> bool {
        let Node::ExprBinaryConcat(concat) = expr else {
            return false;
        };
        [&concat.left, &concat.right].into_iter().flatten().any(|operand| {
            let operand = match operand {
                Node::ExprBrackets(brackets) => match &brackets.expr {
                    Some(inner) => inner,
                    None => return false,
                },
                _ => operand,
            };
            let known = match self.flow {
                Some(flow) => flow.get(operand),
                None => self.resolver.get(operand),
            };
            self.joins_an_array(operand) || known.is_some_and(|known| known.atoms().iter().any(Atom::is_array))
        })
    }

    /// Whether the pass proves an expression's native type and it holds no null. An array item is left out: the pass
    /// reads one of a native function's list as PHPStan's `getType` does, its native type is mixed.
    fn is_proven_not_null(&self, expr: &Node<'_>) -> bool {
        let item_read = match expr {
            // a method returns what it declares, whatever items its arguments read
            Node::ExprMethodCall(call) => call.var.as_ref().is_some_and(reads_item),
            Node::ExprStaticCall(_) => false,
            _ => reads_item(expr),
        };
        let known = match self.flow {
            Some(flow) => flow.get(expr),
            None => self.resolver.get(expr),
        };
        !item_read && known.is_some_and(|known| !known.is_never() && !known.atoms().contains(&Atom::Null))
    }

    /// Drops the union members no return produces. Every return must have a
    /// provable type that is itself a member, so each value matches a kept
    /// member exactly and no coercion ever comes into play.
    fn narrow_union(
        &self,
        union: &Union<'_>,
        returns: &[Option<&Node<'_>>],
        falls_through: bool,
        allow: &mut Allow<'_>,
    ) -> Option<Plan> {
        let types = union.types.as_deref().unwrap_or_default();
        let mut member_names = Vec::with_capacity(types.len());
        for member in types {
            let name = member_name(member)?;
            // true/false would collapse into bool, so leave such a union alone
            if name == "true" || name == "false" {
                return None;
            }
            member_names.push(name);
        }

        let mut produced: HashSet<String> = HashSet::new();
        if falls_through {
            produced.insert("null".to_string());
        }
        for expr in returns {
            // a bare `return;` yields null, as Rector counts it
            let Some(expr) = expr else {
                produced.insert("null".to_string());
                continue;
            };
            produced.extend(self.expression_types(expr)?);
        }
        cover_builtin_classes(&mut produced, &member_names);

        let kept: Vec<usize> = (0..types.len())
            .filter(|index| produced.contains(&member_names[*index]))
            .collect();
        let kept_names: HashSet<&str> = kept.iter().map(|index| member_names[*index].as_str()).collect();
        if produced
            .iter()
            .any(|type_name| !kept_names.contains(type_name.as_str()))
        {
            return None;
        }
        if kept.len() == types.len() || (kept.len() == 1 && kept_names.contains("null")) {
            return None;
        }
        let members: HashMap<String, bool> = member_names
            .iter()
            .map(|name| {
                (
                    name.strip_prefix('\\').unwrap_or(name).to_string(),
                    !kept_names.contains(name.as_str()),
                )
            })
            .collect();
        let docblock = allow(&members)?;
        Some(Plan {
            narrowing: Narrowing::Keep(kept),
            docblock,
        })
    }

    /// The lowercased type names an expression can evaluate to, when its
    /// syntax proves them.
    fn expression_types(&self, expr: &Node<'_>) -> Option<Vec<String>> {
        match expr {
            Node::ExprBrackets(brackets) => return self.expression_types(brackets.expr.as_ref()?),
            Node::ExprConstFetch(_) if is_constant(expr, "null") => return Some(vec!["null".to_string()]),
            Node::ExprTernary(ternary) => {
                // a short ternary `a ?: b` yields `a` when truthy, else `b`
                let first = ternary.if_true.as_ref().or(ternary.cond.as_ref())?;
                let mut types = self.expression_types(first)?;
                types.extend(self.expression_types(ternary.if_false.as_ref()?)?);
                return Some(types);
            }
            _ => {}
        }

        let kind = match self.resolver.kind(expr) {
            Kind::Bool => Some("bool"),
            Kind::Int => Some("int"),
            Kind::Float => Some("float"),
            Kind::Array => Some("array"),
            Kind::String => Some("string"),
            _ => None,
        };
        if let Some(kind) = kind {
            return Some(vec![kind.to_string()]);
        }
        // a fully qualified `new \ArrayIterator()` is that class, wherever it is written
        if let Node::ExprNew(new_expr) = expr
            && let Some(class @ Node::NameFullyQualified(_)) = &new_expr.class
            && let Some(text) = type_text(class)
        {
            return Some(vec![text.to_lowercase()]);
        }
        // `Foo::class` is always the class name string
        if let Node::ExprClassConstFetch(fetch) = expr
            && identifier_name(fetch.r#const.as_ref()).is_some_and(|constant| constant.eq_ignore_ascii_case("class"))
        {
            return Some(vec!["string".to_string()]);
        }
        // an int literal too large for int is a float, which the resolver declined
        if matches!(expr, Node::ScalarLnumber(_)) {
            return None;
        }
        expression_type(expr).map(|type_name| vec![type_name.to_lowercase()])
    }
}

/// The built-in classes and interfaces above a fully qualified built-in class, so a `new` of it satisfies a member
/// naming one.
fn builtin_supertypes(class: &str) -> Vec<String> {
    class
        .strip_prefix('\\')
        .and_then(nativeclass::supertypes)
        .unwrap_or_default()
        .iter()
        .map(|supertype| format!("\\{supertype}"))
        .collect()
}

/// Replaces a produced built-in class that is no member with the fully
/// qualified members it implements.
fn cover_builtin_classes(produced: &mut HashSet<String>, member_names: &[String]) {
    let produced_names: Vec<String> = produced.iter().cloned().collect();
    for type_name in produced_names {
        if member_names.contains(&type_name) {
            continue;
        }
        let covering: Vec<String> = builtin_supertypes(&type_name)
            .into_iter()
            .filter(|supertype| member_names.iter().any(|name| name == supertype))
            .collect();
        if covering.is_empty() {
            continue;
        }
        produced.remove(&type_name);
        produced.extend(covering);
    }
}

/// A union member's lowercased name, written as an identifier or a name; a
/// DNF intersection gives none.
fn member_name(member: &Node<'_>) -> Option<String> {
    match member {
        Node::Identifier(_) | Node::Name(_) | Node::NameFullyQualified(_) => {
            type_text(member).map(|text| text.to_lowercase())
        }
        _ => None,
    }
}

/// Whether an expression reads an array item anywhere.
fn reads_item(expr: &Node<'_>) -> bool {
    let mut reads = false;
    inspect(expr, &mut |node| {
        reads |= matches!(node, Node::ExprArrayDimFetch(_));
        !reads
    });
    reads
}

/// Whether an expression always evaluates to a non-null value: a literal, an
/// object creation, a cast to a non-null type, or an operator whose result is
/// a bool, number or string.
fn is_never_null(expr: &Node<'_>) -> bool {
    match expr {
        Node::ScalarString(_)
        | Node::ScalarLnumber(_)
        | Node::ScalarDnumber(_)
        | Node::ScalarEncapsed(_)
        | Node::ScalarHeredoc(_)
        | Node::ScalarMagicConstant(_)
        | Node::ExprArray(_)
        | Node::ExprNew(_)
        | Node::ExprCastArray(_)
        | Node::ExprCastBool(_)
        | Node::ExprCastDouble(_)
        | Node::ExprCastInt(_)
        | Node::ExprCastObject(_)
        | Node::ExprCastString(_)
        | Node::ExprBooleanNot(_)
        | Node::ExprInstanceOf(_)
        | Node::ExprIsset(_)
        | Node::ExprEmpty(_)
        | Node::ExprBinaryIdentical(_)
        | Node::ExprBinaryNotIdentical(_)
        | Node::ExprBinaryEqual(_)
        | Node::ExprBinaryNotEqual(_)
        | Node::ExprBinarySmaller(_)
        | Node::ExprBinarySmallerOrEqual(_)
        | Node::ExprBinaryGreater(_)
        | Node::ExprBinaryGreaterOrEqual(_)
        | Node::ExprBinarySpaceship(_)
        | Node::ExprBinaryBooleanAnd(_)
        | Node::ExprBinaryBooleanOr(_)
        | Node::ExprBinaryLogicalAnd(_)
        | Node::ExprBinaryLogicalOr(_)
        | Node::ExprBinaryLogicalXor(_)
        | Node::ExprBinaryConcat(_) => true,
        Node::ExprConstFetch(fetch) => is_boolean_constant(fetch),
        Node::ExprBrackets(brackets) => brackets.expr.as_ref().is_some_and(is_never_null),
        _ => false,
    }
}

/// Whether the type node starts with a token carrying its leading trivia: an
/// identifier or a name.
fn has_first_token(type_node: &Node<'_>) -> bool {
    matches!(
        type_node,
        Node::Identifier(_) | Node::Name(_) | Node::NameFullyQualified(_)
    )
}

/// The whitespace and comments before a type's first token.
fn leading_trivia<'a>(type_node: &Node<'a>) -> Trivia<'a> {
    if !has_first_token(type_node) {
        return None;
    }
    leading_token(type_node).and_then(|token| token.free_floating)
}

fn set_type_leading_trivia<'a>(arena: &'a Arena, type_node: &mut Node<'a>, trivia: Trivia<'a>) {
    if has_first_token(type_node) {
        set_leading_trivia(arena, type_node, trivia);
    }
}

fn apply_narrowing<'a>(arena: &'a Arena, slot: &mut Option<Node<'a>>, narrowing: &Narrowing) {
    let Some(current) = slot.take() else {
        return;
    };
    *slot = Some(match (current, narrowing) {
        (Node::Nullable(nullable), Narrowing::Unwrap) => unwrap(arena, nullable),
        (Node::Union(union), Narrowing::Keep(kept)) => keep(arena, union, kept),
        (current, _) => current,
    });
}

/// The type inside `?Type`, the whitespace that sat before the `?` moved onto
/// its first token, so `): ?bool` prints as `): bool`.
fn unwrap<'a>(arena: &'a Arena, nullable: &'a mut Nullable<'a>) -> Node<'a> {
    let Some(mut inner) = nullable.expr.take() else {
        return Nullable {
            question_tkn: nullable.question_tkn,
            ..Default::default()
        }
        .node(arena);
    };
    if let Some(question) = nullable.question_tkn
        && has_first_token(&inner)
    {
        let mut trivia: Vec<_> = question.free_floating.unwrap_or_default().to_vec();
        trivia.extend_from_slice(leading_trivia(&inner).unwrap_or_default());
        let trivia: Trivia<'a> = (!trivia.is_empty()).then(|| &*arena.alloc_slice_copy(&trivia));
        set_leading_trivia(arena, &mut inner, trivia);
    }
    // Rector reprints the class it keeps fully qualified
    if let Node::Name(_) = inner
        && type_text(&inner).is_some_and(|written| !is_native_type_keyword(&written) && written != "static")
        && let Some(class_name) = resolved_name(&inner)
    {
        return fully_qualified_name(arena, class_name, leading_trivia(&inner));
    }
    inner
}

/// The union reduced to the kept members: a single member, `?Type` for one
/// member and null, else a smaller union.
fn keep<'a>(arena: &'a Arena, union: &'a mut Union<'a>, kept: &[usize]) -> Node<'a> {
    let types = union.types.take().map(|types| types.into_iter().collect::<Vec<_>>());
    let mut members: Vec<Node<'a>> = Vec::new();
    let mut leading = None;
    for (index, mut member) in types.unwrap_or_default().into_iter().enumerate() {
        if index == 0 {
            leading = leading_trivia(&member);
        }
        if kept.contains(&index) {
            set_type_leading_trivia(arena, &mut member, None);
            members.push(member);
        }
    }

    let is_null = |member: &Node<'_>| member_name(member).as_deref() == Some("null");
    if members.len() == 2
        && members.iter().any(is_null)
        && let Some(position) = members.iter().position(|member| !is_null(member))
    {
        let member = members.swap_remove(position);
        let question = tokens::with_trivia(arena, tokens::char_token(arena, b'?'), leading);
        return Nullable {
            question_tkn: Some(question),
            expr: Some(member),
            ..Default::default()
        }
        .node(arena);
    }
    if let Some(first) = members.first_mut() {
        set_type_leading_trivia(arena, first, leading);
    }
    if members.len() == 1
        && let Some(member) = members.pop()
    {
        return member;
    }
    let mut types = NodeVec::new_in(arena);
    let mut separators = NodeVec::new_in(arena);
    for (index, member) in members.into_iter().enumerate() {
        if index > 0 {
            separators.push(tokens::char_token(arena, b'|'));
        }
        types.push(member);
    }
    Union {
        types: Some(types),
        separator_tkns: Some(separators),
        ..Default::default()
    }
    .node(arena)
}

/// Drops the members of the method's `@return` tag that narrow a native
/// member about to go - members maps each declared native member to whether it
/// goes. None leaves the method alone; with no tag there is nothing to
/// reconcile. Each tag member must map to a declared native member by its
/// keyword or written class name; a nullable `?Type`, an intersection, an
/// analyser-specific return tag or a second tag leaves the method alone, as
/// does a tag that would lose every member. A rewritten tag names its classes
/// fully qualified, as Rector reprints it.
fn narrow_return_tag(
    method: &StmtClassMethod<'_>,
    members: &HashMap<String, bool>,
    imports: &Imports,
) -> Option<Option<(usize, String)>> {
    let Some((doc_index, comment)) = docblock::doc_comment(method_leading_token(method)) else {
        return Some(None);
    };

    let mut lines: Vec<String> = comment.split('\n').map(str::to_string).collect();
    let mut found = None;
    for (index, line) in lines.iter().enumerate() {
        let Some(tag) = docblock::parse_tag_line(line) else {
            continue;
        };
        if !tag.name.ends_with("return") {
            continue;
        }
        if tag.name != "@return" || found.is_some() {
            return None;
        }
        found = Some((index, tag));
    }
    let Some((tag_index, return_tag)) = found else {
        return Some(None);
    };

    let tag_members = union_members(&return_tag.r#type)?;
    let mut kept = Vec::new();
    for tag_member in &tag_members {
        let removed = members.get(&member_family(tag_member))?;
        if !removed {
            kept.push(imports.qualify_doc_type(tag_member));
        }
    }
    if kept.is_empty() {
        return None;
    }
    if kept.len() == tag_members.len() {
        return Some(None);
    }

    let line = &lines[tag_index];
    let tag_start = line.find("@return")?;
    let type_start = tag_start + line[tag_start..].find(&return_tag.r#type)?;
    let rewritten = format!(
        "{}{}{}",
        &line[..type_start],
        kept.join("|"),
        &line[type_start + return_tag.r#type.len()..]
    );
    lines[tag_index] = rewritten;
    Some(Some((doc_index, lines.join("\n"))))
}

/// Splits a docblock type at its top-level `|`; none for an empty type, a
/// nullable `?Type`, an intersection or a parenthesized group.
fn union_members(type_text: &str) -> Option<Vec<&str>> {
    if type_text.is_empty() || type_text.starts_with('?') || type_text.starts_with('(') {
        return None;
    }
    let mut members = Vec::new();
    let (mut depth, mut start) = (0, 0);
    for (index, character) in type_text.char_indices() {
        match character {
            '<' | '{' | '(' | '[' => depth += 1,
            '>' | '}' | ')' | ']' => depth -= 1,
            '&' if depth == 0 => return None,
            '|' if depth == 0 => {
                members.push(&type_text[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    members.push(&type_text[start..]);
    if members.contains(&"") {
        return None;
    }
    Some(members)
}

/// The lowercased native type a docblock member narrows: a keyword's native
/// type, `array` for `Foo[]`, else the class name as written without its
/// leading backslash or generic arguments.
fn member_family(member: &str) -> String {
    if member.ends_with("[]") {
        return "array".to_string();
    }
    let base = match member.find(['<', '{', '(']) {
        Some(index) => &member[..index],
        None => member,
    };
    let base = base.to_lowercase();
    if let Some(family) = docblock_family(&base) {
        return family.to_string();
    }
    base.strip_prefix('\\').unwrap_or(&base).to_string()
}

/// The native type a docblock type keyword narrows.
fn docblock_family(keyword: &str) -> Option<&'static str> {
    Some(match keyword {
        "string" | "class-string" | "interface-string" | "trait-string" | "enum-string" | "callable-string"
        | "numeric-string" | "literal-string" | "non-empty-string" | "non-falsy-string" | "truthy-string"
        | "lowercase-string" => "string",
        "int" | "integer" | "positive-int" | "negative-int" | "non-positive-int" | "non-negative-int"
        | "non-zero-int" => "int",
        "float" | "double" => "float",
        "bool" | "boolean" | "true" | "false" => "bool",
        "array" | "list" | "non-empty-array" | "non-empty-list" => "array",
        "null" => "null",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::NarrowNullableReturnType;
    use rustor_base::testing::assert_rule;

    fn method(class_declaration: &str, signature: &str, body: &str) -> String {
        format!("<?php\n{class_declaration} Authenticator\n{{\n    {signature}\n    {{\n        {body}\n    }}\n}}")
    }

    fn check(source: &str, expected: &str) {
        assert_rule(&NarrowNullableReturnType::new(), source, expected);
    }

    fn check_method(class_declaration: &str, signature: &str, expected_signature: &str, body: &str) {
        check(
            &method(class_declaration, signature, body),
            &method(class_declaration, expected_signature, body),
        );
    }

    fn check_unchanged(class_declaration: &str, signature: &str, body: &str) {
        check_method(class_declaration, signature, signature, body);
    }

    #[test]
    fn narrows_a_final_class_method_returning_a_comparison() {
        check_method(
            "final class",
            "public function supports($request): ?bool",
            "public function supports($request): bool",
            "return null !== $this->token($request);",
        );
    }

    #[test]
    fn narrows_to_the_fully_qualified_class_of_a_typed_parameter() {
        check(
            "<?php\nnamespace App;\nfinal class Visitor\n{\n    public function leave(Node $node): ?Node\n    {\n        return $node;\n    }\n}",
            "<?php\nnamespace App;\nfinal class Visitor\n{\n    public function leave(Node $node): \\App\\Node\n    {\n        return $node;\n    }\n}",
        );
    }

    #[test]
    fn keeps_null_for_an_item_of_a_native_function_list() {
        check_unchanged(
            "final class",
            "public function part(string $version): ?string",
            "return explode('.', $version)[1] ?? $version;",
        );
    }

    #[test]
    fn keeps_null_for_a_concatenation_joining_what_may_be_an_array() {
        check_unchanged(
            "final class",
            "private function host(?string $host): ?string",
            "$host = $host ?: str_replace('a', 'b', 'c');\n\n        return $host.':80';",
        );
        check_unchanged(
            "final class",
            "private function host(): ?string",
            "return str_replace('a', 'b', 'c').'x';",
        );
        check_method(
            "final class",
            "private function host(): ?string",
            "private function host(): string",
            "return str_replace('a', 'b', 'c');",
        );
    }

    #[test]
    fn narrows_a_method_call_reading_an_item_in_its_arguments() {
        let source = |return_type: &str| {
            format!(
                "<?php\nfinal class Coll {{}}\nfinal class Authenticator\n{{\n    public function load(array $p){return_type}\n    {{\n        return $this->make($p['x']);\n    }}\n\n    public function item(array $p): ?Coll\n    {{\n        return $p['x']->make();\n    }}\n\n    private function make($x): Coll\n    {{\n        return new Coll();\n    }}\n}}"
            )
        };
        check(&source(": ?Coll"), &source(": \\Coll"));
    }

    #[test]
    fn narrows_a_private_method_returning_literals() {
        check_method(
            "class",
            "private function label($x): ?string",
            "private function label($x): string",
            "if ($x) { return 'yes'; }\n        return 'no';",
        );
    }

    #[test]
    fn narrows_a_final_method_returning_a_new_object() {
        check_method(
            "class",
            "final public function create(): ?Money",
            "final public function create(): \\Money",
            "return new Money(1);",
        );
    }

    #[test]
    fn narrows_a_boolean_constant_and_a_cast() {
        check_method(
            "final class",
            "public function check($x): ?bool",
            "public function check($x): bool",
            "if ($x) { return true; }\n        return (bool) $x;",
        );
    }

    #[test]
    fn leaves_a_method_of_a_class_that_can_be_extended() {
        check_unchanged(
            "class",
            "public function supports($request): ?bool",
            "return null !== $request;",
        );
    }

    #[test]
    fn leaves_a_method_returning_null() {
        check_unchanged(
            "final class",
            "public function find($x): ?Money",
            "if ($x) { return new Money(1); }\n        return null;",
        );
    }

    #[test]
    fn leaves_a_method_returning_a_call_that_may_be_null() {
        check_unchanged(
            "final class",
            "public function find(): ?Money",
            "return $this->repository->find();",
        );
    }

    #[test]
    fn drops_null_from_the_return_docblock_too() {
        check_method(
            "final class",
            "/** @return bool|null */\n    public function check($x): ?bool",
            "/** @return bool */\n    public function check($x): bool",
            "return $x === 1;",
        );
    }

    #[test]
    fn drops_the_removed_union_members_from_the_return_docblock() {
        check_method(
            "final class",
            "/**\n     * @return class-string<Foo>|int\n     */\n    public function name(string $class): string|int",
            "/**\n     * @return class-string<\\Foo>\n     */\n    public function name(string $class): string",
            "return $class;",
        );
    }

    #[test]
    fn drops_a_removed_class_with_generics_from_the_return_docblock() {
        check_method(
            "final class",
            "/** @return \\Iterator<int, int>|string */\n    public function name(): \\Iterator|string",
            "/** @return string */\n    public function name(): string",
            "return 'text';",
        );
    }

    #[test]
    fn keeps_a_return_docblock_naming_none_of_the_removed_members() {
        check_method(
            "final class",
            "/** @return string|int */\n    public function data($x): string|int|float",
            "/** @return string|int */\n    public function data($x): string|int",
            "if ($x) { return 'text'; }\n        return 1000;",
        );
    }

    #[test]
    fn leaves_a_method_whose_return_docblock_names_a_type_the_native_one_does_not() {
        check_unchanged(
            "final class",
            "/** @return Foo|int */\n    public function data(string $x): string|int",
            "return $x;",
        );
    }

    #[test]
    fn leaves_a_method_with_a_nullable_return_docblock() {
        check_unchanged(
            "final class",
            "/** @return ?bool */\n    public function check($x): ?bool",
            "return $x === 1;",
        );
    }

    #[test]
    fn leaves_a_method_with_an_analyser_specific_return_docblock() {
        check_unchanged(
            "final class",
            "/**\n     * @return bool|null\n     * @phpstan-return bool|null\n     */\n    public function check($x): ?bool",
            "return $x === 1;",
        );
    }

    #[test]
    fn leaves_a_method_whose_return_docblock_would_lose_every_member() {
        check_unchanged(
            "final class",
            "/** @return null */\n    public function check($x): ?bool",
            "return $x === 1;",
        );
    }

    #[test]
    fn narrows_a_union_to_the_class_constant_name_string() {
        check_method(
            "final class",
            "public function name(): string|int",
            "public function name(): string",
            "return Foo::class;",
        );
    }

    #[test]
    fn narrows_a_union_to_the_built_in_interface_a_fully_qualified_new_implements() {
        check_method(
            "final class",
            "public function items(): \\Iterator|string",
            "public function items(): \\Iterator",
            "return new \\ArrayIterator([1]);",
        );
    }

    #[test]
    fn leaves_a_union_when_a_new_built_in_class_implements_no_member() {
        check_unchanged(
            "final class",
            "public function items(): \\Iterator|string",
            "return new \\ArrayObject([1]);",
        );
    }

    #[test]
    fn leaves_a_non_nullable_return_type() {
        check_unchanged("final class", "public function check($x): bool", "return $x === 1;");
    }

    #[test]
    fn drops_the_union_members_no_return_produces() {
        check_method(
            "final class",
            "public function data($x): string|int|\\DateTime",
            "public function data($x): string|int",
            "if ($x) { return 'text'; }\n        return 1000;",
        );
    }

    #[test]
    fn narrows_a_union_with_null_to_a_nullable_type() {
        check_method(
            "final class",
            "public function data($x): int|string|null",
            "public function data($x): ?string",
            "return $x ? 'text' : null;",
        );
    }

    #[test]
    fn narrows_a_union_to_the_type_of_a_typed_parameter() {
        check_method(
            "class",
            "private function data(int $x): string|int",
            "private function data(int $x): int",
            "return $x;",
        );
    }

    #[test]
    fn keeps_null_when_the_method_can_fall_off_the_end() {
        check_method(
            "final class",
            "public function data($x): string|int|null",
            "public function data($x): ?string",
            "if ($x) { return 'text'; }",
        );
    }

    #[test]
    fn counts_a_bare_return_as_null() {
        check_method(
            "final class",
            "public function data($x): string|int|null",
            "public function data($x): ?string",
            "if ($x) { return; }\n        return 'text';",
        );
    }

    #[test]
    fn drops_null_when_every_other_path_exits() {
        check_method(
            "final class",
            "public function data($x): ?string",
            "public function data($x): string",
            "if ($x) { return 'text'; } else { exit(1); }",
        );
    }

    #[test]
    fn leaves_a_union_when_a_return_is_not_provable() {
        check_unchanged(
            "final class",
            "public function data($x): string|int",
            "if ($x) { return 'text'; }\n        return $x;",
        );
    }

    #[test]
    fn leaves_a_union_when_a_return_type_is_no_member_so_it_may_be_coerced() {
        check_unchanged("final class", "public function data(): float|string", "return 1;");
    }

    #[test]
    fn leaves_a_union_of_a_class_that_can_be_extended() {
        check_unchanged("class", "public function data(): string|int", "return 'text';");
    }

    #[test]
    fn leaves_a_union_holding_false() {
        check_unchanged("final class", "public function data(): string|false", "return 'text';");
    }

    #[test]
    fn narrows_a_closure_and_an_arrow_function() {
        check(
            "<?php\n$a = function ($x): string|int|array|null { if ($x) { return 'a'; } return null; };\n$b = fn ($x): string|int|bool => $x ? 'a' : 1;",
            "<?php\n$a = function ($x): ?string { if ($x) { return 'a'; } return null; };\n$b = fn ($x): string|int => $x ? 'a' : 1;",
        );
    }

    #[test]
    fn narrows_a_function() {
        check(
            "<?php\nfunction data(): int|float|string\n{\n    return 1.5;\n}",
            "<?php\nfunction data(): float\n{\n    return 1.5;\n}",
        );
    }

    #[test]
    fn keeps_a_returned_by_reference_variable() {
        let source = "<?php\nfinal class Foo\n{\n    public function run(string &$name): ?string\n    {\n        return (string) $name;\n    }\n}";
        rustor_base::testing::assert_rule(&NarrowNullableReturnType::new(), source, source);
    }
}
