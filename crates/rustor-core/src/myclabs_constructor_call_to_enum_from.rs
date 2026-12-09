//! Turns `new SomeEnum($value)` on a MyCLabs enum into `\SomeEnum::from($value)`, a port of Rector's
//! MyCLabsConstructorCallToEnumFromRector. `new self` and `new static` take the enclosing class name. Requires
//! PHP 8.1+. The class must be a scanned project class proven to extend `MyCLabs\Enum\Enum`, with no constructor
//! declared along its project ancestry, so the library constructor is the one called.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{ExprNew, ExprStaticCall, IntoNode, Node};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::enumcase::Prover;
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, identifier};
use rustor_base::rule::internal::nodewalk::{leading_token, replace};
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::tokens;

const ENUM_BASE: &str = "MyCLabs\\Enum\\Enum";

/// Turns MyCLabs enum instantiations into `from()` calls.
#[derive(Default)]
pub struct MyCLabsConstructorCallToEnumFrom {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
}

impl MyCLabsConstructorCallToEnumFrom {
    pub fn new() -> Self {
        Self::default()
    }

    /// Proves enum classes declared in other files.
    pub fn with_registry(php_version: Option<Version>, class_registry: Arc<Registry>) -> Self {
        MyCLabsConstructorCallToEnumFrom {
            php_version,
            class_registry: Some(class_registry),
        }
    }
}

impl Rule for MyCLabsConstructorCallToEnumFrom {
    fn name(&self) -> &'static str {
        "myclabs-constructor-call-to-enum-from"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 1)))
        {
            return false;
        }
        let registry = self.class_registry.as_deref();
        let mut class_names: HashMap<usize, String> = HashMap::new();
        {
            let resolver = Resolver::with_class_registry(root, registry);
            let prover = Prover::new(&resolver, registry, ENUM_BASE, &[]);
            objecttype::walk(root, &mut |node, scope| {
                let Node::ExprNew(new_expr) = node else {
                    return;
                };
                let Some(class) = new_expr.class.as_ref() else {
                    return;
                };
                if matches!(class, Node::StmtClass(_)) {
                    return;
                }
                let Some(types) = resolver.class_types(class, scope) else {
                    return;
                };
                let [class_name] = types.as_slice() else {
                    return;
                };
                let class_name = class_name.strip_prefix('\\').unwrap_or(class_name);
                if class_name.eq_ignore_ascii_case(ENUM_BASE)
                    || !resolver.is_subtype(class_name, ENUM_BASE)
                    || prover.has_own_constructor(class_name)
                {
                    return;
                }
                class_names.insert(address(new_expr), class_name.to_string());
            });
        }
        if class_names.is_empty() {
            return false;
        }

        let arena = context.arena;
        replace(root, &mut |node| {
            let Node::ExprNew(new_expr) = node else {
                return None;
            };
            let class_name = class_names.get(&address(new_expr))?;
            let trivia = leading_token(node).and_then(|leading| leading.free_floating);
            let Node::ExprNew(new_expr) = node else {
                return None;
            };
            Some(
                ExprStaticCall {
                    class: Some(fully_qualified_name(arena, class_name, trivia)),
                    double_colon_tkn: Some(tokens::token(arena, TokenId::T_PAAMAYIM_NEKUDOTAYIM, "::")),
                    call: Some(identifier(arena, TokenId::T_STRING, "from")),
                    open_parenthesis_tkn: Some(
                        new_expr
                            .open_parenthesis_tkn
                            .unwrap_or_else(|| tokens::char_token(arena, b'(')),
                    ),
                    args: new_expr.args.take(),
                    separator_tkns: new_expr.separator_tkns.take(),
                    close_parenthesis_tkn: Some(
                        new_expr
                            .close_parenthesis_tkn
                            .unwrap_or_else(|| tokens::char_token(arena, b')')),
                    ),
                    ..Default::default()
                }
                .node(arena),
            )
        });
        true
    }
}

