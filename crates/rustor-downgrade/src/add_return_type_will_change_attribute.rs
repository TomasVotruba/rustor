//! Marks an untyped method that implements an interface PHP 8.1 gave tentative
//! return types with `#[\ReturnTypeWillChange]`, a port of Rector's
//! AddReturnTypeWillChangeAttributeRector.
//!
//! Every class declaring __toString() implements Stringable implicitly.

use std::sync::Arc;

use php_parser::ast::{Node, StmtClass};
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::doctrineannotation::{append_groups, parse_attribute};
use rustor_base::rule::internal::nodeutil::{has_attribute, identifier_name};
use rustor_base::rule::internal::nodewalk::inspect_mut;

/// Each interface with its methods that have tentative types.
const INTERFACE_METHODS: &[(&str, &[&str])] = &[
    (
        "ArrayAccess",
        &["offsetGet", "offsetExists", "offsetSet", "offsetUnset"],
    ),
    ("Countable", &["count"]),
    ("Iterator", &["current", "key", "next", "rewind", "valid"]),
    ("IteratorAggregate", &["getIterator"]),
    ("JsonSerializable", &["jsonSerialize"]),
    ("Stringable", &["__toString"]),
];

/// PHP's own interfaces and classes that implement each interface, so
/// extending one of them counts too.
const BUILTIN_SUBTYPES: &[(&str, &[&str])] = &[
    (
        "ArrayAccess",
        &[
            "ArrayObject",
            "ArrayIterator",
            "RecursiveArrayIterator",
            "SplDoublyLinkedList",
            "SplQueue",
            "SplStack",
            "SplFixedArray",
            "SplObjectStorage",
        ],
    ),
    (
        "Countable",
        &[
            "ArrayObject",
            "ArrayIterator",
            "RecursiveArrayIterator",
            "SplDoublyLinkedList",
            "SplQueue",
            "SplStack",
            "SplFixedArray",
            "SplObjectStorage",
            "SplHeap",
            "SplMinHeap",
            "SplMaxHeap",
            "SplPriorityQueue",
            "CachingIterator",
            "RecursiveCachingIterator",
            "GlobIterator",
        ],
    ),
    (
        "Iterator",
        &[
            "SeekableIterator",
            "RecursiveIterator",
            "OuterIterator",
            "ArrayIterator",
            "RecursiveArrayIterator",
            "SplDoublyLinkedList",
            "SplQueue",
            "SplStack",
            "SplObjectStorage",
            "SplHeap",
            "SplMinHeap",
            "SplMaxHeap",
            "SplPriorityQueue",
            "IteratorIterator",
            "FilterIterator",
            "CallbackFilterIterator",
            "RecursiveFilterIterator",
            "RecursiveCallbackFilterIterator",
            "ParentIterator",
            "LimitIterator",
            "CachingIterator",
            "RecursiveCachingIterator",
            "NoRewindIterator",
            "AppendIterator",
            "InfiniteIterator",
            "RegexIterator",
            "RecursiveRegexIterator",
            "RecursiveIteratorIterator",
            "RecursiveTreeIterator",
            "DirectoryIterator",
            "FilesystemIterator",
            "RecursiveDirectoryIterator",
            "GlobIterator",
            "SplFileObject",
            "SplTempFileObject",
            "MultipleIterator",
            "EmptyIterator",
        ],
    ),
    ("IteratorAggregate", &["ArrayObject", "SplFixedArray"]),
];

/// Adds `#[\ReturnTypeWillChange]` to untyped methods with tentative types.
#[derive(Default)]
pub struct AddReturnTypeWillChangeAttribute {
    class_registry: Option<Arc<Registry>>,
}

