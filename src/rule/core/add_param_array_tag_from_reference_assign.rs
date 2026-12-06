//! Documents the item type of a private method's by-reference `array` parameter from the single item the
//! method writes into it: `$names[] = 'John'` makes it `@param string[] $names`.

use php_parser::ast::Node;

use crate::rector::{FileContext, Rule};
use crate::rule::internal::arraydoc::{self, TagWrites};
use crate::rule::internal::nodeutil::has_modifier;

/// Adds the `@param` item type of a by-reference array parameter.
#[derive(Default)]
pub struct AddParamArrayTagFromReferenceAssign;

impl Rule for AddParamArrayTagFromReferenceAssign {
    fn name(&self) -> &'static str {
        "add-param-array-tag-from-reference-assign"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) {
        let mut writes = TagWrites::default();
        arraydoc::each(root, &mut |function| {
            // a by-reference parameter type is invariant, so narrowing it breaks callers that only a private
            // method keeps in sight
            let (Some(method), Some(body)) = (function.method, function.body) else {
                return;
            };
            if !has_modifier(method, "private") {
                return;
            }
            for param in function.params {
                let Node::Parameter(parameter) = param else {
                    continue;
                };
                if parameter.ampersand_tkn.is_none()
                    || parameter.variadic_tkn.is_some()
                    || !parameter.r#type.as_ref().is_some_and(arraydoc::is_array_type)
                {
                    continue;
                }
                let name = arraydoc::variable_name(parameter.var.as_ref());
                if name.is_empty() {
                    continue;
                }
                let param_tag = arraydoc::tag_type(function.carrier, "@param", name).unwrap_or_default();
                if arraydoc::is_useful_type(&param_tag) {
                    continue;
                }

                let assigned = item_assigns(body, name);
                let [value] = assigned.as_slice() else {
                    continue;
                };
                if let Some(item_type) = function.value_type(value) {
                    writes.add(function, "@param", name, format!("{item_type}[]"));
                }
            }
        });
        arraydoc::write_tags(context.arena, root, &writes);
    }
}

/// The values written into an item of the variable, `$name[] = value` or `$name[key] = value`, in the body's
/// own scope.
fn item_assigns<'t, 'a>(body: &'t [Node<'a>], name: &str) -> Vec<&'t Node<'a>> {
    let mut values = Vec::new();
    arraydoc::scoped_inspect(body, &mut |node| {
        if let Node::ExprAssign(assign) = node
            && let Some(Node::ExprArrayDimFetch(dim_fetch)) = assign.var.as_ref()
            && arraydoc::variable_name(dim_fetch.var.as_ref()) == name
            && let Some(expr) = assign.expr.as_ref()
        {
            values.push(expr);
        }
        true
    });
    values
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::assert_rule;

    fn tag(content: &str) -> String {
        format!("/**\n     * @param {content}\n     */\n    ")
    }

    fn method(docblock: &str, visibility: &str, params: &str, body: &str) -> String {
        format!(
            "<?php\nfinal class SomeClass\n{{\n    {docblock}{visibility} function run({params}): void\n    {{\n        {body}\n    }}\n}}"
        )
    }

    fn check(source: &str, expected: &str) {
        assert_rule(&AddParamArrayTagFromReferenceAssign, source, expected);
    }

    #[test]
    fn adds_the_item_type_of_a_string_append() {
        check(
            &method("", "private", "array &$items", "$items[] = 'John';"),
            &method(
                &tag("string[] $items"),
                "private",
                "array &$items",
                "$items[] = 'John';",
            ),
        );
    }

    #[test]
    fn overrides_a_bare_array_tag() {
        check(
            &method(&tag("array $items"), "private", "array &$items", "$items[] = 'John';"),
            &method(
                &tag("string[] $items"),
                "private",
                "array &$items",
                "$items[] = 'John';",
            ),
        );
    }

    #[test]
    fn resolves_a_new_object_to_its_fully_qualified_class() {
        let prefix = "<?php\nnamespace App;\nuse Other\\Item;\n";
        check(
            &format!(
                "{prefix}{}",
                &method("", "private", "array &$items", "$items[] = new Item();")[6..]
            ),
            &format!(
                "{prefix}{}",
                &method(
                    &tag("\\Other\\Item[] $items"),
                    "private",
                    "array &$items",
                    "$items[] = new Item();"
                )[6..]
            ),
        );
    }

    #[test]
    fn reads_a_typed_parameter() {
        check(
            &method("", "private", "array &$items, int $count", "$items['count'] = $count;"),
            &method(
                &tag("int[] $items"),
                "private",
                "array &$items, int $count",
                "$items['count'] = $count;",
            ),
        );
    }

    #[test]
    fn skips_a_non_private_method() {
        let source = method("", "protected", "array &$items", "$items[] = 'John';");
        check(&source, &source);
    }

    #[test]
    fn skips_a_parameter_passed_by_value() {
        let source = method("", "private", "array $items", "$items[] = 'John';");
        check(&source, &source);
    }

    #[test]
    fn skips_several_writes() {
        let source = method(
            "",
            "private",
            "array &$items",
            "$items[] = 'John';\n        $items[] = 1000;",
        );
        check(&source, &source);
    }

    #[test]
    fn skips_a_nested_item_write() {
        let source = method("", "private", "array &$items", "$items[][] = 'John';");
        check(&source, &source);
    }

    #[test]
    fn skips_an_unknown_value() {
        let source = method(
            &tag("mixed[] $items"),
            "private",
            "array &$items, $node",
            "$items[] = $node['user'];",
        );
        check(&source, &source);
    }

    #[test]
    fn skips_a_useful_tag() {
        let source = method(
            &tag("list<string> $items"),
            "private",
            "array &$items",
            "$items[] = 'John';",
        );
        check(&source, &source);
    }
}
