//! Adds a return type to a private method whose every return reads a constant:
//! a `self::NAME` constant the class declares itself, typed natively or holding
//! a literal value, a `NAME` constant the file declares with `const` and a
//! literal value, a constant of PHP or its extensions, or a `Foo::class` name, which is always a string. Requires
//! PHP 7.0+. [`AddPrivateMethodConstantReturnType::public_protected`] builds the
//! sibling typing public and protected methods, held back when they may be
//! overridden, that also reads a constant `self::NAME` inherits or `Foo::NAME` reads from the registry.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{ExprConstFetch, Node, StmtClass, StmtReturn, StmtTrait};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docclass::ClassHierarchy;
use rustor_base::rule::internal::flow::{Atom, TypeMap};
use rustor_base::rule::internal::methodreturn;
use rustor_base::rule::internal::nativefunction;
use rustor_base::rule::internal::nodeutil::{identifier_name, is_boolean_constant, text};
use rustor_base::rule::internal::nodewalk::inspect;

/// Types methods returning only constants of one type.
#[derive(Default)]
pub struct AddPrivateMethodConstantReturnType {
    php_version: Option<Version>,
    public_protected: bool,
    class_registry: Option<Arc<Registry>>,
}

impl AddPrivateMethodConstantReturnType {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_version(php_version: Version) -> Self {
        AddPrivateMethodConstantReturnType {
            php_version: Some(php_version),
            ..Self::default()
        }
    }

    /// Types public and protected methods, resolving subclasses against the
    /// registry. Without one only same-file subclasses are visible.
    pub fn public_protected(php_version: Option<Version>, class_registry: Option<Arc<Registry>>) -> Self {
        AddPrivateMethodConstantReturnType {
            php_version,
            public_protected: true,
            class_registry,
        }
    }
}

impl AddPrivateMethodConstantReturnType {
    /// `null` for a `null` constant, a type of its own since PHP 8.2.
    fn null_type(&self, expr: Option<&Node<'_>>) -> Option<String> {
        let Some(Node::ExprConstFetch(fetch)) = expr else {
            return None;
        };
        let standalone = !self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 2)));
        (standalone && is_null_constant(fetch)).then(|| "null".to_string())
    }
}

impl Rule for AddPrivateMethodConstantReturnType {
    fn name(&self) -> &'static str {
        if self.public_protected {
            "add-public-protected-method-constant-return-type"
        } else {
            "add-private-method-constant-return-type"
        }
    }

    fn needles(&self) -> &'static [&'static str] {
        if self.public_protected { &[] } else { &["private"] }
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }

        let (class_constants, global_constant_types) = collect_constants(root);
        let signatures = self.class_registry.as_deref().and_then(ClassHierarchy::signatures);
        let types = match signatures {
            Some(signatures) => context.types(root, Some(signatures)),
            None => context.file_types_alone(root),
        };
        let classify = |returns: &[&StmtReturn<'a>], body: &Node<'a>| -> Option<String> {
            // a generator's runtime return type is Generator, not what it returns
            if methodreturn::contains_yield(body) {
                return None;
            }
            let (constant_types, class_fqn) = class_constants.get(&std::ptr::from_ref(body))?;
            let mut type_name: Option<String> = None;
            for return_node in returns {
                let expr = return_node.expr.as_ref();
                let resolved = constant_fetch_type(expr, constant_types, signatures, class_fqn.as_deref(), &types)
                    .or_else(|| global_constant_fetch_type(expr, &global_constant_types))
                    .or_else(|| self.null_type(expr))?;
                if type_name.as_ref().is_some_and(|type_name| *type_name != resolved) {
                    return None;
                }
                type_name = Some(resolved);
            }
            type_name.filter(|type_name| !type_name.eq_ignore_ascii_case("mixed"))
        };
        let mut typed = false;
        let mut resolve = |returns: &[&StmtReturn<'a>], body: &Node<'a>| {
            let type_name = classify(returns, body);
            typed |= type_name.is_some();
            type_name
        };

        if !self.public_protected {
            methodreturn::type_methods(context.arena, root, &mut resolve);
            return typed;
        }
        let built;
        let class_registry = match &self.class_registry {
            Some(class_registry) => class_registry.as_ref(),
            None => {
                built = methodreturn::file_registry(root);
                &built
            }
        };
        methodreturn::type_public_protected_methods(context.arena, root, class_registry, &mut resolve)
    }
}

/// The type of each constant a class declares itself, keyed by name. A
/// constant whose type cannot be told maps to "".
type ConstantTypes = HashMap<String, String>;

