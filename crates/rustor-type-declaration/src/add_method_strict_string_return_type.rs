//! Adds a `string` return type to a method whose every return is a string by
//! its syntax: a string literal, an interpolated string, a concatenation, a
//! `(string)` cast or a `string` parameter the body never rebinds; or any
//! other expression with the native `string` type, as a local holding one, a
//! native function call, a `self::NAME` string constant or a `$this` call
//! declaring `string`. Returns all of one kind a sibling rule covers are left
//! to it. Requires PHP 7.0+.
//!
//! A public or protected method is held back when its hierarchy cannot be
//! proven; as in Rector, an override in a subclass holds nothing back.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::Node;
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::flow::{Atom, TypeMap};
use rustor_base::rule::internal::methodreturn::{
    contains_yield, file_registry, is_written, method_parameter_types, type_overridable_methods,
};
use rustor_base::rule::internal::nativetype::{self, Resolver};
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::inspect;
use rustor_base::rule::internal::replacecall::returned_replacement_types;
use rustor_base::rule::internal::{funccall, nativefunction};

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    Literal,
    Cast,
    Parameter,
    Operation,
}

/// Types methods returning strings of mixed kinds.
#[derive(Default)]
pub struct AddMethodStrictStringReturnType {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
    signatures: Option<Arc<Collector>>,
}

impl AddMethodStrictStringReturnType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddMethodStrictStringReturnType {
            php_version,
            ..Self::default()
        }
    }

    /// Resolves the hierarchy against project-wide data, so a parent declared
    /// in another file is read.
    pub fn with_registry(php_version: Option<Version>, class_registry: Arc<Registry>) -> Self {
        AddMethodStrictStringReturnType {
            php_version,
            class_registry: Some(class_registry),
            signatures: None,
        }
    }
    /// Also types what the project's signatures prove a method call returns.
    pub fn with_signatures(mut self, signatures: Arc<Collector>) -> Self {
        self.signatures = Some(signatures);
        self
    }
}

impl Rule for AddMethodStrictStringReturnType {
    fn name(&self) -> &'static str {
        "add-method-strict-string-return-type"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        let parameter_types = method_parameter_types(root);
        let types = context.types(root, self.signatures.as_deref());
        let (mut native_strings, array_concats) = native_strings(root, context, &types);
        native_strings.extend(
            returned_replacement_types(root, context, self.signatures.as_deref(), Some(&types))
                .into_iter()
                .filter_map(|(address, type_name)| (type_name == "string").then_some(address)),
        );
        let no_types = HashMap::new();
        let file_wide;
        let class_registry = match self.class_registry.as_deref() {
            Some(class_registry) => class_registry,
            None => {
                file_wide = file_registry(root);
                &file_wide
            }
        };
        let mut changed = false;
        type_overridable_methods(context.arena, root, class_registry, &mut |returns, method_body| {
            if contains_yield(method_body) {
                return None;
            }
            let types = parameter_types
                .get(&std::ptr::from_ref(method_body))
                .unwrap_or(&no_types);
            let mut kinds = HashSet::new();
            for return_node in returns {
                let expr = return_node.expr.as_ref()?;
                if array_concats.contains(&std::ptr::from_ref(expr).addr()) {
                    return None;
                }
                let kind = classify(expr, types, method_body).or_else(|| {
                    native_strings
                        .contains(&std::ptr::from_ref(expr).addr())
                        .then_some(Kind::Operation)
                })?;
                kinds.insert(kind);
            }
            // returns all of one sibling-covered kind belong to that rule
            if kinds.len() == 1 && !kinds.contains(&Kind::Operation) {
                return None;
            }
            changed = true;
            Some("string".to_string())
        });
        changed
    }
}

/// Native functions, lowercased, whose PHP 8 return type holds both string and array.
const STRING_OR_ARRAY_FUNCTIONS: &[&str] = &[
    "mb_convert_encoding",
    "parse_url",
    "preg_replace",
    "preg_replace_callback",
    "preg_replace_callback_array",
    "str_ireplace",
    "str_replace",
    "substr_replace",
];

