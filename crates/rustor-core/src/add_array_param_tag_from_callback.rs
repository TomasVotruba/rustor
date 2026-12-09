//! Adds a `@param T[]` tag to an `array` parameter handed to `array_walk()`, `array_map()`, `usort()` or
//! `array_filter()` together with a closure whose item parameter is typed. Several such calls union their
//! item types; a documented, rebound, defaulted or variadic parameter is left alone, and so is an
//! `array_filter()` given a mode, whose callback may receive keys. A method marked `@inheritdoc` is skipped,
//! as its parameter types come from the parent contract.

use std::collections::{HashMap, HashSet};

use php_parser::ast::Node;
use php_parser::visitor::nsresolver::resolved_name;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::arraydoc::{self, Function, TagWrites, variable_name};
use rustor_base::rule::internal::docblock;
use rustor_base::rule::internal::methodreturn::type_text;
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::inspect;

/// Positions of the array and the callback argument of a callback function.
fn argument_positions(function_name: &str) -> Option<(usize, usize)> {
    match function_name {
        "array_walk" | "usort" | "array_filter" => Some((0, 1)),
        "array_map" => Some((1, 0)),
        _ => None,
    }
}

fn scalar_type(name: &str) -> Option<&'static str> {
    match name {
        "int" => Some("int"),
        "float" => Some("float"),
        "string" => Some("string"),
        "bool" => Some("bool"),
        "array" => Some("mixed[]"),
        _ => None,
    }
}

/// Documents array parameters from the typed callbacks they are handed to.
#[derive(Default)]
pub struct AddArrayParamTagFromCallback;

impl AddArrayParamTagFromCallback {
    pub fn new() -> Self {
        AddArrayParamTagFromCallback
    }
}

impl Rule for AddArrayParamTagFromCallback {
    fn name(&self) -> &'static str {
        "add-array-param-tag-from-callback"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut writes = TagWrites::default();
        arraydoc::each(root, &mut |function| add_param_tags(function, &mut writes));
        let changed = !writes.is_empty();
        arraydoc::write_tags(context.arena, root, &writes);
        changed
    }
}

fn add_param_tags(function: &Function<'_, '_>, writes: &mut TagWrites) {
    let Some(body) = function.body else {
        return;
    };
    if function.carrier.is_none() || inherits_doc(function) {
        return;
    }
    let candidates = undocumented_array_params(function);
    if candidates.is_empty() {
        return;
    }

    let mut order: Vec<&str> = Vec::new();
    let mut item_types: HashMap<&str, Vec<String>> = HashMap::new();
    for statement in body {
        inspect(statement, &mut |node| match node {
            Node::ExprClosure(_) | Node::StmtFunction(_) | Node::StmtClass(_) => false,
            Node::ExprFunctionCall(_) => {
                if let Some((name, item_type)) = callback_item_type(node, &candidates) {
                    let types = item_types.entry(name).or_insert_with(|| {
                        order.push(name);
                        Vec::new()
                    });
                    if !types.contains(&item_type) {
                        types.push(item_type);
                    }
                }
                true
            }
            _ => true,
        });
    }

    for name in order {
        writes.add(function, "@param", name, union_of_arrays(&item_types[name]));
    }
}

/// The docblock defers to the parent contract with `@inheritdoc` or `{@inheritdoc}`.
fn inherits_doc(function: &Function<'_, '_>) -> bool {
    docblock::doc_comment(function.carrier)
        .is_some_and(|(_, comment)| comment.to_ascii_lowercase().contains("@inheritdoc"))
}

/// The plain `array` parameters that carry no `@param` tag and are never rebound in the body.
fn undocumented_array_params<'a>(function: &Function<'_, 'a>) -> HashSet<&'a str> {
    let mut documented = HashSet::new();
    if let Some((_, comment)) = docblock::doc_comment(function.carrier) {
        for line in comment.split('\n') {
            if let Some(tag) = docblock::parse_tag_line(line)
                && tag.name == "@param"
            {
                documented.insert(tag.variable_name().to_string());
            }
        }
    }

    let mut candidates = HashSet::new();
    for param in function.params {
        let Node::Parameter(parameter) = param else {
            continue;
        };
        if parameter.variadic_tkn.is_some() || parameter.default_value.is_some() {
            continue;
        }
        if !identifier_name(parameter.r#type.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("array")) {
            continue;
        }
        let name = variable_name(parameter.var.as_ref());
        if name.is_empty() || documented.contains(name) || function.is_written(name) {
            continue;
        }
        candidates.insert(name);
    }
    candidates
}