/// The own constants and the name of the class around each method body, keyed by the body's address. A trait has
/// no class name.
type BodyConstants<'a> = HashMap<*const Node<'a>, (ConstantTypes, Option<String>)>;

/// The constants of each method body, and the type of each constant the file declares with `const`, keyed by its
/// fully qualified name.
fn collect_constants<'a>(root: &Node<'a>) -> (BodyConstants<'a>, HashMap<String, String>) {
    let mut class_constants = HashMap::new();
    let mut global_constant_types = HashMap::new();
    inspect(root, &mut |node| {
        match node {
            Node::StmtConstList(list) => {
                for constant in list.consts.iter().flatten() {
                    if let Node::StmtConstant(constant) = constant
                        && let Some(name) = attributes_resolved_name(&constant.attributes)
                    {
                        global_constant_types
                            .insert(name.to_string(), literal_type(constant.expr.as_ref()).to_string());
                    }
                }
            }
            Node::StmtClass(StmtClass { stmts, attributes, .. })
            | Node::StmtTrait(StmtTrait { stmts, attributes, .. }) => {
                let class_fqn = match node {
                    Node::StmtClass(_) => attributes_resolved_name(attributes).map(str::to_string),
                    _ => None,
                };
                let statements = stmts.as_deref().unwrap_or_default();
                let constant_types = own_constant_types(statements);
                for statement in statements {
                    if let Node::StmtClassMethod(method) = statement
                        && let Some(body) = &method.stmt
                    {
                        class_constants.insert(std::ptr::from_ref(body), (constant_types.clone(), class_fqn.clone()));
                    }
                }
            }
            _ => {}
        }
        true
    });
    (class_constants, global_constant_types)
}

