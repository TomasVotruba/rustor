//! Turns the Spatie enum API into native enum syntax - port of Rector's SpatieEnumMethodCallToEnumConstRector:
//! `StatusEnum::draft()` becomes `\StatusEnum::DRAFT`, and `->getName()` or `->label()` and `->getValue()` or
//! `->value()` on it become `->name` and `->value`. It requires PHP 8.1+.
//!
//! The enum class must be a scanned project class proven to extend Spatie\Enum\Enum, and the magic
//! `StatusEnum::draft()` must name no method declared along its project ancestry, so the library answers it
//! from a @method tag.

use std::collections::HashMap;
use std::sync::Arc;

use php_parser::ast::{ExprPropertyFetch, ExprStaticCall, IntoNode, Node};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::enumcase::{self, Prover};
use rustor_base::rule::internal::nodeutil::{identifier, identifier_name};
use rustor_base::rule::internal::nodewalk::replace;
use rustor_base::rule::internal::objecttype::{self, Resolver};

const ENUM_BASE: &str = "Spatie\\Enum\\Enum";

/// The static methods Spatie\Enum\Enum declares itself, and the ones Rector leaves alone.
const LIBRARY_METHODS: &[&str] = &[
    "from",
    "tryFrom",
    "make",
    "toArray",
    "toValues",
    "toLabels",
    "cases",
    "values",
    "labels",
    "keys",
    "isValid",
    "search",
    "assertValidValue",
    "__callStatic",
];

/// Rewrites Spatie enum calls to native enum syntax.
#[derive(Default)]
pub struct SpatieEnumMethodCallToEnumConst {
    php_version: Option<Version>,
    registry: Option<Arc<Registry>>,
}

impl SpatieEnumMethodCallToEnumConst {
    /// Proves enum classes declared in other files.
    pub fn with_registry(php_version: Option<Version>, registry: Option<Arc<Registry>>) -> Self {
        SpatieEnumMethodCallToEnumConst { php_version, registry }
    }
}

/// The enum property a getter method becomes.
fn property(method_name: &str) -> Option<&'static str> {
    match method_name {
        "getName" | "label" => Some("name"),
        "getValue" | "value" => Some("value"),
        _ => None,
    }
}

impl Rule for SpatieEnumMethodCallToEnumConst {
    fn name(&self) -> &'static str {
        "spatie-enum-method-call-to-enum-const"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 1)))
        {
            return false;
        }
        // static call address -> enum class and magic method name
        let mut cases: HashMap<usize, (String, String)> = HashMap::new();
        {
            let tree = &*root;
            let registry = self.registry.as_deref();
            let resolver = Resolver::with_class_registry(tree, registry);
            let prover = Prover::new(&resolver, registry, ENUM_BASE, LIBRARY_METHODS);
            objecttype::walk(tree, &mut |node, scope| {
                let call = match node {
                    Node::ExprStaticCall(_) => node,
                    Node::ExprMethodCall(method_call) => match &method_call.var {
                        Some(receiver @ Node::ExprStaticCall(_)) => receiver,
                        _ => return,
                    },
                    _ => return,
                };
                if let Node::ExprStaticCall(static_call) = call
                    && let Some(magic) = prover.magic_call(call, scope)
                {
                    cases.insert(address(static_call), magic);
                }
            });
        }
        if cases.is_empty() {
            return false;
        }

        let arena = context.arena;
        let rewrite = |node: &mut Node<'a>| -> Option<Node<'a>> {
            match node {
                Node::ExprStaticCall(call) => {
                    let (class_name, method_name) = cases.get(&address(call))?;
                    enumcase::case_fetch(arena, call, class_name, &method_name.to_uppercase())
                }
                Node::ExprMethodCall(method_call) => {
                    let property = identifier_name(method_call.method.as_ref()).and_then(property)?;
                    if method_call
                        .args
                        .as_deref()
                        .is_some_and(|arguments| !arguments.is_empty())
                    {
                        return None;
                    }
                    let Some(Node::ExprStaticCall(call)) = method_call.var.as_mut() else {
                        return None;
                    };
                    let (class_name, method_name) = cases.get(&address(call))?;
                    let fetch = enumcase::case_fetch(arena, call, class_name, &method_name.to_uppercase())?;
                    Some(
                        ExprPropertyFetch {
                            var: Some(fetch),
                            object_operator_tkn: method_call.object_operator_tkn,
                            prop: Some(identifier(arena, TokenId::T_STRING, property)),
                            ..Default::default()
                        }
                        .node(arena),
                    )
                }
                _ => None,
            }
        };
        let mut changed = false;
        replace(root, &mut |node| {
            let replaced = rewrite(node);
            changed |= replaced.is_some();
            replaced
        });
        changed
    }
}

fn address(call: &ExprStaticCall<'_>) -> usize {
    std::ptr::from_ref(call) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::{apply_and_print, with_root};

    const SOURCES: &str = r"<?php
namespace Source;
use Spatie\Enum\Enum;
/**
 * @method static self draft()
 * @method static self archived()
 */
class StatusEnum extends Enum { public static function custom(): self { return self::draft(); } }
";

    fn apply(source: &str, php_version: Version) -> String {
        let mut registry = Registry::new();
        with_root(SOURCES, |_, root| registry.collect(root));
        with_root(source, |_, root| registry.collect(root));
        let rule = SpatieEnumMethodCallToEnumConst::with_registry(Some(php_version), Some(Arc::new(registry)));
        apply_and_print(&rule, source)
    }

    fn check(source: &str, expected: &str) {
        assert_eq!(apply(source, Version::new(8, 1)), expected);
    }

    #[test]
    fn turns_a_magic_static_call_into_an_upper_cased_case_fetch() {
        check(
            r"<?php namespace Fixture; $archived = \Source\StatusEnum::archived();",
            r"<?php namespace Fixture; $archived = \Source\StatusEnum::ARCHIVED;",
        );
    }

    #[test]
    fn turns_getters_into_name_and_value() {
        check(
            r"<?php namespace Fixture; use Source\StatusEnum; $a = StatusEnum::archived()->getName(); $b = StatusEnum::draft()->label(); $c = StatusEnum::draft()->getValue(); $d = StatusEnum::draft()->value;",
            r"<?php namespace Fixture; use Source\StatusEnum; $a = \Source\StatusEnum::ARCHIVED->name; $b = \Source\StatusEnum::DRAFT->name; $c = \Source\StatusEnum::DRAFT->value; $d = \Source\StatusEnum::DRAFT->value;",
        );
    }

    #[test]
    fn keeps_a_static_method_the_enum_declares() {
        let source = r"<?php namespace Fixture; use Source\StatusEnum; $status = StatusEnum::custom(); $all = StatusEnum::toArray();";
        check(source, source);
    }

    #[test]
    fn keeps_a_getter_on_a_variable() {
        let source = r"<?php namespace Fixture; use Source\StatusEnum; function run(StatusEnum $status) { return $status->getValue(); }";
        check(source, source);
    }

    #[test]
    fn keeps_an_unknown_class() {
        let source = r"<?php namespace Fixture; $archived = \Unknown\StatusEnum::archived();";
        check(source, source);
    }

    #[test]
    fn skips_old_version() {
        let source = r"<?php namespace Fixture; $archived = \Source\StatusEnum::archived();";
        assert_eq!(apply(source, Version::new(8, 0)), source);
    }
}