/// The candidate parameter a native callback function call hands its array, with the item type the
/// callback gives it.
fn callback_item_type<'a>(node: &Node<'a>, candidates: &HashSet<&'a str>) -> Option<(&'a str, String)> {
    let Node::ExprFunctionCall(call) = node else {
        return None;
    };
    let function_name = function_name(call.function.as_ref()?)?;
    let (array_position, callback_position) = argument_positions(&function_name)?;
    let args = call.args.as_deref().unwrap_or_default();
    if args.len() < 2 || (function_name == "array_filter" && args.len() > 2) {
        return None;
    }

    let name = variable_name(Some(argument(args, "array", array_position)?));
    let name = *candidates.get(name)?;
    let callback_params = match argument(args, "callback", callback_position)? {
        Node::ExprClosure(callback) => callback.params.as_deref(),
        Node::ExprArrowFunction(callback) => callback.params.as_deref(),
        _ => return None,
    }
    .unwrap_or_default();
    if callback_params.is_empty() || callback_params.len() > 2 {
        return None;
    }

    let mut item_type = String::new();
    let mut first_text = None;
    for (index, param) in callback_params.iter().enumerate() {
        let Node::Parameter(parameter) = param else {
            return None;
        };
        let parameter_type = parameter.r#type.as_ref()?;
        let text = type_text(parameter_type)?;
        if index == 0 {
            item_type = doc_type(parameter_type)?;
            first_text = Some(text);
            continue;
        }
        if first_text.as_deref() != Some(text.as_str()) {
            return None;
        }
    }
    Some((name, item_type))
}

/// A callback parameter type as Rector documents it: a scalar by name, a class fully qualified.
fn doc_type(type_node: &Node<'_>) -> Option<String> {
    if let Some(type_name) = identifier_name(Some(type_node)) {
        return scalar_type(&type_name.to_lowercase()).map(str::to_string);
    }
    if !matches!(type_node, Node::Name(_) | Node::NameFullyQualified(_)) {
        return None;
    }
    if let Some(text) = type_text(type_node) {
        let lowered = text.to_lowercase();
        if let Some(scalar) = scalar_type(&lowered) {
            return Some(scalar.to_string());
        }
        if matches!(
            lowered.as_str(),
            "self"
                | "static"
                | "parent"
                | "mixed"
                | "iterable"
                | "callable"
                | "object"
                | "null"
                | "void"
                | "never"
                | "false"
                | "true"
        ) {
            return None;
        }
    }
    let resolved = resolved_name(type_node).unwrap_or_default();
    let resolved = resolved.strip_prefix('\\').unwrap_or(resolved);
    (!resolved.is_empty()).then(|| format!("\\{resolved}"))
}

/// `T[]` per item type, arrays first, then by name.
fn union_of_arrays(item_types: &[String]) -> String {
    let mut sorted = item_types.to_vec();
    sorted.sort_by_key(|item_type| sort_key(item_type));
    sorted
        .iter()
        .map(|item_type| format!("{item_type}[]"))
        .collect::<Vec<_>>()
        .join("|")
}

fn sort_key(item_type: &str) -> String {
    if item_type.ends_with("[]") {
        return "array".to_string();
    }
    item_type.strip_prefix('\\').unwrap_or(item_type).to_lowercase()
}

/// A call argument by its name or, unnamed, by its position.
fn argument<'t, 'a>(args: &'t [Node<'a>], name: &str, position: usize) -> Option<&'t Node<'a>> {
    for (index, arg) in args.iter().enumerate() {
        let Node::Argument(arg) = arg else {
            return None;
        };
        if arg.variadic_tkn.is_some() || arg.placeholder_tkn.is_some() {
            continue;
        }
        if arg.name.is_some() {
            if identifier_name(arg.name.as_ref()) == Some(name) {
                return arg.expr.as_ref();
            }
            continue;
        }
        if index == position {
            return arg.expr.as_ref();
        }
    }
    None
}