/// The returned expressions, by address, whose native type is `string`, as
/// PHPStan reads it with the PHP 8 signatures of native functions; and the
/// returned concatenations of a value that may be an array, which PHPStan
/// does not type as string.
fn native_strings<'a>(root: &Node<'a>, context: &FileContext<'a>, types: &TypeMap) -> (HashSet<usize>, HashSet<usize>) {
    let resolver = Resolver::cached_with(
        root,
        context,
        nativetype::ByValue::None,
        nativetype::Options::STRICT_RETURNS,
    );
    let mut strings = HashSet::new();
    let mut array_concats = HashSet::new();
    inspect(root, &mut |node| {
        if let Node::StmtReturn(statement) = node
            && let Some(expr) = &statement.expr
        {
            let is_flow_string = types.get(expr).is_some_and(|known| known.is(&Atom::String));
            if concats_array(expr, &resolver, types) {
                array_concats.insert(std::ptr::from_ref(expr).addr());
            } else if is_flow_string
                || (!matches!(expr, Node::ExprVariable(_))
                    && (resolver.kind(expr) == nativetype::Kind::String
                        || nativefunction::call_return_type(expr) == Some("string")))
            {
                strings.insert(std::ptr::from_ref(expr).addr());
            }
        }
        true
    });
    (strings, array_concats)
}

/// Whether a concatenation joins a value that may be an array: an array
/// itself, a call of a native function that may return one, or a local
/// holding either. Only its own two operands count, PHPStan reads a nested
/// concatenation of an array as mixed, which joins into a string.
fn concats_array(expr: &Node<'_>, resolver: &Resolver<'_, '_>, types: &TypeMap) -> bool {
    match expr {
        Node::ExprBrackets(node) => node
            .expr
            .as_ref()
            .is_some_and(|inner| concats_array(inner, resolver, types)),
        Node::ExprBinaryConcat(node) => [&node.left, &node.right].into_iter().flatten().any(|operand| {
            may_be_array(operand, resolver, 0)
                || types
                    .get(operand)
                    .is_some_and(|known| known.atoms().iter().any(Atom::is_array))
        }),
        _ => false,
    }
}

fn may_be_array(expr: &Node<'_>, resolver: &Resolver<'_, '_>, depth: usize) -> bool {
    if depth > 8 {
        return false;
    }
    match expr {
        Node::ExprBrackets(node) => node
            .expr
            .as_ref()
            .is_some_and(|inner| may_be_array(inner, resolver, depth + 1)),
        Node::ExprBinaryConcat(_) => false,
        Node::ExprArray(_) | Node::ExprCastArray(_) => true,
        Node::ExprFunctionCall(call) => funccall::single_name_part(call.function.as_ref()).is_some_and(|part| {
            let name = text(part.value).to_ascii_lowercase();
            STRING_OR_ARRAY_FUNCTIONS.contains(&name.as_str())
                || (name == "pathinfo" && nativefunction::return_type(expr).is_none())
        }),
        Node::ExprVariable(_) => {
            resolver.kind(expr) == nativetype::Kind::Array
                || resolver
                    .last_value(expr)
                    .is_some_and(|value| may_be_array(value, resolver, depth + 1))
        }
        _ => false,
    }
}

