//! Adds an `\Iterator` return type to a PHPUnit data provider whose own body
//! yields. A data provider is a method of a test class that a
//! `@dataProvider name` tag or a `#[DataProvider('name')]` attribute in the same
//! class names. A provider a subclass overrides, or whose subclasses cannot be
//! proven, keeps no type.

use std::collections::HashSet;
use std::sync::Arc;

use php_parser::ast::{Node, StmtClass, StmtClassMethod};
use php_parser::version::Version;
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::docblock::method_leading_token;
use rustor_base::rule::internal::funccall::plain_string;
use rustor_base::rule::internal::methodreturn::{add_type, file_registry, overridden_methods_in};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect, inspect_mut, token_comments};

const ITERATOR_TYPE: &str = "\\Iterator";

const TEST_CASE_CLASSES: [&str; 2] = ["PHPUnit\\Framework\\TestCase", "PHPUnit_Framework_TestCase"];

const DATA_PROVIDER_ATTRIBUTES: [&str; 2] = [
    "phpunit\\framework\\attributes\\dataprovider",
    "codeception\\attribute\\dataprovider",
];

/// Types yielding data providers as `\Iterator`.
#[derive(Default)]
pub struct AddDataProviderIteratorReturnType {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
}

impl AddDataProviderIteratorReturnType {
    pub fn new(php_version: Option<Version>) -> Self {
        AddDataProviderIteratorReturnType {
            php_version,
            class_registry: None,
        }
    }