impl AddReturnTypeWillChangeAttribute {
    /// Resolves class hierarchies declared in other files.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        AddReturnTypeWillChangeAttribute {
            class_registry: Some(class_registry),
        }
    }

    fn is_tentative(&self, method_name: &str, supertypes: &[String]) -> bool {
        for (interface_name, methods) in INTERFACE_METHODS {
            if !methods.iter().any(|method| method.eq_ignore_ascii_case(method_name)) {
                continue;
            }
            if *interface_name == "Stringable" {
                return true;
            }
            return self.implements(supertypes, interface_name);
        }
        false
    }

    fn implements(&self, supertypes: &[String], interface_name: &str) -> bool {
        let builtin = BUILTIN_SUBTYPES
            .iter()
            .find(|(name, _)| *name == interface_name)
            .map_or(&[][..], |(_, subtypes)| subtypes);
        let targets: std::vec::Vec<&str> = std::iter::once(interface_name).chain(builtin.iter().copied()).collect();
        supertypes.iter().any(|supertype| {
            targets.iter().any(|target| {
                supertype.eq_ignore_ascii_case(target)
                    || self
                        .class_registry
                        .as_ref()
                        .is_some_and(|registry| registry.is_subtype_of(supertype, target))
            })
        })
    }
}

impl Rule for AddReturnTypeWillChangeAttribute {
    fn name(&self) -> &'static str {
        "add-return-type-will-change-attribute"
    }

    fn needles(&self) -> &'static [&'static str] {
        &[
            "offset",
            "count",
            "current",
            "key",
            "next",
            "rewind",
            "valid",
            "getiterator",
            "jsonserialize",
            "__tostring",
        ]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            let supertypes = direct_supertypes(class);
            for statement in class.stmts.iter_mut().flatten() {
                let Node::StmtClassMethod(method) = &*statement else {
                    continue;
                };
                if method.return_type.is_some()
                    || has_attribute(
                        method.attr_groups.as_deref().unwrap_or_default(),
                        "ReturnTypeWillChange",
                    )
                {
                    continue;
                }
                let Some(name) = identifier_name(method.name.as_ref()) else {
                    continue;
                };
                if !self.is_tentative(name, &supertypes) {
                    continue;
                }
                if let Some(group) = parse_attribute(arena, "\\ReturnTypeWillChange") {
                    append_groups(arena, statement, vec![group]);
                    changed = true;
                }
            }
            true
        });
        changed
    }
}

/// The resolved names a class extends and implements.
fn direct_supertypes(class: &StmtClass<'_>) -> std::vec::Vec<String> {
    class
        .extends
        .iter()
        .chain(class.implements.iter().flatten())
        .filter_map(resolved_name)
        .map(|resolved| resolved.strip_prefix('\\').unwrap_or(resolved).to_string())
        .filter(|resolved| !resolved.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::*;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(
            &AddReturnTypeWillChangeAttribute::default(),
            Version::new(8, 4),
            source,
            expected,
        );
    }

    #[test]
    fn array_access() {
        check(
            r"<?php

class ArrayAccessClass implements \ArrayAccess
{
    public function offsetGet($offset)
    {
    }

    public function offsetSet($offset, $value)
    {
    }

    public function other()
    {
    }
}",
            r"<?php

class ArrayAccessClass implements \ArrayAccess
{
    #[\ReturnTypeWillChange]
    public function offsetGet($offset)
    {
    }

    #[\ReturnTypeWillChange]
    public function offsetSet($offset, $value)
    {
    }

    public function other()
    {
    }
}",
        );
    }

    #[test]
    fn builtin_parent_and_implicit_stringable() {
        check(
            r"<?php

class Items extends \ArrayIterator
{
    public function count()
    {
    }

    public function __toString()
    {
    }
}",
            r"<?php

class Items extends \ArrayIterator
{
    #[\ReturnTypeWillChange]
    public function count()
    {
    }

    #[\ReturnTypeWillChange]
    public function __toString()
    {
    }
}",
        );
    }

    #[test]
    fn skip_typed_attributed_and_unrelated() {
        check(
            r"<?php

class SomeClass implements \Countable
{
    #[\ReturnTypeWillChange]
    public function count()
    {
    }

    public function current(): mixed
    {
    }

    public function key()
    {
    }
}",
            r"<?php

class SomeClass implements \Countable
{
    #[\ReturnTypeWillChange]
    public function count()
    {
    }

    public function current(): mixed
    {
    }

    public function key()
    {
    }
}",
        );
    }
}