/// Which kind of string an expression is, or none when its syntax does not
/// make it a string.
fn classify(expr: &Node<'_>, parameter_types: &HashMap<String, String>, method_body: &Node<'_>) -> Option<Kind> {
    match expr {
        Node::ExprBrackets(node) => classify(node.expr.as_ref()?, parameter_types, method_body),
        Node::ScalarString(_) | Node::ScalarEncapsed(_) | Node::ScalarHeredoc(_) => Some(Kind::Literal),
        Node::ExprCastString(_) => Some(Kind::Cast),
        Node::ExprBinaryConcat(_) => Some(Kind::Operation),
        Node::ExprVariable(node) => {
            let name = identifier_name(node.name.as_ref())?;
            if parameter_types.get(name).map(String::as_str) != Some("string") || is_written(method_body, name) {
                return None;
            }
            Some(Kind::Parameter)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::AddMethodStrictStringReturnType;
    use rustor_base::testing::assert_rule;

    fn method(visibility: &str, params: &str, return_type: &str, body: &str) -> String {
        format!(
            "<?php\nclass Base\n{{\n}}\n\nclass Repository extends Base\n{{\n    const NAME = 'Repository';\n\n    {visibility}function handle({params}){return_type}\n    {{\n        {body}\n    }}\n}}"
        )
    }

    #[test]
    fn applies() {
        let cases = [
            // types string from a concatenation
            (
                method("public ", "$value", "", "return $value . '/';"),
                method("public ", "$value", ": string", "return $value . '/';"),
            ),
            // types string when a literal mixes with a cast
            (
                method(
                    "protected ",
                    "$value",
                    "",
                    "if (!$value) { return ''; }\n        return (string) $value;",
                ),
                method(
                    "protected ",
                    "$value",
                    ": string",
                    "if (!$value) { return ''; }\n        return (string) $value;",
                ),
            ),
            // types string when an interpolated string mixes with a string parameter
            (
                method(
                    "private ",
                    "string $value",
                    "",
                    "if ($value === '') { return \"none: {$value}\"; }\n        return $value;",
                ),
                method(
                    "private ",
                    "string $value",
                    ": string",
                    "if ($value === '') { return \"none: {$value}\"; }\n        return $value;",
                ),
            ),
            // leaves only literals to the literal rule
            (
                method(
                    "public ",
                    "$value",
                    "",
                    "if ($value) { return 'yes'; }\n        return 'no';",
                ),
                method(
                    "public ",
                    "$value",
                    "",
                    "if ($value) { return 'yes'; }\n        return 'no';",
                ),
            ),
            // leaves only casts to the cast rule
            (
                method("public ", "$value", "", "return (string) $value;"),
                method("public ", "$value", "", "return (string) $value;"),
            ),
            // leaves the concatenation of a preg_split() item, a string or an array, untouched
            (
                method(
                    "public ",
                    "$value",
                    "",
                    "foreach (preg_split('/,/', $value) as $part) { return 'x' . $part; }\n        return '';",
                ),
                method(
                    "public ",
                    "$value",
                    "",
                    "foreach (preg_split('/,/', $value) as $part) { return 'x' . $part; }\n        return '';",
                ),
            ),
            // leaves a boolean return untouched
            (
                method(
                    "public ",
                    "$value",
                    "",
                    "if ($value) { return 'x' . $value; }\n        return false;",
                ),
                method(
                    "public ",
                    "$value",
                    "",
                    "if ($value) { return 'x' . $value; }\n        return false;",
                ),
            ),
            // leaves a rebound string parameter untouched
            (
                method(
                    "public ",
                    "string $value",
                    "",
                    "$value = 1;\n        if ($value) { return 'x' . $value; }\n        return $value;",
                ),
                method(
                    "public ",
                    "string $value",
                    "",
                    "$value = 1;\n        if ($value) { return 'x' . $value; }\n        return $value;",
                ),
            ),
            // types string from a local holding a native function call
            (
                method("private ", "$text", "", "$name = trim($text);\n        return $name;"),
                method(
                    "private ",
                    "$text",
                    ": string",
                    "$name = trim($text);\n        return $name;",
                ),
            ),
            // types string from a native function call
            (
                method(
                    "private ",
                    "$country, $id",
                    "",
                    "return sprintf('https://apps.apple.com/%s/app/id%s', $country, $id);",
                ),
                method(
                    "private ",
                    "$country, $id",
                    ": string",
                    "return sprintf('https://apps.apple.com/%s/app/id%s', $country, $id);",
                ),
            ),
            // types string from a self constant mixed with a concatenation
            (
                method(
                    "public ",
                    "",
                    "",
                    "if ($this->context) { return self::NAME . ' - ' . $this->context; }\n        return self::NAME;",
                ),
                method(
                    "public ",
                    "",
                    ": string",
                    "if ($this->context) { return self::NAME . ' - ' . $this->context; }\n        return self::NAME;",
                ),
            ),
            // types string from a local every branch assigns a string
            (
                method(
                    "public ",
                    "",
                    "",
                    "switch ($this->context) {\n            case 'Tag':\n                $name = self::NAME . ' | Tag';\n                break;\n            default:\n                $name = self::NAME;\n        }\n        return $name;",
                ),
                method(
                    "public ",
                    "",
                    ": string",
                    "switch ($this->context) {\n            case 'Tag':\n                $name = self::NAME . ' | Tag';\n                break;\n            default:\n                $name = self::NAME;\n        }\n        return $name;",
                ),
            ),
            // types string from a local appended to with .=
            (
                method(
                    "public ",
                    "",
                    "",
                    "$name = parent::getName();\n        $name .= $this->type ? ' - ' . $this->type : '';\n        return $name;",
                ),
                method(
                    "public ",
                    "",
                    ": string",
                    "$name = parent::getName();\n        $name .= $this->type ? ' - ' . $this->type : '';\n        return $name;",
                ),
            ),
            // leaves a static constant untouched, a subclass may redeclare it
            (
                method("public ", "", "", "return static::NAME;"),
                method("public ", "", "", "return static::NAME;"),
            ),
            // leaves a concatenation of a call that may return an array untouched
            (
                method(
                    "public ",
                    "$topic",
                    "",
                    "if ($topic) { return self::NAME . ' - ' . str_replace('_', ' ', $topic); }\n        return self::NAME;",
                ),
                method(
                    "public ",
                    "$topic",
                    "",
                    "if ($topic) { return self::NAME . ' - ' . str_replace('_', ' ', $topic); }\n        return self::NAME;",
                ),
            ),
            // leaves a concatenation of a local that may hold an array untouched
            (
                method(
                    "private ",
                    "$url",
                    "",
                    "$scheme = parse_url($url, PHP_URL_SCHEME);\n        return $scheme . '://';",
                ),
                method(
                    "private ",
                    "$url",
                    "",
                    "$scheme = parse_url($url, PHP_URL_SCHEME);\n        return $scheme . '://';",
                ),
            ),
            // leaves a local read before its first write untouched
            (
                method(
                    "public ",
                    "",
                    "",
                    "if ($this->context) { return $name; }\n        $name = 'x';\n        return $name;",
                ),
                method(
                    "public ",
                    "",
                    "",
                    "if ($this->context) { return $name; }\n        $name = 'x';\n        return $name;",
                ),
            ),
            // leaves a generator untouched
            (
                method("public ", "$value", "", "yield 1;\n        return $value . 'x';"),
                method("public ", "$value", "", "yield 1;\n        return $value . 'x';"),
            ),
            // types a public method a subclass overrides, as Rector
            (
                r#"<?php
class Repository
{
    public function handle($value)
    {
        return $value . 'x';
    }
}
class SpecialRepository extends Repository
{
    public function handle($value)
    {
        return 1;
    }
}"#
                .to_string(),
                r#"<?php
class Repository
{
    public function handle($value): string
    {
        return $value . 'x';
    }
}
class SpecialRepository extends Repository
{
    public function handle($value)
    {
        return 1;
    }
}"#
                .to_string(),
            ),
            // types a public method a subclass overrides returning a string too
            (
                r#"<?php
class Repository
{
    public function handle($value)
    {
        return $value . 'x';
    }
}
class SpecialRepository extends Repository
{
    public function handle($value)
    {
        return 'special';
    }
}"#
                .to_string(),
                r#"<?php
class Repository
{
    public function handle($value): string
    {
        return $value . 'x';
    }
}
class SpecialRepository extends Repository
{
    public function handle($value)
    {
        return 'special';
    }
}"#
                .to_string(),
            ),
            // types a trait method a subclass of its user overrides, as Rector
            (
                r#"<?php
trait FormatsNames
{
    public function handle($value)
    {
        return $value . 'x';
    }
}
class Repository
{
    use FormatsNames;
}
class SpecialRepository extends Repository
{
    public function handle($value)
    {
        return 1;
    }
}"#
                .to_string(),
                r#"<?php
trait FormatsNames
{
    public function handle($value): string
    {
        return $value . 'x';
    }
}
class Repository
{
    use FormatsNames;
}
class SpecialRepository extends Repository
{
    public function handle($value)
    {
        return 1;
    }
}"#
                .to_string(),
            ),
            // types a public method a subclass draws in from a trait, as Rector
            (
                r#"<?php
class Repository
{
    public function handle($value)
    {
        return $value . 'x';
    }
}
trait FormatsNames
{
    public function handle($value)
    {
        return 1;
    }
}
class SpecialRepository extends Repository
{
    use FormatsNames;
}"#
                .to_string(),
                r#"<?php
class Repository
{
    public function handle($value): string
    {
        return $value . 'x';
    }
}
trait FormatsNames
{
    public function handle($value)
    {
        return 1;
    }
}
class SpecialRepository extends Repository
{
    use FormatsNames;
}"#
                .to_string(),
            ),
            // types a trait method a subclass draws in from the same trait again
            (
                r#"<?php
trait FormatsNames
{
    public function handle($value)
    {
        return $value . 'x';
    }
}
class Repository
{
    use FormatsNames;
}
class SpecialRepository extends Repository
{
    use FormatsNames;
}"#
                .to_string(),
                r#"<?php
trait FormatsNames
{
    public function handle($value): string
    {
        return $value . 'x';
    }
}
class Repository
{
    use FormatsNames;
}
class SpecialRepository extends Repository
{
    use FormatsNames;
}"#
                .to_string(),
            ),
        ];
        for (source, expected) in cases {
            assert_rule(&AddMethodStrictStringReturnType::new(None), &source, &expected);
        }
    }

    #[test]
    fn types_a_method_whose_override_returns_a_native_string_call() {
        let source = |return_type: &str| {
            format!(
                "<?php\nclass Grammar\n{{\n    protected function whereNull($column){return_type}\n    {{\n        return $column . ' is null';\n    }}\n}}\n\nfinal class MySqlGrammar extends Grammar\n{{\n    protected function whereNull($column){return_type}\n    {{\n        return $column ? sprintf('%s is null', $column) : 'null';\n    }}\n}}"
            )
        };
        assert_rule(
            &AddMethodStrictStringReturnType::new(None),
            &source(""),
            &source(": string"),
        );
    }

    #[test]
    fn skips_below_php70() {
        let source = method("public ", "$value", "", "return $value . 'x';");
        assert_rule(
            &AddMethodStrictStringReturnType::new(Some(Version::new(5, 6))),
            &source,
            &source,
        );
    }

    #[test]
    fn types_string_proven_along_the_paths() {
        let bodies = [
            "$value = implode('@', $value);\n        if ($this->flag) { $value .= '!'; }\n        return $value;",
            "return match ($value) { 1 => 'one', default => 'other' };",
            "if ($value) { $name = 'x'; }\n        return $name;",
            "if (! is_string($value)) { throw new \\Exception(); }\n        return $value;",
        ];
        for body in bodies {
            assert_rule(
                &AddMethodStrictStringReturnType::new(None),
                &method("private ", "$value", "", body),
                &method("private ", "$value", ": string", body),
            );
        }
    }

    #[test]
    fn types_a_concatenation_whose_nested_concatenation_may_join_an_array() {
        let bodies = [
            "return self::NAME . ' - ' . str_replace('_', ' ', $value) . '.';",
            "$scheme = parse_url($value, PHP_URL_SCHEME);\n        return 'x' . $scheme . '://';",
            "$text = 'a' . str_replace('_', ' ', $value);\n        return $text . 'b';",
            "return 'a' . ('b' . preg_replace('/a/', 'b', $value));",
        ];
        for body in bodies {
            assert_rule(
                &AddMethodStrictStringReturnType::new(None),
                &method("public ", "$value", "", body),
                &method("public ", "$value", ": string", body),
            );
        }
    }

    #[test]
    fn types_only_a_method_a_known_parent_declares_below_an_unknown_one() {
        let source = |return_type: &str| {
            format!(
                "<?php\nclass Base extends \\Vendor\\Unknown\n{{\n    protected function handle($value)\n    {{\n        return $this->other($value);\n    }}\n}}\n\nclass Repository extends Base\n{{\n    protected function handle($value){return_type}\n    {{\n        return $value . '/';\n    }}\n\n    protected function suffix($value)\n    {{\n        return $value . '/';\n    }}\n}}"
            )
        };
        assert_rule(
            &AddMethodStrictStringReturnType::new(None),
            &source(""),
            &source(": string"),
        );
    }

    #[test]
    fn leaves_a_local_that_may_hold_another_type() {
        let bodies = [
            "$text = $items . 'x';\n        return $text;",
            "return match ($items) { [] => 'none', default => 5 };",
            "$text = 'x';\n        if ($items) { $text = null; }\n        return $text;",
        ];
        for body in bodies {
            let source = method("private ", "array $items", "", body);
            assert_rule(&AddMethodStrictStringReturnType::new(None), &source, &source);
        }
    }
}
