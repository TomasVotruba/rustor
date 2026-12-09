//! Declares configured return types on the methods of a class and its
//! subtypes, a port of Rector's AddReturnTypeDeclarationRector. A return type
//! already declared stays when it is the configured type or narrower; one whose
//! relation to the configured type depends on a class hierarchy is left alone.

use std::sync::Arc;

use php_parser::ast::{Arena, Node, StmtClassMethod};
use php_parser::version::Version;
use serde_json::Value;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::configtype::{self, Position, Type};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token, set_leading_trivia};
use rustor_base::rule::internal::objecttype::{Resolver, walk};
use rustor_base::rule::internal::tokens;

const ADD_RETURN_TYPE_DECLARATION_CLASS: &str = "Rector\\TypeDeclaration\\ValueObject\\AddReturnTypeDeclaration";

struct ReturnTypeDeclaration {
    class: String,
    method: String,
    return_type: Type,
}

/// Declares the configured return types.
#[derive(Default)]
pub struct AddReturnTypeDeclaration {
    php_version: Option<Version>,
    registry: Option<Arc<Registry>>,
    declarations: Vec<ReturnTypeDeclaration>,
}

impl AddReturnTypeDeclaration {
    /// Resolves class hierarchies declared in other files through the
    /// registry; no version means the latest.
    pub fn with_registry(php_version: Option<Version>, registry: Option<Arc<Registry>>) -> Self {
        AddReturnTypeDeclaration {
            php_version,
            registry,
            declarations: Vec::new(),
        }
    }

    /// Reads AddReturnTypeDeclaration objects; one whose type has no native
    /// form is skipped.
    pub fn configure(&mut self, configuration: &str) -> Result<(), String> {
        let items: Vec<Value> = serde_json::from_str(configuration).map_err(|error| error.to_string())?;
        self.declarations.clear();
        for item in &items {
            let field = |name: &str| item.get(name).and_then(Value::as_str).unwrap_or_default();
            if field("@class") != ADD_RETURN_TYPE_DECLARATION_CLASS {
                return Err(format!("unsupported configuration {:?}", field("@class")));
            }
            let (class_name, method_name) = (field("class"), field("method"));
            if class_name.is_empty() || method_name.is_empty() {
                return Err(format!("incomplete return type declaration {item}"));
            }
            let Some(return_type) = configtype::parse(item.get("returnType").unwrap_or(&Value::Null)) else {
                continue;
            };
            self.declarations.push(ReturnTypeDeclaration {
                class: class_name.strip_prefix('\\').unwrap_or(class_name).to_string(),
                method: method_name.to_string(),
                return_type,
            });
        }
        Ok(())
    }

    fn declare<'a>(
        &self,
        arena: &'a Arena,
        method: &mut StmtClassMethod<'a>,
        declaration: &ReturnTypeDeclaration,
        class_name: &str,
    ) -> bool {
        let new_type = &declaration.return_type;
        if new_type.is("mixed") {
            // a subtype keeps the return type it narrowed to
            if !declaration.class.eq_ignore_ascii_case(class_name) && method.return_type.is_some() {
                return false;
            }
            if self
                .php_version
                .is_some_and(|version| version.less(&Version::new(8, 0)))
            {
                method.return_type = None;
                method.colon_tkn = None;
                return true;
            }
        }

        let mut leading = tokens::whitespace(arena, " ");
        if let Some(current) = &method.return_type {
            match configtype::describe(current) {
                Some(current_type) if !current_type.within(new_type) && current_type.is_builtin() => {}
                _ => return false,
            }
            if let Some(token) = leading_token(current) {
                leading = token.free_floating;
            }
        }

        let Some(mut type_node) = new_type.node(arena, Position::Return, self.php_version) else {
            return false;
        };
        set_leading_trivia(arena, &mut type_node, leading);
        method.return_type = Some(type_node);
        true
    }
}

impl Rule for AddReturnTypeDeclaration {
    fn name(&self) -> &'static str {
        "add-return-type-declaration"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self.declarations.is_empty() {
            return false;
        }

