//! Knows the methods of PHP's non-final native classes as the PhpStorm stubs
//! declare them for PHP 8.4, the signatures Rector reads through reflection
//! when a class extends one, and the classes and interfaces above every native class.

mod classes;
mod constants;
mod names;
mod static_methods;
mod supertypes;

/// A native method signature.
#[derive(Debug)]
pub struct Method {
    pub visibility: &'static str,
    pub params: &'static [Parameter],
}

/// A native method parameter, its type and default written to read the same
/// in any file.
#[derive(Debug)]
pub struct Parameter {
    pub name: &'static str,
    pub r#type: &'static str,
    pub default: &'static str,
    pub by_reference: bool,
    pub variadic: bool,
    /// Each attribute the stub declares on the parameter, as its own `#[...]` group.
    pub attributes: &'static [&'static str],
}

struct Class {
    name: &'static str,
    parent: &'static str,
    methods: &'static [(&'static str, Method)],
}

/// Whether a native class, interface or enum is the ancestor or extends or implements it.
pub fn is_subtype_of(class_name: &str, ancestor: &str) -> bool {
    let ancestor_key = normalize(ancestor);
    let mut name = normalize(class_name);
    while !name.is_empty() {
        if name == ancestor_key {
            return true;
        }
        if let Some(above) = supertypes(&name) {
            return above.contains(&ancestor_key.as_str());
        }
        let Some(declaration) = class(&name) else {
            return false;
        };
        name = declaration.parent.to_string();
    }
    false
}

/// Every class and interface above a native class, interface or enum, lowercased; None for a name PHP does not
/// declare.
pub fn supertypes(class_name: &str) -> Option<&'static [&'static str]> {
    let key = normalize(class_name);
    let index = supertypes::SUPERTYPES
        .binary_search_by(|(name, _)| (*name).cmp(key.as_str()))
        .ok()?;
    Some(supertypes::SUPERTYPES[index].1)
}

/// Whether the methods of the native class are known.
pub fn has_known_methods(class_name: &str) -> bool {
    class(&normalize(class_name)).is_some()
}

/// The method a native class declares or inherits from a native parent,
/// matched case-insensitively.
pub fn lookup_method(class_name: &str, method_name: &str) -> Option<&'static Method> {
    let method_key = method_name.to_lowercase();
    let mut name = normalize(class_name);
    while !name.is_empty() {
        let declaration = class(&name)?;
        if let Ok(index) = declaration
            .methods
            .binary_search_by(|(key, _)| (*key).cmp(method_key.as_str()))
        {
            return Some(&declaration.methods[index].1);
        }
        name = declaration.parent.to_string();
    }
    None
}

/// Whether a built-in class a constructor call needs no argument for declares the public static method, both
/// matched case-insensitively.
pub fn has_public_static_method(class_name: &str, method_name: &str) -> bool {
    let key = normalize(class_name);
    static_methods::STATIC_METHODS
        .binary_search_by(|(name, _)| (*name).cmp(key.as_str()))
        .is_ok_and(|index| {
            static_methods::STATIC_METHODS[index]
                .1
                .contains(&method_name.to_lowercase().as_str())
        })
}

/// Whether the name is a class, interface, trait or enum the PhpStorm stubs
/// declare, of any extension.
pub fn exists(class_name: &str) -> bool {
    names::NAMES.binary_search(&normalize(class_name).as_str()).is_ok()
}

/// The scalar type, `bool`, `int`, `float` or `string`, of a constant a native class declares; the class
/// matched case-insensitively, the constant by its exact name.
pub fn constant_type(class_name: &str, constant_name: &str) -> Option<&'static str> {
    let key = format!("{}::{constant_name}", normalize(class_name));
    let index = constants::CONSTANTS
        .binary_search_by(|(known, _)| known.cmp(&key.as_str()))
        .ok()?;
    Some(constants::CONSTANTS[index].1)
}

