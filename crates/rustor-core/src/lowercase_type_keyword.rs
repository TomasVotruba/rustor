//! Lowercases reserved scalar and type keywords in a type position, so
//! `function f(Int $x): STRING` becomes `function f(int $x): string`. Only
//! reserved words are touched; class names keep their casing.

use php_parser::ast::{Arena, Node};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodewalk;
use rustor_base::rule::internal::tokens;

/// Every reserved word that names a type, matched against the lowercased form
/// of a single-part name.
const RESERVED_TYPE_KEYWORDS: [&str; 17] = [
    "int", "float", "bool", "string", "void", "iterable", "object", "mixed", "never", "null", "false", "true", "self",
    "parent", "static", "callable", "array",
];

/// Lowercases reserved type keywords used in type positions.
pub struct LowercaseTypeKeyword;

impl Rule for LowercaseTypeKeyword {
    fn name(&self) -> &'static str {
        "lowercase-type-keyword"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        nodewalk::inspect_mut(root, &mut |node| {
            let type_node = match node {
                Node::Parameter(node) => node.r#type.as_mut(),
                Node::StmtPropertyList(node) => node.r#type.as_mut(),
                Node::StmtClassConstList(node) => node.r#type.as_mut(),
                Node::StmtFunction(node) => node.return_type.as_mut(),
                Node::StmtClassMethod(node) => node.return_type.as_mut(),
                Node::ExprClosure(node) => node.return_type.as_mut(),
                Node::ExprArrowFunction(node) => node.return_type.as_mut(),
                _ => None,
            };
            changed |= lower_type(arena, type_node);
            true
        });
        changed
    }
}

/// The lowercased keyword, when the text names a reserved type.
fn reserved_lowercase(value: Option<&[u8]>) -> Option<String> {
    let lowercased = String::from_utf8_lossy(value.unwrap_or_default()).to_lowercase();
    RESERVED_TYPE_KEYWORDS
        .contains(&lowercased.as_str())
        .then_some(lowercased)
}

/// Lowercases a reserved type keyword reachable from the type node, walking
/// through nullable, union and intersection wrappers to every plain name;
/// whether it changed any.
fn lower_type<'a>(arena: &'a Arena, type_node: Option<&mut Node<'a>>) -> bool {
    let Some(type_node) = type_node else {
        return false;
    };
    match type_node {
        Node::Name(name) => {
            let Some([Node::NamePart(part)]) = name.parts.as_deref_mut() else {
                return false;
            };
            let Some(lowercased) = reserved_lowercase(part.value) else {
                return false;
            };
            let changed = part.value != Some(lowercased.as_bytes())
                || part
                    .string_tkn
                    .is_some_and(|token| token.value != Some(lowercased.as_bytes()));
            part.value = Some(arena.alloc_str(&lowercased).as_bytes());
            if let Some(token) = part.string_tkn {
                part.string_tkn = Some(tokens::with_value(arena, token, &lowercased));
            }
            changed
        }
        // keywords that are reserved tokens reach the type position as an identifier
        Node::Identifier(identifier) => {
            let Some(lowercased) = reserved_lowercase(identifier.value) else {
                return false;
            };
            let changed = identifier.value != Some(lowercased.as_bytes())
                || identifier
                    .identifier_tkn
                    .is_some_and(|token| token.value != Some(lowercased.as_bytes()));
            identifier.value = Some(arena.alloc_str(&lowercased).as_bytes());
            if let Some(token) = identifier.identifier_tkn {
                identifier.identifier_tkn = Some(tokens::with_value(arena, token, &lowercased));
            }
            changed
        }
        Node::Nullable(nullable) => lower_type(arena, nullable.expr.as_mut()),
        Node::Union(union) => {
            let mut changed = false;
            for member in union.types.iter_mut().flatten() {
                changed |= lower_type(arena, Some(member));
            }
            changed
        }
        Node::Intersection(intersection) => {
            let mut changed = false;
            for member in intersection.types.iter_mut().flatten() {
                changed |= lower_type(arena, Some(member));
            }
            changed
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    #[test]
    fn lowercases_a_param_type_and_a_return_type() {
        assert_rule(
            &LowercaseTypeKeyword,
            "<?php function f(Int $x): STRING {}",
            "<?php function f(int $x): string {}",
        );
    }

    #[test]
    fn lowercases_a_nullable_type() {
        assert_rule(
            &LowercaseTypeKeyword,
            "<?php function f(?Bool $x) {}",
            "<?php function f(?bool $x) {}",
        );
    }

    #[test]
    fn lowercases_each_member_of_a_union_type() {
        assert_rule(
            &LowercaseTypeKeyword,
            "<?php function f(Int|String $x) {}",
            "<?php function f(int|string $x) {}",
        );
    }

    #[test]
    fn lowercases_a_property_type() {
        assert_rule(
            &LowercaseTypeKeyword,
            "<?php class C { private ARRAY $items; }",
            "<?php class C { private array $items; }",
        );
    }

    #[test]
    fn leaves_a_real_class_type_untouched() {
        let source = "<?php function f(Foo $x): Bar {}";
        assert_rule(&LowercaseTypeKeyword, source, source);
    }

    #[test]
    fn leaves_an_already_lowercase_type_untouched() {
        let source = "<?php function f(int $x): string {}";
        assert_rule(&LowercaseTypeKeyword, source, source);
    }
}