        let mut decisions: Vec<(usize, usize, String)> = Vec::new();
        {
            let resolver = Resolver::with_class_registry(root, self.registry.as_deref());
            walk(root, &mut |node, scope| {
                let Node::StmtClass(class) = node else {
                    return;
                };
                for statement in class.stmts.iter().flatten() {
                    let Node::StmtClassMethod(method) = statement else {
                        continue;
                    };
                    let Some(name) = identifier_name(method.name.as_ref()) else {
                        continue;
                    };
                    for (index, declaration) in self.declarations.iter().enumerate() {
                        if name.eq_ignore_ascii_case(&declaration.method)
                            && resolver.is_subtype(&scope.class_name, &declaration.class)
                        {
                            decisions.push((address(statement), index, scope.class_name.clone()));
                        }
                    }
                }
            });
        }
        if decisions.is_empty() {
            return false;
        }

        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let node_address = address(node);
            if let Node::StmtClassMethod(method) = node {
                for (_, index, class_name) in decisions.iter().filter(|(decided, ..)| *decided == node_address) {
                    changed |= self.declare(context.arena, method, &self.declarations[*index], class_name);
                }
            }
            true
        });
        changed
    }
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::version::Version;

    use super::AddReturnTypeDeclaration;
    use rustor_base::classresolver::Registry;
    use rustor_base::testing::{assert_rule, with_root};

    /// Stands in for the Source directory of Rector's fixtures, declared in
    /// another file and known through the registry.
    const SOURCES: &str = r"<?php
