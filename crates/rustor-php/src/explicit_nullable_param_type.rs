//! Makes an implicitly nullable parameter type explicit, turning
//! `SomeType $value = null` into `?SomeType $value = null`. A union gains a
//! `|null` member, and an intersection becomes `(A&B)|null` on PHP 8.2+.
//! Requires PHP 7.1+ for the `?` marker.

use php_parser::ast::{Arena, Identifier, IntoNode, Node, Nullable, Union, Vec};
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk;
use rustor_base::rule::internal::tokens;

/// Marks implicitly nullable parameter types with an explicit `?`.
#[derive(Default)]
pub struct ExplicitNullableParamType {
    php_version: Option<Version>,
}

impl ExplicitNullableParamType {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_version(php_version: Version) -> Self {
        ExplicitNullableParamType {
            php_version: Some(php_version),
        }
    }
}

impl Rule for ExplicitNullableParamType {
    fn name(&self) -> &'static str {
        "explicit-nullable-param-type"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["null"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 1)))
        {
            return false;
        }
        let allows_dnf_types = self
            .php_version
            .is_none_or(|version| !version.less(&Version::new(8, 2)));
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            if let Node::Parameter(parameter) = node
                && parameter.default_value.as_ref().is_some_and(is_null_constant)
                && let Some(parameter_type) = parameter.r#type.take()
            {
                let (parameter_type, marked) = mark(arena, parameter_type, allows_dnf_types);
                parameter.r#type = Some(parameter_type);
                changed |= marked;
            }
            true
        });
        changed
    }
}

fn mark<'a>(arena: &'a Arena, mut parameter_type: Node<'a>, allows_dnf_types: bool) -> (Node<'a>, bool) {
    match &mut parameter_type {
        Node::Union(union) => {
            if union.types.as_deref().is_some_and(has_nullable_member) {
                return (parameter_type, false);
            }
            union
                .types
                .get_or_insert_with(|| Vec::new_in(arena))
                .push(null_identifier(arena));
            return (parameter_type, true);
        }
        Node::Intersection(_) => {
            if allows_dnf_types {
                return nullable_intersection(arena, parameter_type);
            }
            return (parameter_type, false);
        }
        _ => {}
    }
    if !accepts_marker(&parameter_type) {
        return (parameter_type, false);
    }
    let Some(leading) = nodewalk::leading_token(&parameter_type) else {
        return (parameter_type, false);
    };
    // the `?` takes over the type's leading trivia
    let question = tokens::with_trivia(arena, tokens::char_token(arena, b'?'), leading.free_floating);
    nodewalk::set_leading_trivia(arena, &mut parameter_type, None);
    let nullable = Nullable {
        question_tkn: Some(question),
        expr: Some(parameter_type),
        ..Default::default()
    }
    .node(arena);
    (nullable, true)
}

/// Wraps an intersection in parentheses and unions it with null.
fn nullable_intersection<'a>(arena: &'a Arena, mut node: Node<'a>) -> (Node<'a>, bool) {
    let Node::Intersection(intersection) = &mut node else {
        return (node, false);
    };
    if intersection.open_parenthesis_tkn.is_some() {
        return (node, false);
    }
    let Some(first) = intersection.types.as_mut().and_then(|types| types.first_mut()) else {
        return (node, false);
    };
    if !accepts_marker(first) {
        return (node, false);
    }
    let Some(leading) = nodewalk::leading_token(first) else {
        return (node, false);
    };
    let open = tokens::with_trivia(arena, tokens::char_token(arena, b'('), leading.free_floating);
    nodewalk::set_leading_trivia(arena, first, None);
    intersection.open_parenthesis_tkn = Some(open);
    intersection.close_parenthesis_tkn = Some(tokens::char_token(arena, b')'));

    let mut types = Vec::new_in(arena);
    types.push(node);
    types.push(null_identifier(arena));
    let union = Union {
        types: Some(types),
        ..Default::default()
    }
    .node(arena);
    (union, true)
}

fn null_identifier<'a>(arena: &'a Arena) -> Node<'a> {
    Identifier {
        value: Some(b"null"),
        ..Default::default()
    }
    .node(arena)
}

