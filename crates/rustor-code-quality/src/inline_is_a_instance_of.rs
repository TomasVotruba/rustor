//! Replaces `is_a()` on an object with the `instanceof` operator: `is_a($object, SomeType::class)` becomes
//! `$object instanceof SomeType`, a class held in a variable stays a variable, and a class constant of the file
//! holding `SomeType::class` gives its class, unless fetched by `static::`. The first argument must
//! be known to hold an object - a value typed with a class or `object`, not `$this` - and the call must have
//! no third argument.

use std::collections::HashMap;

use php_parser::ast::{Arena, ExprFunctionCall, ExprInstanceOf, IntoNode, Node, StmtClass};
use php_parser::position::Position;
use php_parser::token::TokenId;
use php_parser::typescope::{self, Scopes};
use php_parser::visitor::nsresolver::{attributes_resolved_name, resolved_name};
use php_parser::visitor::walk::for_each_child;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::funccall;
use rustor_base::rule::internal::nodeutil::{fully_qualified_name, identifier_name, text};
use rustor_base::rule::internal::nodewalk;
use rustor_base::rule::internal::precedence;
use rustor_base::rule::internal::tokens;

/// Replaces `is_a($object, SomeType::class)` with `$object instanceof SomeType`.
#[derive(Default)]
pub struct InlineIsAInstanceOf;

impl Rule for InlineIsAInstanceOf {
    fn name(&self) -> &'static str {
        "inline-is-a-instance-of"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut calls = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let scopes = typescope::collect(tree);
            let constants = class_constants(tree);
            collect_calls(tree, &scopes, &constants, "", &mut calls);
        }
        if calls.is_empty() {
            return false;
        }
        let arena = context.arena;
        nodewalk::replace(root, &mut |node| {
            let Node::ExprFunctionCall(call) = node else {
                return None;
            };
            let (wrap, held_class) = calls.remove(&address(call))?;
            let instance_of = to_instance_of(arena, call, held_class.as_deref())?;
            Some(if wrap {
                precedence::wrap(arena, instance_of)
            } else {
                instance_of
            })
        });
        true
    }
}

fn address(call: &ExprFunctionCall<'_>) -> usize {
    std::ptr::from_ref(call) as usize
}

/// The class a constant holds as `SomeType::class`, by the lowercased class declaring it and the constant name.
type ClassConstants = HashMap<(String, String), String>;

