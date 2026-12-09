//! Declares configured parameter types on the methods of a class and its
//! subtypes, a port of Rector's AddParamTypeDeclarationRector. Only a class
//! that extends or implements something is touched, as the configured type
//! mimics a parent signature.

use std::sync::Arc;

use php_parser::ast::{Arena, Node, Parameter};
use php_parser::version::Version;
use serde_json::Value;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::configtype::{self, Position, Type};
use rustor_base::rule::internal::nodeutil::identifier_name;
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token, set_leading_trivia};
use rustor_base::rule::internal::objecttype::{Resolver, walk};
use rustor_base::rule::internal::tokens::{self, Trivia};

const ADD_PARAM_TYPE_DECLARATION_CLASS: &str = "Rector\\TypeDeclaration\\ValueObject\\AddParamTypeDeclaration";

struct ParamTypeDeclaration {
    class: String,
    method: String,
    position: usize,
    param_type: Type,
}

/// Declares the configured parameter types.
#[derive(Default)]
pub struct AddParamTypeDeclaration {
    php_version: Option<Version>,
    registry: Option<Arc<Registry>>,
    declarations: Vec<ParamTypeDeclaration>,
}

impl AddParamTypeDeclaration {
    /// Resolves class hierarchies declared in other files through the
    /// registry; no version means the latest.
    pub fn with_registry(php_version: Option<Version>, registry: Option<Arc<Registry>>) -> Self {
        AddParamTypeDeclaration {
            php_version,
            registry,
            declarations: Vec::new(),
        }
    }

    /// Reads AddParamTypeDeclaration objects; one whose type has no native
    /// form is skipped.
    pub fn configure(&mut self, configuration: &str) -> Result<(), String> {
        let items: Vec<Value> = serde_json::from_str(configuration).map_err(|error| error.to_string())?;
        self.declarations.clear();
        for item in &items {
            let field = |name: &str| item.get(name).and_then(Value::as_str).unwrap_or_default();
            if field("@class") != ADD_PARAM_TYPE_DECLARATION_CLASS {
                return Err(format!("unsupported configuration {:?}", field("@class")));
            }
            let position = item.get("position").and_then(Value::as_i64);
            let (class_name, method_name) = (field("className"), field("methodName"));
            let Some(position) = position.filter(|position| *position >= 0) else {
                return Err(format!("incomplete param type declaration {item}"));
            };
            if class_name.is_empty() || method_name.is_empty() {
                return Err(format!("incomplete param type declaration {item}"));
            }
            let Some(param_type) = configtype::parse(item.get("paramType").unwrap_or(&Value::Null)) else {
                continue;
            };
            self.declarations.push(ParamTypeDeclaration {
                class: class_name.strip_prefix('\\').unwrap_or(class_name).to_string(),
                method: method_name.to_string(),
                position: position as usize,
                param_type,
            });
        }
        Ok(())
    }

    fn declare<'a>(&self, arena: &'a Arena, parameter: &mut Parameter<'a>, new_type: &Type) {
        if let Some(current) = &parameter.r#type {
            match configtype::describe(current) {
                Some(current_type) if !current_type.equal(new_type) => {}
                _ => return,
            }
        }

        // mixed is the same as no type before PHP 8.0
        if new_type.is("mixed")
            && self
                .php_version
                .is_some_and(|version| version.less(&Version::new(8, 0)))
        {
            if let Some(current) = parameter.r#type.take() {
                let trivia = leading_token(&current).and_then(|token| token.free_floating);
                set_following_trivia(arena, parameter, trivia);
            }
            return;
        }

        let Some(mut type_node) = new_type.node(arena, Position::Param, self.php_version) else {
            return;
        };
        match &parameter.r#type {
            Some(current) => {
                let trivia = leading_token(current).and_then(|token| token.free_floating);
                set_leading_trivia(arena, &mut type_node, trivia);
            }
            None => {
                set_leading_trivia(arena, &mut type_node, following_trivia(parameter));
                set_following_trivia(arena, parameter, tokens::whitespace(arena, " "));
            }
        }
        parameter.r#type = Some(type_node);
    }
}

impl Rule for AddParamTypeDeclaration {
    fn name(&self) -> &'static str {
        "add-param-type-declaration"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self.declarations.is_empty() {
            return false;
        }

