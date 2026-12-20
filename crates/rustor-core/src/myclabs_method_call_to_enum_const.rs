//! Turns the MyCLabs enum API into native enum syntax, a port of Rector's MyCLabsMethodCallToEnumConstRector:
//! `SomeEnum::VALUE()` becomes `\SomeEnum::VALUE`, `->getKey()` and `->getValue()` become `->name` and
//! `->value`, and `$a->equals($b)` becomes `$a === $b`. Requires PHP 8.1+.
//!
//! The enum class must be a scanned project class proven to extend `MyCLabs\Enum\Enum`, a magic
//! `SomeEnum::VALUE()` must name no method declared along its project ancestry, and a receiver must be such a
//! call, a local whose only assignment is one, a variable or property proven an enum, or - given the project's
//! class signatures - a call to a method declaring an enum class, or self on one, as its return type.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use php_parser::ast::{Arena, ExprBinaryIdentical, ExprPropertyFetch, IntoNode, Node};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::classresolver::Registry;
use rustor_base::classsignature::Collector;
use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::enumcase::{self, Prover};
use rustor_base::rule::internal::literalvariable;
use rustor_base::rule::internal::localvalue::sole_definition;
use rustor_base::rule::internal::nodeutil::{identifier, identifier_name};
use rustor_base::rule::internal::nodewalk::{leading_token, replace_with_parent, set_leading_trivia};
use rustor_base::rule::internal::precedence;
use rustor_base::rule::internal::scope::{self, Scope};
use rustor_base::rule::internal::tokens;
use rustor_base::rule::internal::types::Types;

const ENUM_BASE: &str = "MyCLabs\\Enum\\Enum";

/// The methods `MyCLabs\Enum\Enum` declares itself.
const LIBRARY_METHODS: &[&str] = &[
    "from",
    "values",
    "keys",
    "isValid",
    "isValidKey",
    "search",
    "toArray",
    "assertValidValue",
    "assertValidKey",
    "getValue",
    "getKey",
    "equals",
    "jsonSerialize",
    "__toString",
    "__callStatic",
];

/// Rewrites MyCLabs enum calls to native enum syntax.
#[derive(Default)]
pub struct MyCLabsMethodCallToEnumConst {
    php_version: Option<Version>,
    class_registry: Option<Arc<Registry>>,
    signatures: Option<Arc<Collector>>,
}

impl MyCLabsMethodCallToEnumConst {
    pub fn new() -> Self {
        Self::default()
    }

    /// Proves enum classes declared in other files.
    pub fn with_registry(php_version: Option<Version>, class_registry: Arc<Registry>) -> Self {
        MyCLabsMethodCallToEnumConst {
            php_version,
            class_registry: Some(class_registry),
            signatures: None,
        }
    }

    /// Adds the project's class signatures, so a call returning an enum counts as an enum operand.
    pub fn with_signatures(mut self, signatures: Arc<Collector>) -> Self {
        self.signatures = Some(signatures);
        self
    }
}

/// A magic case call, as its class and case names.
type Case = (String, String);

/// The rewrite picked for a call.
enum Plan {
    /// A magic static call becomes a case fetch.
    CaseFetch(Case),
    /// `->getKey()` or `->getValue()` becomes a property fetch; the receiver may be a magic call.
    Property(&'static str, Option<Case>),
    /// `->equals()` becomes `===`; either side may be a magic call.
    Identical(Option<Case>, Option<Case>),
}

impl Rule for MyCLabsMethodCallToEnumConst {
    fn name(&self) -> &'static str {
        "myclabs-method-call-to-enum-const"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 1)))
        {
            return false;
        }
        let plans = self.plans(root, context);
        if plans.is_empty() {
            return false;
        }

        let arena = context.arena;
        let wrapped = RefCell::new(HashSet::new());
        replace_with_parent(
            root,
            &mut |node, parent| {
                let Some(address) = call_address(node) else {
                    return false;
                };
                let Some(plan) = plans.get(&address) else {
                    return false;
                };
                if matches!(plan, Plan::Identical(..)) && needs_brackets(node, parent) {
                    wrapped.borrow_mut().insert(address);
                }
                true
            },
            &mut |node| {
                let address = call_address(node)?;
                let replacement = build(arena, node, plans.get(&address)?)?;
                if wrapped.borrow().contains(&address) {
                    return Some(precedence::wrap(arena, replacement));
                }
                Some(replacement)
            },
        );
        true
    }
}

