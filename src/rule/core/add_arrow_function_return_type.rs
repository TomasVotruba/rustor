//! Adds a return type to an arrow function whose expression has a syntactically
//! certain type: a literal, a cast, a comparison or boolean operator, a
//! concatenation, `new` of a plainly or fully qualified named class, of an
//! anonymous class (`object`) or, inside a class-like, of
//! `self`/`parent`/`static`, or a scalar or array typed parameter the body never
//! writes. A ternary types as the union of its branches, and `$param ?? $fallback`
//! as the parameter's type, joined with the fallback's when the parameter is
//! nullable. A key fetch `$item['key']` on the parameter of an array_map()
//! callback types from the shape a `@param` tag gives the mapped items. A union
//! of several non-null types needs PHP 8.0+, as does `static`. Requires PHP 7.4+.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{ExprArrayDimFetch, ExprArrowFunction, ExprConstFetch, ExprNew, Node};
use php_parser::version::Version;

use crate::rector::{FileContext, Rule};
use crate::rule::internal::docblock;
use crate::rule::internal::funccall;
use crate::rule::internal::methodreturn::{expression_type, is_written, type_identifier, type_text};
use crate::rule::internal::nodeutil::{identifier_name, text};
use crate::rule::internal::nodewalk::{inspect, inspect_mut};

/// The shape value types a key fetch is typed with.
const SHAPE_SCALARS: [&str; 4] = ["int", "float", "string", "bool"];

/// Types arrow functions from their expression.
#[derive(Default)]
pub struct AddArrowFunctionReturnType {
    php_version: Option<Version>,
}

impl AddArrowFunctionReturnType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddArrowFunctionReturnType { php_version }
    }
}

impl Rule for AddArrowFunctionReturnType {
    fn name(&self) -> &'static str {
        "add-arrow-function-return-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 4)))
        {
            return false;
        }
        let php80 = self
            .php_version
            .is_none_or(|version| !version.less(&Version::new(8, 0)));
        let in_class_like = class_like_arrow_functions(root);
        let shapes = callback_shapes(root);

        let mut types = HashMap::new();
        inspect(root, &mut |node| {
            if let Node::ExprArrowFunction(arrow_function) = node {
                let address = std::ptr::from_ref::<ExprArrowFunction<'_>>(arrow_function) as usize;
                if let Some(type_name) = arrow_function_type(
                    arrow_function,
                    in_class_like.contains(&address),
                    php80,
                    shapes.get(&address),
                ) {
                    types.insert(address, type_name);
                }
            }
            true
        });
        if types.is_empty() {
            return false;
        }

        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            if let Node::ExprArrowFunction(arrow_function) = node
                && let Some(type_name) =
                    types.get(&(std::ptr::from_ref::<ExprArrowFunction<'_>>(arrow_function) as usize))
            {
                arrow_function.return_type = Some(type_identifier(arena, type_name));
            }
            true
        });
        true
    }
}

fn arrow_function_type(
    arrow_function: &ExprArrowFunction<'_>,
    relative_allowed: bool,
    php80: bool,
    shape: Option<&HashMap<String, String>>,
) -> Option<String> {
    if arrow_function.return_type.is_some() || arrow_function.ampersand_tkn.is_some() {
        return None;
    }
    let expr = arrow_function.expr.as_ref()?;
    let mut resolver = TypeResolver {
        parameter_types: parameter_types(arrow_function.params.as_deref().unwrap_or_default(), expr),
        relative_allowed,
        static_allowed: php80,
        shape_parameter: String::new(),
        shape: HashMap::new(),
    };
    if let Some(shape) = shape {
        resolver.shape_parameter = first_untyped_parameter(arrow_function);
        resolver.shape = shape.clone();
    }
    let members = resolver.resolve(expr)?;
    render(&members, php80)
}

/// Resolves an expression to the set of types it may evaluate to, "null" among
/// them when it may be null.
struct TypeResolver {
    parameter_types: HashMap<String, String>,
    relative_allowed: bool,
    static_allowed: bool,
    /// Named with its `$`, receives an array of the shape; empty when none.
    shape_parameter: String,
    shape: HashMap<String, String>,
}

