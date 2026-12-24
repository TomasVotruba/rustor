//! Documents the key type of an `array` parameter from the keys the body reads or writes it with: only
//! string keys make it `@param array<string, mixed> $data`, only int keys `array<int, mixed>`.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::arraydoc::{self, Function, TagWrites};
use rustor_base::rule::internal::funccall::plain_string;

/// Adds the `@param` key type of an array parameter.
#[derive(Default)]
pub struct AddParamArrayTagFromDimFetch;

impl Rule for AddParamArrayTagFromDimFetch {
    fn name(&self) -> &'static str {
        "add-param-array-tag-from-dim-fetch"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut writes = TagWrites::default();
        arraydoc::each(root, &mut |function| {
            if function.body.is_none() || !has_no_parent_contract(function) {
                return;
            }
            for param in function.params {
                let Node::Parameter(parameter) = param else {
                    continue;
                };
                if parameter.variadic_tkn.is_some() || !parameter.r#type.as_ref().is_some_and(arraydoc::is_array_type) {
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
                // a rebound variable may hold another array by the time it is read
                if function.is_written(name) {
                    continue;
                }
                if let Some(key_type) = key_type(function, name) {
                    writes.add(function, "@param", name, format!("array<{key_type}, mixed>"));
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

/// Whether a method cannot override a parent or interface declaration, whose `@param` the new tag could
/// contradict: it sits in a class that neither extends nor implements anything. A function always passes.
fn has_no_parent_contract(function: &Function<'_, '_>) -> bool {
    if function.method.is_none() {
        return true;
    }
    matches!(function.class, Some(Node::StmtClass(class))
        if class.extends.is_none() && class.implements.as_ref().is_none_or(|implements| implements.is_empty()))
}

/// `string` or `int` when every key the variable is fetched with has that type, and at least one is.
fn key_type(function: &Function<'_, '_>, name: &str) -> Option<String> {
    let mut key_types = Vec::new();
    let mut resolved = true;
    arraydoc::scoped_inspect(function.body.unwrap_or_default(), &mut |node| {
        let Node::ExprArrayDimFetch(dim_fetch) = node else {
            return true;
        };
        if arraydoc::variable_name(dim_fetch.var.as_ref()) != name {
            return true;
        }
        let Some(dim) = dim_fetch.dim.as_ref() else {
            return true;
        };
        if is_numeric_string(dim) {
            resolved = false;
            return true;
        }
        match function.value_type(dim) {
            Some(value_type) => key_types.push(value_type),
            None => resolved = false,
        }
        true
    });
    let first = key_types.first()?;
    if !resolved || key_types.iter().any(|key_type| key_type != first) {
        return None;
    }
    matches!(first.as_str(), "string" | "int").then(|| first.clone())
}

/// Whether a key is a string literal PHP casts to an int key, so its string type would not hold.
fn is_numeric_string(key: &Node<'_>) -> bool {
    plain_string(key).is_some_and(|text| !text.is_empty() && text.parse::<i64>().is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    const STRING_KEYS_BODY: &str = "$item = $data['key'];\n        $anotherItem = $data['another_key'];";

    fn tag(content: &str) -> String {
        format!("/**\n     * @param {content}\n     */\n    ")
    }

    fn method(class_suffix: &str, docblock: &str, params: &str, body: &str) -> String {
        format!(
            "<?php\nfinal class SomeClass{class_suffix}\n{{\n    {docblock}public function process({params}): void\n    {{\n        {body}\n    }}\n}}"
        )
    }

    fn check(source: &str, expected: &str) {
        assert_rule(&AddParamArrayTagFromDimFetch, source, expected);
    }

    #[test]
    fn adds_string_keys() {
        check(
            &method("", "", "array $data", STRING_KEYS_BODY),
            &method("", &tag("array<string, mixed> $data"), "array $data", STRING_KEYS_BODY),
        );
    }

    #[test]
    fn adds_int_keys() {
        let body = "$item = $data[55];\n        $anotherItem = $data[132];";
        check(
            &method("", "", "array $data", body),
            &method("", &tag("array<int, mixed> $data"), "array $data", body),
        );
    }

    #[test]
    fn overrides_a_bare_array_tag() {
        check(
            &method("", &tag("array $data"), "array $data", STRING_KEYS_BODY),
            &method("", &tag("array<string, mixed> $data"), "array $data", STRING_KEYS_BODY),
        );
    }

    #[test]
    fn reads_a_typed_key_parameter() {
        let body = "$item = $data[$key];";
        check(
            &method("", "", "array $data, string $key", body),
            &method("", &tag("array<string, mixed> $data"), "array $data, string $key", body),
        );
    }

    #[test]
    fn adds_the_tag_to_a_function() {
        check(
            "<?php\nfunction process(array $data): void\n{\n    $item = $data['key'];\n}",
            "<?php\n/**\n * @param array<string, mixed> $data\n */\nfunction process(array $data): void\n{\n    $item = $data['key'];\n}",
        );
    }

    #[test]
    fn keeps_the_param_columns_aligned() {
        let params = "Mailer $mailer, array $config";
        let body = "$host = $config['host'];";
        check(
            &method(
                "",
                "/**\n     * @param Mailer $mailer Mailer instance\n     * @param array  $config Configuration\n     */\n    ",
                params,
                body,
            ),
            &method(
                "",
                "/**\n     * @param Mailer               $mailer Mailer instance\n     * @param array<string, mixed> $config Configuration\n     */\n    ",
                params,
                body,
            ),
        );
    }

    #[test]
    fn skips_a_multi_line_array_shape_tag() {
        let docblock = "/**\n     * @param  array{\n     *     key?:         string,\n     *     another_key?: int,\n     * }  $data\n     *\n     * @throws Exception\n     */\n    ";
        let source = method("", docblock, "array $data", STRING_KEYS_BODY);
        check(&source, &source);
    }

    #[test]
    fn skips_a_key_of_mixed_type() {
        let source = method("", "", "array $data, int|string $key", "$item = $data[$key];");
        check(&source, &source);
    }

    #[test]
    fn skips_string_and_int_keys_together() {
        let source = method(
            "",
            "",
            "array $data",
            "$item = $data['key'];\n        $anotherItem = $data[1];",
        );
        check(&source, &source);
    }

    #[test]
    fn skips_a_numeric_string_key() {
        let source = method("", "", "array $data", "$item = $data['5'];");
        check(&source, &source);
    }

    #[test]
    fn skips_appends_only() {
        let source = method("", "", "array $data", "$data[] = '111';");
        check(&source, &source);
    }

    #[test]
    fn skips_a_method_that_may_implement_a_contract() {
        let source = method(" implements SomeContract", "", "array $data", STRING_KEYS_BODY);
        check(&source, &source);
    }

    #[test]
    fn skips_a_rebound_parameter() {
        let source = method("", "", "array $data", "$data = [];\n        $item = $data['key'];");
        check(&source, &source);
    }
}