        let mut decisions: Vec<(usize, usize)> = Vec::new();
        {
            let resolver = Resolver::with_class_registry(root, self.registry.as_deref());
            walk(root, &mut |node, scope| {
                let Node::StmtClass(class) = node else {
                    return;
                };
                if class.extends.is_none() && class.implements.as_ref().is_none_or(|implements| implements.is_empty()) {
                    return;
                }
                for statement in class.stmts.iter().flatten() {
                    let Node::StmtClassMethod(method) = statement else {
                        continue;
                    };
                    let Some(name) = identifier_name(method.name.as_ref()) else {
                        continue;
                    };
                    let params = method.params.as_deref().unwrap_or_default();
                    for (index, declaration) in self.declarations.iter().enumerate() {
                        let Some(parameter) = params.get(declaration.position) else {
                            continue;
                        };
                        if name.eq_ignore_ascii_case(&declaration.method)
                            && resolver.is_subtype(&scope.class_name, &declaration.class)
                            && matches!(parameter, Node::Parameter(_))
                        {
                            decisions.push((address(parameter), index));
                        }
                    }
                }
            });
        }
        if decisions.is_empty() {
            return false;
        }

        inspect_mut(root, &mut |node| {
            let node_address = address(node);
            if let Node::Parameter(parameter) = node {
                for (_, index) in decisions.iter().filter(|(decided, _)| *decided == node_address) {
                    self.declare(context.arena, parameter, &self.declarations[*index].param_type);
                }
            }
            true
        });
        true
    }
}

fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

/// The trivia of the token printed right after a parameter's type: the
/// by-reference ampersand, the variadic dots or the variable.
fn following_trivia<'a>(parameter: &Parameter<'a>) -> Trivia<'a> {
    if let Some(token) = parameter.ampersand_tkn.or(parameter.variadic_tkn) {
        return token.free_floating;
    }
    parameter
        .var
        .as_ref()
        .and_then(leading_token)
        .and_then(|token| token.free_floating)
}

