//! Adds `@return array<string, mixed>` to a method or function whose only return decodes JSON into an
//! array: `json_decode($json, true)` or Nette's `Json::decode($json, true)`.

use php_parser::ast::Node;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::arraydoc::{self, TagWrites};
use rustor_base::rule::internal::funccall::{is_constant, single_name_part};
use rustor_base::rule::internal::nodeutil::{identifier_name, text};

const DECODED_ARRAY_TYPE: &str = "array<string, mixed>";

/// Documents the array a JSON decode returns.
#[derive(Default)]
pub struct AddReturnArrayTagForJsonDecode;

impl Rule for AddReturnArrayTagForJsonDecode {
    fn name(&self) -> &'static str {
        "add-return-array-tag-for-json-decode"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut writes = TagWrites::default();
        arraydoc::each(root, &mut |function| {
            if !function.allows_array_return() {
                return;
            }
            if !function.only_return_expr().is_some_and(is_json_decode_to_array) {
                return;
            }
            let return_tag = arraydoc::tag_type(function.carrier, "@return", "").unwrap_or_default();
            if arraydoc::is_useful_type(&return_tag) {
                return;
            }
            writes.add(function, "@return", "", DECODED_ARRAY_TYPE.to_string());
        });
        let changed = !writes.is_empty();
        arraydoc::write_tags(context.arena, root, &writes);
        changed
    }
}

fn is_json_decode_to_array(expr: &Node<'_>) -> bool {
    match expr {
        Node::ExprFunctionCall(call) => {
            single_name_part(call.function.as_ref())
                .is_some_and(|name_part| text(name_part.value).eq_ignore_ascii_case("json_decode"))
                && is_true_argument(call.args.as_deref(), "associative", 1)
        }
        Node::ExprStaticCall(call) => {
            call.class
                .as_ref()
                .and_then(arraydoc::class_name)
                .is_some_and(|class_name| class_name.eq_ignore_ascii_case("\\Nette\\Utils\\Json"))
                && identifier_name(call.call.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("decode"))
                && is_true_argument(call.args.as_deref(), "forceArrays", 1)
        }
        _ => false,
    }
}

/// Whether the argument passed by name, or else at the position, is the literal `true`.
fn is_true_argument(arguments: Option<&[Node<'_>]>, name: &str, position: usize) -> bool {
    for (index, argument) in arguments.unwrap_or_default().iter().enumerate() {
        let Node::Argument(typed) = argument else {
            return false;
        };
        if typed.variadic_tkn.is_some() {
            continue;
        }
        let argument_name = identifier_name(typed.name.as_ref());
        if argument_name == Some(name) || (typed.name.is_none() && index == position) {
            return typed.expr.as_ref().is_some_and(|expr| is_constant(expr, "true"));
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    const ADDED_TAG: &str = "/**\n     * @return array<string, mixed>\n     */\n    ";

    fn method(docblock: &str, body: &str) -> String {
        format!(
            "<?php\nfinal class SomeClass\n{{\n    {docblock}public function provide(string $contents): array\n    {{\n        {body}\n    }}\n}}"
        )
    }

    fn check(source: &str, expected: &str) {
        assert_rule(&AddReturnArrayTagForJsonDecode, source, expected);
    }

    #[test]
    fn adds_the_tag_for_json_decode_to_an_array() {
        let body = "return json_decode($contents, true);";
        check(&method("", body), &method(ADDED_TAG, body));
    }

    #[test]
    fn reads_the_named_associative_argument() {
        let body = "return json_decode(associative: true, json: $contents);";
        check(&method("", body), &method(ADDED_TAG, body));
    }

    #[test]
    fn adds_the_tag_for_nette_json_decode() {
        let prefix = "<?php\nuse Nette\\Utils\\Json;\n";
        let body = "return Json::decode($contents, true);";
        check(
            &format!("{prefix}{}", &method("", body)[6..]),
            &format!("{prefix}{}", &method(ADDED_TAG, body)[6..]),
        );
    }

    #[test]
    fn overrides_a_bare_array_tag() {
        let body = "return json_decode($contents, true);";
        check(
            &method("/**\n     * @return array\n     */\n    ", body),
            &method(ADDED_TAG, body),
        );
    }

    #[test]
    fn appends_to_a_docblock_without_a_return_tag() {
        let body = "return json_decode($contents, true);";
        check(
            &method("/**\n     * Decodes.\n     */\n    ", body),
            &method(
                "/**\n     * Decodes.\n     * @return array<string, mixed>\n     */\n    ",
                body,
            ),
        );
    }

    #[test]
    fn skips_an_already_useful_tag() {
        let source = method(
            "/**\n     * @return array<string, array<string, mixed>>\n     */\n    ",
            "return json_decode($contents, true);",
        );
        check(&source, &source);
    }

    #[test]
    fn skips_a_decode_to_objects() {
        let source = method("", "return json_decode($contents, false);");
        check(&source, &source);
    }

    #[test]
    fn skips_a_first_class_callable() {
        let source = method("", "return json_decode(...);");
        check(&source, &source);
    }

    #[test]
    fn skips_a_second_return() {
        let source = method(
            "",
            "if ($contents === '') {\n            return [];\n        }\n        return json_decode($contents, true);",
        );
        check(&source, &source);
    }
}
