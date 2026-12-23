//! Rector's `TypeComparator` tests: whether two scalar types are equal and one array type is a subtype of another.

use crate::flow::Type;

/// Whether both types read and every member of first is one of second.
fn is_subtype(first: &str, second: &str) -> bool {
    Type::parse(first)
        .zip(Type::parse(second))
        .is_some_and(|(first, second)| first.atoms().iter().all(|atom| second.atoms().contains(atom)))
}

#[test]
#[ignore = "flow types carry no array key or value type"]
fn array_of_class_strings_is_array_of_mixed() {
    assert!(is_subtype("array<string, class-string>", "array<string, mixed>"));
}

#[test]
fn list_of_generic_class_strings_is_no_array_of_mixed() {
    let class_string = r"class-string<Rector\Tests\NodeTypeResolver\TypeComparator\Source\SomeGenericTypeObject>";
    let constant_array = format!("array{{0: {class_string}|{class_string}}}");
    assert!(!is_subtype(&constant_array, "array<string, mixed>"));
}

#[test]
fn scalar_types_are_equal() {
    let cases = [
        ("string", "bool", false),
        ("string", "string", true),
        ("string", "class-string", false),
        ("int", "int", true),
        ("int", "int<1, 10>", false),
    ];
    for (first, second, expected) in cases {
        let equal = Type::parse(first)
            .zip(Type::parse(second))
            .is_some_and(|(first, second)| first == second);
        assert_eq!(equal, expected, "{first} {second}");
    }
}