    /// Resolves the test case ancestry and subclasses against project-wide data.
    pub fn with_registry(php_version: Option<Version>, class_registry: Arc<Registry>) -> Self {
        AddDataProviderIteratorReturnType {
            php_version,
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for AddDataProviderIteratorReturnType {
    fn name(&self) -> &'static str {
        "add-data-provider-iterator-return-type"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["dataprovider"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(7, 0)))
        {
            return false;
        }
        let file_wide;
        let class_registry = match self.class_registry.as_deref() {
            Some(class_registry) => class_registry,
            None => {
                file_wide = file_registry(root);
                &file_wide
            }
        };

        let mut providers_to_type = HashSet::new();
        let mut overridden = None;
        let tree: &Node<'a> = root;
        inspect(tree, &mut |node| {
            let Node::StmtClass(class) = node else {
                return true;
            };
            if !is_test_class(class, class_registry) {
                return true;
            }
            let providers = data_provider_names(class);
            if providers.is_empty() {
                return true;
            }
            let overridden = overridden.get_or_insert_with(|| overridden_methods_in(tree, class_registry));
            for statement in class.stmts.iter().flatten() {
                let Node::StmtClassMethod(method) = statement else {
                    continue;
                };
                let pointer = std::ptr::from_ref::<StmtClassMethod<'a>>(method);
                if method.return_type.is_some() || overridden.contains(&pointer) {
                    continue;
                }
                if !identifier_name(method.name.as_ref()).is_some_and(|name| providers.contains(&name.to_lowercase())) {
                    continue;
                }
                let Some(Node::StmtStmtList(body)) = &method.stmt else {
                    continue;
                };
                if yields(body.stmts.as_deref().unwrap_or_default()) {
                    providers_to_type.insert(pointer as usize);
                }
            }
            true
        });
        if providers_to_type.is_empty() {
            return false;
        }

        let arena = context.arena;
        inspect_mut(root, &mut |node| {
            if let Node::StmtClassMethod(method) = node
                && providers_to_type.contains(&(std::ptr::from_ref::<StmtClassMethod<'a>>(method) as usize))
            {
                add_type(arena, method, ITERATOR_TYPE);
            }
            true
        });
        true
    }
}

fn is_test_class(class: &StmtClass<'_>, class_registry: &Registry) -> bool {
    let Some(extends) = &class.extends else {
        return false;
    };
    let class_fqn = attributes_resolved_name(&class.attributes);
    let parent_fqn = resolved_name(extends).unwrap_or_default();
    let parent_fqn = parent_fqn.strip_prefix('\\').unwrap_or(parent_fqn);
    TEST_CASE_CLASSES.iter().any(|test_case| {
        parent_fqn.eq_ignore_ascii_case(test_case)
            || class_fqn.is_some_and(|class_fqn| class_registry.is_subtype_of(class_fqn, test_case))
    })
}

/// The lowercased names of the methods the class's `@dataProvider` tags and
/// `#[DataProvider]` attributes point at.
fn data_provider_names(class: &StmtClass<'_>) -> HashSet<String> {
    let mut names = HashSet::new();
    for statement in class.stmts.iter().flatten() {
        let Node::StmtClassMethod(method) = statement else {
            continue;
        };
        for name in tagged_providers(&token_comments(method_leading_token(method))) {
            names.insert(name.to_lowercase());
        }
        for group in method.attr_groups.iter().flatten() {
            let Node::AttributeGroup(group) = group else {
                continue;
            };
            for attribute in group.attrs.iter().flatten() {
                let Node::Attribute(attribute) = attribute else {
                    continue;
                };
                let resolved = attribute.name.as_ref().and_then(resolved_name).unwrap_or_default();
                let resolved = resolved.strip_prefix('\\').unwrap_or(resolved).to_lowercase();
                if !DATA_PROVIDER_ATTRIBUTES.contains(&resolved.as_str()) {
                    continue;
                }
                if let Some(Node::Argument(argument)) = attribute.args.as_deref().unwrap_or_default().first()
                    && let Some(name) = argument.expr.as_ref().and_then(plain_string)
                {
                    names.insert(name.to_lowercase());
                }
            }
        }
    }
    names
}

/// The methods `@dataProvider` tags in the comments name, as
/// `@dataProvider\s+([A-Za-z_][A-Za-z0-9_]*)(?:\s|\*|$)` captures them.
fn tagged_providers(comments: &str) -> Vec<&str> {
    const TAG: &str = "@dataProvider";
    let bytes = comments.as_bytes();
    let mut names = Vec::new();
    let mut from = 0;
    while let Some(found) = comments[from..].find(TAG) {
        let start = from + found;
        from = start + 1;
        let mut position = start + TAG.len();
        let spaces = bytes[position..].iter().take_while(|byte| is_space(**byte)).count();
        if spaces == 0 {
            continue;
        }
        position += spaces;
        let name_start = position;
        if !bytes
            .get(position)
            .is_some_and(|byte| byte.is_ascii_alphabetic() || *byte == b'_')
        {
            continue;
        }
        position += bytes[position..]
            .iter()
            .take_while(|byte| byte.is_ascii_alphanumeric() || **byte == b'_')
            .count();
        let name_end = position;
        match bytes.get(position) {
            None => {}
            Some(byte) if is_space(*byte) || *byte == b'*' => position += 1,
            Some(_) => continue,
        }
        names.push(&comments[name_start..name_end]);
        from = position;
    }
    names
}

/// `\s` of Go's regexp.
fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\x0c' | b'\r')
}

/// Whether the statements yield in their own scope; a yield inside a nested
/// closure, function or class does not count.
fn yields(stmts: &[Node<'_>]) -> bool {
    let mut found = false;
    for stmt in stmts {
        inspect(stmt, &mut |node| {
            match node {
                Node::ExprYield(_) | Node::ExprYieldFrom(_) => found = true,
                Node::ExprClosure(_) | Node::ExprArrowFunction(_) | Node::StmtFunction(_) | Node::StmtClass(_) => {
                    return false;
                }
                _ => {}
            }
            !found
        });
    }
    found
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::AddDataProviderIteratorReturnType;
    use rustor_base::testing::assert_rule;

    #[test]
    fn applies() {
        let cases = [
            // types a provider named by a tag
            (
                "<?php\nuse PHPUnit\\Framework\\TestCase;\nfinal class SomeTest extends TestCase {\n    /**\n     * @dataProvider provideData\n     */\n    public function testIt($value) {}\n    public function provideData()\n    {\n        yield [5];\n    }\n}",
                "<?php\nuse PHPUnit\\Framework\\TestCase;\nfinal class SomeTest extends TestCase {\n    /**\n     * @dataProvider provideData\n     */\n    public function testIt($value) {}\n    public function provideData(): \\Iterator\n    {\n        yield [5];\n    }\n}",
            ),
            // types a provider named by an attribute
            (
                "<?php\nuse PHPUnit\\Framework\\Attributes\\DataProvider;\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    #[DataProvider('provideData')]\n    public function testIt($value) {}\n    public static function provideData() { yield [5]; }\n}",
                "<?php\nuse PHPUnit\\Framework\\Attributes\\DataProvider;\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase {\n    #[DataProvider('provideData')]\n    public function testIt($value) {}\n    public static function provideData(): \\Iterator { yield [5]; }\n}",
            ),
            // keeps a yielding method no test names
            (
                "<?php\nuse PHPUnit\\Framework\\TestCase;\nfinal class SomeTest extends TestCase {\n    public function testIt() {}\n    public function provideData() { yield [5]; }\n}",
                "<?php\nuse PHPUnit\\Framework\\TestCase;\nfinal class SomeTest extends TestCase {\n    public function testIt() {}\n    public function provideData() { yield [5]; }\n}",
            ),
            // keeps a provider returning an array
            (
                "<?php\nuse PHPUnit\\Framework\\TestCase;\nfinal class SomeTest extends TestCase {\n    /** @dataProvider provideData */\n    public function testIt($value) {}\n    public function provideData() { return [[5]]; }\n}",
                "<?php\nuse PHPUnit\\Framework\\TestCase;\nfinal class SomeTest extends TestCase {\n    /** @dataProvider provideData */\n    public function testIt($value) {}\n    public function provideData() { return [[5]]; }\n}",
            ),
            // keeps a provider with a return type
            (
                "<?php\nuse PHPUnit\\Framework\\TestCase;\nfinal class SomeTest extends TestCase {\n    /** @dataProvider provideData */\n    public function testIt($value) {}\n    public function provideData(): \\Generator { yield [5]; }\n}",
                "<?php\nuse PHPUnit\\Framework\\TestCase;\nfinal class SomeTest extends TestCase {\n    /** @dataProvider provideData */\n    public function testIt($value) {}\n    public function provideData(): \\Generator { yield [5]; }\n}",
            ),
            // keeps a non-test class
            (
                "<?php\nfinal class Some {\n    /** @dataProvider provideData */\n    public function testIt($value) {}\n    public function provideData() { yield [5]; }\n}",
                "<?php\nfinal class Some {\n    /** @dataProvider provideData */\n    public function testIt($value) {}\n    public function provideData() { yield [5]; }\n}",
            ),
            // keeps a provider a subclass overrides
            (
                "<?php\nuse PHPUnit\\Framework\\TestCase;\nabstract class BaseTest extends TestCase {\n    /** @dataProvider provideData */\n    public function testIt($value) {}\n    public function provideData() { yield [5]; }\n}\nfinal class SomeTest extends BaseTest {\n    public function provideData() { yield [6]; }\n}",
                "<?php\nuse PHPUnit\\Framework\\TestCase;\nabstract class BaseTest extends TestCase {\n    /** @dataProvider provideData */\n    public function testIt($value) {}\n    public function provideData() { yield [5]; }\n}\nfinal class SomeTest extends BaseTest {\n    public function provideData() { yield [6]; }\n}",
            ),
        ];
        for (source, expected) in cases {
            assert_rule(
                &AddDataProviderIteratorReturnType::new(Some(Version::new(8, 0))),
                source,
                expected,
            );
        }
    }
}