fn function_name(node: &Node<'_>) -> Option<String> {
    let text = type_text(node)?;
    if !matches!(node, Node::Name(_) | Node::NameFullyQualified(_)) {
        return None;
    }
    let text = text.strip_prefix('\\').unwrap_or(&text);
    (!text.contains('\\')).then(|| text.to_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn method(docblock: &str, params: &str, body: &str) -> String {
        format!(
            "<?php\nuse stdClass;\n\nfinal class SomeClass\n{{\n    {docblock}public function process({params}): void\n    {{\n        {body}\n    }}\n}}"
        )
    }

    fn check(source: &str, expected: &str) {
        assert_rule(&AddArrayParamTagFromCallback::new(), source, expected);
    }

    #[test]
    fn adds_a_class_item_type_from_array_walk() {
        let body = "array_walk($items, function (stdClass $item) {\n            echo $item->value;\n        });";
        check(
            &method("", "array $items", body),
            &method(
                "/**\n     * @param \\stdClass[] $items\n     */\n    ",
                "array $items",
                body,
            ),
        );
    }

    #[test]
    fn reads_array_map_with_the_callback_first() {
        let body = "array_map(fn (stdClass $item): string => $item->value, $items);";
        check(
            &method("", "array $items", body),
            &method(
                "/**\n     * @param \\stdClass[] $items\n     */\n    ",
                "array $items",
                body,
            ),
        );
    }

    #[test]
    fn reads_named_arguments() {
        let body = "array_walk(callback: function (stdClass $item) {\n        }, array: $items);";
        check(
            &method("", "array $items", body),
            &method(
                "/**\n     * @param \\stdClass[] $items\n     */\n    ",
                "array $items",
                body,
            ),
        );
    }

    #[test]
    fn reads_a_usort_comparator_with_two_alike_parameters() {
        let body =
            "usort($classes, function (stdClass $first, stdClass $second): int {\n            return 1;\n        });";
        check(
            &method("", "array $classes", body),
            &method(
                "/**\n     * @param \\stdClass[] $classes\n     */\n    ",
                "array $classes",
                body,
            ),
        );
    }

    #[test]
    fn unions_the_item_types_of_several_calls_sorted() {
        let body = "if (rand(0, 1)) {
            array_filter($items, fn (string $value): bool => $value === 'a');
            return;
        }
        array_walk($items, function (stdClass $item) {
        });";
        check(
            &method("", "array $items", body),
            &method(
                "/**\n     * @param \\stdClass[]|string[] $items\n     */\n    ",
                "array $items",
                body,
            ),
        );
    }

    #[test]
    fn appends_to_an_existing_docblock() {
        let body = "array_walk($items, fn (int $item) => $item);";
        check(
            &method("/**\n     * Process the items.\n     */\n    ", "array $items", body),
            &method(
                "/**\n     * Process the items.\n     * @param int[] $items\n     */\n    ",
                "array $items",
                body,
            ),
        );
    }

    #[test]
    fn skips_a_documented_parameter() {
        let source = method(
            "/**\n     * @param stdClass[] $items\n     */\n    ",
            "array $items",
            "array_walk($items, function (stdClass $item) {\n        });",
        );
        check(&source, &source);
    }

    #[test]
    fn skips_an_inheritdoc_method() {
        let source = method(
            "/**\n     * @inheritdoc\n     */\n    ",
            "array $items",
            "array_map(fn (stdClass $item) => $item->value, $items);",
        );
        check(&source, &source);
    }

    #[test]
    fn skips_an_inline_inheritdoc_method() {
        let source = method(
            "/**\n     * {@inheritDoc}\n     */\n    ",
            "array $items",
            "array_walk($items, function (stdClass $item) {\n        });",
        );
        check(&source, &source);
    }

    #[test]
    fn skips_an_untyped_callable() {
        let source = method("", "array $items, $callable", "array_walk($items, $callable);");
        check(&source, &source);
    }

    #[test]
    fn skips_a_first_class_callable() {
        let source = method("", "array $items", "array_walk(...);");
        check(&source, &source);
    }

    #[test]
    fn skips_a_reassigned_parameter() {
        let source = method(
            "",
            "array $items",
            "$items = new stdClass;\n        array_walk($items, function (stdClass $item) {\n        });",
        );
        check(&source, &source);
    }

    #[test]
    fn skips_differently_typed_callback_parameters() {
        let source = method(
            "",
            "array $items",
            "array_walk($items, function (int $item, string $key) {\n        });",
        );
        check(&source, &source);
    }

    #[test]
    fn skips_array_filter_with_a_mode() {
        let source = method(
            "",
            "array $items",
            "array_filter($items, fn (string $key) => $key !== '', ARRAY_FILTER_USE_KEY);",
        );
        check(&source, &source);
    }
}
