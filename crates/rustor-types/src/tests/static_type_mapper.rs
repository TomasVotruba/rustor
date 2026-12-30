//! Rector's `StaticTypeMapperTest`: docblock and native types read into types, and types written back.

use std::rc::Rc;

use php_parser::ast::Node;

use crate::classsignature::Collector;
use crate::flow::{Atom, Items, Type, TypeMap};
use crate::nodewalk::inspect;
use crate::testing::with_root;

/// The `@var` type of a property as the signatures read it.
fn doc_type(type_text: &str) -> String {
    with_root(
        &format!("<?php class Foo {{ /** @var {type_text} */ public $value; }}"),
        |_, root| {
            let mut signatures = Collector::new();
            signatures.collect(root);
            signatures.property_doc_type("Foo", "value").unwrap_or("-").to_string()
        },
    )
}

/// PHPStan reads `Traversable<>` as a generic object, `iterable<string>` as iterable; the signatures keep the class
/// and the keyword, generics dropped.
#[test]
fn maps_doc_type_node_to_type() {
    let cases = [
        ("Traversable<>", "Traversable"),
        ("iterable<string>", "iterable"),
        ("mixed", "mixed"),
    ];
    for (type_text, expected) in cases {
        assert_eq!(doc_type(type_text), expected, "{type_text}");
    }
}

#[test]
fn maps_iterable_type_to_generic_doc_type_node() {
    let items = Items {
        key: None,
        value: Some(Atom::ClassString(None).into()),
        non_empty: false,
    };
    let iterable = Type::from(Atom::Iterable(Some(Rc::new(items))));
    assert_eq!(iterable.members(), ["iterable<class-string>"]);
    assert_eq!(Type::parse("iterable<class-string>"), Some(iterable));
}

/// `T[]` is an array of T, `list<T>` one keyed by int, `non-empty-list<T>` one holding an item.
#[test]
fn maps_array_and_list_doc_types() {
    let array_of = |key: Option<Type>, value: Type| {
        Type::from(Atom::Array(Some(Rc::new(Items {
            key,
            value: Some(value),
            non_empty: false,
        }))))
    };
    let foo = Type::from(Atom::class("App\\Foo"));
    assert_eq!(Type::parse("App\\Foo[]"), Some(array_of(None, foo.clone())));
    assert_eq!(Type::parse("App\\Foo[][]"), Some(array_of(None, array_of(None, foo))));
    let list = array_of(Some(Atom::Int.into()), Atom::String.into());
    assert_eq!(Type::parse("list<string>"), Some(list.clone()));
    let non_empty = Type::parse("non-empty-list<string>");
    assert_eq!(
        non_empty.as_ref().map(Type::members),
        Some(vec!["non-empty-array<int, string>".to_string()])
    );
    assert_eq!(non_empty.map(|known| known.maybe_empty()), Some(list));
    assert_eq!(Type::parse("list<int, string>"), None);
}

/// The flow pass knows no mixed type: it leaves out what it cannot prove.
#[test]
fn maps_mixed_type_to_identifier() {
    assert_eq!(Type::parse("mixed"), None);
}

#[test]
fn maps_php_parser_node_to_type() {
    with_root("<?php function run(iterable $items) { return $items; }", |_, root| {
        let types = TypeMap::of(root, None);
        let mut found = Vec::new();
        inspect(root, &mut |node| {
            if let Node::StmtReturn(statement) = node
                && let Some(expr) = &statement.expr
            {
                found.push(types.get(expr).cloned());
            }
            true
        });
        assert_eq!(found, [Some(Type::from(Atom::ITERABLE))]);
    });
}
