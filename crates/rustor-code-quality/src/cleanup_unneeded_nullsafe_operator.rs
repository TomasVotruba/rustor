//! Turns `$x?->method()` into `$x->method()` when $x is a call whose declared
//! return type cannot be null. The callee must be declared in the same file:
//! a function of the file's namespace, a method of the enclosing class, or a
//! method of a class the file declares. A single class type, `self`, `static`
//! or `object` proves an object.

use std::collections::HashSet;

use php_parser::ast::{ExprMethodCall, IntoNode, Node, StmtClass};
use php_parser::token::TokenId;
use php_parser::version::Version;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::localcallee::is_this;
use rustor_base::rule::internal::nodeutil::{identifier_name, text};
use rustor_base::rule::internal::nodewalk::{inspect, replace};
use rustor_base::rule::internal::samefile::{self, Declarations, find_method, unqualified_name};
use rustor_base::rule::internal::tokens;

/// The built-in type names that do not guarantee an object.
const NON_OBJECT_TYPES: &[&str] = &[
    "array", "bool", "callable", "false", "float", "int", "iterable", "mixed", "never", "null", "string", "true",
    "void",
];

/// Drops the nullsafe operator after a call that always returns an object.
#[derive(Default)]
pub struct CleanupUnneededNullsafeOperator {
    pub php_version: Option<Version>,
}

impl CleanupUnneededNullsafeOperator {
    pub fn new(php_version: Option<Version>) -> Self {
        CleanupUnneededNullsafeOperator { php_version }
    }
}

impl Rule for CleanupUnneededNullsafeOperator {
    fn name(&self) -> &'static str {
        "cleanup-unneeded-nullsafe-operator"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        if self
            .php_version
            .is_some_and(|version| version.less(&Version::new(8, 0)))
        {
            return false;
        }
        let eligible = eligible_calls(root);
        if eligible.is_empty() {
            return false;
        }
        let mut changed = false;

        let arena = context.arena;
        replace(root, &mut |node| {
            if !eligible.contains(&node_id(node)) {
                return None;
            }
            let Node::ExprNullsafeMethodCall(call) = node else {
                return None;
            };
            if !matches!(call.method, Some(Node::Identifier(_))) {
                return None;
            }
            let mut operator = tokens::token(arena, TokenId::T_OBJECT_OPERATOR, "->");
            if let Some(nullsafe) = call.object_operator_tkn {
                operator = tokens::with_trivia(arena, operator, nullsafe.free_floating);
            }
            changed = true;
            Some(
                ExprMethodCall {
                    position: call.position,
                    var: call.var.take(),
                    object_operator_tkn: Some(operator),
                    open_curly_bracket_tkn: call.open_curly_bracket_tkn,
                    method: call.method.take(),
                    close_curly_bracket_tkn: call.close_curly_bracket_tkn,
                    open_parenthesis_tkn: call.open_parenthesis_tkn,
                    args: call.args.take(),
                    separator_tkns: call.separator_tkns.take(),
                    close_parenthesis_tkn: call.close_parenthesis_tkn,
                    ..Default::default()
                }
                .node(arena),
            )
        });
        changed
    }
}

/// The nullsafe calls made on a call that always returns an object.
fn eligible_calls(root: &Node<'_>) -> HashSet<usize> {
    let mut eligible = HashSet::new();
    let Some(declarations) = samefile::collect(root) else {
        return eligible;
    };
    inspect(root, &mut |node| {
        if let Node::ExprNullsafeMethodCall(call) = node
            && returns_object(&declarations, call.var.as_ref(), None)
        {
            eligible.insert(node_id(node));
        }
        true
    });
    for class in declarations.classes.values() {
        for statement in class.stmts.iter().flatten() {
            let Node::StmtClassMethod(method) = statement else {
                continue;
            };
            let Some(body) = &method.stmt else {
                continue;
            };
            inspect_class_scope(body, &mut |node, var| {
                if returns_object(&declarations, var, Some(class)) {
                    eligible.insert(node_id(node));
                }
            });
        }
    }
    eligible
}