fn own_constant_types(statements: &[Node<'_>]) -> ConstantTypes {
    let mut constant_types = HashMap::new();
    for statement in statements {
        let Node::StmtClassConstList(list) = statement else {
            continue;
        };
        for constant in list.consts.iter().flatten() {
            let Node::StmtConstant(constant) = constant else {
                continue;
            };
            let Some(name) = identifier_name(constant.name.as_ref()) else {
                continue;
            };
            constant_types.insert(
                name.to_string(),
                constant_type(list.r#type.as_ref(), constant.expr.as_ref()),
            );
        }
    }
    constant_types
}

/// The type of a `Foo::class` name or a `self::NAME` fetch of a constant the
/// class declares. With the signatures and the name of the class, also of a constant `self::NAME` inherits and of
/// a `Foo::NAME` fetch. `static::NAME` is left out, as a subclass may redeclare the constant with a value of
/// another type.
fn constant_fetch_type(
    expr: Option<&Node<'_>>,
    constant_types: &ConstantTypes,
    signatures: Option<&Collector>,
    class_fqn: Option<&str>,
    types: &TypeMap,
) -> Option<String> {
    let Some(Node::ExprClassConstFetch(fetch)) = expr else {
        return None;
    };
    let name = identifier_name(fetch.r#const.as_ref())?;
    if name.eq_ignore_ascii_case("class") {
        // `$object::class` by the type of the object, `Foo::class` always a string
        return match types.get(expr?)?.atoms() {
            [Atom::String] => Some("string".to_string()),
            [Atom::String, Atom::Null] => Some("?string".to_string()),
            _ => None,
        };
    }
    let class_fqn = if is_self(fetch.class.as_ref()) {
        if let Some(type_name) = constant_types.get(name) {
            return Some(type_name.clone()).filter(|type_name| !type_name.is_empty());
        }
        class_fqn?
    } else {
        match fetch.class.as_ref()? {
            class @ (Node::Name(_) | Node::NameFullyQualified(_)) => resolved_name(class)?,
            _ => return None,
        }
    };
    if matches!(class_fqn.to_ascii_lowercase().as_str(), "self" | "static" | "parent") {
        return None;
    }
    let type_name = &signatures?.class_constant(class_fqn, name)?.type_name;
    Some(type_name.clone()).filter(|type_name| !type_name.is_empty())
}

/// The type of a `NAME` fetch of a constant the file declares with `const`. A
/// constant can never be redeclared, so the fetch always reads that value.
fn global_constant_fetch_type(
    expr: Option<&Node<'_>>,
    global_constant_types: &HashMap<String, String>,
) -> Option<String> {
    let Some(Node::ExprConstFetch(fetch)) = expr else {
        return None;
    };
    let name = resolved_name(fetch.r#const.as_ref()?)?;
    match global_constant_types.get(name) {
        Some(type_name) => Some(type_name.clone()).filter(|type_name| !type_name.is_empty()),
        // one of PHP or its extensions, as no file declares it
        None => nativefunction::constant_type(name).map(str::to_string),
    }
}

/// A constant's native type when declared (PHP 8.3+), or else the type of its
/// literal value.
fn constant_type(declared_type: Option<&Node<'_>>, value: Option<&Node<'_>>) -> String {
    match declared_type {
        Some(declared_type) => methodreturn::type_text(declared_type).unwrap_or_default(),
        None => literal_type(value).to_string(),
    }
}

fn literal_type(value: Option<&Node<'_>>) -> &'static str {
    match value {
        Some(Node::ScalarString(_) | Node::ExprBinaryConcat(_)) => "string",
        Some(Node::ScalarLnumber(_)) => "int",
        Some(Node::ScalarDnumber(_)) => "float",
        Some(Node::ExprArray(_)) => "array",
        Some(Node::ExprUnaryMinus(node)) => numeric_type(node.expr.as_ref()),
        Some(Node::ExprUnaryPlus(node)) => numeric_type(node.expr.as_ref()),
        Some(Node::ExprClassConstFetch(node))
            if identifier_name(node.r#const.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("class")) =>
        {
            "string"
        }
        Some(Node::ExprConstFetch(node)) if is_boolean_constant(node) => "bool",
        _ => "",
    }
}

fn numeric_type(value: Option<&Node<'_>>) -> &'static str {
    match value {
        Some(Node::ScalarLnumber(_)) => "int",
        Some(Node::ScalarDnumber(_)) => "float",
        _ => "",
    }
}

fn is_null_constant(fetch: &ExprConstFetch<'_>) -> bool {
    let Some(Node::Name(name)) = &fetch.r#const else {
        return false;
    };
    matches!(name.parts.as_deref(), Some([Node::NamePart(part)]) if text(part.value).eq_ignore_ascii_case("null"))
}

fn is_self(node: Option<&Node<'_>>) -> bool {
    let Some(Node::Name(name)) = node else {
        return false;
    };
    matches!(name.parts.as_deref(), Some([Node::NamePart(part)]) if text(part.value).eq_ignore_ascii_case("self"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    /// A class with the given members and a private run() method.
    fn run(members: &str, return_type: &str, body: &str) -> String {
        format!(
            "<?php\nclass SomeClass\n{{\n    {members}\n\n    private function run($x){return_type}\n    {{\n        {body}\n    }}\n}}"
        )
    }

    /// A file with the given header and a class with a private run() method.
    fn file_constant(header: &str, return_type: &str, body: &str) -> String {
        format!(
            "<?php\n{header}\n\nclass SomeClass\n{{\n    private function run(){return_type}\n    {{\n        {body}\n    }}\n}}"
        )
    }

    #[test]
    fn types_from_a_string_constant() {
        assert_rule(
            &AddPrivateMethodConstantReturnType::new(),
            &run("public const NAME = 'name';", "", "return self::NAME;"),
            &run("public const NAME = 'name';", ": string", "return self::NAME;"),
        );
    }

    #[test]
    fn types_null_from_a_null_constant() {
        assert_rule(
            &AddPrivateMethodConstantReturnType::new(),
            &run("", "", "return null;"),
            &run("", ": null", "return null;"),
        );
    }

    #[test]
    fn leaves_a_null_constant_before_php_82() {
        let source = run("", "", "return null;");
        assert_rule(
            &AddPrivateMethodConstantReturnType::with_version(Version::new(8, 1)),
            &source,
            &source,
        );
    }

    #[test]
    fn leaves_null_mixed_with_another_constant() {
        let source = run(
            "const NAME = 'name';",
            "",
            "if ($x) { return null; } return self::NAME;",
        );
        assert_rule(&AddPrivateMethodConstantReturnType::new(), &source, &source);
    }

    #[test]
    fn types_from_an_int_constant() {
        assert_rule(
            &AddPrivateMethodConstantReturnType::new(),
            &run("const LIMIT = 10;", "", "return self::LIMIT;"),
            &run("const LIMIT = 10;", ": int", "return self::LIMIT;"),
        );
    }

    #[test]
    fn types_from_a_negative_float_constant() {
        assert_rule(
            &AddPrivateMethodConstantReturnType::new(),
            &run("const OFFSET = -1.5;", "", "return self::OFFSET;"),
            &run("const OFFSET = -1.5;", ": float", "return self::OFFSET;"),
        );
    }

    #[test]
    fn types_from_an_array_constant() {
        assert_rule(
            &AddPrivateMethodConstantReturnType::new(),
            &run("const NAMES = ['a', 'b'];", "", "return self::NAMES;"),
            &run("const NAMES = ['a', 'b'];", ": array", "return self::NAMES;"),
        );
    }

    #[test]
    fn types_from_a_bool_constant() {
        assert_rule(
            &AddPrivateMethodConstantReturnType::new(),
            &run("const ENABLED = true;", "", "return self::ENABLED;"),
            &run("const ENABLED = true;", ": bool", "return self::ENABLED;"),
        );
    }

    #[test]
    fn types_from_a_concatenated_constant() {
        assert_rule(
            &AddPrivateMethodConstantReturnType::new(),
            &run("const PREFIX = 'a' . 'b';", "", "return self::PREFIX;"),
            &run("const PREFIX = 'a' . 'b';", ": string", "return self::PREFIX;"),
        );
    }

    #[test]
    fn types_from_a_natively_typed_constant() {
        assert_rule(
            &AddPrivateMethodConstantReturnType::new(),
            &run("const string NAME = self::OTHER;", "", "return self::NAME;"),
            &run("const string NAME = self::OTHER;", ": string", "return self::NAME;"),
        );
    }

    #[test]
    fn types_a_class_name_as_string() {
        assert_rule(
            &AddPrivateMethodConstantReturnType::new(),
            &run("", "", "return \\App\\Item::class;"),
            &run("", ": string", "return \\App\\Item::class;"),
        );
    }

    #[test]
    fn types_the_class_name_of_an_object_by_its_type() {
        for (members, body, return_type) in [
            ("private \\App\\Item $item;", "return $this->item::class;", ": string"),
            ("private ?\\App\\Item $item;", "return $this->item::class;", ": ?string"),
            ("", "return $this::class;", ": string"),
            // what may hold anything has no class name PHPStan knows
            ("private $item;", "return $this->item::class;", ""),
            ("", "return $x::class;", ""),
        ] {
            assert_rule(
                &AddPrivateMethodConstantReturnType::new(),
                &run(members, "", body),
                &run(members, return_type, body),
            );
        }
    }

    #[test]
    fn types_when_every_return_reads_a_constant_of_the_same_type() {
        assert_rule(
            &AddPrivateMethodConstantReturnType::new(),
            &run(
                "const FIRST = 'a'; const LAST = 'b';",
                "",
                "if ($x) { return self::FIRST; } return self::LAST;",
            ),
            &run(
                "const FIRST = 'a'; const LAST = 'b';",
                ": string",
                "if ($x) { return self::FIRST; } return self::LAST;",
            ),
        );
    }

    #[test]
    fn leaves_untouched_when_constant_types_differ() {
        assert_rule(
            &AddPrivateMethodConstantReturnType::new(),
            &run(
                "const FIRST = 'a'; const LAST = 1;",
                "",
                "if ($x) { return self::FIRST; } return self::LAST;",
            ),
            &run(
                "const FIRST = 'a'; const LAST = 1;",
                "",
                "if ($x) { return self::FIRST; } return self::LAST;",
            ),
        );
    }

    #[test]
    fn leaves_a_static_fetch_untouched() {
        assert_rule(
            &AddPrivateMethodConstantReturnType::new(),
            &run("const NAME = 'name';", "", "return static::NAME;"),
            &run("const NAME = 'name';", "", "return static::NAME;"),
        );
    }

    #[test]
    fn leaves_an_inherited_constant_untouched() {
        assert_rule(
            &AddPrivateMethodConstantReturnType::new(),
            &run("", "", "return self::NAME;"),
            &run("", "", "return self::NAME;"),
        );
    }

    #[test]
    fn leaves_another_class_s_constant_untouched() {
        assert_rule(
            &AddPrivateMethodConstantReturnType::new(),
            &run("const NAME = 'name';", "", "return Other::NAME;"),
            &run("const NAME = 'name';", "", "return Other::NAME;"),
        );
    }

    #[test]
    fn leaves_a_constant_referencing_another_constant_untouched() {
        assert_rule(
            &AddPrivateMethodConstantReturnType::new(),
            &run("const NAME = self::OTHER;", "", "return self::NAME;"),
            &run("const NAME = self::OTHER;", "", "return self::NAME;"),
        );
    }

    #[test]
    fn leaves_a_null_constant_untouched() {
        assert_rule(
            &AddPrivateMethodConstantReturnType::new(),
            &run("const NAME = null;", "", "return self::NAME;"),
            &run("const NAME = null;", "", "return self::NAME;"),
        );
    }

    #[test]
    fn types_a_constant_of_php_or_its_extensions() {
        let cases = [
            ("return PHP_EOL;", ": string"),
            ("return \\PHP_INT_MAX;", ": int"),
            ("return M_PI;", ": float"),
            (
                "if ($x) { return PASSWORD_ARGON2I; } return PASSWORD_DEFAULT;",
                ": string",
            ),
            // a constant PHP does not know stays untyped
            ("return SOME_UNKNOWN_CONSTANT;", ""),
        ];
        for (body, return_type) in cases {
            assert_rule(
                &AddPrivateMethodConstantReturnType::new(),
                &run("", "", body),
                &run("", return_type, body),
            );
        }
    }

    #[test]
    fn leaves_a_mixed_return_untouched() {
        assert_rule(
            &AddPrivateMethodConstantReturnType::new(),
            &run("const NAME = 'name';", "", "if ($x) { return $x; } return self::NAME;"),
            &run("const NAME = 'name';", "", "if ($x) { return $x; } return self::NAME;"),
        );
    }

    #[test]
    fn leaves_untyped_when_a_path_falls_through() {
        assert_rule(
            &AddPrivateMethodConstantReturnType::new(),
            &run("const NAME = 'name';", "", "if ($x) { return self::NAME; }"),
            &run("const NAME = 'name';", "", "if ($x) { return self::NAME; }"),
        );
    }

    #[test]
    fn types_from_a_constant_the_file_declares() {
        assert_rule(
            &AddPrivateMethodConstantReturnType::new(),
            &file_constant("namespace App;\n\nconst NAMES = [];", "", "return NAMES;"),
            &file_constant("namespace App;\n\nconst NAMES = [];", ": array", "return NAMES;"),
        );
    }

    #[test]
    fn types_from_a_fully_qualified_constant_the_file_declares() {
        assert_rule(
            &AddPrivateMethodConstantReturnType::new(),
            &file_constant("namespace App;\n\nconst LIMIT = 5;", "", "return \\App\\LIMIT;"),
            &file_constant("namespace App;\n\nconst LIMIT = 5;", ": int", "return \\App\\LIMIT;"),
        );
    }

    #[test]
    fn leaves_a_same_named_constant_of_another_namespace_untouched() {
        assert_rule(
            &AddPrivateMethodConstantReturnType::new(),
            &file_constant("namespace App;\n\nconst LIMIT = 5;", "", "return \\Other\\LIMIT;"),
            &file_constant("namespace App;\n\nconst LIMIT = 5;", "", "return \\Other\\LIMIT;"),
        );
    }

    #[test]
    fn leaves_a_file_constant_without_a_literal_value_untouched() {
        assert_rule(
            &AddPrivateMethodConstantReturnType::new(),
            &file_constant("namespace App;\n\nconst LIMIT = OTHER;", "", "return LIMIT;"),
            &file_constant("namespace App;\n\nconst LIMIT = OTHER;", "", "return LIMIT;"),
        );
    }

    #[test]
    fn public_protected_types_a_public_method() {
        assert_rule(
            &AddPrivateMethodConstantReturnType::public_protected(None, None),
            r#"<?php
class SomeClass
{
    public const NAME = 'name';

    public function run()
    {
        return self::NAME;
    }
}"#,
            r#"<?php
class SomeClass
{
    public const NAME = 'name';

    public function run(): string
    {
        return self::NAME;
    }
}"#,
        );
    }

    #[test]
    fn public_protected_leaves_a_method_a_native_interface_declares() {
        let source = r#"<?php
class SomeClass implements JsonSerializable
{
    public function jsonSerialize()
    {
        return null;
    }
}"#;
        assert_rule(
            &AddPrivateMethodConstantReturnType::public_protected(None, None),
            source,
            source,
        );
    }

    #[test]
    fn public_protected_types_null() {
        assert_rule(
            &AddPrivateMethodConstantReturnType::public_protected(None, None),
            r#"<?php
class SomeClass
{
    public function run()
    {
        return null;
    }
}"#,
            r#"<?php
class SomeClass
{
    public function run(): null
    {
        return null;
    }
}"#,
        );
    }

    #[test]
    fn public_protected_types_a_public_method_returning_a_file_constant() {
        assert_rule(
            &AddPrivateMethodConstantReturnType::public_protected(None, None),
            r#"<?php
namespace App;

const A = [];

class WithConstant
{
    public function run()
    {
        return A;
    }
}"#,
            r#"<?php
namespace App;

const A = [];

class WithConstant
{
    public function run(): array
    {
        return A;
    }
}"#,
        );
    }

    #[test]
    fn public_protected_types_a_method_a_subclass_overrides() {
        assert_rule(
            &AddPrivateMethodConstantReturnType::public_protected(None, None),
            r#"<?php
class SomeClass
{
    const NAME = 'name';

    protected function run()
    {
        return self::NAME;
    }
}

final class ChildClass extends SomeClass
{
    protected function run()
    {
        return 1;
    }
}"#,
            r#"<?php
class SomeClass
{
    const NAME = 'name';

    protected function run(): string
    {
        return self::NAME;
    }
}

final class ChildClass extends SomeClass
{
    protected function run()
    {
        return 1;
    }
}"#,
        );
    }

    #[test]
    fn public_protected_leaves_a_method_of_a_class_with_an_unknown_parent_untouched() {
        assert_rule(
            &AddPrivateMethodConstantReturnType::public_protected(None, None),
            r#"<?php
final class SomeClass extends VendorClass
{
    const NAME = 'name';

    public function run()
    {
        return self::NAME;
    }
}"#,
            r#"<?php
final class SomeClass extends VendorClass
{
    const NAME = 'name';

    public function run()
    {
        return self::NAME;
    }
}"#,
        );
    }

    #[test]
    fn public_protected_leaves_a_private_method_to_the_private_sibling() {
        assert_rule(
            &AddPrivateMethodConstantReturnType::public_protected(None, None),
            r#"<?php
final class SomeClass
{
    const NAME = 'name';

    private function run()
    {
        return self::NAME;
    }
}"#,
            r#"<?php
final class SomeClass
{
    const NAME = 'name';

    private function run()
    {
        return self::NAME;
    }
}"#,
        );
    }

    #[test]
    fn skips_below_php70() {
        let source = run("const NAME = 'name';", "", "return self::NAME;");
        assert_rule(
            &AddPrivateMethodConstantReturnType::with_version(Version::new(5, 6)),
            &source,
            &source,
        );
    }

    #[test]
    fn types_a_trait_method_returning_a_constant_of_the_trait() {
        assert_rule(
            &AddPrivateMethodConstantReturnType::public_protected(None, None),
            "<?php\ntrait Named\n{\n    const NAME = 'x';\n    public function name()\n    {\n        return self::NAME;\n    }\n}",
            "<?php\ntrait Named\n{\n    const NAME = 'x';\n    public function name(): string\n    {\n        return self::NAME;\n    }\n}",
        );
    }

    /// The public_protected rule, with the registry and signatures of the sources.
    fn with_sources(sources: &[&str]) -> AddPrivateMethodConstantReturnType {
        let mut registry = rustor_base::testing::registry(sources);
        registry.set_signatures(Arc::new(rustor_base::testing::collector(sources)));
        AddPrivateMethodConstantReturnType::public_protected(None, Some(Arc::new(registry)))
    }

    const COMMAND: &str = "<?php\nnamespace Vendor;\n\nclass Command\n{\n    public const SUCCESS = 0;\n}";
    const SOURCE: &str = "<?php\nnamespace App;\n\nuse Vendor\\Command;\n\nclass Run extends Command\n{\n    use Helps;\n\n    public function handle()\n    {\n        if (rand()) {\n            return Command::SUCCESS;\n        }\n        return self::SUCCESS;\n    }\n}";

    #[test]
    fn public_protected_types_from_a_constant_of_a_parent_class() {
        let helps = "<?php\nnamespace App;\n\ntrait Helps\n{\n}";
        assert_rule(
            &with_sources(&[COMMAND, helps, SOURCE]),
            SOURCE,
            &SOURCE.replace("handle()", "handle(): int"),
        );
    }

    #[test]
    fn public_protected_leaves_a_constant_a_used_trait_may_declare_untouched() {
        let helps = "<?php\nnamespace App;\n\ntrait Helps\n{\n    public const SUCCESS = 'yes';\n}";
        assert_rule(&with_sources(&[COMMAND, helps, SOURCE]), SOURCE, SOURCE);
        assert_rule(&with_sources(&[COMMAND, SOURCE]), SOURCE, SOURCE);
    }
}
