//! Rewrites the name of the enclosing class into `self` in `new`, `instanceof`,
//! constant and static property fetches. A static method call converts only
//! where nothing can extend the class, as `self::` forwards late static binding
//! and the class name does not. Closures, traits and anonymous classes are left
//! alone, as `self` can name another class there.

use php_parser::ast::{Arena, Node};
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classscope;
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token};

/// Replaces the own class name with `self`.
pub struct OwnClassNameToSelf;

impl Rule for OwnClassNameToSelf {
    fn name(&self) -> &'static str {
        "own-class-name-to-self"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let (attributes, is_final, statements) = match node {
                Node::StmtClass(class) if class.name.is_some() => (
                    &class.attributes,
                    classscope::has_final_modifier(class),
                    &mut class.stmts,
                ),
                Node::StmtInterface(interface) => (&interface.attributes, false, &mut interface.stmts),
                Node::StmtEnum(declared) => (&declared.attributes, true, &mut declared.stmts),
                _ => return true,
            };
            if let Some(class_name) = attributes_resolved_name(attributes) {
                for statement in statements.iter_mut().flatten() {
                    changed |= rewrite(context.arena, statement, class_name, is_final);
                }
            }
            true
        });
        changed
    }
}

/// Swaps the class name for `self` in every expression of the class scope.
fn rewrite<'a>(arena: &'a Arena, statement: &mut Node<'a>, class_name: &str, is_final: bool) -> bool {
    let mut changed = false;
    inspect_mut(statement, &mut |node| {
        let class = match node {
            Node::ExprClosure(_)
            | Node::ExprArrowFunction(_)
            | Node::StmtFunction(_)
            | Node::StmtClass(_)
            | Node::StmtInterface(_)
            | Node::StmtTrait(_)
            | Node::StmtEnum(_) => return false,
            Node::ExprNew(new) => &mut new.class,
            Node::ExprInstanceOf(instance_of) => &mut instance_of.class,
            Node::ExprClassConstFetch(fetch) => &mut fetch.class,
            Node::ExprStaticPropertyFetch(fetch) => &mut fetch.class,
            Node::ExprStaticCall(call) if is_final => &mut call.class,
            _ => return true,
        };
        if let Some(name @ (Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_))) = class
            && resolved_name(name).is_some_and(|resolved| resolved.eq_ignore_ascii_case(class_name))
        {
            let trivia = leading_token(name).and_then(|leading| leading.free_floating);
            *name = classscope::keyword(arena, "self", trivia);
            changed = true;
        }
        true
    });
    changed
}

#[cfg(test)]
mod tests {
    use super::OwnClassNameToSelf;
    use rustor_base::testing::assert_rule;

    fn assert(source: &str, expected: &str) {
        assert_rule(&OwnClassNameToSelf, source, expected);
    }

    fn assert_kept(source: &str) {
        assert(source, source);
    }

    #[test]
    fn rewrites_expressions() {
        assert(
            r"<?php namespace App; class Foo { const A = 1; private static $b; public function run($c = Foo::A) { Foo::$b = /* own */ Foo::class; return $c instanceof Foo ? $c : new Foo(Foo::A); } }",
            r"<?php namespace App; class Foo { const A = 1; private static $b; public function run($c = self::A) { self::$b = /* own */ self::class; return $c instanceof self ? $c : new self(self::A); } }",
        );
    }

    #[test]
    fn rewrites_a_fully_qualified_name() {
        assert(
            r"<?php namespace App; class Foo { public function run($a) { return $a instanceof \App\Foo; } }",
            r"<?php namespace App; class Foo { public function run($a) { return $a instanceof self; } }",
        );
    }

    #[test]
    fn rewrites_interface_constant() {
        assert(
            r"<?php interface Foo { const A = 1; const B = Foo::A; }",
            r"<?php interface Foo { const A = 1; const B = self::A; }",
        );
    }

    #[test]
    fn rewrites_a_static_call_where_nothing_extends_the_class() {
        assert(
            r"<?php final class Foo { public function run() { return Foo::create(); } }",
            r"<?php final class Foo { public function run() { return self::create(); } }",
        );
        assert(
            r"<?php enum Foo: int { case A = 1; public function run() { return Foo::from(Foo::A->value); } }",
            r"<?php enum Foo: int { case A = 1; public function run() { return self::from(self::A->value); } }",
        );
    }

    #[test]
    fn keeps_a_static_call_in_a_class_that_can_be_extended() {
        assert_kept(r"<?php class Foo { public function run() { return Foo::create(); } }");
    }

    #[test]
    fn keeps_static_in_a_class_that_can_be_extended() {
        assert_kept(
            r"<?php class Foo { const A = 1; public static function create(): static { return new static(); } public function run($a) { return $a instanceof static && static::A === 1; } }",
        );
    }

    #[test]
    fn keeps_closures() {
        assert_kept(
            r"<?php class Foo { public function run() { return [function () { return Foo::class; }, fn () => new Foo()]; } }",
        );
    }

    #[test]
    fn keeps_an_anonymous_class() {
        assert_kept(
            r"<?php class Foo { public function run() { return new class { public function run() { return new Foo(); } }; } }",
        );
    }

    #[test]
    fn keeps_a_trait() {
        assert_kept(r"<?php trait Foo { public function run() { return Foo::class; } }");
    }

    #[test]
    fn keeps_another_class_of_the_same_short_name() {
        assert_kept(r"<?php namespace App; class Foo { public function run() { return \Foo::class; } }");
    }

    #[test]
    fn keeps_types() {
        assert_kept(r"<?php class Foo { private ?Foo $a; public function run(Foo $b): Foo { return $b; } }");
    }
}
