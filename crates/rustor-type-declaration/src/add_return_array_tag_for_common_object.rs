//! Documents the array literal a method or function returns when every item is an object of one class:
//! `return [new Foo(), new Foo()]` gets `@return \Foo[]`, and string keys `array<string, \Foo>`.
//!
//! Items of different classes take the one interface they all implement, read from the class registry.
//! Unlike Rector, which prefers a shared parent class, items sharing a parent class or several interfaces
//! are left alone.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{ExprArray, Node};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::arraydoc::{self, Function, TagWrites};
use rustor_base::rule::internal::funccall::plain_string;
use rustor_base::rule::internal::nodeutil::text;

/// Adds the `@return` item type of a returned array of same-class objects.
#[derive(Default)]
pub struct AddReturnArrayTagForCommonObject {
    class_registry: Option<Arc<Registry>>,
}

impl AddReturnArrayTagForCommonObject {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads the interfaces of item classes from the registry, so items of different classes can share one.
    pub fn with_registry(class_registry: Arc<Registry>) -> Self {
        AddReturnArrayTagForCommonObject {
            class_registry: Some(class_registry),
        }
    }

    /// Types the array from its keys and its common item type.
    fn array_doc_type(&self, function: &Function<'_, '_>, array: &ExprArray<'_>) -> Option<String> {
        let mut class_names: Vec<String> = Vec::new();
        let mut seen_classes = HashSet::new();
        let mut keys = HashSet::new();
        let mut key_types = HashSet::new();
        let mut next_index = 0;
        let items = array.items.as_deref().unwrap_or_default();
        for (index, item) in items.iter().enumerate() {
            let Node::ExprArrayItem(array_item) = item else {
                return None;
            };
            // a trailing comma parses to an empty last item
            if index == items.len() - 1 && array_item.val.is_none() && array_item.key.is_none() {
                continue;
            }
            if array_item.ellipsis_tkn.is_some() || array_item.ampersand_tkn.is_some() {
                return None;
            }
            let item_class = function.value_type(array_item.val.as_ref()?)?;
            if !item_class.starts_with('\\') {
                return None;
            }
            if seen_classes.insert(item_class.to_lowercase()) {
                class_names.push(item_class);
            }

            let (key, key_type) = item_key(array_item.key.as_ref(), &mut next_index)?;
            keys.insert(key);
            key_types.insert(key_type);
        }

        let class_name = self.common_type(&class_names)?;

        // one distinct key leaves PHPStan a constant key, which Rector widens to mixed
        if keys.len() == 1 || (key_types.len() == 1 && key_types.contains("int")) {
            return Some(format!("{class_name}[]"));
        }
        if key_types.len() == 1 {
            return Some(format!("array<string, {class_name}>"));
        }
        Some(format!("array<int|string, {class_name}>"))
    }

    /// The one class all items are, or else the one interface they all implement when no parent class is
    /// shared.
    fn common_type(&self, class_names: &[String]) -> Option<String> {
        if let [class_name] = class_names {
            return Some(class_name.clone());
        }
        let class_registry = self.class_registry.as_ref()?;
        let mut shared: HashMap<String, usize> = HashMap::new();
        for class_name in class_names {
            let class_name = class_name.strip_prefix('\\').unwrap_or(class_name);
            if !class_registry.is_unique(class_name) {
                return None;
            }
            for interface_name in class_registry.interfaces_of(class_name) {
                *shared.entry(interface_name).or_default() += 1;
            }
        }
        let interface_names: Vec<_> = shared
            .into_iter()
            .filter(|(_, count)| *count == class_names.len())
            .map(|(name, _)| name)
            .collect();
        let [interface_name] = interface_names.as_slice() else {
            return None;
        };
        let shares_parent = class_registry.extended_class_names().iter().any(|extended_name| {
            !class_registry.is_interface(extended_name)
                && class_names.iter().all(|class_name| {
                    class_registry.is_subtype_of(class_name.strip_prefix('\\').unwrap_or(class_name), extended_name)
                })
        });
        (!shares_parent).then(|| format!("\\{interface_name}"))
    }
}

impl Rule for AddReturnArrayTagForCommonObject {
    fn name(&self) -> &'static str {
        "add-return-array-tag-for-common-object"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut writes = TagWrites::default();
        arraydoc::each(root, &mut |function| {
            let return_tag = arraydoc::tag_type(function.carrier, "@return", "").unwrap_or_default();
            if !function.allows_array_return() || arraydoc::is_useful_type(&return_tag) {
                return;
            }
            let Some(Node::ExprArray(array)) = function.only_return_expr() else {
                return;
            };
            if array.items.as_ref().is_none_or(|items| items.is_empty()) {
                return;
            }
            if let Some(doc_type) = self.array_doc_type(function, array) {
                writes.add(function, "@return", "", doc_type);
            }
        });
        let changed = !writes.is_empty();
        arraydoc::write_tags(context.arena, root, &writes);
        changed
    }
}