/// The constants of the file's classes holding a `SomeType::class`.
fn class_constants(root: &Node<'_>) -> ClassConstants {
    let mut constants = HashMap::new();
    nodewalk::inspect(root, &mut |node| {
        let Node::StmtClass(class) = node else {
            return true;
        };
        let class_name = class_name(class);
        for statement in class.stmts.iter().flatten() {
            let Node::StmtClassConstList(list) = statement else {
                continue;
            };
            for constant in list.consts.iter().flatten() {
                if let Node::StmtConstant(constant) = constant
                    && let Some(name) = identifier_name(constant.name.as_ref())
                    && let Some(Node::ExprClassConstFetch(fetch)) = &constant.expr
                    && identifier_name(fetch.r#const.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("class"))
                    && let Some(held) = fetch.class.as_ref().and_then(resolved_name)
                    && !is_relative_class(held)
                {
                    constants.insert(
                        (class_name.clone(), name.to_string()),
                        held.trim_start_matches('\\').to_string(),
                    );
                }
            }
        }
        true
    });
    constants
}

/// The lowercased fully qualified name of a class, empty for an anonymous one.
fn class_name(class: &StmtClass<'_>) -> String {
    attributes_resolved_name(&class.attributes)
        .unwrap_or_default()
        .trim_start_matches('\\')
        .to_lowercase()
}

fn is_relative_class(name: &str) -> bool {
    ["self", "static", "parent"]
        .iter()
        .any(|keyword| name.trim_start_matches('\\').eq_ignore_ascii_case(keyword))
}

/// The class held by the constant fetched as `self::NAME` or `SomeClass::NAME`.
fn held_class(expr: &Node<'_>, constants: &ClassConstants, class_name: &str) -> Option<String> {
    let Node::ExprClassConstFetch(fetch) = expr else {
        return None;
    };
    let name = identifier_name(fetch.r#const.as_ref())?.to_string();
    let fetched = match fetch.class.as_ref()? {
        Node::Identifier(keyword) => text(keyword.value),
        class => resolved_name(class)?,
    };
    let declaring = if fetched.eq_ignore_ascii_case("self") {
        class_name.to_string()
    } else {
        fetched.trim_start_matches('\\').to_lowercase()
    };
    (!declaring.is_empty())
        .then(|| constants.get(&(declaring, name)).cloned())
        .flatten()
}

/// Collects the convertible calls under node, by address, each with whether its parent needs brackets and the class
/// its constant holds. The class name is that of the enclosing class.
fn collect_calls(
    node: &Node<'_>,
    scopes: &Scopes<'_, '_>,
    constants: &ClassConstants,
    enclosing: &str,
    calls: &mut HashMap<usize, (bool, Option<String>)>,
) {
    let own_name = match node {
        Node::StmtClass(class) => Some(class_name(class)),
        // self is another class here
        Node::StmtTrait(_) | Node::StmtEnum(_) | Node::StmtInterface(_) => Some(String::new()),
        _ => None,
    };
    let enclosing = own_name.as_deref().unwrap_or(enclosing);
    for_each_child(node, &mut |child| {
        if let Some((call, held)) = convertible(child, scopes, constants, enclosing) {
            let wrap = precedence::needs_brackets(node, precedence::INSTANCE_OF);
            calls.insert(address(call), (wrap, held));
        }
        collect_calls(child, scopes, constants, enclosing, calls);
    });
}

fn convertible<'t, 'a>(
    node: &'t Node<'a>,
    scopes: &Scopes<'_, '_>,
    constants: &ClassConstants,
    enclosing: &str,
) -> Option<(&'t ExprFunctionCall<'a>, Option<String>)> {
    let call = funccall::named(node, "is_a", 2)?;
    let [Node::Argument(object), Node::Argument(class)] = call.args.as_deref()? else {
        return None;
    };
    let object = object.expr.as_ref()?;
    let class = class.expr.as_ref()?;
    let held = held_class(class, constants, enclosing);
    if (held.is_none() && !is_instance_of_class(class))
        || !precedence::binds_tighter(object, precedence::INSTANCE_OF)
        || !is_object(object, scopes)
    {
        return None;
    }
    // a comment inside the call goes with it
    if nodewalk::comment_text(node) != nodewalk::token_comments(nodewalk::leading_token(node)) {
        return None;
    }
    Some((call, held))
}

/// Whether is_a()'s class argument is what `instanceof` takes: a variable, or a `SomeType::class` fetch.
fn is_instance_of_class(expr: &Node<'_>) -> bool {
    match expr {
        Node::ExprVariable(variable) => matches!(variable.name, Some(Node::Identifier(_))),
        Node::ExprClassConstFetch(fetch) => {
            matches!(&fetch.r#const, Some(Node::Identifier(constant)) if text(constant.value).eq_ignore_ascii_case("class"))
                && matches!(
                    fetch.class,
                    Some(Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_) | Node::Identifier(_))
                )
        }
        _ => false,
    }
}

/// Whether an expression certainly holds an object, read from a type that allows no null, as Rector does.
fn is_object(expr: &Node<'_>, scopes: &Scopes<'_, '_>) -> bool {
    if let Node::ExprVariable(variable) = expr
        && identifier_name(variable.name.as_ref()) == Some("$this")
    {
        return false;
    }
    let Some(position) = node_position(expr) else {
        return false;
    };
    if scopes.is_nullable_declaration(expr, Some(position)) {
        return false;
    }
    scopes.resolve_type(expr, Some(position)).is_some_and(|type_name| {
        type_name.eq_ignore_ascii_case("object") || !typescope::is_builtin_type(&type_name.to_lowercase())
    })
}

fn node_position<'n>(expr: &'n Node<'_>) -> Option<&'n Position> {
    match expr {
        Node::ExprVariable(node) => node.position.as_ref(),
        Node::ExprPropertyFetch(node) => node.position.as_ref(),
        Node::ExprNew(node) => node.position.as_ref(),
        Node::ExprMethodCall(node) => node.position.as_ref(),
        _ => None,
    }
}

fn to_instance_of<'a>(arena: &'a Arena, call: &mut ExprFunctionCall<'a>, held_class: Option<&str>) -> Option<Node<'a>> {
    let leading = call
        .function
        .as_ref()
        .and_then(nodewalk::leading_token)
        .and_then(|leading| leading.free_floating);
    let [mut object, class] = <[Node<'a>; 2]>::try_from(funccall::take_argument_expressions(call)).ok()?;
    let mut class = match (held_class, class) {
        (Some(held), _) => fully_qualified_name(arena, held, None),
        (None, Node::ExprClassConstFetch(fetch)) => fetch.class.take()?,
        (None, class) => class,
    };
    nodewalk::set_leading_trivia(arena, &mut object, leading);
    nodewalk::set_leading_trivia(arena, &mut class, tokens::whitespace(arena, " "));
    let instance_of_tkn = tokens::token(arena, TokenId::T_INSTANCEOF, "instanceof");
    Some(
        ExprInstanceOf {
            expr: Some(object),
            instance_of_tkn: Some(tokens::with_trivia(
                arena,
                instance_of_tkn,
                tokens::whitespace(arena, " "),
            )),
            class: Some(class),
            ..Default::default()
        }
        .node(arena),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&InlineIsAInstanceOf, source, expected);
    }

    #[test]
    fn inlines_a_class_constant() {
        check(
            "<?php\nfunction run(object $object) {\n    return is_a($object, SomeType::class);\n}",
            "<?php\nfunction run(object $object) {\n    return $object instanceof SomeType;\n}",
        );
    }

    #[test]
    fn inlines_a_class_held_in_a_variable() {
        check(
            "<?php\nfunction run(object $object, string $type) {\n    return is_a($object, $type);\n}",
            "<?php\nfunction run(object $object, string $type) {\n    return $object instanceof $type;\n}",
        );
    }

    #[test]
    fn inlines_a_class_typed_value() {
        check(
            "<?php\nfunction run(Node $node) {\n    return !is_a($node, \\App\\Expr::class);\n}",
            "<?php\nfunction run(Node $node) {\n    return !$node instanceof \\App\\Expr;\n}",
        );
    }

    #[test]
    fn keeps_a_nullable_property() {
        let source = "<?php\nclass Foo {\n    private ?Foo $foo;\n    public function run() {\n        return is_a($this->foo, Foo::class);\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_this_as_rector_does() {
        let source =
            "<?php\nclass Foo {\n    public function run() {\n        return is_a($this, static::class);\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_string_value() {
        let source = "<?php\nfunction run(string $stringType) {\n    return is_a($stringType, SomeType::class);\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_string_class_name() {
        let source = "<?php\nfunction run(object $object) {\n    return is_a($object, 'SomeType');\n}";
        check(source, source);
    }

    #[test]
    fn keeps_an_untyped_value() {
        let source = "<?php\nfunction run($object) {\n    return is_a($object, SomeType::class);\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_third_argument() {
        let source = "<?php\nfunction run(object $object) {\n    return is_a($object, SomeType::class, true);\n}";
        check(source, source);
    }

    #[test]
    fn inlines_a_self_constant_holding_a_class() {
        check(
            "<?php\nnamespace App;\n\nuse Lib\\SomeType;\n\nfinal class Foo {\n    private const TYPE = SomeType::class;\n    public function run(object $object) {\n        return is_a($object, self::TYPE);\n    }\n}",
            "<?php\nnamespace App;\n\nuse Lib\\SomeType;\n\nfinal class Foo {\n    private const TYPE = SomeType::class;\n    public function run(object $object) {\n        return $object instanceof \\Lib\\SomeType;\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_late_bound_constant() {
        let source = "<?php\nabstract class Foo {\n    protected const TYPE = SomeType::class;\n    public function run(object $object) {\n        return is_a($object, static::TYPE);\n    }\n}";
        check(source, source);
    }
}