/// Whether a union already accepts null, through a `null` or `mixed` member.
fn has_nullable_member(types: &[Node<'_>]) -> bool {
    types.iter().any(|member| match member {
        Node::Identifier(identifier) => is_nullable_keyword(identifier.value.unwrap_or_default()),
        Node::Name(name) => is_nullable_keyword(&name_text(name.parts.as_deref())),
        _ => false,
    })
}

/// Whether the `?` marker can prefix a single named type: not `mixed` or
/// `null`, and with a token to take the trivia from.
fn accepts_marker(node: &Node<'_>) -> bool {
    match node {
        Node::Identifier(identifier) => {
            !is_nullable_keyword(identifier.value.unwrap_or_default()) && identifier.identifier_tkn.is_some()
        }
        Node::Name(name) => {
            !is_nullable_keyword(&name_text(name.parts.as_deref()))
                && matches!(
                    name.parts.as_deref(),
                    Some([Node::NamePart(part), ..]) if part.string_tkn.is_some()
                )
        }
        Node::NameFullyQualified(name) => name.ns_separator_tkn.is_some(),
        Node::NameRelative(name) => name.ns_tkn.is_some(),
        _ => false,
    }
}

/// A name's parts joined, so only a single-part name can match a keyword.
fn name_text(parts: Option<&[Node<'_>]>) -> std::vec::Vec<u8> {
    let mut text = std::vec::Vec::new();
    for (index, part) in parts.unwrap_or_default().iter().enumerate() {
        let Node::NamePart(part) = part else {
            return std::vec::Vec::new();
        };
        if index > 0 {
            text.push(b'\\');
        }
        text.extend_from_slice(part.value.unwrap_or_default());
    }
    text
}

fn is_nullable_keyword(type_name: &[u8]) -> bool {
    type_name.eq_ignore_ascii_case(b"mixed") || type_name.eq_ignore_ascii_case(b"null")
}

/// Whether an expression is the unqualified literal null, in any casing.
fn is_null_constant(expression: &Node<'_>) -> bool {
    let Node::ExprConstFetch(fetch) = expression else {
        return false;
    };
    let Some(Node::Name(name)) = &fetch.r#const else {
        return false;
    };
    matches!(
        name.parts.as_deref(),
        Some([Node::NamePart(part)]) if part.value.unwrap_or_default().eq_ignore_ascii_case(b"null")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn marks_a_class_type() {
        assert_rule(
            &ExplicitNullableParamType::new(),
            r#"<?php function run(SomeType $value = null) {}"#,
            r#"<?php function run(?SomeType $value = null) {}"#,
        );
    }

    #[test]
    fn marks_a_scalar_type() {
        assert_rule(
            &ExplicitNullableParamType::new(),
            r#"<?php function run(string $value = null) {}"#,
            r#"<?php function run(?string $value = null) {}"#,
        );
    }

    #[test]
    fn marks_a_fully_qualified_type() {
        assert_rule(
            &ExplicitNullableParamType::new(),
            r#"<?php function run(\Some\Type $value = null) {}"#,
            r#"<?php function run(?\Some\Type $value = null) {}"#,
        );
    }

    #[test]
    fn marks_an_uppercase_null_default() {
        assert_rule(
            &ExplicitNullableParamType::new(),
            r#"<?php function run(string $value = NULL) {}"#,
            r#"<?php function run(?string $value = NULL) {}"#,
        );
    }

    #[test]
    fn marks_a_later_parameter_without_adding_a_space() {
        assert_rule(
            &ExplicitNullableParamType::new(),
            r#"<?php function run(int $first, string $second = null) {}"#,
            r#"<?php function run(int $first, ?string $second = null) {}"#,
        );
    }

    #[test]
    fn marks_every_implicitly_nullable_parameter() {
        assert_rule(
            &ExplicitNullableParamType::new(),
            r#"<?php function run(string $first = null, int $second = null) {}"#,
            r#"<?php function run(?string $first = null, ?int $second = null) {}"#,
        );
    }

    #[test]
    fn marks_a_method_parameter() {
        assert_rule(
            &ExplicitNullableParamType::new(),
            r#"<?php class Foo { public function run(SomeType $value = null) {} }"#,
            r#"<?php class Foo { public function run(?SomeType $value = null) {} }"#,
        );
    }

    #[test]
    fn marks_a_promoted_parameter() {
        assert_rule(
            &ExplicitNullableParamType::new(),
            r#"<?php class Foo { public function __construct(private ?SomeType $value = null) {} }"#,
            r#"<?php class Foo { public function __construct(private ?SomeType $value = null) {} }"#,
        );
    }

    #[test]
    fn leaves_an_already_nullable_type_untouched() {
        assert_rule(
            &ExplicitNullableParamType::new(),
            r#"<?php function run(?string $value = null) {}"#,
            r#"<?php function run(?string $value = null) {}"#,
        );
    }

    #[test]
    fn adds_null_to_a_union_type() {
        assert_rule(
            &ExplicitNullableParamType::new(),
            r#"<?php function run(int|string $value = null) {}"#,
            r#"<?php function run(int|string|null $value = null) {}"#,
        );
    }

    #[test]
    fn adds_null_to_a_union_type_holding_an_intersection() {
        assert_rule(
            &ExplicitNullableParamType::new(),
            r#"<?php function run((A&B)|C $value = null) {}"#,
            r#"<?php function run((A&B)|C|null $value = null) {}"#,
        );
    }

    #[test]
    fn leaves_a_union_type_with_uppercase_null_untouched() {
        assert_rule(
            &ExplicitNullableParamType::new(),
            r#"<?php function run(int|NULL $value = null) {}"#,
            r#"<?php function run(int|NULL $value = null) {}"#,
        );
    }

    #[test]
    fn turns_an_intersection_type_into_a_nullable_dnf_type() {
        assert_rule(
            &ExplicitNullableParamType::new(),
            r#"<?php function run(int $first, A&B $value = null) {}"#,
            r#"<?php function run(int $first, (A&B)|null $value = null) {}"#,
        );
    }

    #[test]
    fn leaves_a_union_type_with_a_non_null_default_untouched() {
        assert_rule(
            &ExplicitNullableParamType::new(),
            r#"<?php function run(int|string $value = 1) {}"#,
            r#"<?php function run(int|string $value = 1) {}"#,
        );
    }

    #[test]
    fn leaves_mixed_untouched() {
        assert_rule(
            &ExplicitNullableParamType::new(),
            r#"<?php function run(mixed $value = null) {}"#,
            r#"<?php function run(mixed $value = null) {}"#,
        );
    }

    #[test]
    fn leaves_a_null_type_untouched() {
        assert_rule(
            &ExplicitNullableParamType::new(),
            r#"<?php class Foo { public function run(null $value = null) {} }"#,
            r#"<?php class Foo { public function run(null $value = null) {} }"#,
        );
    }

    #[test]
    fn leaves_an_uppercase_null_type_untouched() {
        assert_rule(
            &ExplicitNullableParamType::new(),
            r#"<?php function run(NULL $value = null) {}"#,
            r#"<?php function run(NULL $value = null) {}"#,
        );
    }

    #[test]
    fn leaves_a_union_type_with_null_untouched() {
        assert_rule(
            &ExplicitNullableParamType::new(),
            r#"<?php function run(int|null $value = null) {}"#,
            r#"<?php function run(int|null $value = null) {}"#,
        );
    }

    #[test]
    fn leaves_a_non_null_default_untouched() {
        assert_rule(
            &ExplicitNullableParamType::new(),
            r#"<?php function run(string $value = 'a') {}"#,
            r#"<?php function run(string $value = 'a') {}"#,
        );
    }

    #[test]
    fn leaves_a_parameter_without_a_default_untouched() {
        assert_rule(
            &ExplicitNullableParamType::new(),
            r#"<?php function run(string $value) {}"#,
            r#"<?php function run(string $value) {}"#,
        );
    }

    #[test]
    fn leaves_an_untyped_parameter_untouched() {
        assert_rule(
            &ExplicitNullableParamType::new(),
            r#"<?php function run($value = null) {}"#,
            r#"<?php function run($value = null) {}"#,
        );
    }

    #[test]
    fn keeps_a_docblock_in_front_of_the_type() {
        assert_rule(
            &ExplicitNullableParamType::new(),
            r#"<?php function run(/* comment */ string $value = null) {}"#,
            r#"<?php function run(/* comment */ ?string $value = null) {}"#,
        );
    }

    #[test]
    fn keeps_indentation_of_a_multiline_signature() {
        assert_rule(
            &ExplicitNullableParamType::new(),
            r#"<?php
function run(
    string $first,
    SomeType $second = null
) {}"#,
            r#"<?php
function run(
    string $first,
    ?SomeType $second = null
) {}"#,
        );
    }

    #[test]
    fn skips_old_version() {
        let source = "<?php function run(string $value = null) {}";
        assert_rule(
            &ExplicitNullableParamType::with_version(Version::new(7, 0)),
            source,
            source,
        );
    }

    #[test]
    fn skips_intersection_before_dnf_types() {
        assert_rule(
            &ExplicitNullableParamType::with_version(Version::new(8, 1)),
            "<?php function run(A&B $value = null, int|string $other = null) {}",
            "<?php function run(A&B $value = null, int|string|null $other = null) {}",
        );
    }
}
