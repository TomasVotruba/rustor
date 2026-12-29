//! Adds a nullable return type to a method whose returns mix `null` with
//! values of one other type: a number, string or array literal, a bool
//! expression, or an expression whose native type is proven, like a typed
//! parameter, a local kept at one type, a native function call, a replacing
//! call on a string or an array subject, or a local only ever written through
//! `$local[...] = ...`, an array, or objects the flow pass proves of one class,
//! `static` or `object`. On PHP 8.2+,
//! `null` next to only `false` gives `?false`. Requires PHP 7.1+.
//!
//! A public or protected method is held back when its hierarchy cannot be
//! proven; as in Rector, an override in a subclass holds nothing back.

use std::sync::Arc;

use std::cell::OnceCell;
use std::collections::HashMap;

use php_parser::ast::{Node, StmtClassMethod, StmtReturn};
use php_parser::version::Version;
use php_parser::visitor::walk::walk;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::boolexpr;
use rustor_base::rule::internal::classscope::has_final_modifier;
use rustor_base::rule::internal::docclass::ClassHierarchy;
use rustor_base::rule::internal::flow::{Atom, Kind, TypeMap};
use rustor_base::rule::internal::funccall::is_constant;
use rustor_base::rule::internal::infer;
use rustor_base::rule::internal::methodreturn;
use rustor_base::rule::internal::nativefunction;
use rustor_base::rule::internal::nodeutil::{identifier_name, is_return_type_forbidden};
use rustor_base::rule::internal::nodewalk::inspect;
use rustor_base::rule::internal::replacecall::returned_replacement_types;
use rustor_base::rule::internal::scope;
use rustor_base::rule::internal::variablescope::{count_variable, has_hidden_access};

use crate::add_closure_return_type::{VarTagged, proven_scalar, reads_var_tagged, var_tagged_variables};

/// Types methods returning null or one other syntax-fixed type.
#[derive(Default)]
pub struct AddMethodNullableReturnType {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
}

impl AddMethodNullableReturnType {
    /// Resolves the hierarchy against project-wide data, so a parent declared
    /// in another file is read.
    pub fn with_registry(php_version: Option<Version>, class_registry: Option<Arc<Registry>>) -> Self {
        AddMethodNullableReturnType {
            php_version,
            class_registry,
        }
    }
}

impl Rule for AddMethodNullableReturnType {
    fn name(&self) -> &'static str {
        "add-method-nullable-return-type"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["null"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 1)))
        {
            return false;
        }
        let false_type_allowed = self
            .php_version
            .is_none_or(|version| !version.less(&Version::new(8, 2)));
        let built;
        let class_registry = match &self.class_registry {
            Some(class_registry) => class_registry.as_ref(),
            None => {
                built = methodreturn::file_registry(root);
                &built
            }
        };
        let mut types = HashMap::new();
        {
            let is_typable = methodreturn::overridable_gate(root, class_registry);
            let signatures = class_registry.signatures();
            let flow = context.types(root, signatures);
            let var_tagged = var_tagged_variables(root);
            // `?string` of a `preg_*()` call joins the null returns
            let replacements: HashMap<usize, &'static str> =
                returned_replacement_types(root, context, signatures, Some(&flow))
                    .into_iter()
                    .filter_map(|(address, type_name)| {
                        let type_name = type_name.strip_prefix('?').unwrap_or(type_name);
                        (!type_name.contains('|')).then_some((address, type_name))
                    })
                    .collect();
            let inferred = OnceCell::new();
            let own_classes = own_classes(root);
            inspect(root, &mut |node| {
                let Node::StmtClassMethod(method) = node else {
                    return true;
                };
                let Some(body) = &method.stmt else {
                    return true;
                };
                if method.return_type.is_some()
                    || is_return_type_forbidden(method)
                    || !is_typable(method)
                    || methodreturn::contains_yield(body)
                {
                    return true;
                }
                let returns = methodreturn::collect_returns(body);
                if returns.is_empty() || !methodreturn::always_returns(body) {
                    return true;
                }
                let type_name = resolve_nullable(&returns, false_type_allowed, &flow, &|expr| {
                    replacements
                        .get(&std::ptr::from_ref(expr).addr())
                        .copied()
                        .or_else(|| {
                            dim_written_array(expr, body, method.params.as_deref().unwrap_or_default())
                                .then_some("array")
                        })
                        .or_else(|| proven_scalar(expr, &flow, &var_tagged))
                        .or_else(|| short_ternary_scalar(expr, &flow, &var_tagged))
                })
                .or_else(|| nullable_array(&returns, &flow))
                .or_else(|| {
                    let inferred = inferred
                        .get_or_init(|| infer::returned_members(root, context, Some(class_registry), signatures));
                    let own_class = own_classes.get(&std::ptr::from_ref(&**method));
                    nullable_object(&returns, inferred, own_class, self.php_version.as_ref())
                });
                if let Some(type_name) = type_name {
                    types.insert(std::ptr::from_ref(node.attributes()) as usize, type_name);
                }
                true
            });
        }
        if types.is_empty() {
            return false;
        }
        methodreturn::add_types(context.arena, root, &types);
        true
    }
}