impl MyCLabsMethodCallToEnumConst {
    /// Picks the rewrite of every call on the untouched tree, keyed by [`call_address`].
    fn plans(&self, root: &Node<'_>, context: &FileContext<'_>) -> HashMap<usize, Plan> {
        let registry = self.class_registry.as_deref();
        let resolver = context.object_types(root, registry);
        let mut prover = EnumProver {
            root,
            prover: Prover::new(&resolver, registry, ENUM_BASE, LIBRARY_METHODS),
            magic_locals: HashSet::new(),
            resolver: &resolver,
            signatures: self.signatures.as_deref(),
        };

        // a local assigned a magic case call is read before the rewrite turns the assignment into a case fetch
        let mut calls = Vec::new();
        scope::walk(root, &mut |node, scope| match node {
            Node::ExprStaticCall(_) => calls.push((node, scope.clone())),
            Node::ExprMethodCall(call) => {
                calls.push((node, scope.clone()));
                if let Some(var) = call.var.as_ref() {
                    prover.mark_magic_local(var, scope);
                }
                for argument in call.args.iter().flatten() {
                    if let Node::Argument(argument) = argument
                        && let Some(expr) = argument.expr.as_ref()
                    {
                        prover.mark_magic_local(expr, scope);
                    }
                }
            }
            _ => {}
        });

        let mut plans = HashMap::new();
        for (node, scope) in calls {
            let Some(address) = call_address(node) else {
                continue;
            };
            let plan = match node {
                Node::ExprStaticCall(_) => prover.prover.magic_call(node, &scope).map(Plan::CaseFetch),
                _ => refactor_method_call(&prover, node, &scope),
            };
            if let Some(plan) = plan {
                plans.insert(address, plan);
            }
        }
        plans
    }
}

/// Adds the locals whose only assignment is a magic case call, and the calls declared to return an enum.
struct EnumProver<'p, 't, 'a, 'r> {
    root: &'t Node<'a>,
    prover: Prover<'p, 'r>,
    magic_locals: HashSet<usize>,
    resolver: &'p Types<'r>,
    signatures: Option<&'p Collector>,
}

impl<'t, 'a> EnumProver<'_, 't, 'a, '_> {
    /// Whether a method or static call's callee declares a non-nullable enum class, or self on an enum class,
    /// as its return type.
    fn returns_enum(&self, expr: &Node<'_>, scope: &Scope<'t, 'a>) -> bool {
        let Some(signatures) = self.signatures else {
            return false;
        };
        let (receiver_types, method) = match expr {
            Node::ExprMethodCall(call) => (
                call.var.as_ref().and_then(|var| self.resolver.object_types(var, scope)),
                call.method.as_ref(),
            ),
            Node::ExprStaticCall(call) => (
                call.class
                    .as_ref()
                    .and_then(|class| self.resolver.class_types(class, scope)),
                call.call.as_ref(),
            ),
            _ => return false,
        };
        let Some([receiver]) = receiver_types.as_deref() else {
            return false;
        };
        let Some(method_name) = identifier_name(method) else {
            return false;
        };
        let receiver = receiver.strip_prefix('\\').unwrap_or(receiver);
        let Some(method) = signatures.declared_method(receiver, method_name) else {
            return false;
        };
        // self and static name the receiver or one of its ancestors, an enum class too once the receiver is one:
        // the enum base is no project class
        let mut returned = method.return_type.source.as_str();
        if method.returns_self || returned.eq_ignore_ascii_case("static") {
            returned = receiver;
        }
        if returned.is_empty() || returned.contains(['?', '|', '&']) {
            return false;
        }
        let returned = returned.strip_prefix('\\').unwrap_or(returned);
        self.resolver.all_subtypes(&[returned.to_string()], ENUM_BASE)
    }

    fn mark_magic_local(&mut self, expr: &Node<'_>, scope: &Scope<'t, 'a>) {
        let Node::ExprVariable(variable) = expr else {
            return;
        };
        let Some(name) = identifier_name(variable.name.as_ref()) else {
            return;
        };
        if name == "$this" {
            return;
        }
        let Some((Some(value), _)) = sole_definition(self.root, name, scope) else {
            return;
        };
        if self.prover.magic_call(value, scope).is_some() {
            self.magic_locals.insert(literalvariable::address(variable));
        }
    }