impl TypeResolver {
    fn resolve(&self, expr: &Node<'_>) -> Option<HashSet<String>> {
        match expr {
            Node::ExprBrackets(node) => return self.resolve(node.expr.as_ref()?),
            Node::ExprTernary(node) => {
                let if_true = node.if_true.as_ref()?;
                let mut members = self.resolve(if_true)?;
                members.extend(self.resolve(node.if_false.as_ref()?)?);
                return Some(members);
            }
            Node::ExprBinaryCoalesce(node) => {
                let parameter_type = self.parameter_type(node.left.as_ref())?;
                let Some(non_null_type) = parameter_type.strip_prefix('?') else {
                    return Some(HashSet::from([parameter_type.to_string()]));
                };
                let mut fallback = self.resolve(node.right.as_ref()?)?;
                fallback.insert(non_null_type.to_string());
                return Some(fallback);
            }
            Node::ExprVariable(_) => {
                let parameter_type = self.parameter_type(Some(expr))?;
                if let Some(non_null_type) = parameter_type.strip_prefix('?') {
                    return Some(HashSet::from([non_null_type.to_string(), "null".to_string()]));
                }
                return Some(HashSet::from([parameter_type.to_string()]));
            }
            Node::ExprConstFetch(node) if is_null(node) => return Some(HashSet::from(["null".to_string()])),
            Node::ExprArrayDimFetch(node) => {
                if let Some(type_name) = self.shape_key_type(node) {
                    return Some(HashSet::from([type_name.to_string()]));
                }
            }
            Node::ExprNew(node) => return Some(HashSet::from([self.classify_new(expr, node)?])),
            _ => {}
        }
        Some(HashSet::from([expression_type(expr)?.to_string()]))
    }

    fn parameter_type(&self, expr: Option<&Node<'_>>) -> Option<&str> {
        let Some(Node::ExprVariable(variable)) = expr else {
            return None;
        };
        let name = identifier_name(variable.name.as_ref())?;
        self.parameter_types.get(name).map(String::as_str)
    }

    /// Resolves `new Foo()` to `Foo`, `new \Foo\Bar()` to `\Foo\Bar`, an
    /// anonymous class to `object`, and - inside a class-like - `new self`,
    /// `new parent` and `new static` to that keyword.
    fn classify_new(&self, expr: &Node<'_>, node: &ExprNew<'_>) -> Option<String> {
        match node.class.as_ref()? {
            Node::StmtClass(_) => Some("object".to_string()),
            class @ Node::NameFullyQualified(_) => type_text(class),
            // `new static` parses as an identifier
            Node::Identifier(class) => {
                (self.relative_allowed && self.static_allowed && text(class.value).eq_ignore_ascii_case("static"))
                    .then(|| "static".to_string())
            }
            class @ Node::Name(_) => {
                if let Some(type_name) = expression_type(expr) {
                    return Some(type_name.to_string());
                }
                let type_name = type_text(class)?;
                if !self.relative_allowed {
                    return None;
                }
                let lowered = type_name.to_lowercase();
                matches!(lowered.as_str(), "self" | "parent").then_some(lowered)
            }
            _ => None,
        }
    }

    /// Types `$item['key']` on the arrow function's first parameter when it
    /// receives a known shape holding a scalar under that key.
    fn shape_key_type(&self, fetch: &ExprArrayDimFetch<'_>) -> Option<&str> {
        if self.shape_parameter.is_empty() {
            return None;
        }
        let Some(Node::ExprVariable(variable)) = &fetch.var else {
            return None;
        };
        if identifier_name(variable.name.as_ref())? != self.shape_parameter {
            return None;
        }
        let key = funccall::plain_string(fetch.dim.as_ref()?)?;
        self.shape.get(key).map(String::as_str)
    }
}

