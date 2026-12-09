//! Splits `$this->assertSame(['name' => 'John'], (array) $object)` into one
//! `$this->assertSame('John', $object->name)` per key.
//!
//! Only an object whose class is proven qualifies, and only literal values
//! under distinct keys that are valid property names.

use std::collections::{HashMap, HashSet};

use php_parser::ast::{Arena, ExprPropertyFetch, IntoNode, Node};
use php_parser::token::TokenId;
use php_parser::visitor::classresolver::Registry;

use rustor_base::rector::{FileContext, Rule};
use rustor_base::rule::internal::nodeutil::identifier;
use rustor_base::rule::internal::nodewalk::{
    clone, comment_text, expression_statements, leading_token, rewrite_statements, token_comments,
};
use rustor_base::rule::internal::objecttype::{self, Resolver};
use rustor_base::rule::internal::phpunit::{
    call_name, call_positional_arguments, extends_test_case, is_test_case_call, new_this_call,
};
use rustor_base::rule::internal::{literalvalue, tokens};

/// Splits an assert on an object cast to array into one assert per property.
pub struct AssertArrayCastedObjectToAssertSame;

impl Rule for AssertArrayCastedObjectToAssertSame {
    fn name(&self) -> &'static str {
        "assert-array-casted-object-to-assert-same"
    }

    fn apply<'a>(&self, root: &mut Node<'a>, context: &FileContext<'a>) -> bool {
        let arena = context.arena;
        let mut splits: HashMap<usize, std::vec::Vec<Node<'a>>> = HashMap::new();
        {
            let tree: &Node<'a> = root;
            let mut registry = Registry::new();
            registry.collect_with_resolved_names(tree);
            let resolver = Resolver::new(tree, Some(&registry));
            objecttype::walk(tree, &mut |node, scope| {
                let Node::StmtExpression(statement) = node else {
                    return;
                };
                let Some(call @ Node::ExprMethodCall(_)) = &statement.expr else {
                    return;
                };
                let in_test_case = matches!(scope.class_like, Some(Node::StmtClass(class)) if extends_test_case(class));
                if !is_test_case_call(call, in_test_case)
                    || !call_name(call).is_some_and(|name| name.eq_ignore_ascii_case("assertSame"))
                {
                    return;
                }
                if let Some(expressions) = split(arena, call, &resolver, scope) {
                    splits.insert(address(node), expressions);
                }
            });
        }
        if splits.is_empty() {
            return false;
        }
        rewrite_statements(root, &mut |statements| {
            if !statements
                .iter()
                .any(|statement| splits.contains_key(&address(statement)))
            {
                return;
            }
            let all = std::mem::replace(statements, php_parser::ast::Vec::new_in(arena));
            for statement in all {
                match splits.remove(&address(&statement)) {
                    Some(expressions) => statements.extend(expression_statements(arena, expressions, &statement)),
                    None => statements.push(statement),
                }
            }
        });
        true
    }
}

/// Identifies a node by its payload, which stays put while slots move.
fn address(node: &Node<'_>) -> usize {
    std::ptr::from_ref(node.attributes()) as usize
}

fn split<'t, 'a>(
    arena: &'a Arena,
    call: &Node<'a>,
    resolver: &Resolver<'t, 'a, '_>,
    scope: &objecttype::Scope<'t, 'a>,
) -> Option<std::vec::Vec<Node<'a>>> {
    let arguments = call_positional_arguments(call)?;
    if arguments.len() != 2 {
        return None;
    }
    let Some(Node::ExprArray(array)) = &arguments[0].expr else {
        return None;
    };
    let Some(Node::ExprCastArray(cast)) = &arguments[1].expr else {
        return None;
    };
    let object = cast.expr.as_ref()?;
    if resolver
        .object_types(object, scope)
        .is_none_or(|types| types.is_empty())
    {
        return None;
    }
    // a comment inside the assert would be lost
    if comment_text(call) != token_comments(leading_token(call)) {
        return None;
    }

    let mut expressions = std::vec::Vec::new();
    let mut seen = HashSet::new();
    for item in array.items.iter().flatten() {
        let Node::ExprArrayItem(item) = item else {
            continue;
        };
        if item.val.is_none() && item.key.is_none() {
            continue;
        }
        let (Some(key), Some(value)) = (&item.key, &item.val) else {
            return None;
        };
        if item.ellipsis_tkn.is_some() || item.ampersand_tkn.is_some() {
            return None;
        }
        let key = literalvalue::from_expr(key)?;
        let name = std::str::from_utf8(key.as_string()?).ok()?;
        if !is_property_name(name) || !seen.insert(name.to_string()) {
            return None;
        }
        let expected = literalvalue::expr(arena, &literalvalue::from_expr(value)?)?;
        let fetch = ExprPropertyFetch {
            var: Some(clone(arena, object)),
            object_operator_tkn: Some(tokens::token(arena, TokenId::T_OBJECT_OPERATOR, "->")),
            prop: Some(identifier(arena, TokenId::T_STRING, name)),
            ..Default::default()
        }
        .node(arena);
        expressions.push(new_this_call(arena, "assertSame", vec![expected, fetch]));
    }
    (!expressions.is_empty()).then_some(expressions)
}

/// Matches `^[A-Za-z_][A-Za-z0-9_]*$`.
fn is_property_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == b'_')
        && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

#[cfg(test)]
mod tests {
    use super::AssertArrayCastedObjectToAssertSame;
    use rustor_base::testing::assert_rule;

    fn check(source: &str, expected: &str) {
        assert_rule(&AssertArrayCastedObjectToAssertSame, source, expected);
    }

    #[test]
    fn splits_the_assert_per_property() {
        check(
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test()\n    {\n        $someObject = new SomeObject();\n\n        $this->assertSame([\n            'name' => \"John\",\n            'surname' => 'Doe',\n        ], (array) $someObject);\n    }\n}",
            "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test()\n    {\n        $someObject = new SomeObject();\n        $this->assertSame('John', $someObject->name);\n        $this->assertSame('Doe', $someObject->surname);\n    }\n}",
        );
    }

    #[test]
    fn keeps_a_cast_of_an_unproven_value() {
        let source = "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test()\n    {\n        $someObject = 'some string';\n        $this->assertSame(['name' => 'John'], (array) $someObject);\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_integer_keys_computed_values_and_messages() {
        let source = "<?php\nfinal class SomeTest extends \\PHPUnit\\Framework\\TestCase\n{\n    public function test(SomeObject $someObject)\n    {\n        $this->assertSame(['John'], (array) $someObject);\n        $this->assertSame(['name' => $name], (array) $someObject);\n        $this->assertSame(['name' => 'John'], (array) $someObject, 'message');\n    }\n}";
        check(source, source);
    }

    #[test]
    fn keeps_a_call_outside_a_test_case() {
        let source = "<?php\nfinal class Checker\n{\n    public function check(SomeObject $someObject)\n    {\n        $this->assertSame(['name' => 'John'], (array) $someObject);\n    }\n}";
        check(source, source);
    }
}
