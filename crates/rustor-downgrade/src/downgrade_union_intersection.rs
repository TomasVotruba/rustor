//! Drops the PHP 8.2 DNF types, a union holding an intersection such as `(A&B)|C`, from parameters, return types
//! and properties, keeping them as `@param`, `@return` and `@var` docblock tags.

use std::collections::HashSet;

use php_parser::ast::{Arena, Node, Vec};
use php_parser::token::Token;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::{
    add_tags, doc_comment, function_leading_token, function_leading_token_mut, method_leading_token,
    method_leading_token_mut, parse, property_leading_token_mut,
};
use rustor_base::rule::internal::downgrade::{document_var, node_id, written_order_doc_type};
use rustor_base::rule::internal::nodeutil::{identifier_name, name_text};
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token, set_leading_trivia};
use rustor_base::rule::internal::scope::{self, Scope};
use rustor_base::rule::internal::tokens;

/// Moves DNF types into docblocks.
pub struct DowngradeUnionIntersection;

impl Rule for DowngradeUnionIntersection {
    fn name(&self) -> &'static str {
        "downgrade-union-intersection"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["&"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut with_ancestor = HashSet::new();
        scope::walk(root, &mut |node, scope| {
            if matches!(node, Node::StmtClassMethod(_)) && has_ancestor(scope) {
                with_ancestor.insert(node_id(node));
            }
        });
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let return_allowed = !with_ancestor.contains(&node_id(node));
            match node {
                Node::StmtFunction(function) => {
                    let plan = plan(
                        function_leading_token(function),
                        &function.params,
                        &function.return_type,
                        true,
                    );
                    if plan.tags.is_empty() || add_tags(arena, function_leading_token_mut(function), &plan.tags) {
                        changed |= !plan.tags.is_empty();
                        changed |= apply_plan(
                            arena,
                            &plan,
                            &mut function.params,
                            &mut function.return_type,
                            &mut function.colon_tkn,
                        );
                    }
                }
                Node::StmtClassMethod(method) => {
                    let plan = plan(
                        method_leading_token(method),
                        &method.params,
                        &method.return_type,
                        return_allowed,
                    );
                    if plan.tags.is_empty() || add_tags(arena, method_leading_token_mut(method), &plan.tags) {
                        changed |= !plan.tags.is_empty();
                        changed |= apply_plan(
                            arena,
                            &plan,
                            &mut method.params,
                            &mut method.return_type,
                            &mut method.colon_tkn,
                        );
                    }
                }
                Node::StmtPropertyList(property) => {
                    if !property.r#type.as_ref().is_some_and(is_dnf)
                        || property.props.as_ref().is_none_or(|props| props.is_empty())
                    {
                        return true;
                    }
                    let Some(type_node) = property.r#type.take() else {
                        return true;
                    };
                    let type_leading = leading_token(&type_node);
                    if !document_var(arena, property_leading_token_mut(property), &type_node) {
                        property.r#type = Some(type_node);
                        return true;
                    }
                    changed = true;
                    if let Some(first) = property.props.as_mut().and_then(|props| props.first_mut()) {
                        drop_type(arena, type_leading, first);
                    }
                    property.r#type = None;
                }
                _ => {}
            }
            true
        });
        changed
    }
}

/// Whether the method's class-like has a parent or interface, whose declaration could fix the return type it may
/// drop to.
fn has_ancestor(scope: &Scope<'_, '_>) -> bool {
    let non_empty = |list: &Option<Vec<'_, Node<'_>>>| list.as_ref().is_some_and(|list| !list.is_empty());
    match scope.class_like {
        Some(Node::StmtClass(class)) => class.extends.is_some() || non_empty(&class.implements),
        Some(Node::StmtInterface(interface)) => non_empty(&interface.extends),
        Some(Node::StmtEnum(enumeration)) => non_empty(&enumeration.implements),
        _ => false,
    }
}

/// The tags to write and the types to drop from a function-like.
struct Plan {
    tags: std::vec::Vec<String>,
    dropped: HashSet<usize>,
    drop_return: bool,
}