    /// Whether the expression is a magic case call, or a variable or property proven an enum.
    fn is_enum_operand(&self, expr: &Node<'_>, scope: &Scope<'t, 'a>) -> bool {
        if self.prover.magic_call(expr, scope).is_some() {
            return true;
        }
        match expr {
            Node::ExprVariable(variable) if self.magic_locals.contains(&literalvariable::address(variable)) => true,
            Node::ExprVariable(_) | Node::ExprPropertyFetch(_) => self.prover.is_enum(expr, scope),
            Node::ExprMethodCall(_) | Node::ExprStaticCall(_) => self.returns_enum(expr, scope),
            _ => false,
        }
    }
}

fn refactor_method_call<'t, 'a>(
    prover: &EnumProver<'_, 't, 'a, '_>,
    node: &Node<'_>,
    scope: &Scope<'t, 'a>,
) -> Option<Plan> {
    let Node::ExprMethodCall(call) = node else {
        return None;
    };
    let method_name = identifier_name(call.method.as_ref())?;
    let var = call.var.as_ref()?;
    let arguments = call.args.as_deref().unwrap_or_default();
    match method_name {
        "getKey" | "getValue" => {
            if !arguments.is_empty() || !prover.is_enum_operand(var, scope) {
                return None;
            }
            let property = if method_name == "getValue" { "value" } else { "name" };
            Some(Plan::Property(property, prover.prover.magic_call(var, scope)))
        }
        "equals" => {
            if arguments.len() != 1 || !prover.is_enum_operand(var, scope) {
                return None;
            }
            let Node::Argument(argument) = &arguments[0] else {
                return None;
            };
            if argument.name.is_some() || argument.variadic_tkn.is_some() {
                return None;
            }
            let expr = argument.expr.as_ref()?;
            if !prover.is_enum_operand(expr, scope) && !is_call(expr) {
                return None;
            }
            Some(Plan::Identical(
                prover.prover.magic_call(var, scope),
                prover.prover.magic_call(expr, scope),
            ))
        }
        _ => None,
    }
}

fn build<'a>(arena: &'a Arena, node: &mut Node<'a>, plan: &Plan) -> Option<Node<'a>> {
    match (node, plan) {
        (Node::ExprStaticCall(call), Plan::CaseFetch((class_name, case_name))) => {
            enumcase::case_fetch(arena, call, class_name, case_name)
        }
        (Node::ExprMethodCall(call), Plan::Property(property, case)) => {
            let var = operand(arena, call.var.take()?, case.as_ref());
            Some(
                ExprPropertyFetch {
                    var: Some(var),
                    object_operator_tkn: call.object_operator_tkn,
                    prop: Some(identifier(arena, TokenId::T_STRING, property)),
                    ..Default::default()
                }
                .node(arena),
            )
        }
        (Node::ExprMethodCall(call), Plan::Identical(left_case, right_case)) => {
            let Some(Node::Argument(argument)) = call.args.as_mut()?.first_mut() else {
                return None;
            };
            let mut right = operand(arena, argument.expr.take()?, right_case.as_ref());
            if leading_token(&right).is_some_and(|leading| tokens::whitespace_only(leading.free_floating)) {
                set_leading_trivia(arena, &mut right, tokens::whitespace(arena, " "));
            }
            let left = operand(arena, call.var.take()?, left_case.as_ref());
            let operator = tokens::token(arena, TokenId::T_IS_IDENTICAL, "===");
            Some(
                ExprBinaryIdentical {
                    left: Some(left),
                    op_tkn: Some(tokens::with_trivia(arena, operator, tokens::whitespace(arena, " "))),
                    right: Some(right),
                    ..Default::default()
                }
                .node(arena),
            )
        }
        _ => None,
    }
}

/// Turns a magic case call into its case fetch and keeps anything else.
fn operand<'a>(arena: &'a Arena, mut expr: Node<'a>, case: Option<&Case>) -> Node<'a> {
    if let (Some((class_name, case_name)), Node::ExprStaticCall(call)) = (case, &mut expr)
        && let Some(fetch) = enumcase::case_fetch(arena, call, class_name, case_name)
    {
        return fetch;
    }
    expr
}

/// Whether the expression is a call, whose result MyCLabs' equals() takes only as an enum of the same class or
/// null, just as `===` tells them apart.
fn is_call(expr: &Node<'_>) -> bool {
    matches!(expr, Node::ExprStaticCall(_) | Node::ExprMethodCall(_))
}