/// `?array` when the flow pass proves every return an array, null or either, and both come back.
fn nullable_array(returns: &[&StmtReturn<'_>], flow: &TypeMap) -> Option<String> {
    let mut has_null = false;
    let mut has_array = false;
    for return_node in returns {
        let expr = return_node.expr.as_ref()?;
        if is_constant(expr, "null") {
            has_null = true;
            continue;
        }
        let known = flow.get_defined(expr)?;
        if !known.atoms().iter().all(|atom| atom.is_array() || *atom == Atom::Null) {
            return None;
        }
        has_null |= known.atoms().contains(&Atom::Null);
        has_array |= known.atoms().iter().any(Atom::is_array);
    }
    (has_null && has_array).then(|| "?array".to_string())
}

/// Requires at least one `null` return and every other return to share one
/// type.
fn resolve_nullable(
    returns: &[&StmtReturn<'_>],
    false_type_allowed: bool,
    natives: &TypeMap,
    otherwise: &dyn Fn(&Node<'_>) -> Option<&'static str>,
) -> Option<String> {
    let mut has_null = false;
    let mut only_false = true;
    let mut type_name: Option<&str> = None;
    for return_node in returns {
        let mut expr = return_node.expr.as_ref()?;
        if is_constant(expr, "null") {
            has_null = true;
            continue;
        }
        // `$condition ? $value : null` returns either
        if let Node::ExprTernary(ternary) = expr
            && let (Some(if_true), Some(if_false)) = (&ternary.if_true, &ternary.if_false)
        {
            if is_constant(if_false, "null") {
                has_null = true;
                expr = if_true;
            } else if is_constant(if_true, "null") {
                has_null = true;
                expr = if_false;
            }
            // left to the union rule, which reads the branch by its native `string|false`
            if nativefunction::is_json_encode_throwing(expr) {
                return None;
            }
        } else if nativefunction::is_json_encode_throwing(expr) {
            if type_name.is_some_and(|type_name| type_name != "string") {
                return None;
            }
            type_name = Some("string");
            only_false = false;
            continue;
        }
        let return_type = classify(expr)
            .or_else(|| kind_name(natives.kind(expr)))
            .or_else(|| otherwise(expr))?;
        has_null |= is_null_short_ternary(expr);
        if type_name.is_some_and(|type_name| type_name != return_type) {
            return None;
        }
        type_name = Some(return_type);
        only_false = only_false && boolexpr::is_false(expr);
    }
    let type_name = type_name.filter(|_| has_null)?;
    if only_false && false_type_allowed {
        return Some("?false".to_string());
    }
    Some(format!("?{type_name}"))
}

/// Whether the expression is `$value ?: null` or `$value ?? null`.
fn is_null_short_ternary(expr: &Node<'_>) -> bool {
    let fallback = match expr {
        Node::ExprTernary(ternary) if ternary.if_true.is_none() => &ternary.if_false,
        Node::ExprBinaryCoalesce(coalesce) => &coalesce.right,
        _ => return false,
    };
    fallback.as_ref().is_some_and(|other| is_constant(other, "null"))
}

/// The one scalar or array type `$value ?: null` or `$value ?? null` holds besides null, as the flow pass proves it.
fn short_ternary_scalar(expr: &Node<'_>, flow: &TypeMap, var_tagged: &VarTagged) -> Option<&'static str> {
    if !is_null_short_ternary(expr) || reads_var_tagged(expr, var_tagged) {
        return None;
    }
    let known = flow.get_defined(expr)?.without_null().base().members();
    let [member] = &known[..] else {
        return None;
    };
    ["string", "int", "float", "array"]
        .into_iter()
        .find(|scalar| scalar == member)
}

/// The name of the class around each method and whether it can be extended, by method address; a trait and an
/// anonymous class have none.
fn own_classes<'a>(root: &Node<'a>) -> HashMap<*const StmtClassMethod<'a>, (String, bool)> {
    let mut classes = HashMap::new();
    scope::walk(root, &mut |node, scope| {
        if let Node::StmtClassMethod(method) = node
            && let Some(Node::StmtClass(class)) = scope.class_like
            && class.name.is_some()
        {
            let open = !has_final_modifier(class);
            classes.insert(std::ptr::from_ref(&**method), (scope.class_name.clone(), open));
        }
    });
    classes
}

/// `?T` for returns the flow pass proves hold null or objects of one class, `static` or `object`, as Rector maps
/// the union of their native types. The class itself is left out: Rector writes it `self` or by name.
fn nullable_object(
    returns: &[&StmtReturn<'_>],
    inferred: &HashMap<usize, infer::Members>,
    own_class: Option<&(String, bool)>,
    php_version: Option<&Version>,
) -> Option<String> {
    let mut members = infer::Members::new();
    for return_node in returns {
        let expr = return_node.expr.as_ref()?;
        if is_constant(expr, "null") {
            members.push("null".to_string());
        } else {
            members.extend(inferred.get(&std::ptr::from_ref(expr).addr())?.iter().cloned());
        }
    }
    let type_name = infer::single_type(&members, php_version)?;
    let single = type_name.strip_prefix('?')?;
    let is_object = match single.strip_prefix('\\') {
        Some(class_name) => own_class.is_none_or(|(own, _)| !class_name.eq_ignore_ascii_case(own)),
        // `static` of an open class; Rector writes the one of a final class `self`
        None => single == "object" || (single == "static" && own_class.is_some_and(|(_, open)| *open)),
    };
    is_object.then_some(type_name)
}

/// The type an expression's syntax fixes.
fn classify(expr: &Node<'_>) -> Option<&'static str> {
    match expr {
        Node::ScalarLnumber(_) => Some("int"),
        Node::ScalarDnumber(_) => Some("float"),
        Node::ScalarString(_) | Node::ScalarEncapsed(_) | Node::ScalarHeredoc(_) => Some("string"),
        Node::ExprArray(_) => Some("array"),
        _ => boolexpr::is_bool(expr).then_some("bool"),
    }
}

/// Whether expr is a local that is not a parameter and every other mention of
/// it in the body is a `$local[...] = ...` write or a `return $local;`, so it
/// holds an array whenever it is returned.
fn dim_written_array(expr: &Node<'_>, body: &Node<'_>, parameters: &[Node<'_>]) -> bool {
    let Node::ExprVariable(variable) = expr else {
        return false;
    };
    let Some(name) = identifier_name(variable.name.as_ref()) else {
        return false;
    };
    let is_parameter = parameters.iter().any(|parameter| {
        matches!(parameter, Node::Parameter(parameter)
            if matches!(&parameter.var, Some(Node::ExprVariable(variable))
                if identifier_name(variable.name.as_ref()) == Some(name)))
    });
    if is_parameter || name == "$this" || has_hidden_access(body) {
        return false;
    }
    let mut known = 0;
    let mut writes = 0;
    walk(body, &mut |node| match node {
        Node::ExprAssign(assign) => {
            let mut target = assign.var.as_ref();
            let mut through_dim = false;
            while let Some(Node::ExprArrayDimFetch(fetch)) = target {
                target = fetch.var.as_ref();
                through_dim = true;
            }
            if through_dim
                && let Some(Node::ExprVariable(variable)) = target
                && identifier_name(variable.name.as_ref()) == Some(name)
            {
                writes += 1;
            }
        }
        Node::StmtReturn(return_node) => {
            if let Some(Node::ExprVariable(variable)) = &return_node.expr
                && identifier_name(variable.name.as_ref()) == Some(name)
            {
                known += 1;
            }
        }
        _ => {}
    });
    writes > 0 && count_variable(body, name) == writes + known
}

/// The type name of a proven native kind; an object has no single name.
fn kind_name(kind: Kind) -> Option<&'static str> {
    match kind {
        Kind::Bool => Some("bool"),
        Kind::Int => Some("int"),
        Kind::Float => Some("float"),
        Kind::Array => Some("array"),
        Kind::String => Some("string"),
        Kind::Object | Kind::Unknown => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn method(visibility: &str, params: &str, return_type: &str, body: &str) -> String {
        format!(
            "<?php\nclass Repository\n{{\n    {visibility}function handle({params}){return_type}\n    {{\n        {body}\n    }}\n}}"
        )
    }

    fn check(source: &str, expected: &str, php_version: Option<Version>) {
        assert_rule(
            &AddMethodNullableReturnType::with_registry(php_version, None),
            source,
            expected,
        );
    }

    #[test]
    fn types_a_call_on_an_item_of_the_array_a_built_in_method_returns() {
        let body = "$attributes = (new \\ReflectionClass($target))->getAttributes($name);\n        if (count($attributes) > 0) {\n            return $attributes[0]->newInstance();\n        }\n        foreach ((new \\ReflectionClass($target))->getTraits() as $trait) {\n            return $trait->newInstance();\n        }\n        return null;";
        let source = method("public ", "$target, string $name", "", body);
        let mut registry = Registry::new();
        rustor_base::testing::with_root(&source, |_, root| registry.collect(root));
        registry.set_signatures(Arc::new(rustor_base::classsignature::Collector::new()));
        assert_rule(
            &AddMethodNullableReturnType::with_registry(None, Some(Arc::new(registry))),
            &source,
            &method("public ", "$target, string $name", ": ?object", body),
        );
    }

    #[test]
    fn types_arrays_of_any_kind_next_to_null() {
        let method = |return_type: &str, body: &str| {
            format!(
                "<?php\nfinal class Schedule\n{{\n    public function expand($field){return_type}\n    {{\n        {body}\n    }}\n}}"
            )
        };
        let bodies = [
            "if ($field === '*') {\n            return range(1, 5);\n        }\n        if ($field === '') {\n            return null;\n        }\n        $values = array_values(array_unique(explode(',', $field)));\n        sort($values);\n        return $values;",
            "return match (true) {\n            $field === 1 => [1, 'one'],\n            $field === 2 => [2, 'two'],\n            default => null,\n        };",
        ];
        for body in bodies {
            check(&method("", body), &method(": ?array", body), None);
        }
        let unknown = method(
            "",
            "if ($field) {\n            return null;\n        }\n        return $field;",
        );
        check(&unknown, &unknown, None);
    }

    #[test]
    fn types_a_return_only_the_flow_pass_proves() {
        // a local passed to a call that takes it by value
        let body =
            "$view = 'errors::' . $value;\n        if (file_exists($view)) { return $view; }\n        return null;";
        check(
            &method("public ", "$value", "", body),
            &method("public ", "$value", ": ?string", body),
            None,
        );
        let body = "if ($value) { return null; }\n        return md5_file($value) ?: null;";
        check(
            &method("public ", "$value", "", body),
            &method("public ", "$value", ": ?string", body),
            None,
        );
        // an item of the strings a native call returns, or null
        let body = "if ($value) { return 'none'; }\n        return explode(' ', $value)[2] ?? null;";
        check(
            &method("public ", "$value", "", body),
            &method("public ", "$value", ": ?string", body),
            None,
        );
    }

    #[test]
    fn types_int_from_null_and_an_int_literal() {
        check(
            &method(
                "public ",
                "$value",
                "",
                "if ($value) { return null; }\n        return 1;",
            ),
            &method(
                "public ",
                "$value",
                ": ?int",
                "if ($value) { return null; }\n        return 1;",
            ),
            None,
        );
    }

    #[test]
    fn types_a_class_from_null_and_a_new() {
        check(
            &method(
                "protected ",
                "$value",
                "",
                "if ($value) { return null; }\n        return new \\DateTime();",
            ),
            &method(
                "protected ",
                "$value",
                ": ?\\DateTime",
                "if ($value) { return null; }\n        return new \\DateTime();",
            ),
            None,
        );
    }

    #[test]
    fn types_static_from_null_and_a_new_static() {
        check(
            &method(
                "public static ",
                "$value",
                "",
                "if ($value) { return null; }\n        return new static();",
            ),
            &method(
                "public static ",
                "$value",
                ": ?static",
                "if ($value) { return null; }\n        return new static();",
            ),
            None,
        );
    }

    #[test]
    fn types_a_class_from_a_ternary_with_null() {
        check(
            &method("private ", "$value", "", "return $value ? new \\DateTime() : null;"),
            &method(
                "private ",
                "$value",
                ": ?\\DateTime",
                "return $value ? new \\DateTime() : null;",
            ),
            None,
        );
    }

    #[test]
    fn leaves_null_and_the_class_itself_or_two_classes() {
        for body in [
            "if ($value) { return null; }\n        return new self();",
            "if ($value) { return null; }\n        if ($value > 1) { return new \\DateTime(); }\n        return new \\stdClass();",
        ] {
            let source = method("private ", "$value", "", body);
            check(&source, &source, None);
        }
    }

    #[test]
    fn types_bool_from_null_and_a_comparison() {
        check(
            &method(
                "private ",
                "$value",
                "",
                "if ($value === null) { return null; }\n        return $value > 5;",
            ),
            &method(
                "private ",
                "$value",
                ": ?bool",
                "if ($value === null) { return null; }\n        return $value > 5;",
            ),
            None,
        );
    }

    #[test]
    fn types_false_from_null_and_only_false_on_php_8_2() {
        check(
            &method(
                "public ",
                "$value",
                "",
                "if ($value) { return null; }\n        return false;",
            ),
            &method(
                "public ",
                "$value",
                ": ?false",
                "if ($value) { return null; }\n        return false;",
            ),
            None,
        );
    }

    #[test]
    fn types_string_from_null_and_strings() {
        check(
            &method(
                "protected ",
                "$value",
                "",
                "if ($value) { return \"x{$value}\"; }\n        return null;",
            ),
            &method(
                "protected ",
                "$value",
                ": ?string",
                "if ($value) { return \"x{$value}\"; }\n        return null;",
            ),
            None,
        );
    }

    #[test]
    fn leaves_only_null_untouched() {
        let source = method("public ", "$value", "", "return null;");
        check(&source, &source, None);
    }

    #[test]
    fn leaves_a_method_without_null_untouched() {
        let source = method("public ", "$value", "", "if ($value) { return 2; }\n        return 1;");
        check(&source, &source, None);
    }

    #[test]
    fn leaves_an_unknown_value_next_to_null_untouched() {
        let source = method(
            "public ",
            "$value",
            "",
            "if ($value) { return $this->value; }\n        return null;",
        );
        check(&source, &source, None);
    }

    #[test]
    fn leaves_two_different_types_next_to_null_untouched() {
        let source = method(
            "public ",
            "$value",
            "",
            "if ($value) { return 'x'; }\n        if (!$value) { return 1; }\n        return null;",
        );
        check(&source, &source, None);
    }

    #[test]
    fn types_a_public_method_a_subclass_overrides() {
        let source = |return_type: &str| {
            format!(
                r#"<?php
class Repository
{{
    public function handle($value){return_type}
    {{
        if ($value) {{ return null; }}
        return 1;
    }}
}}
class SpecialRepository extends Repository
{{
    public function handle($value)
    {{
        return 'x';
    }}
}}"#
            )
        };
        check(&source(""), &source(": ?int"), None);
    }

    #[test]
    fn types_array_from_a_typed_parameter_written_by_element() {
        // reduced from GolemBridge::parseItem() of RSS-Bridge
        let body = "$item['content'] ??= '';\n        if ($item['uri'] === '') {\n            return null;\n        }\n        $item['content'] .= 'x';\n        return $item;";
        check(
            &method("protected ", "array $item", "", body),
            &method("protected ", "array $item", ": ?array", body),
            None,
        );
    }

    #[test]
    fn types_array_from_a_local_only_written_by_element() {
        // reduced from ThreadsBridge::detectParameters() of RSS-Bridge
        let body = "if (preg_match('/x/', $url, $matches) > 0) {\n            $params['context'] = 'By username';\n            $params['u'][] = urldecode($matches[3]);\n            return $params;\n        }\n        return null;";
        check(
            &method("public ", "$url", "", body),
            &method("public ", "$url", ": ?array", body),
            None,
        );
    }

    #[test]
    fn types_string_from_a_local_assigned_a_native_call() {
        // reduced from DeveloppezDotComBridge::getVideoUrl() of RSS-Bridge
        let body = "if (empty($p)) {\n            return null;\n        }\n        $src = trim($p->getAttribute('src'));\n        if (str_starts_with($src, '//')) {\n            $src = 'https:' . $src;\n        }\n        return $src;";
        check(
            &method("private ", "$p", "", body),
            &method("private ", "$p", ": ?string", body),
            None,
        );
    }

    #[test]
    fn types_a_replacing_call_and_a_json_encode_throwing_on_error() {
        for (params, returned, expected) in [
            ("string $s", "str_replace('a', 'b', $s)", ": ?string"),
            ("string $s", "preg_replace('/a/', 'b', $s)", ": ?string"),
            ("array $s", "str_replace('a', 'b', $s)", ": ?array"),
            ("$s", "json_encode($s, JSON_THROW_ON_ERROR)", ": ?string"),
            ("$s", "json_encode($s)", ""),
            ("$s", "str_replace('a', 'b', $s)", ""),
        ] {
            let body = format!("if (! $s) {{\n            return null;\n        }}\n        return {returned};");
            check(
                &method("private ", params, "", &body),
                &method("private ", params, expected, &body),
                None,
            );
        }
        // a ternary of it is left to the union rule
        let body = "return $s ? json_encode($s, JSON_THROW_ON_ERROR) : null;";
        check(
            &method("private ", "$s", "", body),
            &method("private ", "$s", "", body),
            None,
        );
    }

    #[test]
    fn types_array_from_a_ternary_with_null() {
        // reduced from FilterBridge::parseItem() of RSS-Bridge
        let body = "return $keep ? $item : null;";
        check(
            &method("protected ", "array $item, $keep", "", body),
            &method("protected ", "array $item, $keep", ": ?array", body),
            None,
        );
    }

    #[test]
    fn leaves_a_local_also_written_otherwise_untouched() {
        let source = method(
            "public ",
            "$url",
            "",
            "if ($url) {\n            $params['u'] = $url;\n            return $params;\n        }\n        $params = $url;\n        return null;",
        );
        check(&source, &source, None);
    }

    #[test]
    fn leaves_a_parameter_written_by_element_untyped_untouched() {
        let source = method(
            "public ",
            "$item",
            "",
            "if (!$item) {\n            return null;\n        }\n        $item['u'] = 1;\n        return $item;",
        );
        check(&source, &source, None);
    }

    #[test]
    fn types_a_class_from_null_and_an_object_variable() {
        let body = "if ($value) {\n            return null;\n        }\n        $object = new \\stdClass();\n        return $object;";
        check(
            &method("public ", "$value", "", body),
            &method("public ", "$value", ": ?\\stdClass", body),
            None,
        );
    }

    #[test]
    fn skips_below_php71() {
        let source = method(
            "public ",
            "$value",
            "",
            "if ($value) { return null; }\n        return 1;",
        );
        check(&source, &source, Some(Version::new(7, 0)));
    }

    #[test]
    fn types_nullable_bool_for_false_below_php82() {
        check(
            &method(
                "public ",
                "$value",
                "",
                "if ($value) { return null; }\n        return false;",
            ),
            &method(
                "public ",
                "$value",
                ": ?bool",
                "if ($value) { return null; }\n        return false;",
            ),
            Some(Version::new(8, 1)),
        );
    }
}