/// Whether any known native class declares a method of the name taking the
/// argument at position, or at any position when none, by reference.
pub fn any_method_takes_by_reference(method_name: &str, position: Option<usize>) -> bool {
    let method_key = method_name.to_lowercase();
    classes::CLASSES.iter().any(|class| {
        class
            .methods
            .binary_search_by(|(key, _)| (*key).cmp(method_key.as_str()))
            .is_ok_and(|index| {
                class.methods[index].1.params.iter().enumerate().any(|(index, param)| {
                    param.by_reference
                        && position.is_none_or(|position| index == position || (param.variadic && index < position))
                })
            })
    })
}

fn class(name: &str) -> Option<&'static Class> {
    let index = classes::CLASSES.binary_search_by(|class| class.name.cmp(name)).ok()?;
    classes::CLASSES.get(index)
}

fn normalize(class_name: &str) -> String {
    class_name.strip_prefix('\\').unwrap_or(class_name).to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::{any_method_takes_by_reference, constant_type, exists, is_subtype_of, lookup_method, supertypes};

    #[test]
    fn types_constants() {
        assert_eq!(constant_type("\\Memcached", "HAVE_JSON"), Some("bool"));
        assert_eq!(constant_type("PDO", "PARAM_INT"), Some("int"));
        assert_eq!(constant_type("pdo", "param_int"), None);
        assert_eq!(constant_type("IntlChar", "NO_NUMERIC_VALUE"), Some("float"));
        assert_eq!(constant_type("Vendor\\Unknown", "FOO"), None);
    }

    #[test]
    fn looks_up_methods() {
        let method = lookup_method("\\mysqli", "QUERY").expect("mysqli::query()");
        assert_eq!(method.params.len(), 2);
        assert_eq!(method.params[1].default, "\\MYSQLI_STORE_RESULT");
        assert!(lookup_method("RuntimeException", "getMessage").is_some());
        assert!(lookup_method("ArrayIterator", "count").is_some());
        assert!(lookup_method("Vendor\\Unknown", "run").is_none());
    }

    #[test]
    fn finds_by_reference_parameters() {
        assert!(any_method_takes_by_reference("bindParam", Some(1)));
        assert!(any_method_takes_by_reference("BINDPARAM", None));
        assert!(!any_method_takes_by_reference("bindParam", Some(0)));
        assert!(!any_method_takes_by_reference("getMessage", None));
    }

    #[test]
    fn checks_subtypes() {
        assert!(is_subtype_of("PDO", "pdo"));
        assert!(!is_subtype_of("mysqli", "PDO"));
        assert!(is_subtype_of("RecursiveArrayIterator", "ArrayIterator"));
        assert!(is_subtype_of("\\RuntimeException", "Throwable"));
        assert!(is_subtype_of("ArgumentCountError", "TypeError"));
        assert!(is_subtype_of("ReflectionEnumBackedCase", "ReflectionClassConstant"));
        assert!(is_subtype_of("ReflectionMethod", "Stringable"));
        assert!(is_subtype_of("BackedEnum", "UnitEnum"));
        assert!(is_subtype_of("ArrayObject", "Traversable"));
        assert!(is_subtype_of("Generator", "Iterator"));
        assert!(is_subtype_of("DateTimeImmutable", "DateTimeInterface"));
        assert!(!is_subtype_of("Exception", "Error"));
        assert!(!is_subtype_of("Vendor\\Unknown", "Throwable"));
    }

    #[test]
    fn lists_supertypes() {
        assert_eq!(supertypes("Stringable"), Some(&[][..]));
        assert_eq!(
            supertypes("\\LogicException"),
            Some(&["exception", "stringable", "throwable"][..])
        );
        assert_eq!(supertypes("Vendor\\Unknown"), None);
    }

    #[test]
    fn checks_existence() {
        for name in ["Countable", "\\Stringable", "Aerospike\\Bytes"] {
            assert!(exists(name), "{name}");
        }
        assert!(!exists("Nette\\Application\\UI\\Presenter"));
    }
}