fn set_following_trivia<'a>(arena: &'a Arena, parameter: &mut Parameter<'a>, trivia: Trivia<'a>) {
    if let Some(token) = parameter.ampersand_tkn {
        parameter.ampersand_tkn = Some(tokens::with_trivia(arena, token, trivia));
    } else if let Some(token) = parameter.variadic_tkn {
        parameter.variadic_tkn = Some(tokens::with_trivia(arena, token, trivia));
    } else if let Some(var) = &mut parameter.var {
        set_leading_trivia(arena, var, trivia);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::version::Version;

    use super::AddParamTypeDeclaration;
    use rustor_base::classresolver::Registry;
    use rustor_base::testing::{assert_rule, with_root};

    /// Stands in for the Source directory of Rector's fixtures, declared in
    /// another file and known through the registry.
    const SOURCES: &str = r"<?php
namespace Source;
interface ParentInterfaceWithChangeTypeInterface {}
interface ParentTypeToMixed {}
interface ParserInterface { public function parse($code, \PhpParser\ErrorHandler $errorHandler = null); }
class ClassMetadataFactory {}
";

    const CONFIGURATION: &str = r#"[
	{"@class": "Rector\\TypeDeclaration\\ValueObject\\AddParamTypeDeclaration", "className": "Source\\ParentInterfaceWithChangeTypeInterface", "methodName": "process", "position": 0, "paramType": {"@class": "PHPStan\\Type\\StringType"}},
	{"@class": "Rector\\TypeDeclaration\\ValueObject\\AddParamTypeDeclaration", "className": "Source\\ParentInterfaceWithChangeTypeInterface", "methodName": "run", "position": 0, "paramType": {"@class": "PHPStan\\Type\\StringType"}},
	{"@class": "Rector\\TypeDeclaration\\ValueObject\\AddParamTypeDeclaration", "className": "Source\\ParserInterface", "methodName": "parse", "position": 0, "paramType": {"@class": "PHPStan\\Type\\StringType"}},
	{"@class": "Rector\\TypeDeclaration\\ValueObject\\AddParamTypeDeclaration", "className": "Source\\ClassMetadataFactory", "methodName": "setEntityManager", "position": 0, "paramType": {"@class": "PHPStan\\Type\\ObjectType", "className": "Doctrine\\ORM\\EntityManagerInterface", "classReflection": null}},
	{"@class": "Rector\\TypeDeclaration\\ValueObject\\AddParamTypeDeclaration", "className": "Source\\ParentTypeToMixed", "methodName": "process", "position": 0, "paramType": {"@class": "PHPStan\\Type\\MixedType", "isExplicitMixed": true, "subtractedType": null}},
	{"@class": "Rector\\TypeDeclaration\\ValueObject\\AddParamTypeDeclaration", "className": "Source\\ParserInterface", "methodName": "tokenize", "position": 1, "paramType": {"@class": "PHPStan\\Type\\UnionType", "types": [{"@class": "PHPStan\\Type\\NullType"}, {"@class": "PHPStan\\Type\\IntegerType"}]}},
	{"@class": "Rector\\TypeDeclaration\\ValueObject\\AddParamTypeDeclaration", "className": "Source\\ParserInterface", "methodName": "generic", "position": 0, "paramType": {"@class": "PHPStan\\Type\\Generic\\GenericObjectType", "types": []}}
]"#;

    fn rule(source: &str, configuration: &str, php_version: Option<Version>) -> AddParamTypeDeclaration {
        let mut registry = Registry::new();
        with_root(SOURCES, |_, root| registry.collect(root));
        with_root(source, |_, root| registry.collect(root));
        let mut rule = AddParamTypeDeclaration::with_registry(php_version, Some(Arc::new(registry)));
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
    fn types_the_configured_methods_of_an_implementation() {
        check(
            r"<?php namespace Fixture; use Source\ParentInterfaceWithChangeTypeInterface; class DetectedByParentInterface implements ParentInterfaceWithChangeTypeInterface { public function notChanged($name) {} public function process($name) {} public function run($name) {} }",
            r"<?php namespace Fixture; use Source\ParentInterfaceWithChangeTypeInterface; class DetectedByParentInterface implements ParentInterfaceWithChangeTypeInterface { public function notChanged($name) {} public function process(string $name) {} public function run(string $name) {} }",
        );
    }

    #[test]
    fn types_only_the_configured_position() {
        check(
            r"<?php namespace Fixture; use Source\ParserInterface; class SomeClassImplementingParserInterface implements ParserInterface { public function parse($code, \PhpParser\ErrorHandler $errorHandler = null) {} }",
            r"<?php namespace Fixture; use Source\ParserInterface; class SomeClassImplementingParserInterface implements ParserInterface { public function parse(string $code, \PhpParser\ErrorHandler $errorHandler = null) {} }",
        );
    }

    #[test]
    fn replaces_a_different_declared_type() {
        check(
            r"<?php namespace Fixture; use Doctrine\ORM\EntityManager; use Source\ClassMetadataFactory; class MyMetadataFactory extends ClassMetadataFactory { public function setEntityManager(EntityManager $emanager) { $this->em = $emanager; } }",
            r"<?php namespace Fixture; use Doctrine\ORM\EntityManager; use Source\ClassMetadataFactory; class MyMetadataFactory extends ClassMetadataFactory { public function setEntityManager(\Doctrine\ORM\EntityManagerInterface $emanager) { $this->em = $emanager; } }",
        );
    }

    #[test]
    fn adds_mixed() {
        check(
            r"<?php namespace Fixture; final class AddParamMixed implements \Source\ParentTypeToMixed { public function process($name) {} }",
            r"<?php namespace Fixture; final class AddParamMixed implements \Source\ParentTypeToMixed { public function process(mixed $name) {} }",
        );
    }

    #[test]
    fn drops_the_type_for_mixed_before_php_80() {
        check_version(
            r"<?php namespace Fixture; final class AddParamMixed implements \Source\ParentTypeToMixed { public function process(string $name) {} }",
            r"<?php namespace Fixture; final class AddParamMixed implements \Source\ParentTypeToMixed { public function process($name) {} }",
            Some(Version::new(7, 4)),
        );
    }

    #[test]
    fn adds_a_nullable_type_before_a_by_reference_parameter() {
        check(
            r"<?php namespace Fixture; class Parser implements \Source\ParserInterface { public function tokenize($code, &$tokens) {} }",
            r"<?php namespace Fixture; class Parser implements \Source\ParserInterface { public function tokenize($code, ?int &$tokens) {} }",
        );
    }

    #[test]
    fn skips_the_type_already_declared() {
        let source = r"<?php namespace Fixture; class Parser implements \Source\ParserInterface { public function tokenize($code, int|null $tokens) {} }";
        check(source, source);
    }

    #[test]
    fn skips_a_type_with_no_native_form() {
        let source = r"<?php namespace Fixture; class Parser implements \Source\ParserInterface { public function generic($code) {} }";
        check(source, source);
    }

    #[test]
    fn skips_a_class_extending_and_implementing_nothing() {
        let source =
            r"<?php namespace Source; class ClassMetadataFactory { public function setEntityManager($emanager) {} }";
        check(source, source);
    }

    #[test]
    fn skips_an_enum() {
        let source = r"<?php namespace Fixture; enum SkipEnum implements \Source\ParentTypeToMixed { public function process($a) {} }";
        check(source, source);
    }

    #[test]
    fn skips_an_unrelated_class() {
        let source = r"<?php namespace Fixture; class Other extends \Some\Base { public function process($name) {} }";
        check(source, source);
    }

    #[test]
    fn leaves_the_code_without_configuration() {
        let source = r"<?php class Parser implements \Source\ParserInterface { public function parse($code) {} }";
        assert_rule(&rule(source, "", None), source, source);
    }
}