namespace Source;
interface DataTransformerInterface { public function transform(); }
interface FileInterface {}
interface FolderInterface {}
interface FormTypeInterface { public function getParent(); }
abstract class PHPUnitTestCase {}
abstract class FirstChildPHPUnitTestCase extends PHPUnitTestCase {}
";

    const CONFIGURATION: &str = r#"[
	{"@class": "Rector\\TypeDeclaration\\ValueObject\\AddReturnTypeDeclaration", "class": "Source\\PHPUnitTestCase", "method": "tearDown", "returnType": {"@class": "PHPStan\\Type\\VoidType"}},
	{"@class": "Rector\\TypeDeclaration\\ValueObject\\AddReturnTypeDeclaration", "class": "Fixture\\ReturnTheMixed", "method": "create", "returnType": {"@class": "PHPStan\\Type\\MixedType", "isExplicitMixed": true, "subtractedType": null}},
	{"@class": "Rector\\TypeDeclaration\\ValueObject\\AddReturnTypeDeclaration", "class": "Fixture\\ReturnOfStatic", "method": "create", "returnType": {"@class": "Rector\\StaticTypeMapper\\ValueObject\\Type\\SimpleStaticType", "className": "Fixture\\ReturnOfStatic"}},
	{"@class": "Rector\\TypeDeclaration\\ValueObject\\AddReturnTypeDeclaration", "class": "Source\\DataTransformerInterface", "method": "transform", "returnType": {"@class": "PHPStan\\Type\\MixedType", "isExplicitMixed": false, "subtractedType": null}},
	{"@class": "Rector\\TypeDeclaration\\ValueObject\\AddReturnTypeDeclaration", "class": "Source\\FormTypeInterface", "method": "getParent", "returnType": {"@class": "PHPStan\\Type\\UnionType", "types": [{"@class": "PHPStan\\Type\\NullType"}, {"@class": "PHPStan\\Type\\StringType"}]}},
	{"@class": "Rector\\TypeDeclaration\\ValueObject\\AddReturnTypeDeclaration", "class": "Source\\FolderInterface", "method": "create", "returnType": {"@class": "PHPStan\\Type\\UnionType", "types": [{"@class": "PHPStan\\Type\\NullType"}, {"@class": "PHPStan\\Type\\ObjectType", "className": "Source\\FileInterface"}]}},
	{"@class": "Rector\\TypeDeclaration\\ValueObject\\AddReturnTypeDeclaration", "class": "Fixture\\SkipAlreadyStaticReturn", "method": "transform", "returnType": {"@class": "Rector\\StaticTypeMapper\\ValueObject\\Type\\SimpleStaticType", "className": "Fixture\\SkipAlreadyStaticReturn"}},
	{"@class": "Rector\\TypeDeclaration\\ValueObject\\AddReturnTypeDeclaration", "class": "Fixture\\ReturnDifferentOverStatic", "method": "transform", "returnType": {"@class": "Rector\\StaticTypeMapper\\ValueObject\\Type\\SimpleStaticType", "className": "Fixture\\ReturnDifferentOverStatic"}}
]"#;

    fn rule(source: &str, configuration: &str, php_version: Option<Version>) -> AddReturnTypeDeclaration {
        let mut registry = Registry::new();
        with_root(SOURCES, |_, root| registry.collect(root));
        with_root(source, |_, root| registry.collect(root));
        let mut rule = AddReturnTypeDeclaration::with_registry(php_version, Some(Arc::new(registry)));
        if !configuration.is_empty() {
            rule.configure(configuration).expect("configure");
        }
        rule
    }

    fn check_version(source: &str, expected: &str, php_version: Option<Version>) {
        assert_rule(&rule(source, CONFIGURATION, php_version), source, expected);
    }

    fn check(source: &str, expected: &str) {
        check_version(source, expected, None);
    }

    #[test]
    fn adds_void_through_a_chain_of_parents_in_the_same_file() {
        check(
            "<?php\nnamespace {\n    abstract class Abstract_Test_Case extends \\Source\\PHPUnitTestCase { protected function tearDown() {} }\n}\nnamespace Fixture {\n    final class FinalTestCase extends \\Abstract_Test_Case { public function tearDown() {} }\n}",
            "<?php\nnamespace {\n    abstract class Abstract_Test_Case extends \\Source\\PHPUnitTestCase { protected function tearDown(): void {} }\n}\nnamespace Fixture {\n    final class FinalTestCase extends \\Abstract_Test_Case { public function tearDown(): void {} }\n}",
        );
    }

    #[test]
    fn adds_void_through_a_parent_in_another_file() {
        check(
            r"<?php namespace Fixture; use Source\FirstChildPHPUnitTestCase; class FirstChild extends FirstChildPHPUnitTestCase { public function tearDown() {} }",
            r"<?php namespace Fixture; use Source\FirstChildPHPUnitTestCase; class FirstChild extends FirstChildPHPUnitTestCase { public function tearDown(): void {} }",
        );
    }

    #[test]
    fn adds_a_nullable_object_type() {
        check(
            r"<?php namespace Fixture; use Source\FolderInterface; class NullWithObjectType implements FolderInterface { public function create(string $fileName) {} }",
            r"<?php namespace Fixture; use Source\FolderInterface; class NullWithObjectType implements FolderInterface { public function create(string $fileName): ?\Source\FileInterface {} }",
        );
    }

    #[test]
    fn replaces_a_different_builtin_type_with_static() {
        check(
            r"<?php namespace Fixture; final class ReturnDifferentOverStatic { public function transform(): string {} }",
            r"<?php namespace Fixture; final class ReturnDifferentOverStatic { public function transform(): static {} }",
        );
    }

    #[test]
    fn adds_static() {
        check(
            r"<?php namespace Fixture; final class ReturnOfStatic { public function create() {} }",
            r"<?php namespace Fixture; final class ReturnOfStatic { public function create(): static {} }",
        );
    }

    #[test]
    fn adds_mixed() {
        check(
            r"<?php namespace Fixture; final class ReturnTheMixed { public function create() {} }",
            r"<?php namespace Fixture; final class ReturnTheMixed { public function create(): mixed {} }",
        );
    }

    #[test]
    fn drops_the_type_for_mixed_before_php_80() {
        check_version(
            r"<?php namespace Fixture; final class ReturnTheMixed { public function create(): string {} }",
            r"<?php namespace Fixture; final class ReturnTheMixed { public function create() {} }",
            Some(Version::new(7, 4)),
        );
    }

    #[test]
    fn skips_static_already_declared() {
        let source = r"<?php namespace Fixture; final class SkipAlreadyStaticReturn { public function transform(): static { return $this; } }";
        check(source, source);
    }

    #[test]
    fn skips_mixed_over_a_type_a_subtype_declares() {
        let source = r"<?php namespace Fixture; use Source\DataTransformerInterface; final class MyDataTransformer implements DataTransformerInterface { public function transform(): string { return 'foo'; } }";
        check(source, source);
    }

    #[test]
    fn skips_a_narrower_type() {
        let source = r"<?php namespace Fixture; use Source\FormTypeInterface; final class MyFormType implements FormTypeInterface { public function getParent(): string { return 'foo'; } }";
        check(source, source);
    }

    #[test]
    fn skips_a_declared_class_type() {
        let source = r"<?php namespace Fixture; class OtherFolder implements \Source\FolderInterface { public function create(): \Some\File {} }";
        check(source, source);
    }

    #[test]
    fn skips_static_before_php_80() {
        let source = r"<?php namespace Fixture; final class ReturnOfStatic { public function create() {} }";
        check_version(source, source, Some(Version::new(7, 4)));
    }

    #[test]
    fn skips_an_unrelated_class() {
        let source = r"<?php namespace Fixture; class Other { public function tearDown() {} }";
        check(source, source);
    }

    #[test]
    fn leaves_the_code_without_configuration() {
        let source = r"<?php class Child extends \Source\PHPUnitTestCase { public function tearDown() {} }";
        assert_rule(&rule(source, "", None), source, source);
    }
}
