//! Reads and rewrites the members of a class body.

use std::collections::HashSet;

use php_parser::ast::{Arena, Identifier, IntoNode, Node, StmtClass, StmtClassMethod, Vec};
use php_parser::token::TokenId;
use php_parser::version::Version;
use php_parser::visitor::classresolver::Registry;
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};
use php_parser::{Config, parse};

use super::nodeutil::text;
use super::tokens::{self, Trivia};

/// The methods declared in the class body.
pub fn methods<'t, 'a>(class: &'t StmtClass<'a>) -> std::vec::Vec<&'t StmtClassMethod<'a>> {
    let statements = class.stmts.as_deref().unwrap_or_default();
    statements
        .iter()
        .filter_map(|statement| match statement {
            Node::StmtClassMethod(method) => Some(&**method),
            _ => None,
        })
        .collect()
}

/// Like [`methods`], with methods the caller may change.
pub fn methods_mut<'t, 'a>(class: &'t mut StmtClass<'a>) -> std::vec::Vec<&'t mut StmtClassMethod<'a>> {
    let statements = class.stmts.as_deref_mut().unwrap_or_default();
    statements
        .iter_mut()
        .filter_map(|statement| match statement {
            Node::StmtClassMethod(method) => Some(&mut **method),
            _ => None,
        })
        .collect()
}

/// Parses class member source, written with its leading line breaks and
/// indentation, into nodes ready to splice into a class body.
pub fn parse_members<'a>(arena: &'a Arena, code: &str) -> Option<Vec<'a, Node<'a>>> {
    let source = arena.alloc_str(&format!("<?php class Members {{{code}}}"));
    let parsed = parse(
        arena,
        source.as_bytes(),
        Config {
            version: Some(Version::new(8, 4)),
        },
    )
    .ok()?;
    if !parsed.errors.is_empty() {
        return None;
    }
    let Some(Node::Root(root)) = parsed.root else {
        return None;
    };
    match root.stmts.as_deref_mut()? {
        [Node::StmtClass(class)] => class.stmts.take(),
        _ => None,
    }
}

/// Whether a subclass may redeclare the method: false for a final class, or
/// when the registry proves no descendant declares it.
pub fn may_be_overridden(class: &StmtClass<'_>, method_name: &str, registry: Option<&Registry<'_, '_>>) -> bool {
    if is_final(class) {
        return false;
    }
    let (Some(class_fqn), Some(registry)) = (attributes_resolved_name(&class.attributes), registry) else {
        return true;
    };
    let (declared, resolvable) = registry.descendant_declares_method(class_fqn, method_name);
    declared || !resolvable
}

/// Whether a collected ancestor declares the method public or protected. A
/// vendor ancestor, such as PHPUnit's TestCase, is not collected and counts as
/// declaring none of the test's own methods.
pub fn inherits_method(class: &StmtClass<'_>, method_name: &str, registry: Option<&Registry<'_, '_>>) -> bool {
    let (Some(extends), Some(registry)) = (&class.extends, registry) else {
        return false;
    };
    let Some(parent_fqn) = resolved_name(extends) else {
        return true;
    };
    registry.inherits_visible_method(parent_fqn, method_name).0
}

fn is_final(class: &StmtClass<'_>) -> bool {
    class.modifiers.as_deref().unwrap_or_default().iter().any(|modifier| {
        matches!(modifier, Node::Identifier(identifier) if text(identifier.value).eq_ignore_ascii_case("final"))
    })
}

/// Method modifiers in the order Rector prints them.
const MODIFIER_ORDER: [(&str, TokenId); 6] = [
    ("final", TokenId::T_FINAL),
    ("abstract", TokenId::T_ABSTRACT),
    ("public", TokenId::T_PUBLIC),
    ("protected", TokenId::T_PROTECTED),
    ("private", TokenId::T_PRIVATE),
    ("static", TokenId::T_STATIC),
];

