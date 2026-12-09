//! Documents the item type of a private method's by-reference `array` parameter from the single item the
//! method writes into it: `$names[] = 'John'` makes it `@param string[] $names`.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::arraydoc::{self, TagWrites};
use rustor_base::rule::internal::nodeutil::has_modifier;

/// Adds the `@param` item type of a by-reference array parameter.
#[derive(Default)]
pub struct AddParamArrayTagFromReferenceAssign;

impl Rule for AddParamArrayTagFromReferenceAssign {
    fn name(&self) -> &'static str {
        "add-param-array-tag-from-reference-assign"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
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
                let Some([value]) = assigned.as_deref() else {
                    continue;
                };
                if let Some(item_type) = function.value_type(value) {
                    writes.add(function, "@param", name, format!("{item_type}[]"));
                }
            }
        });
        if writes.is_empty() {
            return false;
        }
        arraydoc::write_tags(context.arena, root, &writes);
        true
    }
}

/// The values written into an item of the variable, `$name[] = value` or `$name[key] = value`, in the body's
/// own scope; `None` when an item is also written another way, e.g. `??=`, `.=`, `++` or a nested item.
fn item_assigns<'t, 'a>(body: &'t [Node<'a>], name: &str) -> Option<Vec<&'t Node<'a>>> {
    let mut values = Vec::new();
    let mut other_write = false;
    arraydoc::scoped_inspect(body, &mut |node| {
        let target = match node {
            Node::ExprAssign(assign) => {
                if let Some(Node::ExprArrayDimFetch(dim_fetch)) = assign.var.as_ref()
                    && arraydoc::variable_name(dim_fetch.var.as_ref()) == name
                    && let Some(expr) = assign.expr.as_ref()
                {
                    values.push(expr);
                    return true;
                }
                assign.var.as_ref()
            }
            Node::ExprAssignReference(node) => node.var.as_ref(),
            Node::ExprAssignBitwiseAnd(node) => node.var.as_ref(),
            Node::ExprAssignBitwiseOr(node) => node.var.as_ref(),
            Node::ExprAssignBitwiseXor(node) => node.var.as_ref(),
            Node::ExprAssignCoalesce(node) => node.var.as_ref(),
            Node::ExprAssignConcat(node) => node.var.as_ref(),
            Node::ExprAssignDiv(node) => node.var.as_ref(),
            Node::ExprAssignMinus(node) => node.var.as_ref(),
            Node::ExprAssignMod(node) => node.var.as_ref(),
            Node::ExprAssignMul(node) => node.var.as_ref(),
            Node::ExprAssignPlus(node) => node.var.as_ref(),
            Node::ExprAssignPow(node) => node.var.as_ref(),
            Node::ExprAssignShiftLeft(node) => node.var.as_ref(),
            Node::ExprAssignShiftRight(node) => node.var.as_ref(),
            Node::ExprPreInc(node) => node.var.as_ref(),
            Node::ExprPreDec(node) => node.var.as_ref(),
            Node::ExprPostInc(node) => node.var.as_ref(),
            Node::ExprPostDec(node) => node.var.as_ref(),
            _ => return true,
        };
        other_write |= writes_item_of(target, name);
        true
    });
    (!other_write).then_some(values)
}

/// Whether the write target is an item of the variable, at any depth: `$name[...]` or `$name[...][...]`.
fn writes_item_of(mut target: Option<&Node<'_>>, name: &str) -> bool {
    while let Some(Node::ExprArrayDimFetch(dim_fetch)) = target {
        target = dim_fetch.var.as_ref();
        if arraydoc::variable_name(target) == name {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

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
    fn skips_a_coalesce_assign_next_to_a_write() {
        let source = method(
            "",
            "private",
            "array &$items",
            "$items['name'] ??= 'John';\n        $items['active'] = true;",
        );
        check(&source, &source);
    }

    #[test]
    fn skips_a_concat_assign_next_to_a_write() {
        let source = method(
            "",
            "private",
            "array &$items",
            "$items['name'] = 'John';\n        $items['name'] .= 'Doe';",
        );
        check(&source, &source);
    }

    #[test]
    fn skips_a_nested_item_write_next_to_a_write() {
        let source = method(
            "",
            "private",
            "array &$items",
            "$items['user']['name'] = 'John';\n        $items['active'] = true;",
        );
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