/// The key an item lands under and its type: a keyless item takes the next int index, a literal int or
/// plain non-numeric string key keeps its value. Any other key is unresolved.
fn item_key(key: Option<&Node<'_>>, next_index: &mut i64) -> Option<(String, &'static str)> {
    let Some(key) = key else {
        let index = *next_index;
        *next_index = index + 1;
        return Some((index.to_string(), "int"));
    };
    if let Node::ScalarLnumber(number) = key {
        let index: i64 = text(number.value).parse().ok()?;
        if index < 0 {
            return None;
        }
        if index >= *next_index {
            *next_index = index + 1;
        }
        return Some((index.to_string(), "int"));
    }
    let text = plain_string(key)?;
    if text.parse::<i64>().is_ok() {
        return None;
    }
    Some((format!("'{text}"), "string"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{assert_rule, with_root};

    fn tag(content: &str) -> String {
        format!("/**\n     * @return {content}\n     */\n    ")
    }

    fn method(docblock: &str, body: &str) -> String {
        format!(
            "<?php\nnamespace App;\n\nuse Other\\Item;\n\nfinal class SomeClass\n{{\n    {docblock}public function getExtensions(): array\n    {{\n        {body}\n    }}\n}}"
        )
    }

    fn check(source: &str, expected: &str) {
        assert_rule(&AddReturnArrayTagForCommonObject::new(), source, expected);
    }

    fn check_with_registry(source: &str, expected: &str) {
        let mut registry = Registry::new();
        with_root(source, |_, root| registry.collect(root));
        assert_rule(
            &AddReturnArrayTagForCommonObject::with_registry(Arc::new(registry)),
            source,
            expected,
        );
    }

    #[test]
    fn adds_the_shared_class() {
        let body = "return [\n            new \\DateTime('now'),\n            new \\DateTime('tomorrow'),\n        ];";
        check(&method("", body), &method(&tag("\\DateTime[]"), body));
    }

    #[test]
    fn resolves_an_imported_class() {
        let body = "return [new Item(), new Item()];";
        check(&method("", body), &method(&tag("\\Other\\Item[]"), body));
    }

    #[test]
    fn keeps_string_keys() {
        let body = "return ['a' => new Item(), 'b' => new Item()];";
        check(&method("", body), &method(&tag("array<string, \\Other\\Item>"), body));
    }

    #[test]
    fn widens_a_single_key_to_mixed() {
        let body = "return ['a' => new Item()];";
        check(&method("", body), &method(&tag("\\Other\\Item[]"), body));
    }

    #[test]
    fn joins_int_and_string_keys() {
        let body = "return [new Item(), 'a' => new Item()];";
        check(
            &method("", body),
            &method(&tag("array<int|string, \\Other\\Item>"), body),
        );
    }

    #[test]
    fn overrides_a_bare_array_tag() {
        let body = "return [new Item(), new Item()];";
        check(&method(&tag("array"), body), &method(&tag("\\Other\\Item[]"), body));
    }

    #[test]
    fn skips_a_useful_tag() {
        let source = method(&tag("object[]"), "return [new Item(), new Item()];");
        check(&source, &source);
    }

    #[test]
    fn skips_objects_of_different_classes() {
        let source = method("", "return [new Item(), new \\DateTime()];");
        check(&source, &source);
    }

    #[test]
    fn skips_a_scalar_item() {
        let source = method("", "return [new Item(), 555];");
        check(&source, &source);
    }

    #[test]
    fn skips_a_class_name_string() {
        let source = method("", "return [Item::class];");
        check(&source, &source);
    }

    #[test]
    fn skips_a_nested_array() {
        let source = method("", "return [[new Item(), new Item()]];");
        check(&source, &source);
    }

    #[test]
    fn skips_several_returns() {
        let source = method(
            "",
            "if (rand(0, 1)) {\n            return [new Item()];\n        }\n        return ['string'];",
        );
        check(&source, &source);
    }

    const DECLARATIONS: &str = "\ninterface Extension {}\ninterface Other {}\nclass Base {}\nfinal class First implements Extension {}\nfinal class Second implements Extension, Other {}\nfinal class Third extends Base implements Extension {}\nfinal class Fourth extends Base implements Extension {}";

    #[test]
    fn adds_the_one_shared_interface() {
        let body = "return [new \\App\\First(), new \\App\\Second()];";
        check_with_registry(
            &format!("{}{DECLARATIONS}", method("", body)),
            &format!("{}{DECLARATIONS}", method(&tag("\\App\\Extension[]"), body)),
        );
    }

    #[test]
    fn skips_items_sharing_a_parent_class() {
        let source = format!(
            "{}{DECLARATIONS}",
            method("", "return [new \\App\\Third(), new \\App\\Fourth()];")
        );
        check_with_registry(&source, &source);
    }

    #[test]
    fn skips_an_unknown_item_class() {
        let source = format!(
            "{}{DECLARATIONS}",
            method("", "return [new \\App\\First(), new \\Vendor\\Unknown()];")
        );
        check_with_registry(&source, &source);
    }
}