/// Plans moving the DNF parameter types, and when allowed the DNF return type, into the docblock on the carrier.
fn plan(
    carrier: Option<&Token<'_>>,
    params: &Option<Vec<'_, Node<'_>>>,
    return_type: &Option<Node<'_>>,
    return_allowed: bool,
) -> Plan {
    let existing = doc_comment(carrier)
        .map(|(_, comment)| parse(comment))
        .unwrap_or_default();
    let documented: HashSet<&str> = existing.params.iter().map(|param| param.name.as_str()).collect();

    let mut tags = std::vec::Vec::new();
    let mut dropped = HashSet::new();
    for (index, param) in params.iter().flatten().enumerate() {
        let Node::Parameter(parameter) = param else {
            continue;
        };
        let Some(type_node) = parameter.r#type.as_ref().filter(|type_node| is_dnf(type_node)) else {
            continue;
        };
        if parameter.variadic_tkn.is_some() {
            continue;
        }
        let Some(Node::ExprVariable(variable)) = &parameter.var else {
            continue;
        };
        let Some(name) = identifier_name(variable.name.as_ref()) else {
            continue;
        };
        if !documented.contains(name) {
            let Some(type_text) = written_order_doc_type(type_node) else {
                continue;
            };
            tags.push(format!("@param {type_text} {name}"));
        }
        dropped.insert(index);
    }

    let mut drop_return = false;
    if return_allowed && let Some(return_type) = return_type.as_ref().filter(|type_node| is_dnf(type_node)) {
        if existing.return_tag.is_some() {
            drop_return = true;
        } else if let Some(type_text) = written_order_doc_type(return_type) {
            tags.push(format!("@return {type_text}"));
            drop_return = true;
        }
    }
    Plan {
        tags,
        dropped,
        drop_return,
    }
}

/// Drops the types the plan picked, once their tags are written, reporting whether it dropped any.
fn apply_plan<'a>(
    arena: &'a Arena,
    plan: &Plan,
    params: &mut Option<Vec<'a, Node<'a>>>,
    return_type: &mut Option<Node<'a>>,
    colon: &mut Option<&'a Token<'a>>,
) -> bool {
    let mut changed = false;
    for (index, param) in params.iter_mut().flatten().enumerate() {
        let Node::Parameter(parameter) = param else {
            continue;
        };
        if !plan.dropped.contains(&index) {
            continue;
        }
        let type_leading = parameter.r#type.as_ref().and_then(leading_token);
        if let Some(ampersand) = parameter.ampersand_tkn {
            if let Some(type_leading) = type_leading {
                parameter.ampersand_tkn = Some(tokens::with_trivia(arena, ampersand, type_leading.free_floating));
            }
        } else if let Some(var) = &mut parameter.var {
            drop_type(arena, type_leading, var);
        }
        parameter.r#type = None;
        changed = true;
    }
    if plan.drop_return {
        *return_type = None;
        *colon = None;
        changed = true;
    }
    changed
}

/// Hands the removed type's leading whitespace to the node after it.
fn drop_type<'a>(arena: &'a Arena, type_leading: Option<&'a Token<'a>>, next: &mut Node<'a>) {
    if let Some(type_leading) = type_leading
        && leading_token(next).is_some()
    {
        set_leading_trivia(arena, next, type_leading.free_floating);
    }
}

/// Whether a type is a union holding an intersection and no null, which Rector would turn into a nullable type
/// instead.
fn is_dnf(type_node: &Node<'_>) -> bool {
    let Node::Union(union) = type_node else {
        return false;
    };
    let mut has_intersection = false;
    for member in union.types.iter().flatten() {
        match member {
            Node::Intersection(_) => has_intersection = true,
            Node::Name(_) if name_text(member).eq_ignore_ascii_case("null") => return false,
            _ => {}
        }
    }
    has_intersection
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::DowngradeUnionIntersection;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&DowngradeUnionIntersection, Version::new(8, 2), source, expected);
    }

    #[test]
    fn moves_a_dnf_parameter_and_return_type_into_the_docblock() {
        check(
            r"<?php
namespace App;

function run((A&B)|C $foo): (A&B)|C
{
    return $foo;
}",
            r"<?php
namespace App;

/**
 * @param (\App\A&\App\B)|\App\C $foo
 * @return (\App\A&\App\B)|\App\C
 */
function run($foo)
{
    return $foo;
}",
        );
    }

    #[test]
    fn moves_a_dnf_property_type_into_a_var_tag() {
        check(
            r"<?php
namespace App;

final class SomeClass
{
    public (A&B)|C $foo;
}",
            r"<?php
namespace App;

final class SomeClass
{
    /**
     * @var (\App\A&\App\B)|\App\C
     */
    public $foo;
}",
        );
    }

    #[test]
    fn keeps_the_return_type_of_a_method_with_a_parent() {
        check(
            r"<?php
namespace App;

final class SomeClass extends ParentClass
{
    public function run((A&B)|C $foo): (A&B)|C
    {
        return $foo;
    }
}",
            r"<?php
namespace App;

final class SomeClass extends ParentClass
{
    /**
     * @param (\App\A&\App\B)|\App\C $foo
     */
    public function run($foo): (A&B)|C
    {
        return $foo;
    }
}",
        );
    }

    #[test]
    fn leaves_a_plain_union_untouched() {
        check(
            "<?php final class SomeClass { public A|B|C $foo; }",
            "<?php final class SomeClass { public A|B|C $foo; }",
        );
    }

    #[test]
    fn leaves_a_nullable_dnf_type_untouched() {
        check(
            "<?php final class SomeClass { public (A&B)|null $foo; }",
            "<?php final class SomeClass { public (A&B)|null $foo; }",
        );
    }
}
