//! Rewrites `$object::class`, which PHP 8.0 introduced, into
//! `get_class($object)`.

use php_parser::ast::{Arena, Argument, ExprFunctionCall, IntoNode, Name, Node, Vec};

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::{identifier_name, move_leading_trivia, name_part};
use rustor_base::rule::internal::nodewalk::{replace, set_leading_trivia};
use rustor_base::rule::internal::tokens::char_token;

/// Replaces `::class` on an expression with a get_class() call.
pub struct ClassOnObjectToGetClass;

impl Rule for ClassOnObjectToGetClass {
    fn name(&self) -> &'static str {
        "downgrade-class-on-object-to-get-class"
    }

    fn needles(&self) -> &'static [&'static str] {
        &["::"]
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let mut changed = false;
        replace(root, &mut |node| {
            let Node::ExprClassConstFetch(fetch) = node else {
                return None;
            };
            if !identifier_name(fetch.r#const.as_ref()).is_some_and(|name| name.eq_ignore_ascii_case("class"))
                || fetch.class.as_ref().is_none_or(is_class_name)
            {
                return None;
            }
            let object = fetch.class.take()?;
            changed = true;
            Some(get_class(context.arena, object))
        });
        changed
    }
}

/// Whether the node is a name or keyword (`Foo`, `self`, `static`), which
/// keeps its `::class`; only an expression on the left changes.
fn is_class_name(node: &Node<'_>) -> bool {
    matches!(
        node,
        Node::Name(_) | Node::NameFullyQualified(_) | Node::NameRelative(_) | Node::Identifier(_)
    )
}

fn get_class<'a>(arena: &'a Arena, mut object: Node<'a>) -> Node<'a> {
    let mut parts = Vec::new_in(arena);
    parts.push(name_part(arena, "get_class", None));
    let mut function = Name {
        parts: Some(parts),
        ..Default::default()
    }
    .node(arena);
    move_leading_trivia(arena, &object, &mut function);
    set_leading_trivia(arena, &mut object, None);

    let mut args = Vec::new_in(arena);
    args.push(
        Argument {
            expr: Some(object),
            ..Default::default()
        }
        .node(arena),
    );
    ExprFunctionCall {
        function: Some(function),
        open_parenthesis_tkn: Some(char_token(arena, b'(')),
        args: Some(args),
        close_parenthesis_tkn: Some(char_token(arena, b')')),
        ..Default::default()
    }
    .node(arena)
}

#[cfg(test)]
mod tests {
    use php_parser::version::Version;

    use super::ClassOnObjectToGetClass;
    use rustor_base::testing::assert_rule_as;

    fn check(source: &str, expected: &str) {
        assert_rule_as(&ClassOnObjectToGetClass, Version::new(8, 0), source, expected);
    }

    #[test]
    fn replaces_class_on_a_variable() {
        check(
            "<?php\nfunction run($object)\n{\n    return $object::class;\n}",
            "<?php\nfunction run($object)\n{\n    return get_class($object);\n}",
        );
    }

    #[test]
    fn replaces_class_on_a_function_call() {
        check("<?php\nreturn test()::class;", "<?php\nreturn get_class(test());");
    }

    #[test]
    fn replaces_class_on_property_fetches() {
        check(
            "<?php\n$first = $this->rector::class;\n$second = self::$rector::class;",
            "<?php\n$first = get_class($this->rector);\n$second = get_class(self::$rector);",
        );
    }

    #[test]
    fn keeps_class_on_class_names_and_keywords() {
        check(
            "<?php\n$first = Foo::class;\n$second = \\Foo\\Bar::class;\n$third = static::class;\n$fourth = self::class;",
            "<?php\n$first = Foo::class;\n$second = \\Foo\\Bar::class;\n$third = static::class;\n$fourth = self::class;",
        );
    }

    #[test]
    fn keeps_other_constants_on_an_object() {
        check("<?php\nreturn $object::NAME;", "<?php\nreturn $object::NAME;");
    }
}