/// Lets change edit the lowercased modifier set of a method, then prints the
/// set back in Rector's order - final or abstract, visibility, static -
/// keeping the leading trivia on whichever token comes first.
pub fn rewrite_modifiers<'a>(
    arena: &'a Arena,
    method: &mut StmtClassMethod<'a>,
    change: impl FnOnce(&mut HashSet<String>),
) {
    let Some(function_tkn) = method.function_tkn else {
        return;
    };
    let mut modifiers = HashSet::new();
    let mut leading = function_tkn.free_floating;
    for (index, modifier) in method.modifiers.as_deref().unwrap_or_default().iter().enumerate() {
        let Node::Identifier(identifier) = modifier else {
            return;
        };
        if index == 0 {
            leading = identifier.identifier_tkn.and_then(|token| token.free_floating);
        }
        modifiers.insert(text(identifier.value).to_ascii_lowercase());
    }
    change(&mut modifiers);

    let mut rebuilt = Vec::new_in(arena);
    for (name, id) in MODIFIER_ORDER {
        if !modifiers.contains(name) {
            continue;
        }
        let trivia: Trivia<'a> = if rebuilt.is_empty() {
            leading
        } else {
            tokens::whitespace(arena, " ")
        };
        let token = tokens::with_trivia(arena, tokens::token(arena, id, name), trivia);
        rebuilt.push(
            Identifier {
                identifier_tkn: Some(token),
                value: token.value,
                ..Default::default()
            }
            .node(arena),
        );
    }
    let function_trivia = if rebuilt.is_empty() {
        leading
    } else {
        tokens::whitespace(arena, " ")
    };
    method.function_tkn = Some(tokens::with_trivia(arena, function_tkn, function_trivia));
    method.modifiers = Some(rebuilt);
}

#[cfg(test)]
mod tests {
    use php_parser::visitor::nsresolver::resolve_names;
    use php_parser::visitor::printer::Printer;

    use super::*;

    #[test]
    fn reads_inheritance() {
        let source = r"<?php
abstract class BaseTestCase extends \PHPUnit\Framework\TestCase
{
    public function testShared($value) {}
}

class OpenTest extends BaseTestCase
{
    public function testShared($value) {}
    public function testOwn($value) {}
    public function testRedeclared($value) {}
}

final class ChildTest extends OpenTest
{
    public function testRedeclared($value) {}
}

final class SealedTest extends \PHPUnit\Framework\TestCase
{
    public function testOwn($value) {}
}";
        let arena = Arena::new();
        let parsed = parse(
            &arena,
            source.as_bytes(),
            Config {
                version: Some(Version::new(8, 3)),
            },
        )
        .expect("version");
        let mut root = parsed.root.expect("root");
        resolve_names(&arena, &mut root);
        let mut registry = Registry::new();
        registry.collect_with_resolved_names(&root);

        let Node::Root(root_node) = &root else {
            panic!("no root");
        };
        let class = |name: &str| {
            root_node
                .stmts
                .as_deref()
                .unwrap_or_default()
                .iter()
                .find_map(|statement| match statement {
                    Node::StmtClass(class) if attributes_resolved_name(&class.attributes) == Some(name) => {
                        Some(&**class)
                    }
                    _ => None,
                })
                .expect("class")
        };

        let cases = [
            ("OpenTest", "testShared", false, true),
            ("OpenTest", "testOwn", false, false),
            ("OpenTest", "testRedeclared", true, false),
            ("SealedTest", "testOwn", false, false),
        ];
        for (class_name, method, overridden, inherited) in cases {
            let class = class(class_name);
            assert_eq!(
                may_be_overridden(class, method, Some(&registry)),
                overridden,
                "{class_name}::{method}"
            );
            assert_eq!(
                inherits_method(class, method, Some(&registry)),
                inherited,
                "{class_name}::{method}"
            );
        }
    }

    #[test]
    fn parses_members() {
        let arena = Arena::new();
        let members = parse_members(&arena, "\n    use SomeTrait;\n    public function run()\n    {\n    }");
        assert_eq!(members.map(|members| members.len()), Some(2));
        assert!(parse_members(&arena, "public function (").is_none());
    }

    #[test]
    fn rewrites_modifiers() {
        let arena = Arena::new();
        let source =
            "<?php class Some\n{\n    /** doc */\n    static protected function provide() {}\n    function run() {}\n}";
        let mut root = parse(
            &arena,
            source.as_bytes(),
            Config {
                version: Some(Version::new(8, 3)),
            },
        )
        .expect("version")
        .root
        .expect("root");
        let Node::Root(root_node) = &mut root else {
            panic!("no root");
        };
        let Some([Node::StmtClass(class)]) = root_node.stmts.as_deref_mut() else {
            panic!("no class");
        };
        for method in methods_mut(class) {
            rewrite_modifiers(&arena, method, |modifiers| {
                modifiers.remove("protected");
                modifiers.insert("public".to_string());
            });
        }

        let mut printer = Printer::new(std::vec::Vec::new());
        printer.print(&root).expect("print");
        assert_eq!(
            String::from_utf8(printer.into_inner()).expect("utf-8"),
            "<?php class Some\n{\n    /** doc */\n    public static function provide() {}\n\
             \x20   public function run() {}\n}"
        );
    }
}