/// Visits the nullsafe calls whose `$this`, `self` and `static` are the
/// enclosing class, stopping at closures and nested declarations.
fn inspect_class_scope<'t, 'a>(body: &'t Node<'a>, visit: &mut dyn FnMut(&'t Node<'a>, Option<&'t Node<'a>>)) {
    inspect(body, &mut |node| match node {
        Node::ExprClosure(_)
        | Node::ExprArrowFunction(_)
        | Node::StmtFunction(_)
        | Node::StmtClass(_)
        | Node::StmtTrait(_)
        | Node::StmtInterface(_)
        | Node::StmtEnum(_) => false,
        Node::ExprNullsafeMethodCall(call) => {
            visit(node, call.var.as_ref());
            true
        }
        _ => true,
    });
}

/// Whether a call reaches a same-file callee declaring an object return type.
fn returns_object<'t, 'a>(
    collected: &Declarations<'t, 'a>,
    expr: Option<&Node<'_>>,
    enclosing: Option<&'t StmtClass<'a>>,
) -> bool {
    match expr {
        Some(Node::ExprFunctionCall(call)) => unqualified_name(call.function.as_ref())
            .and_then(|name| collected.functions.get(&name.to_lowercase()))
            .is_some_and(|function| is_object_type(function.return_type.as_ref())),
        Some(Node::ExprMethodCall(call)) => {
            let mut class = newed_class(collected, call.var.as_ref());
            if class.is_none() && is_this(call.var.as_ref()) {
                class = enclosing;
            }
            is_object_type(method_return_type(class, call.method.as_ref()))
        }
        Some(Node::ExprStaticCall(call)) => {
            let class = static_call_class(collected, call.class.as_ref(), enclosing);
            is_object_type(method_return_type(class, call.call.as_ref()))
        }
        _ => false,
    }
}

/// The same-file class a `new X()` or `(new X())` creates.
fn newed_class<'t, 'a>(collected: &Declarations<'t, 'a>, mut expr: Option<&Node<'_>>) -> Option<&'t StmtClass<'a>> {
    if let Some(Node::ExprBrackets(brackets)) = expr {
        expr = brackets.expr.as_ref();
    }
    let Some(Node::ExprNew(new)) = expr else {
        return None;
    };
    let name = unqualified_name(new.class.as_ref())?;
    collected.classes.get(&name.to_lowercase()).copied()
}

/// The class a static call names: `self`, `static` and the enclosing class's
/// own name inside it, or any same-file class.
fn static_call_class<'c, 'a>(
    collected: &Declarations<'c, 'a>,
    class: Option<&Node<'_>>,
    enclosing: Option<&'c StmtClass<'a>>,
) -> Option<&'c StmtClass<'a>> {
    if let Some(Node::Identifier(identifier)) = class
        && text(identifier.value).eq_ignore_ascii_case("static")
    {
        return enclosing;
    }
    let name = unqualified_name(class)?.to_lowercase();
    match name.as_str() {
        "self" => enclosing,
        "static" | "parent" => None,
        _ => collected.classes.get(&name).copied(),
    }
}

/// The declared return type of a method the class itself declares.
fn method_return_type<'t, 'a>(class: Option<&'t StmtClass<'a>>, method: Option<&Node<'_>>) -> Option<&'t Node<'a>> {
    let method_name = identifier_name(method)?;
    find_method(class, method_name)?.return_type.as_ref()
}

/// Whether a declared type is a single non-nullable class name, `self`,
/// `static` or `object`.
fn is_object_type(declared: Option<&Node<'_>>) -> bool {
    match declared {
        Some(Node::Identifier(identifier)) => text(identifier.value).eq_ignore_ascii_case("static"),
        Some(Node::NameFullyQualified(_)) => true,
        Some(Node::Name(name)) => match name.parts.as_deref().unwrap_or_default() {
            [Node::NamePart(part)] => !NON_OBJECT_TYPES.contains(&text(part.value).to_lowercase().as_str()),
            [_] => false,
            _ => true,
        },
        _ => false,
    }
}