/// Joins the member types into a declaration: `T`, `?T`, or a union sorted by
/// name with null last. A union of several non-null types needs PHP 8.0+. A
/// class-relative keyword is only rendered on its own, and `object` beside a
/// class name is a redundant union PHP rejects.
fn render(members: &HashSet<String>, union_allowed: bool) -> Option<String> {
    let nullable = members.contains("null");
    let mut names = Vec::new();
    let (mut has_object, mut has_class, mut has_relative) = (false, false, false);
    for member in members {
        match member.to_lowercase().as_str() {
            "null" => continue,
            "object" => has_object = true,
            "self" | "parent" | "static" => has_relative = true,
            "string" | "int" | "float" | "bool" | "array" => {}
            _ => has_class = true,
        }
        names.push(member.clone());
    }

    match names.len() {
        0 => return None,
        1 if !nullable => return names.pop(),
        1 => return Some(format!("?{}", names[0])),
        _ if !union_allowed || has_relative || (has_object && has_class) => return None,
        _ => {}
    }
    names.sort();
    names.sort_by_key(|name| union_sort_key(name));
    if nullable {
        names.push("null".to_string());
    }
    Some(names.join("|"))
}

/// Orders union members by name, as Rector prints them, except that `object`
/// leads.
fn union_sort_key(type_name: &str) -> String {
    if type_name == "object" {
        return String::new();
    }
    type_name.strip_prefix('\\').unwrap_or(type_name).to_lowercase()
}

/// Each parameter, named with its `$`, declared with a plain or nullable scalar
/// or array type, lowercased. By-reference, variadic, implicitly nullable and
/// written parameters are left out.
fn parameter_types(params: &[Node<'_>], body: &Node<'_>) -> HashMap<String, String> {
    let mut types = HashMap::new();
    for parameter in params {
        let Node::Parameter(parameter) = parameter else {
            continue;
        };
        if parameter.ampersand_tkn.is_some() || parameter.variadic_tkn.is_some() {
            continue;
        }
        let Some(type_name) = parameter.r#type.as_ref().and_then(type_text) else {
            continue;
        };
        let type_name = type_name.to_lowercase();
        if !matches!(
            type_name.strip_prefix('?').unwrap_or(&type_name),
            "int" | "float" | "string" | "bool" | "array"
        ) {
            continue;
        }
        if let Some(Node::ExprConstFetch(default_value)) = &parameter.default_value
            && is_null(default_value)
            && !type_name.starts_with('?')
        {
            continue;
        }
        let Some(Node::ExprVariable(variable)) = &parameter.var else {
            continue;
        };
        let Some(name) = identifier_name(variable.name.as_ref()) else {
            continue;
        };
        if is_written(body, name) {
            continue;
        }
        types.insert(name.to_string(), type_name);
    }
    types
}

/// The name of an arrow function's first parameter when it is untyped, by
/// value, not variadic and never written, else empty.
fn first_untyped_parameter(arrow_function: &ExprArrowFunction<'_>) -> String {
    let Some(Node::Parameter(parameter)) = arrow_function.params.as_deref().unwrap_or_default().first() else {
        return String::new();
    };
    if parameter.r#type.is_some() || parameter.ampersand_tkn.is_some() || parameter.variadic_tkn.is_some() {
        return String::new();
    }
    let Some(Node::ExprVariable(variable)) = &parameter.var else {
        return String::new();
    };
    let Some(name) = identifier_name(variable.name.as_ref()) else {
        return String::new();
    };
    if arrow_function.expr.as_ref().is_some_and(|expr| is_written(expr, name)) {
        return String::new();
    }
    name.to_string()
}

fn is_null(node: &ExprConstFetch<'_>) -> bool {
    let Some(Node::Name(name)) = &node.r#const else {
        return false;
    };
    matches!(name.parts.as_deref(), Some([Node::NamePart(part)]) if text(part.value).eq_ignore_ascii_case("null"))
}