fn address(new_expr: &ExprNew<'_>) -> usize {
    std::ptr::from_ref(new_expr) as usize
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::ast::Arena;
    use php_parser::version::Version;
    use php_parser::{Config, parse};

    use super::MyCLabsConstructorCallToEnumFrom;
    use rustor_base::classresolver::Registry;
    use rustor_base::rector::{FileContext, Rule};
    use rustor_base::testing::print;

    /// Stand in for the Source directory of Rector's fixtures, declared in another file and known through the
    /// registry.
    const SOURCES: &str = r"<?php
namespace Source;
use MyCLabs\Enum\Enum;
final class SomeEnum extends Enum { const VALUE = 'value'; }
final class SomeEnumWithConstructor extends Enum { const VALUE = 'value'; public function __construct($value) { parent::__construct($value); } }
class BaseEnum extends Enum { private function __construct($value) {} }
final class ChildEnum extends BaseEnum {}
final class SomeClass {}
";

    fn apply_and_print(source: &str, php_version: Version) -> String {
        let arena = Arena::new();
        let config = || Config {
            version: Some(Version::new(8, 1)),
        };
        let mut registry = Registry::new();
        let mut sources_root = parse(&arena, SOURCES.as_bytes(), config())
            .expect("supported version")
            .root
            .expect("root node");
        FileContext::new(&arena, &mut sources_root);
        registry.collect(&sources_root);

        let mut root = parse(&arena, source.as_bytes(), config())
            .expect("supported version")
            .root
            .expect("root node");
        let context = FileContext::new(&arena, &mut root);
        registry.collect(&root);

        let before = print(&root);
        let changed = MyCLabsConstructorCallToEnumFrom::with_registry(Some(php_version), Arc::new(registry))
            .apply(&mut root, &context);
        let after = print(&root);
        assert!(changed || before == after, "changed the tree but returned false");
        after
    }

    fn check(source: &str, expected: &str) {
        let actual = apply_and_print(source, Version::new(8, 1));
        assert_eq!(actual, expected, "\nexpected:\n{expected}\n\ngot:\n{actual}");
    }

    #[test]
    fn turns_a_constructor_call_into_from() {
        check(
            r"<?php namespace Fixture; use Source\SomeEnum; function run(): SomeEnum { return new SomeEnum('value'); }",
            r"<?php namespace Fixture; use Source\SomeEnum; function run(): SomeEnum { return \Source\SomeEnum::from('value'); }",
        );
    }

    #[test]
    fn names_the_enclosing_class_for_self_and_static() {
        check(
            r"<?php namespace Fixture; class Some extends \MyCLabs\Enum\Enum { const VALUE = 'value'; public static function a(): self { return new self('value'); } public static function b(): static { return new static('value'); } }",
            r"<?php namespace Fixture; class Some extends \MyCLabs\Enum\Enum { const VALUE = 'value'; public static function a(): self { return \Fixture\Some::from('value'); } public static function b(): static { return \Fixture\Some::from('value'); } }",
        );
    }

    #[test]
    fn keeps_a_class_with_its_own_constructor() {
        check(
            r"<?php namespace Fixture; use Source\SomeEnumWithConstructor; $enum = new SomeEnumWithConstructor('value');",
            r"<?php namespace Fixture; use Source\SomeEnumWithConstructor; $enum = new SomeEnumWithConstructor('value');",
        );
    }

    #[test]
    fn keeps_a_class_inheriting_a_private_constructor() {
        check(
            r"<?php namespace Fixture; use Source\ChildEnum; $enum = new ChildEnum('value');",
            r"<?php namespace Fixture; use Source\ChildEnum; $enum = new ChildEnum('value');",
        );
    }

    #[test]
    fn keeps_a_class_that_is_no_enum() {
        check(
            r"<?php namespace Fixture; use Source\SomeClass; $object = new SomeClass();",
            r"<?php namespace Fixture; use Source\SomeClass; $object = new SomeClass();",
        );
    }

    #[test]
    fn keeps_an_unknown_class() {
        check(
            r"<?php namespace Fixture; use Unknown\SomeEnum; $enum = new SomeEnum('value');",
            r"<?php namespace Fixture; use Unknown\SomeEnum; $enum = new SomeEnum('value');",
        );
    }

    #[test]
    fn skips_old_version() {
        let source = r"<?php namespace Fixture; use Source\SomeEnum; $enum = new SomeEnum('value');";
        assert_eq!(apply_and_print(source, Version::new(8, 0)), source);
    }
}
