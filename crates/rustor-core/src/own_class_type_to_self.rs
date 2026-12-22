//! Rewrites the name of the enclosing class into `self` in property, param and
//! return types. Traits and anonymous classes are left alone, as `self` names
//! another class there.

use php_parser::ast::{Arena, Node};
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::classscope;
use rustor_base::rule::internal::nodeutil::name_text;
use rustor_base::rule::internal::nodewalk::{inspect_mut, leading_token};

/// Replaces the own class name with `self` in types.
pub struct OwnClassTypeToSelf;

impl Rule for OwnClassTypeToSelf {
    fn name(&self) -> &'static str {
        "own-class-type-to-self"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        inspect_mut(root, &mut |node| {
            let (attributes, statements) = match node {
                Node::StmtClass(class) if class.name.is_some() => (&class.attributes, &mut class.stmts),
                Node::StmtInterface(interface) => (&interface.attributes, &mut interface.stmts),
                Node::StmtEnum(declared) => (&declared.attributes, &mut declared.stmts),
                _ => return true,
            };
            let Some(class_name) = attributes_resolved_name(attributes) else {
                return true;
            };
            for statement in statements.iter_mut().flatten() {
                match statement {
                    Node::StmtPropertyList(properties) => {
                        changed |= rewrite(context.arena, &mut properties.r#type, class_name);
                    }
                    Node::StmtClassMethod(method) => {
                        changed |= rewrite(context.arena, &mut method.return_type, class_name);
                        for param in method.params.iter_mut().flatten() {
                            if let Node::Parameter(param) = param {
                                changed |= rewrite(context.arena, &mut param.r#type, class_name);
                            }
                        }
                    }
                    _ => {}
                }
            }
            true
        });
        changed
    }
}

fn rewrite<'a>(arena: &'a Arena, type_node: &mut Option<Node<'a>>, class_name: &str) -> bool {
    type_node
        .as_mut()
        .is_some_and(|type_node| rewrite_type(arena, type_node, class_name))
}

/// Swaps the class name for `self` in the type and the types nested in it.
fn rewrite_type<'a>(arena: &'a Arena, type_node: &mut Node<'a>, class_name: &str) -> bool {
    let members = match type_node {
        Node::Nullable(nullable) => return rewrite(arena, &mut nullable.expr, class_name),
        Node::Union(union) => &mut union.types,
        Node::Intersection(intersection) => &mut intersection.types,
        Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_) => {
            if !resolved_name(type_node).is_some_and(|resolved| resolved.eq_ignore_ascii_case(class_name)) {
                return false;
            }
            let trivia = leading_token(type_node).and_then(|leading| leading.free_floating);
            *type_node = classscope::keyword(arena, "self", trivia);
            return true;
        }
        _ => return false,
    };
    // `self|self` is a fatal error
    if members
        .iter()
        .flatten()
        .any(|member| matches!(member, Node::Name(_)) && name_text(member).eq_ignore_ascii_case("self"))
    {
        return false;
    }
    let mut changed = false;
    for member in members.iter_mut().flatten() {
        changed |= rewrite_type(arena, member, class_name);
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::OwnClassTypeToSelf;
    use rustor_base::testing::assert_rule;

    fn assert(source: &str, expected: &str) {
        assert_rule(&OwnClassTypeToSelf, source, expected);
    }

    fn assert_kept(source: &str) {
        assert(source, source);
    }

    #[test]
    fn rewrites_property_param_and_return_types() {
        assert(
            r"<?php namespace App; class Foo { private Foo $a; private ?Foo $b = null; public function __construct(private ?Foo $c = null) {} public function merge(Foo|array $d, /* rest */ Foo ...$e): Foo { return $this; } }",
            r"<?php namespace App; class Foo { private self $a; private ?self $b = null; public function __construct(private ?self $c = null) {} public function merge(self|array $d, /* rest */ self ...$e): self { return $this; } }",
        );
    }

    #[test]
    fn rewrites_a_fully_qualified_name() {
        assert(
            r"<?php namespace App; class Foo { public function run(\App\Foo $a): void {} }",
            r"<?php namespace App; class Foo { public function run(self $a): void {} }",
        );
    }

    #[test]
    fn rewrites_intersection_types() {
        assert(
            r"<?php class Foo { public function run((Foo&\Countable)|null $a, Foo&\Countable $b): void {} }",
            r"<?php class Foo { public function run((self&\Countable)|null $a, self&\Countable $b): void {} }",
        );
    }

    #[test]
    fn rewrites_interface_and_enum_methods() {
        assert(
            r"<?php interface Foo { public function filter(?callable $a = null): Foo; public function find(string $b): ?Foo; }",
            r"<?php interface Foo { public function filter(?callable $a = null): self; public function find(string $b): ?self; }",
        );
        assert(
            r"<?php enum Foo { case One; public function next(Foo $a): Foo { return $a; } }",
            r"<?php enum Foo { case One; public function next(self $a): self { return $a; } }",
        );
    }

    #[test]
    fn keeps_a_union_that_already_holds_self() {
        assert_kept(r"<?php class Foo { public function run(self $a, self|Foo $b): static { return $this; } }");
    }

    #[test]
    fn keeps_static_in_a_class_that_can_be_extended() {
        assert_kept(r"<?php class Foo { public function with(string $a): static { return clone $this; } }");
    }

    #[test]
    fn keeps_an_anonymous_class() {
        assert_kept(
            r"<?php class Foo { public function run(): object { return new class { public function create(Foo $a): Foo { return $a; } }; } }",
        );
    }

    #[test]
    fn keeps_another_class_of_the_same_short_name() {
        assert_kept(r"<?php namespace App; class Foo { public function run(\Another\Foo $a): \Foo {} }");
    }

    #[test]
    fn keeps_a_trait() {
        assert_kept(r"<?php trait Foo { public function run(Foo $a): Foo {} }");
    }

    #[test]
    fn keeps_types_of_a_closure() {
        assert_kept(r"<?php class Foo { public function run() { return fn (Foo $a): Foo => $a; } }");
    }
}