/// Whether a bare `===` in the slot would bind differently.
fn needs_brackets<'a>(node: &Node<'a>, parent: &Node<'a>) -> bool {
    let var = match parent {
        Node::ExprMethodCall(typed) => &typed.var,
        Node::ExprNullsafeMethodCall(typed) => &typed.var,
        Node::ExprPropertyFetch(typed) => &typed.var,
        Node::ExprNullsafePropertyFetch(typed) => &typed.var,
        Node::ExprArrayDimFetch(typed) => &typed.var,
        _ => return precedence::needs_brackets(parent, precedence::EQUALITY),
    };
    var.as_ref().is_some_and(|var| std::ptr::eq(var, node))
}

/// Identifies a static or method call by the address of its node.
fn call_address(node: &Node<'_>) -> Option<usize> {
    match node {
        Node::ExprStaticCall(call) => Some(std::ptr::from_ref(&**call) as usize),
        Node::ExprMethodCall(call) => Some(std::ptr::from_ref(&**call) as usize),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use php_parser::ast::Arena;
    use php_parser::version::Version;
    use php_parser::{Config, parse};

    use super::MyCLabsMethodCallToEnumConst;
    use rustor_base::classresolver::Registry;
    use rustor_base::classsignature::Collector;
    use rustor_base::rector::{FileContext, Rule};
    use rustor_base::testing::print;

    /// Stand in for the Source directory of Rector's fixtures, declared in another file and known through the
    /// registry.
    const SOURCES: &str = r"<?php
namespace Source;
use MyCLabs\Enum\Enum;
final class SomeEnum extends Enum { const USED_TO_BE_CONST = 'value'; public static function create(): self { return self::USED_TO_BE_CONST(); } }
final class SomeClass { public function getValue(): string { return 'value'; } }
final class MagicEnum extends Enum { public static function __callStatic($name, $arguments) {} }
";

    fn apply_and_print(source: &str, php_version: Version) -> String {
        let arena = Arena::new();
        let config = || Config {
            version: Some(Version::new(8, 1)),
        };
        let mut registry = Registry::new();
        let mut signatures = Collector::new();
        let mut sources_root = parse(&arena, SOURCES.as_bytes(), config())
            .expect("supported version")
            .root
            .expect("root node");
        FileContext::new(&arena, &mut sources_root);
        registry.collect(&sources_root);
        signatures.collect(&sources_root);

        let mut root = parse(&arena, source.as_bytes(), config())
            .expect("supported version")
            .root
            .expect("root node");
        let context = FileContext::new(&arena, &mut root);
        registry.collect(&root);
        signatures.collect(&root);

        let before = print(&root);
        let changed = MyCLabsMethodCallToEnumConst::with_registry(Some(php_version), Arc::new(registry))
            .with_signatures(Arc::new(signatures))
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
    fn turns_a_magic_static_call_into_a_case_fetch() {
        check(
            r"<?php namespace Fixture; use Source\SomeEnum; $compare = SomeEnum::USED_TO_BE_CONST();",
            r"<?php namespace Fixture; use Source\SomeEnum; $compare = \Source\SomeEnum::USED_TO_BE_CONST;",
        );
    }

    #[test]
    fn turns_get_key_and_get_value_into_name_and_value() {
        check(
            r"<?php namespace Fixture; use Source\SomeEnum; $name = SomeEnum::USED_TO_BE_CONST()->getKey(); $value = SomeEnum::USED_TO_BE_CONST()->getValue();",
            r"<?php namespace Fixture; use Source\SomeEnum; $name = \Source\SomeEnum::USED_TO_BE_CONST->name; $value = \Source\SomeEnum::USED_TO_BE_CONST->value;",
        );
    }

    #[test]
    fn reads_a_typed_parameter_as_the_enum() {
        check(
            r"<?php namespace Fixture; use Source\SomeEnum; function run(SomeEnum $enum) { return $enum->getValue(); }",
            r"<?php namespace Fixture; use Source\SomeEnum; function run(SomeEnum $enum) { return $enum->value; }",
        );
    }

    #[test]
    fn reads_a_local_assigned_a_magic_call_once_as_the_enum() {
        check(
            r"<?php namespace Fixture; use Source\SomeEnum; function run() { $enum = SomeEnum::USED_TO_BE_CONST(); return $enum->getKey(); }",
            r"<?php namespace Fixture; use Source\SomeEnum; function run() { $enum = \Source\SomeEnum::USED_TO_BE_CONST; return $enum->name; }",
        );
    }

    #[test]
    fn keeps_a_local_assigned_twice() {
        check(
            r"<?php namespace Fixture; use Source\SomeEnum; function run($other) { $enum = SomeEnum::USED_TO_BE_CONST(); $enum = $other; return $enum->getKey(); }",
            r"<?php namespace Fixture; use Source\SomeEnum; function run($other) { $enum = \Source\SomeEnum::USED_TO_BE_CONST; $enum = $other; return $enum->getKey(); }",
        );
    }

    #[test]
    fn turns_equals_into_an_identity_comparison() {
        check(
            r"<?php namespace Fixture; use Source\SomeEnum; function run(SomeEnum $enum) { $a = SomeEnum::USED_TO_BE_CONST()->equals($enum); $b = $enum->equals(SomeEnum::create()); return !$enum->equals(SomeEnum::USED_TO_BE_CONST()); }",
            r"<?php namespace Fixture; use Source\SomeEnum; function run(SomeEnum $enum) { $a = \Source\SomeEnum::USED_TO_BE_CONST === $enum; $b = $enum === SomeEnum::create(); return !($enum === \Source\SomeEnum::USED_TO_BE_CONST); }",
        );
    }

    #[test]
    fn reads_a_call_declared_to_return_the_enum_as_a_receiver() {
        check(
            r"<?php namespace Fixture; use Source\SomeEnum; final class Some { public function get(): SomeEnum {} public function getMaybe(): ?SomeEnum {} public function run(SomeEnum $other) { $a = SomeEnum::create()->equals($other); $b = $this->get()->equals($other); $c = $this->getMaybe()->equals($other); } }",
            r"<?php namespace Fixture; use Source\SomeEnum; final class Some { public function get(): SomeEnum {} public function getMaybe(): ?SomeEnum {} public function run(SomeEnum $other) { $a = SomeEnum::create() === $other; $b = $this->get() === $other; $c = $this->getMaybe()->equals($other); } }",
        );
    }

    #[test]
    fn keeps_library_static_methods() {
        check(
            r"<?php namespace Fixture; use Source\SomeEnum; $values = SomeEnum::values(); $enum = SomeEnum::from($value);",
            r"<?php namespace Fixture; use Source\SomeEnum; $values = SomeEnum::values(); $enum = SomeEnum::from($value);",
        );
    }

    #[test]
    fn keeps_a_static_method_the_enum_declares() {
        check(
            r"<?php namespace Fixture; use Source\SomeEnum; $enum = SomeEnum::create();",
            r"<?php namespace Fixture; use Source\SomeEnum; $enum = SomeEnum::create();",
        );
    }

    #[test]
    fn keeps_an_enum_overriding_call_static() {
        check(
            r"<?php namespace Fixture; use Source\MagicEnum; $enum = MagicEnum::SOME();",
            r"<?php namespace Fixture; use Source\MagicEnum; $enum = MagicEnum::SOME();",
        );
    }

    #[test]
    fn keeps_a_get_value_on_another_class() {
        check(
            r"<?php namespace Fixture; use Source\SomeClass; $object = new SomeClass(); $value = $object->getValue();",
            r"<?php namespace Fixture; use Source\SomeClass; $object = new SomeClass(); $value = $object->getValue();",
        );
    }

    #[test]
    fn keeps_an_unknown_class() {
        check(
            r"<?php namespace Fixture; use Unknown\SomeEnum; $compare = SomeEnum::USED_TO_BE_CONST();",
            r"<?php namespace Fixture; use Unknown\SomeEnum; $compare = SomeEnum::USED_TO_BE_CONST();",
        );
    }

    #[test]
    fn keeps_a_parent_call() {
        check(
            r"<?php namespace Fixture; final class SkipParentName extends \MyCLabs\Enum\Enum { public function run() { return parent::someCall(); } }",
            r"<?php namespace Fixture; final class SkipParentName extends \MyCLabs\Enum\Enum { public function run() { return parent::someCall(); } }",
        );
    }

    #[test]
    fn keeps_an_equals_against_an_unproven_variable() {
        check(
            r"<?php namespace Fixture; use Source\SomeEnum; function run(SomeEnum $enum, $other) { return $enum->equals($other); }",
            r"<?php namespace Fixture; use Source\SomeEnum; function run(SomeEnum $enum, $other) { return $enum->equals($other); }",
        );
    }

    #[test]
    fn skips_old_version() {
        let source = r"<?php namespace Fixture; use Source\SomeEnum; $compare = SomeEnum::USED_TO_BE_CONST();";
        assert_eq!(apply_and_print(source, Version::new(8, 0)), source);
    }
}