/// The arrow functions, by address, declared inside a class, trait or enum
/// body, where `self`, `parent` and `static` name a class.
fn class_like_arrow_functions(root: &Node<'_>) -> HashSet<usize> {
    let mut arrow_functions = HashSet::new();
    inspect(root, &mut |node| {
        let statements = match node {
            Node::StmtClass(node) => node.stmts.as_deref(),
            Node::StmtTrait(node) => node.stmts.as_deref(),
            Node::StmtEnum(node) => node.stmts.as_deref(),
            _ => return true,
        };
        for statement in statements.unwrap_or_default() {
            inspect(statement, &mut |child| {
                if let Node::ExprArrowFunction(arrow_function) = child {
                    arrow_functions.insert(std::ptr::from_ref::<ExprArrowFunction<'_>>(arrow_function) as usize);
                }
                true
            });
        }
        true
    });
    arrow_functions
}

/// Each arrow function, by address, passed to `array_map(fn, $items)`, with the
/// array shape its first parameter receives: the items of an `$items` parameter
/// documented as an array of one shape. Only the scalar-valued, required keys
/// of the shape are kept.
fn callback_shapes(root: &Node<'_>) -> HashMap<usize, HashMap<String, String>> {
    let mut shapes = HashMap::new();
    inspect(root, &mut |node| {
        let (params, body, comment) = match node {
            Node::StmtClassMethod(function) => (
                function.params.as_deref(),
                function.stmt.as_ref().map(std::slice::from_ref),
                docblock::doc_comment(docblock::method_leading_token(function)),
            ),
            Node::StmtFunction(function) => (
                function.params.as_deref(),
                Some(function.stmts.as_deref().unwrap_or_default()),
                docblock::doc_comment(docblock::function_leading_token(function)),
            ),
            _ => return true,
        };
        let (Some(body), Some((_, comment))) = (body, comment) else {
            return true;
        };
        if comment.is_empty() {
            return true;
        }
        let params = params.unwrap_or_default();
        for statement in body {
            inspect(statement, &mut |child| match child {
                Node::ExprClosure(_) | Node::StmtFunction(_) | Node::StmtClass(_) => false,
                Node::ExprFunctionCall(_) => {
                    if let Some((callback, shape)) = array_map_shape(child, params, body, comment) {
                        shapes.insert(callback, shape);
                    }
                    true
                }
                _ => true,
            });
        }
        true
    });
    shapes
}

/// Reads `array_map(fn ($item) => ..., $items)` over a parameter the function
/// never writes.
fn array_map_shape(
    call: &Node<'_>,
    params: &[Node<'_>],
    body: &[Node<'_>],
    comment: &str,
) -> Option<(usize, HashMap<String, String>)> {
    let call = funccall::named(call, "array_map", 2)?;
    let argument_expr = |index: usize| match call.args.as_deref()?.get(index)? {
        Node::Argument(argument) => argument.expr.as_ref(),
        _ => None,
    };
    let Some(Node::ExprArrowFunction(callback)) = argument_expr(0) else {
        return None;
    };
    let Some(Node::ExprVariable(items)) = argument_expr(1) else {
        return None;
    };
    let name = identifier_name(items.name.as_ref())?;
    if !is_plain_parameter(params, name) || body.iter().any(|statement| is_written(statement, name)) {
        return None;
    }
    let shape = item_shape(param_tag_type(comment, name)?)?;
    Some((std::ptr::from_ref::<ExprArrowFunction<'_>>(callback) as usize, shape))
}

/// Whether a parameter of that name exists, by value, not variadic, and
/// native-typed `array` or untyped.
fn is_plain_parameter(params: &[Node<'_>], name: &str) -> bool {
    for parameter in params {
        let Node::Parameter(parameter) = parameter else {
            continue;
        };
        let Some(Node::ExprVariable(variable)) = &parameter.var else {
            continue;
        };
        if identifier_name(variable.name.as_ref()) != Some(name) {
            continue;
        }
        if parameter.ampersand_tkn.is_some() || parameter.variadic_tkn.is_some() {
            return false;
        }
        let Some(type_node) = &parameter.r#type else {
            return true;
        };
        return identifier_name(Some(type_node)).is_some_and(|type_name| type_name.eq_ignore_ascii_case("array"));
    }
    false
}

/// The whole type of the `@param` tag naming the variable, spaces inside a
/// generic or shape included.
fn param_tag_type<'c>(comment: &'c str, name: &str) -> Option<&'c str> {
    for line in comment.split('\n') {
        let Some((_, rest)) = line.split_once("@param ") else {
            continue;
        };
        let Some((type_text, after)) = rest.split_once(name) else {
            continue;
        };
        if !after.is_empty() && !after.starts_with(' ') {
            continue;
        }
        return Some(type_text.trim());
    }
    None
}

/// Reads the shape of the items of `array<K, array{...}>`, `array<array{...}>`,
/// `list<array{...}>` or `array{...}[]`.
fn item_shape(type_text: &str) -> Option<HashMap<String, String>> {
    let inner = if type_text.ends_with("}[]") && type_text.starts_with("array{") {
        type_text.strip_suffix("[]")?
    } else if type_text.starts_with("array<") || type_text.starts_with("list<") {
        let open = type_text.find('<')?;
        let arguments = type_text[open + 1..].strip_suffix('>')?;
        let parts = split_top_level(arguments, ',');
        if parts.is_empty() || parts.len() > 2 || (parts.len() == 2 && type_text.starts_with("list<")) {
            return None;
        }
        parts[parts.len() - 1].trim()
    } else {
        return None;
    };

    let body = inner.strip_prefix("array{")?.strip_suffix('}')?;
    let mut shape = HashMap::new();
    for entry in split_top_level(body, ',') {
        let Some((key, value)) = entry.split_once(':') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() || key.ends_with('?') || key.contains(['{', '}', '<', '>', '|', '\'', '"']) {
            continue;
        }
        let value = value.trim();
        if SHAPE_SCALARS.contains(&value) {
            shape.insert(key.to_string(), value.to_string());
        }
    }
    (!shape.is_empty()).then_some(shape)
}

/// Splits text on a separator outside any `<>`, `{}` or `()`.
fn split_top_level(text: &str, separator: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut depth, mut start) = (0, 0);
    for (index, character) in text.char_indices() {
        match character {
            '<' | '{' | '(' => depth += 1,
            '>' | '}' | ')' => depth -= 1,
            _ if character == separator && depth == 0 => {
                parts.push(&text[start..index]);
                start = index + character.len_utf8();
            }
            _ => {}
        }
    }
    if !text[start..].trim().is_empty() {
        parts.push(&text[start..]);
    }
    parts
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::AddArrowFunctionReturnType;
    use crate::testing::assert_rule;

    #[test]
    fn applies() {
        let cases = [
            // array literal
            ("fn () => []", "fn (): array => []"),
            // string literal
            ("fn () => 'name'", "fn (): string => 'name'"),
            // interpolated string
            ("fn ($name) => \"hello $name\"", "fn ($name): string => \"hello $name\""),
            // concatenation
            (
                "fn ($name) => 'hello ' . $name",
                "fn ($name): string => 'hello ' . $name",
            ),
            // integer literal
            ("fn () => 0x1F", "fn (): int => 0x1F"),
            // float literal
            ("fn () => 1.5", "fn (): float => 1.5"),
            // boolean constant
            ("fn () => TRUE", "fn (): bool => TRUE"),
            // comparison
            (
                "fn ($first, $second) => $first === $second",
                "fn ($first, $second): bool => $first === $second",
            ),
            // negation
            ("fn ($value) => !$value", "fn ($value): bool => !$value"),
            // instanceof
            (
                "fn ($value) => $value instanceof Item",
                "fn ($value): bool => $value instanceof Item",
            ),
            // isset
            (
                "fn ($items) => isset($items[0])",
                "fn ($items): bool => isset($items[0])",
            ),
            // boolean operator
            (
                "fn ($first, $second) => $first && $second",
                "fn ($first, $second): bool => $first && $second",
            ),
            // spaceship
            (
                "fn ($first, $second) => $first <=> $second",
                "fn ($first, $second): int => $first <=> $second",
            ),
            // int cast
            ("fn ($value) => (int) $value", "fn ($value): int => (int) $value"),
            // object cast
            (
                "fn ($value) => (object) $value",
                "fn ($value): object => (object) $value",
            ),
            // new of a plain class
            (
                "static fn ($id) => new Item($id)",
                "static fn ($id): Item => new Item($id)",
            ),
            // integer literal overflowing to float
            ("fn () => 9223372036854775808", "fn (): float => 9223372036854775808"),
            // hex literal overflowing to float
            ("fn () => 0xFFFFFFFFFFFFFFFFF", "fn (): float => 0xFFFFFFFFFFFFFFFFF"),
            // leaves arithmetic
            ("fn ($value) => $value + 1", "fn ($value) => $value + 1"),
            // leaves null
            ("fn () => null", "fn () => null"),
            // leaves a call
            ("fn ($value) => strlen($value)", "fn ($value) => strlen($value)"),
            // leaves a variable
            ("fn ($value) => $value", "fn ($value) => $value"),
            // ternary of one type
            (
                "fn ($value) => $value ? 100 : 500",
                "fn ($value): int => $value ? 100 : 500",
            ),
            // ternary with null
            (
                "fn () => rand(0, 1) ? [] : null",
                "fn (): ?array => rand(0, 1) ? [] : null",
            ),
            // ternary union sorted by name
            (
                "fn ($value) => $value ? true : ($value ? [] : 0)",
                "fn ($value): array|bool|int => $value ? true : ($value ? [] : 0)",
            ),
            // ternary union with null last
            (
                "fn ($value) => $value ? 'one' : ($value ? 1 : null)",
                "fn ($value): int|string|null => $value ? 'one' : ($value ? 1 : null)",
            ),
            // anonymous class
            ("fn () => new class {}", "fn (): object => new class {}"),
            // ternary of anonymous class leads with object
            (
                "fn ($value) => $value ? new class {} : true",
                "fn ($value): object|bool => $value ? new class {} : true",
            ),
            // new of a fully qualified class
            ("fn () => new \\stdClass()", "fn (): \\stdClass => new \\stdClass()"),
            // typed parameter
            ("fn (int $value) => $value", "fn (int $value): int => $value"),
            // nullable parameter
            (
                "fn (?string $value) => $value",
                "fn (?string $value): ?string => $value",
            ),
            // coalesce of a non-nullable parameter
            (
                "fn (int $value) => $value ?? null",
                "fn (int $value): int => $value ?? null",
            ),
            // coalesce of a nullable parameter
            (
                "fn (?string $value) => $value ?? null",
                "fn (?string $value): ?string => $value ?? null",
            ),
            // coalesce of a nullable parameter with a fallback
            (
                "fn (?string $value) => $value ?? 1",
                "fn (?string $value): int|string => $value ?? 1",
            ),
            // leaves a short ternary
            ("fn ($value) => $value ?: 'one'", "fn ($value) => $value ?: 'one'"),
            // leaves a ternary with an unknown branch
            (
                "fn ($value) => $value ? 1 : $value",
                "fn ($value) => $value ? 1 : $value",
            ),
            // leaves a ternary of only null
            (
                "fn ($value) => $value ? null : null",
                "fn ($value) => $value ? null : null",
            ),
            // leaves object beside a class
            (
                "fn ($value) => $value ? new class {} : new Item()",
                "fn ($value) => $value ? new class {} : new Item()",
            ),
            // leaves a written parameter
            ("fn (int $value) => $value = 'one'", "fn (int $value) => $value = 'one'"),
            // leaves a by-reference parameter
            ("fn (int &$value) => $value", "fn (int &$value) => $value"),
            // leaves a variadic parameter
            ("fn (int ...$values) => $values", "fn (int ...$values) => $values"),
            // leaves an implicitly nullable parameter
            ("fn (int $value = null) => $value", "fn (int $value = null) => $value"),
            // leaves a class typed parameter
            ("fn (Item $value) => $value", "fn (Item $value) => $value"),
            // leaves coalesce of an untyped parameter
            ("fn ($value) => $value ?? 1", "fn ($value) => $value ?? 1"),
            // leaves new static outside a class
            ("fn () => new static()", "fn () => new static()"),
            // leaves new self outside a class
            ("fn () => new self()", "fn () => new self()"),
            // leaves new of a qualified class
            ("fn () => new Model\\Item()", "fn () => new Model\\Item()"),
            // leaves an already typed arrow function
            ("fn (): ?array => []", "fn (): ?array => []"),
            // leaves a by-reference arrow function
            ("fn &() => []", "fn &() => []"),
            // types nested arrow functions independently
            ("fn () => fn () => []", "fn () => fn (): array => []"),
        ];
        for (source, expected) in cases {
            assert_rule(
                &AddArrowFunctionReturnType::new(None),
                &format!("<?php\n$callback = {source};"),
                &format!("<?php\n$callback = {expected};"),
            );
        }
    }

    #[test]
    fn skips_below_php74() {
        let source = "<?php\n$callback = fn () => [];";
        assert_rule(
            &AddArrowFunctionReturnType::new(Some(Version::new(7, 3))),
            source,
            source,
        );
    }

    #[test]
    fn class_relative_new() {
        let cases = [
            // new parent in a trait
            (
                "trait Lazy { function make() { return fn () => new parent(); } }",
                "trait Lazy { function make() { return fn (): parent => new parent(); } }",
            ),
            // new self in a class
            (
                "class Item { function make() { return fn () => new self(); } }",
                "class Item { function make() { return fn (): self => new self(); } }",
            ),
            // new static in a class
            (
                "class Item { function make() { return fn () => new static(); } }",
                "class Item { function make() { return fn (): static => new static(); } }",
            ),
            // leaves new self beside another type
            (
                "class Item { function make($flag) { return fn () => $flag ? new self() : 1; } }",
                "class Item { function make($flag) { return fn () => $flag ? new self() : 1; } }",
            ),
        ];
        for (source, expected) in cases {
            assert_rule(
                &AddArrowFunctionReturnType::new(None),
                &format!("<?php\n{source}"),
                &format!("<?php\n{expected}"),
            );
        }
    }

    #[test]
    fn skips_unions_and_static_below_php80() {
        let rule = AddArrowFunctionReturnType::new(Some(Version::new(7, 4)));
        for source in [
            "<?php\n$callback = fn ($value) => $value ? 1 : 'one';",
            "<?php\nclass Item { function make() { return fn () => new static(); } }",
        ] {
            assert_rule(&rule, source, source);
        }
        assert_rule(
            &rule,
            "<?php\n$callback = fn () => rand(0, 1) ? [] : null;",
            "<?php\n$callback = fn (): ?array => rand(0, 1) ? [] : null;",
        );
    }

    #[test]
    fn array_map_shape() {
        let cases = [
            // types a shape key fetch
            (
                "array<int, array{bar: int}>",
                "fn ($value) => $value['bar']",
                "fn ($value): int => $value['bar']",
            ),
            // types a key of a list of shapes
            (
                "list<array{bar: string}>",
                "fn ($value) => $value['bar']",
                "fn ($value): string => $value['bar']",
            ),
            // leaves an optional key
            (
                "array<int, array{bar?: int}>",
                "fn ($value) => $value['bar']",
                "fn ($value) => $value['bar']",
            ),
            // leaves a key the shape lacks
            (
                "array<int, array{bar: int}>",
                "fn ($value) => $value['baz']",
                "fn ($value) => $value['baz']",
            ),
        ];
        for (doc_type, callback, expected) in cases {
            let class = |callback: &str| {
                format!(
                    "<?php\nclass Report\n{{\n    /**\n     * @param {doc_type} $values\n     */\n    private function run(array $values): void\n    {{\n        $bars = array_map({callback}, $values);\n    }}\n}}"
                )
            };
            assert_rule(
                &AddArrowFunctionReturnType::new(Some(Version::new(8, 0))),
                &class(callback),
                &class(expected),
            );
        }
    }
}