fn node_id(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn assert_default(source: &str, expected: &str) {
        assert_rule(
            &CleanupUnneededNullsafeOperator::new(Some(Version::new(8, 0))),
            source,
            expected,
        );
    }

    #[test]
    fn drops_nullsafe_after_a_same_file_function_returning_a_class() {
        assert_default(
            "<?php\nfunction get(): Foo { return new Foo(); }\necho get()?->name();",
            "<?php\nfunction get(): Foo { return new Foo(); }\necho get()->name();",
        );
    }

    #[test]
    fn drops_nullsafe_inside_a_namespace() {
        assert_default(
            "<?php\nnamespace App;\nfunction get(): \\App\\Foo { return new Foo(); }\necho get()?->name();",
            "<?php\nnamespace App;\nfunction get(): \\App\\Foo { return new Foo(); }\necho get()->name();",
        );
    }

    #[test]
    fn drops_nullsafe_after_a_method_of_a_new_same_file_class() {
        assert_default(
            "<?php\nclass Foo { public function get(): Foo { return $this; } }\n(new Foo())->get()?->name();",
            "<?php\nclass Foo { public function get(): Foo { return $this; } }\n(new Foo())->get()->name();",
        );
    }

    #[test]
    fn drops_nullsafe_after_a_this_call_returning_static() {
        assert_default(
            "<?php\nclass Foo { public function get(): static { return $this; } public function run() { return $this->get()?->name(); } }",
            "<?php\nclass Foo { public function get(): static { return $this; } public function run() { return $this->get()->name(); } }",
        );
    }

    #[test]
    fn drops_nullsafe_after_a_self_call_returning_self() {
        assert_default(
            "<?php\nclass Foo { public static function create(): self { return new self(); } public function run() { return self::create()?->name(); } }",
            "<?php\nclass Foo { public static function create(): self { return new self(); } public function run() { return self::create()->name(); } }",
        );
    }

    #[test]
    fn drops_nullsafe_after_a_static_call_on_a_same_file_class() {
        assert_default(
            "<?php\nclass Foo { public static function create(): object { return new self(); } }\nFoo::create()?->name();",
            "<?php\nclass Foo { public static function create(): object { return new self(); } }\nFoo::create()->name();",
        );
    }

    #[test]
    fn keeps_a_nullable_return_type() {
        let source = "<?php\nfunction get(): ?Foo { return null; }\necho get()?->name();";
        assert_default(source, source);
    }

    #[test]
    fn keeps_a_union_return_type() {
        let source = "<?php\nfunction get(): Foo|Bar { return new Foo(); }\necho get()?->name();";
        assert_default(source, source);
    }

    #[test]
    fn keeps_a_scalar_return_type() {
        let source = "<?php\nfunction get(): mixed { return null; }\necho get()?->name();";
        assert_default(source, source);
    }

    #[test]
    fn keeps_a_function_declared_elsewhere() {
        let source = "<?php\necho get()?->name();";
        assert_default(source, source);
    }

    #[test]
    fn keeps_a_conditionally_declared_function() {
        let source = "<?php\nif (true) { function get(): Foo { return new Foo(); } }\necho get()?->name();";
        assert_default(source, source);
    }

    #[test]
    fn keeps_a_this_call_inside_a_closure() {
        let source = "<?php\nclass Foo { public function get(): Foo { return $this; } public function run() { return function () { return $this->get()?->name(); }; } }";
        assert_default(source, source);
    }

    #[test]
    fn keeps_an_inherited_method() {
        let source = "<?php\nclass Foo extends Bar { public function run() { return $this->get()?->name(); } }";
        assert_default(source, source);
    }

    #[test]
    fn keeps_a_this_call_outside_a_class() {
        let source = "<?php\nfunction get(): Foo { return new Foo(); }\n$this->get()?->name();";
        assert_default(source, source);
    }

    #[test]
    fn keeps_a_file_with_two_namespaces() {
        let source =
            "<?php\nnamespace A { function get(): Foo { return new Foo(); } }\nnamespace B { echo get()?->name(); }";
        assert_default(source, source);
    }

    #[test]
    fn keeps_a_nullsafe_on_a_variable() {
        let source = "<?php\n$foo?->name();";
        assert_default(source, source);
    }

    #[test]
    fn skips_below_php80() {
        let source = "<?php\nfunction get(): Foo { return new Foo(); }\necho get()?->name();";
        assert_rule(
            &CleanupUnneededNullsafeOperator::new(Some(Version::new(7, 4))),
            source,
            source,
        );
    }
}
